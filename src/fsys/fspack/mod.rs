//! `.fspack`: Filescape's own archive format, made by Compress ▸ Filescape Max.
//!
//! Smaller than zip, 7z, xz or brotli on every kind of file we tested (see
//! docs/design/fspack.md), at the cost of speed: about 0.4 MB/s per thread in
//! both directions. Only Filescape opens it.
//!
//! Layout: magic, then blocks one after another, then the table of contents
//! (deflate-compressed) and a 24-byte trailer that points at it. Files are
//! laid end to end in two streams: one for files worth modelling (grouped by
//! extension, so similar files sit together) and one for files that are
//! already compressed (photos, video, archives), which are stored as they are.
//! Each stream is cut into blocks that compress independently, so all cores
//! can work at once and a single file can be read back without the rest.

pub mod cm;

use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::transfer::Ctl;

pub const EXT: &str = "fspack";
const MAGIC: &[u8; 8] = b"FSPACK\x00\x01";
const TRAILER: &[u8; 8] = b"FSPKEND1";
/// Raw bytes per block: big enough to learn from, small enough to share out.
const BLOCK: usize = 8 << 20;
/// Files bigger than this skip the executable filters (they're read in pieces).
const FILTER_MAX: u64 = 256 << 20;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Path inside the archive, names joined with '/'.
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    /// Seconds since the Unix epoch, 0 when unknown.
    pub modified: i64,
    /// Unix permission bits, 0 when unknown.
    pub mode: u32,
    /// 0 none, 1 x86, 2 ARM64.
    filter: u8,
    /// 0 modelled, 1 stored.
    stream: u8,
    /// Where the file starts in its stream.
    offset: u64,
}

#[derive(Clone, Debug)]
struct Block {
    stream: u8,
    /// Where it starts in its stream, and how long it is there.
    start: u64,
    raw: u64,
    /// Where its bytes are in the file, and how many.
    at: u64,
    packed: u64,
    /// 0 stored, 1 context mixing.
    method: u8,
    crc: u32,
}

pub struct Archive {
    pub entries: Vec<Entry>,
    blocks: Vec<Block>,
}

impl Archive {
    /// Bytes once unpacked, and bytes in the archive.
    pub fn sizes(&self) -> (u64, u64) {
        (self.entries.iter().map(|e| e.size).sum(), self.blocks.iter().map(|b| b.packed).sum())
    }
}

/// How many blocks to work on at once: one per core, up to 4 (each needs about 120 MB).
pub fn threads() -> usize {
    std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 4)
}

// ---------- the table of contents ----------

fn put_u64(o: &mut Vec<u8>, v: u64) {
    o.extend_from_slice(&v.to_le_bytes());
}
fn put_str(o: &mut Vec<u8>, s: &str) {
    put_u64(o, s.len() as u64);
    o.extend_from_slice(s.as_bytes());
}

struct Cur<'a>(&'a [u8], usize);
impl Cur<'_> {
    fn take(&mut self, n: usize) -> io::Result<&[u8]> {
        let end = self.1.checked_add(n).filter(|&e| e <= self.0.len()).ok_or_else(|| bad("table of contents is cut short"))?;
        let s = &self.0[self.1..end];
        self.1 = end;
        Ok(s)
    }
    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn str(&mut self) -> io::Result<String> {
        let n = self.u64()? as usize;
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| bad("a name isn't valid text"))
    }
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("damaged Filescape archive: {what}"))
}

fn write_toc(entries: &[Entry], blocks: &[Block]) -> Vec<u8> {
    let mut o = Vec::new();
    put_u64(&mut o, entries.len() as u64);
    for e in entries {
        put_str(&mut o, &e.path);
        o.push(u8::from(e.is_dir) | (e.filter << 1) | (e.stream << 3));
        put_u64(&mut o, e.size);
        put_u64(&mut o, e.modified as u64);
        put_u64(&mut o, e.mode as u64);
        put_u64(&mut o, e.offset);
    }
    put_u64(&mut o, blocks.len() as u64);
    for b in blocks {
        o.push(b.stream | (b.method << 1));
        for v in [b.start, b.raw, b.at, b.packed, b.crc as u64] {
            put_u64(&mut o, v);
        }
    }
    let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    z.write_all(&o).unwrap();
    z.finish().unwrap()
}

fn read_toc(z: &[u8]) -> io::Result<Archive> {
    let mut raw = Vec::new();
    flate2::read::DeflateDecoder::new(z).take(1 << 30).read_to_end(&mut raw).map_err(|_| bad("table of contents won't unpack"))?;
    let mut c = Cur(&raw, 0);
    let n = c.u64()? as usize;
    let mut entries = Vec::with_capacity(n.min(1 << 20));
    for _ in 0..n {
        let path = c.str()?;
        let f = c.u8()?;
        entries.push(Entry {
            path,
            is_dir: f & 1 != 0,
            filter: (f >> 1) & 3,
            stream: (f >> 3) & 1,
            size: c.u64()?,
            modified: c.u64()? as i64,
            mode: c.u64()? as u32,
            offset: c.u64()?,
        });
    }
    let n = c.u64()? as usize;
    let mut blocks = Vec::with_capacity(n.min(1 << 20));
    for _ in 0..n {
        let f = c.u8()?;
        blocks.push(Block { stream: f & 1, method: f >> 1, start: c.u64()?, raw: c.u64()?, at: c.u64()?, packed: c.u64()?, crc: c.u64()? as u32 });
    }
    Ok(Archive { entries, blocks })
}

/// Read an archive's table of contents.
pub fn open(path: &Path) -> io::Result<Archive> {
    let mut f = fs::File::open(path)?;
    let len = f.metadata()?.len();
    let mut head = [0u8; 8];
    f.read_exact(&mut head)?;
    if &head != MAGIC {
        return Err(bad("not a Filescape archive, or made by a newer Filescape"));
    }
    if len < 32 {
        return Err(bad("too short"));
    }
    f.seek(SeekFrom::End(-24))?;
    let mut t = [0u8; 24];
    f.read_exact(&mut t)?;
    if &t[16..] != TRAILER {
        return Err(bad("the end is missing (was it copied completely?)"));
    }
    let at = u64::from_le_bytes(t[..8].try_into().unwrap());
    let n = u64::from_le_bytes(t[8..16].try_into().unwrap());
    if at.checked_add(n).is_none_or(|e| e > len - 24) {
        return Err(bad("table of contents is out of place"));
    }
    f.seek(SeekFrom::Start(at))?;
    let mut z = vec![0u8; n as usize];
    f.read_exact(&mut z)?;
    read_toc(&z)
}

// ---------- executable filters ----------
// Calls and jumps hold targets relative to where they are; turning them into
// absolute targets makes repeated calls to one function identical bytes.

pub fn filter_of(head: &[u8]) -> u8 {
    if head.len() < 64 {
        return 0;
    }
    let magic = u32::from_le_bytes(head[0..4].try_into().unwrap());
    let cpu = u32::from_le_bytes(head[4..8].try_into().unwrap());
    if magic == 0xFEED_FACF && cpu == 0x0100_000C {
        2 // Mach-O arm64
    } else if magic == 0xBEBA_FECA {
        2 // universal binary: the arm64 half gains, the Intel half is no worse off
    } else if &head[0..4] == b"\x7fELF" && head[18] == 62 || &head[0..2] == b"MZ" {
        1
    } else {
        0
    }
}

fn filter_x86(d: &mut [u8], enc: bool) {
    let mut i = 0usize;
    while i + 5 <= d.len() {
        if d[i] == 0xE8 || d[i] == 0xE9 {
            let v = i32::from_le_bytes(d[i + 1..i + 5].try_into().unwrap());
            // Only near targets (top byte 0x00 or 0xFF) are changed, and stay that shape.
            if v >> 24 == 0 || v >> 24 == -1 {
                let p = (i + 5) as i32;
                let nv = if enc { v.wrapping_add(p) } else { v.wrapping_sub(p) };
                let mut t = nv & 0x01FF_FFFF;
                if t & 0x0100_0000 != 0 {
                    t |= !0x01FF_FFFF;
                }
                d[i + 1..i + 5].copy_from_slice(&t.to_le_bytes());
            }
            i += 5;
        } else {
            i += 1;
        }
    }
}

fn filter_arm64(d: &mut [u8], enc: bool) {
    let mut i = 0usize;
    while i + 4 <= d.len() {
        let w = u32::from_le_bytes(d[i..i + 4].try_into().unwrap());
        if w >> 26 == 0x25 {
            // BL
            let pc = (i as u32 >> 2) & 0x03FF_FFFF;
            let imm = w & 0x03FF_FFFF;
            let n = if enc { imm.wrapping_add(pc) } else { imm.wrapping_sub(pc) } & 0x03FF_FFFF;
            d[i..i + 4].copy_from_slice(&(0x9400_0000 | n).to_le_bytes());
        } else if w & 0x9F00_0000 == 0x9000_0000 {
            // ADRP, as in xz's (public domain) ARM64 filter
            let src = ((w >> 29) & 3) | ((w >> 3) & 0x001F_FFFC);
            if src.wrapping_add(0x0002_0000) & 0x001C_0000 == 0 {
                let pc = (i as u32) >> 12;
                let dest = if enc { src.wrapping_add(pc) } else { src.wrapping_sub(pc) };
                let mut nw = w & 0x9000_001F;
                nw |= (dest & 3) << 29;
                nw |= (dest & 0x0003_FFFC) << 3;
                nw |= 0u32.wrapping_sub(dest & 0x0002_0000) & 0x00E0_0000;
                d[i..i + 4].copy_from_slice(&nw.to_le_bytes());
            }
        }
        i += 4;
    }
}

fn apply_filter(f: u8, d: &mut [u8], enc: bool) {
    match f {
        1 => filter_x86(d, enc),
        2 => filter_arm64(d, enc),
        _ => {}
    }
}

// ---------- packing ----------

/// Extensions whose contents are already compressed: stored, not modelled.
const PACKED: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "avif", "jxl", "mp4", "m4v", "mov", "mkv", "webm", "avi", "mp3", "m4a", "aac", "ogg",
    "opus", "flac", "zip", "7z", "rar", "gz", "tgz", "xz", "txz", "bz2", "zst", "lz4", "br", "dmg", "pkg", "jar", "apk", "ipa", "docx", "xlsx",
    "pptx", "pages", "numbers", "key", "epub", "woff", "woff2", "fspack", "sparsebundle", "car",
];

pub fn already_packed(path: &Path, size: u64) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if PACKED.contains(&ext.as_str()) {
        return true;
    }
    if size < 64 << 10 {
        return false;
    }
    // A quick test: if a fast deflate can't shrink a sample, modelling won't pay either.
    let Ok(mut f) = fs::File::open(path) else { return false };
    let mut s = vec![0u8; 64 << 10];
    let _ = f.seek(SeekFrom::Start(size / 3));
    let Ok(n) = f.read(&mut s) else { return false };
    let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
    let _ = z.write_all(&s[..n]);
    z.finish().map_or(false, |z| z.len() * 100 > n * 97)
}

struct Source {
    abs: PathBuf,
    entry: Entry,
}

fn walk(abs: &Path, rel: String, out: &mut Vec<Source>, ctl: &Ctl) -> io::Result<()> {
    if !ctl.go_on() {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
    }
    let md = fs::symlink_metadata(abs)?;
    if md.file_type().is_symlink() {
        return Ok(()); // links aren't followed or kept
    }
    let modified = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
    #[cfg(unix)]
    let mode = std::os::unix::fs::PermissionsExt::mode(&md.permissions()) & 0o7777;
    #[cfg(not(unix))]
    let mode = 0;
    let is_dir = md.is_dir();
    out.push(Source { abs: abs.to_path_buf(), entry: Entry { path: rel.clone(), is_dir, size: if is_dir { 0 } else { md.len() }, modified, mode, filter: 0, stream: 0, offset: 0 } });
    if is_dir {
        let mut kids: Vec<_> = fs::read_dir(abs)?.flatten().map(|e| e.file_name()).collect();
        kids.sort();
        for k in kids {
            walk(&abs.join(&k), format!("{rel}/{}", k.to_string_lossy()), out, ctl)?;
        }
    }
    Ok(())
}

/// What packing did.
#[derive(Debug, Default)]
pub struct Summary {
    pub files: usize,
    pub bytes_in: u64,
    pub bytes_out: u64,
}

/// Pack files and folders (each kept under its own name) into a new archive at `dest`.
/// A half-written archive is removed if anything goes wrong or `ctl` stops it.
pub fn pack(sources: &[PathBuf], dest: &Path, ctl: &Ctl) -> io::Result<Summary> {
    let r = pack_inner(sources, dest, ctl);
    if r.is_err() {
        let _ = fs::remove_file(dest);
    }
    r
}

fn pack_inner(sources: &[PathBuf], dest: &Path, ctl: &Ctl) -> io::Result<Summary> {
    ctl.counting.store(true, Ordering::Relaxed);
    let mut items = Vec::new();
    for s in sources {
        let name = s.file_name().ok_or_else(|| io::Error::other("can't pack a drive's root"))?.to_string_lossy().to_string();
        walk(s, name, &mut items, ctl)?;
    }
    // Sort the files: already-compressed ones last, the rest grouped by extension.
    let mut order: Vec<usize> = (0..items.len()).filter(|&i| !items[i].entry.is_dir).collect();
    for &i in &order {
        let s = &mut items[i];
        s.entry.stream = u8::from(already_packed(&s.abs, s.entry.size));
    }
    let key = |s: &Source| {
        let p = Path::new(&s.entry.path);
        (s.entry.stream, p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default(), p.file_name().map(|n| n.to_os_string()))
    };
    order.sort_by_cached_key(|&i| key(&items[i]));
    let total: u64 = order.iter().map(|&i| items[i].entry.size).sum();
    ctl.bytes_total.store(total, Ordering::Relaxed);
    ctl.counting.store(false, Ordering::Relaxed);

    let mut out = io::BufWriter::new(fs::File::create(dest)?);
    out.write_all(MAGIC)?;
    let mut at = MAGIC.len() as u64;
    let mut blocks: Vec<Block> = Vec::new();
    let mut pos = [0u64; 2];
    let mut pending: Vec<(u8, u64, Vec<u8>)> = Vec::new();
    let threads = threads();
    let mut buf: Vec<u8> = Vec::new();
    let mut cur_stream = 0u8;
    let mut buf_start = 0u64;

    // Compress the queued blocks (in parallel) and write them in order.
    let flush = |pending: &mut Vec<(u8, u64, Vec<u8>)>, out: &mut io::BufWriter<fs::File>, at: &mut u64, blocks: &mut Vec<Block>| -> io::Result<()> {
        if pending.is_empty() {
            return Ok(());
        }
        let done: &AtomicU64 = &ctl.bytes_done;
        let packed: Vec<Option<Vec<u8>>> = std::thread::scope(|sc| {
            let hs: Vec<_> = pending
                .iter()
                .map(|(stream, _, d)| {
                    sc.spawn(move || {
                        if *stream == 1 {
                            done.fetch_add(d.len() as u64, Ordering::Relaxed);
                            Some(Vec::new())
                        } else {
                            cm::encode(d, &ctl.stop, done)
                        }
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap_or(None)).collect()
        });
        for ((stream, start, d), z) in pending.drain(..).zip(packed) {
            let z = z.ok_or_else(|| io::Error::new(io::ErrorKind::Interrupted, "stopped"))?;
            let (method, body): (u8, &[u8]) = if stream == 1 || z.len() >= d.len() { (0, &d) } else { (1, &z) };
            out.write_all(body)?;
            blocks.push(Block { stream, start, raw: d.len() as u64, at: *at, packed: body.len() as u64, method, crc: crc32fast::hash(&d) });
            *at += body.len() as u64;
        }
        Ok(())
    };

    for &i in &order {
        let s = &mut items[i];
        if s.entry.stream != cur_stream {
            if !buf.is_empty() {
                pending.push((cur_stream, buf_start, std::mem::take(&mut buf)));
            }
            flush(&mut pending, &mut out, &mut at, &mut blocks)?;
            cur_stream = s.entry.stream;
            buf_start = pos[cur_stream as usize];
        }
        if let Ok(mut c) = ctl.current.lock() {
            *c = Path::new(&s.entry.path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        }
        s.entry.offset = pos[cur_stream as usize];
        let mut f = fs::File::open(&s.abs)?;
        // Small enough files go through whole, so the executable filters can see them.
        let mut whole = Vec::new();
        let mut reader: Box<dyn Read> = if cur_stream == 0 && s.entry.size <= FILTER_MAX {
            f.read_to_end(&mut whole)?;
            s.entry.filter = filter_of(&whole);
            apply_filter(s.entry.filter, &mut whole, true);
            Box::new(io::Cursor::new(whole))
        } else {
            Box::new(f)
        };
        let mut left = s.entry.size;
        while left > 0 {
            let room = BLOCK - buf.len();
            let want = room.min(left as usize);
            let old = buf.len();
            buf.resize(old + want, 0);
            reader.read_exact(&mut buf[old..]).map_err(|e| io::Error::new(e.kind(), format!("{} changed while being packed: {e}", s.entry.path)))?;
            left -= want as u64;
            pos[cur_stream as usize] += want as u64;
            if buf.len() == BLOCK {
                pending.push((cur_stream, buf_start, std::mem::take(&mut buf)));
                buf_start = pos[cur_stream as usize];
                if pending.len() >= threads || cur_stream == 1 {
                    flush(&mut pending, &mut out, &mut at, &mut blocks)?;
                }
            }
        }
        if !ctl.go_on() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
        }
    }
    if !buf.is_empty() {
        pending.push((cur_stream, buf_start, std::mem::take(&mut buf)));
    }
    flush(&mut pending, &mut out, &mut at, &mut blocks)?;

    let entries: Vec<Entry> = items.into_iter().map(|s| s.entry).collect();
    let toc = write_toc(&entries, &blocks);
    out.write_all(&toc)?;
    out.write_all(&at.to_le_bytes())?;
    out.write_all(&(toc.len() as u64).to_le_bytes())?;
    out.write_all(TRAILER)?;
    out.flush()?;
    let bytes_out = out.get_ref().metadata()?.len();
    Ok(Summary { files: entries.iter().filter(|e| !e.is_dir).count(), bytes_in: total, bytes_out })
}

// ---------- unpacking ----------

/// Unpack the files `want` names a destination for (None = skip). Folders are left to the
/// caller, except that each file's parent folder is created.
pub fn unpack(path: &Path, ar: &Archive, want: &dyn Fn(&str) -> Option<io::Result<PathBuf>>, ctl: &Ctl) -> io::Result<()> {
    let mut files: Vec<(&Entry, PathBuf)> = Vec::new();
    for e in ar.entries.iter().filter(|e| !e.is_dir) {
        if let Some(t) = want(&e.path) {
            files.push((e, t?));
        }
    }
    files.sort_by_key(|(e, _)| (e.stream, e.offset));
    // The blocks those files touch, in stream order.
    let touches = |b: &Block| files.iter().any(|(e, _)| e.stream == b.stream && e.size > 0 && e.offset < b.start + b.raw && b.start < e.offset + e.size);
    let need: Vec<&Block> = {
        let mut v: Vec<&Block> = ar.blocks.iter().filter(|b| touches(b)).collect();
        v.sort_by_key(|b| (b.stream, b.start));
        v
    };
    ctl.bytes_total.store(need.iter().map(|b| b.raw).sum(), Ordering::Relaxed);
    let mut f = fs::File::open(path)?;
    let threads = threads();
    // Decoded bytes waiting to be written, as (stream, start, data) in order.
    let mut have: std::collections::VecDeque<(u8, u64, Vec<u8>)> = Default::default();
    let mut next_block = 0usize;
    for (e, to) in files.iter() {
        if let Ok(mut c) = ctl.current.lock() {
            *c = to.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        }
        let mut data: Vec<u8> = Vec::with_capacity(e.size.min(FILTER_MAX) as usize);
        if let Some(p) = to.parent() {
            fs::create_dir_all(p)?;
        }
        let mut file = io::BufWriter::new(fs::File::create(to)?);
        let mut got = 0u64;
        while got < e.size {
            // Drop decoded blocks this file is past.
            while have.front().is_some_and(|(s, st, d)| (*s, *st + d.len() as u64) <= (e.stream, e.offset + got)) {
                have.pop_front();
            }
            let hit = have.iter().find(|(s, st, d)| *s == e.stream && *st <= e.offset + got && e.offset + got < *st + d.len() as u64);
            let Some((_, st, d)) = hit else {
                // Decode the next few blocks.
                if next_block >= need.len() {
                    return Err(bad("a file runs past the end of the data"));
                }
                let wave: Vec<&Block> = need[next_block..(next_block + threads).min(need.len())].to_vec();
                next_block += wave.len();
                let mut bodies = Vec::new();
                for b in &wave {
                    let mut z = vec![0u8; usize::try_from(b.packed).map_err(|_| bad("block too large"))?];
                    f.seek(SeekFrom::Start(b.at))?;
                    f.read_exact(&mut z)?;
                    bodies.push(z);
                }
                let done: &AtomicU64 = &ctl.bytes_done;
                let decoded: Vec<io::Result<Vec<u8>>> = std::thread::scope(|sc| {
                    let hs: Vec<_> = wave
                        .iter()
                        .zip(bodies)
                        .map(|(b, z)| {
                            sc.spawn(move || -> io::Result<Vec<u8>> {
                                let d = if b.method == 0 {
                                    done.fetch_add(b.raw, Ordering::Relaxed);
                                    z
                                } else {
                                    cm::decode(&z, b.raw as usize, &ctl.stop, done).ok_or_else(|| io::Error::new(io::ErrorKind::Interrupted, "stopped"))?
                                };
                                if d.len() as u64 != b.raw || crc32fast::hash(&d) != b.crc {
                                    return Err(bad("a block's checksum doesn't match"));
                                }
                                Ok(d)
                            })
                        })
                        .collect();
                    hs.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(bad("decoder crashed")))).collect()
                });
                for (b, d) in wave.iter().zip(decoded) {
                    have.push_back((b.stream, b.start, d?));
                }
                continue;
            };
            let from = (e.offset + got - st) as usize;
            let n = ((e.size - got) as usize).min(d.len() - from);
            if e.filter != 0 && e.size <= FILTER_MAX {
                data.extend_from_slice(&d[from..from + n]);
            } else {
                file.write_all(&d[from..from + n])?;
            }
            got += n as u64;
            if !ctl.go_on() {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
            }
        }
        if e.filter != 0 && e.size <= FILTER_MAX {
            apply_filter(e.filter, &mut data, false);
            file.write_all(&data)?;
        }
        let file = file.into_inner().map_err(|e| e.into_error())?;
        if e.modified > 0 {
            let _ = file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(e.modified as u64));
        }
        #[cfg(unix)]
        if e.mode != 0 {
            use std::os::unix::fs::PermissionsExt;
            let _ = file.set_permissions(fs::Permissions::from_mode(e.mode & 0o777));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(root: &Path) {
        fs::create_dir_all(root.join("src/deep")).unwrap();
        fs::create_dir_all(root.join("empty")).unwrap();
        let mut text = String::new();
        for i in 0..40_000 {
            text.push_str(&format!("fn item_{i}() -> u32 {{ {} }}\n", i * 7 % 13));
        }
        fs::write(root.join("src/main.rs"), &text).unwrap();
        fs::write(root.join("src/deep/notes.md"), text.replace("fn", "## note")).unwrap();
        // An "executable" with x86 calls, and a fake already-compressed file.
        let mut exe = vec![0u8; 64];
        exe[..4].copy_from_slice(b"\x7fELF");
        exe[18] = 62;
        for i in 0..50_000u32 {
            exe.push(0xE8);
            exe.extend_from_slice(&((1000 - (i as i32) * 5) as u32).to_le_bytes());
            exe.push((i % 7) as u8);
        }
        fs::write(root.join("tool"), &exe).unwrap();
        let noise: Vec<u8> = (0..300_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        fs::write(root.join("photo.jpg"), &noise).unwrap();
        fs::write(root.join("zero.txt"), b"").unwrap();
    }

    #[test]
    fn packs_and_unpacks_a_folder() {
        let tmp = std::env::temp_dir().join(format!("fspack-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let src = tmp.join("project");
        tree(&src);
        let ctl = Ctl::default();
        let dest = tmp.join("project.fspack");
        let s = pack(std::slice::from_ref(&src), &dest, &ctl).unwrap();
        assert_eq!(s.files, 5);
        assert!(s.bytes_out < s.bytes_in / 3, "{s:?}");
        let ar = open(&dest).unwrap();
        assert!(ar.entries.iter().any(|e| e.path == "project/empty" && e.is_dir));
        assert_eq!(ar.entries.iter().find(|e| e.path == "project/photo.jpg").unwrap().stream, 1);
        assert_eq!(ar.entries.iter().find(|e| e.path == "project/tool").unwrap().filter, 1);
        let out = tmp.join("out");
        unpack(&dest, &ar, &|p| Some(Ok(out.join(p))), &Ctl::default()).unwrap();
        for f in ["src/main.rs", "src/deep/notes.md", "tool", "photo.jpg", "zero.txt"] {
            assert_eq!(fs::read(src.join(f)).unwrap(), fs::read(out.join("project").join(f)).unwrap(), "{f}");
        }
        // Just one file.
        let one = tmp.join("one.md");
        unpack(&dest, &ar, &|p| (p == "project/src/deep/notes.md").then(|| Ok(one.clone())), &Ctl::default()).unwrap();
        assert_eq!(fs::read(&one).unwrap(), fs::read(src.join("src/deep/notes.md")).unwrap());
        // Damage is caught.
        let mut bytes = fs::read(&dest).unwrap();
        bytes[100] ^= 0x55;
        let broken = tmp.join("broken.fspack");
        fs::write(&broken, &bytes).unwrap();
        let ar = open(&broken).unwrap();
        assert!(unpack(&broken, &ar, &|p| Some(Ok(tmp.join("b").join(p))), &Ctl::default()).is_err());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn filters_round_trip() {
        let d: Vec<u8> = (0..100_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 11) as u8).collect();
        for f in [1u8, 2] {
            let mut x = d.clone();
            apply_filter(f, &mut x, true);
            apply_filter(f, &mut x, false);
            assert_eq!(x, d);
        }
    }
}
