//! Looking inside archives (zip, 7z, rar, tar, tar.gz, tar.xz, tar.bz2, tar.zst) as if they were
//! folders, and taking things out of them; also unpacking single compressed files (.gz, .xz,
//! .bz2, .zst).
//!
//! RAR is read through a tool the system already has (7-Zip, bsdtar or unar; see `rar`): the
//! UnRAR source has its own licence, so Filescape doesn't include it.
//!
//! A path inside an archive is the archive's path followed by the path within it, for example
//! `D:\shots\plates.zip\day1\A001.exr`. Archives are only read, never changed. Their table of
//! contents is read once (on a listing thread) and kept for the few archives used most recently;
//! extracting checks every name, so nothing in an archive can be written outside the folder it's
//! extracted to.

use super::listing::Entry;
use crate::transfer::Ctl;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Zip,
    SevenZ,
    Tar,
    TarGz,
    TarXz,
    TarBz2,
    TarZst,
    Rar,
}

/// The archive format of a file, from its name.
pub fn format_of(name: &str) -> Option<Format> {
    let n = name.to_ascii_lowercase();
    Some(if n.ends_with(".zip") {
        Format::Zip
    } else if n.ends_with(".7z") {
        Format::SevenZ
    } else if n.ends_with(".tar") {
        Format::Tar
    } else if n.ends_with(".tar.gz") || n.ends_with(".tgz") {
        Format::TarGz
    } else if n.ends_with(".tar.xz") || n.ends_with(".txz") {
        Format::TarXz
    } else if n.ends_with(".tar.bz2") || n.ends_with(".tbz2") || n.ends_with(".tbz") {
        Format::TarBz2
    } else if n.ends_with(".tar.zst") || n.ends_with(".tzst") {
        Format::TarZst
    } else if n.ends_with(".rar") {
        Format::Rar
    } else {
        return None;
    })
}

/// An archive's name without its archive extension ("plates.tar.gz" → "plates").
pub fn stem(name: &str) -> String {
    let n = name.to_ascii_lowercase();
    for ext in [".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst", ".tgz", ".txz", ".tbz2", ".tbz", ".tzst", ".tar", ".zip", ".7z", ".rar"] {
        if n.ends_with(ext) && name.len() > ext.len() {
            return name[..name.len() - ext.len()].to_string();
        }
    }
    name.to_string()
}

/// Whether a file of this name is an archive dirmap can open.
pub fn is_archive(name: &str) -> bool {
    format_of(name).is_some()
}

/// A single compressed file (not an archive of several): unpacked, never browsed into, so
/// files like `scene.xcf.gz` keep their own previews.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Packed {
    Gz,
    Xz,
    Bz2,
    Zst,
}

/// The compression of a single compressed file, from its name (None for archives).
pub fn packed_of(name: &str) -> Option<Packed> {
    if is_archive(name) {
        return None;
    }
    let n = name.to_ascii_lowercase();
    let (ext, p) = [(".gz", Packed::Gz), (".xz", Packed::Xz), (".bz2", Packed::Bz2), (".zst", Packed::Zst)].into_iter().find(|(e, _)| n.ends_with(e))?;
    (name.len() > ext.len()).then_some(p)
}

/// What 7-Zip lists in a file it can open, such as a Mac disk image: (path, is a folder, size,
/// modified) for each file and folder, links left out. None when 7-Zip isn't installed.
pub fn seven_zip_list(file: &Path) -> Option<Result<Vec<(String, bool, u64, i64)>, String>> {
    let exe = rar::seven_zip()?;
    Some(rar::seven_listing(&exe, file).map(|text| {
        rar::seven_list(&text).into_iter().filter(|r| !r.5).map(|(p, dir, size, modified, _, _)| (p, dir, size, modified)).collect()
    }))
}

/// Whether the 7-Zip here knows a format by this name (as `7z i` lists them, such as "APFS").
pub fn seven_zip_reads(format: &str) -> bool {
    rar::seven_zip().is_some_and(|exe| rar::says(&exe, "i", &format!(" {format} ")))
}

/// Whether Extract Here and Extract To… apply to a file of this name.
pub fn can_extract(name: &str) -> bool {
    is_archive(name) || packed_of(name).is_some()
}

/// What an extracted file or folder is called: the archive's name without its archive
/// extension, or a compressed file's name without its compression ("log.txt.gz" → "log.txt").
pub fn extracted_name(name: &str) -> String {
    if packed_of(name).is_some() {
        return name.rsplit_once('.').map_or(name, |(a, _)| a).to_string();
    }
    stem(name)
}

/// A reader that counts the bytes read through it (for progress on compressed input).
struct Counted<'a, R> {
    r: R,
    ctl: &'a Ctl,
}

impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.r.read(buf)?;
        self.ctl.bytes_done.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

/// Zstandard, frame after frame (files made by `pzstd` or joined with `cat` have several).
struct Zst<R: io::BufRead> {
    dec: Option<ruzstd::decoding::StreamingDecoder<R, ruzstd::decoding::FrameDecoder>>,
}

impl<R: io::BufRead> Zst<R> {
    fn new(r: R) -> io::Result<Self> {
        Ok(Zst { dec: Some(Self::frame(r, ruzstd::decoding::FrameDecoder::new())?) })
    }

    fn frame(r: R, mut d: ruzstd::decoding::FrameDecoder) -> io::Result<ruzstd::decoding::StreamingDecoder<R, ruzstd::decoding::FrameDecoder>> {
        // Allow the large windows of `zstd --long`.
        d.set_max_window_size(1 << 31);
        ruzstd::decoding::StreamingDecoder::new_with_decoder(r, d).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
    }
}

impl<R: io::BufRead> Read for Zst<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let Some(d) = self.dec.as_mut() else { return Ok(0) };
            let n = d.read(buf)?;
            if n > 0 || buf.is_empty() {
                return Ok(n);
            }
            let (mut r, fd) = self.dec.take().unwrap().into_parts();
            if r.fill_buf()?.is_empty() {
                return Ok(0);
            }
            self.dec = Some(Self::frame(r, fd)?);
        }
    }
}

/// Unpack a single compressed file `src` into the new file `dest`.
pub fn decompress(src: &Path, dest: &Path, ctl: &Ctl) -> io::Result<()> {
    let p = src.file_name().and_then(|n| packed_of(&n.to_string_lossy())).ok_or_else(|| io::Error::other("not a compressed file"))?;
    if fs::symlink_metadata(dest).is_ok() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} already exists", dest.display())));
    }
    let f = io::BufReader::new(Counted { r: fs::File::open(src)?, ctl });
    let mut r: Box<dyn Read> = match p {
        Packed::Gz => Box::new(flate2::read::MultiGzDecoder::new(f)),
        Packed::Xz => Box::new(lzma_rust2::XzReader::new(f, true)),
        Packed::Bz2 => Box::new(bzip2::read::MultiBzDecoder::new(f)),
        Packed::Zst => Box::new(Zst::new(f)?),
    };
    let modified = fs::metadata(src).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
    // Progress counts the compressed bytes read, so write_file mustn't count again.
    let quiet = Ctl::default();
    let mut made = Made::default();
    write_file_with(&mut r, dest, dest, modified, ctl, &quiet, &mut made).map_err(|e| made.undo(e, dest))
}

/// For a path into an archive: the archive file and the path inside it ("" for its top level,
/// otherwise names joined with '/'). Decided by the names alone; a real folder named like an
/// archive is told apart when it's read.
pub fn split(path: &Path) -> Option<(PathBuf, String)> {
    // An archive on a server is a file like any other there.
    if super::remote::is_remote(path) {
        return None;
    }
    let mut prefix = PathBuf::new();
    let mut comps = path.components();
    while let Some(c) = comps.next() {
        prefix.push(c);
        if let Component::Normal(n) = c
            && is_archive(&n.to_string_lossy())
        {
            let rest: Vec<String> = comps.map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
            return Some((prefix, rest.join("/")));
        }
    }
    None
}

/// Whether a path is something inside an archive (not the archive itself).
pub fn inside(path: &Path) -> bool {
    split(path).is_some_and(|(_, inner)| !inner.is_empty())
}

/// One item in an archive.
#[derive(Clone, Debug)]
pub struct Item {
    /// Its path inside the archive, names joined with '/'.
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    /// Seconds since the Unix epoch, 0 when unknown.
    pub modified: i64,
    /// Its compressed size, where the format keeps one per file (zip).
    pub packed: Option<u64>,
}

/// An archive's table of contents, folders included (also ones only implied by paths).
pub struct Index {
    pub items: Vec<Item>,
    /// Names left out because they would land outside the folder it's extracted to.
    pub unsafe_names: usize,
    /// Files that need a password.
    pub encrypted: usize,
}

impl Index {
    fn get(&self, inner: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.path == inner)
    }
}

type Cache = Vec<(PathBuf, i64, u64, Arc<Index>)>;
static CACHE: Mutex<Cache> = Mutex::new(Vec::new());
const CACHE_MAX: usize = 6;

/// The table of contents of an archive, read once and kept while the file is unchanged.
pub fn index(archive: &Path) -> Result<Arc<Index>, String> {
    let md = fs::metadata(archive).map_err(|e| super::listing::describe(&e))?;
    let stamp = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
    if let Ok(c) = CACHE.lock()
        && let Some(hit) = c.iter().find(|x| x.0 == archive && x.1 == stamp && x.2 == md.len())
    {
        return Ok(hit.3.clone());
    }
    let fmt = archive.file_name().and_then(|n| format_of(&n.to_string_lossy())).ok_or("Not an archive")?;
    let raw = read_items(archive, fmt).map_err(|e| format!("This archive couldn't be read: {e}"))?;
    let ix = Arc::new(complete(raw));
    if let Ok(mut c) = CACHE.lock() {
        c.retain(|x| x.0 != archive);
        c.insert(0, (archive.to_path_buf(), stamp, md.len(), ix.clone()));
        c.truncate(CACHE_MAX);
    }
    Ok(ix)
}

/// Clean a name from an archive: '/' separators, no leading or trailing slash, no "." parts.
/// None for names that would climb out ("..") or are empty.
fn clean(name: &str) -> Option<String> {
    let mut parts = Vec::new();
    let name = name.replace('\\', "/");
    for p in name.split('/') {
        match p {
            "" | "." => {}
            ".." => return None,
            p => parts.push(p),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Add the folders that are only implied by the paths of what's in them, and drop duplicates.
fn complete(raw: Raw) -> Index {
    let Raw { items: raw, unsafe_names, encrypted } = raw;
    let mut map: BTreeMap<String, Item> = BTreeMap::new();
    for it in raw {
        let mut p = it.path.as_str();
        while let Some((parent, _)) = p.rsplit_once('/') {
            map.entry(parent.to_string()).or_insert(Item { path: parent.to_string(), is_dir: true, size: 0, modified: 0, packed: None });
            p = parent;
        }
        map.insert(it.path.clone(), it);
    }
    Index { items: map.into_values().collect(), unsafe_names, encrypted }
}

fn zip_time(d: Option<zip::DateTime>) -> i64 {
    let Some(d) = d else { return 0 };
    chrono::NaiveDate::from_ymd_opt(d.year() as i32, d.month() as u32, d.day() as u32)
        .and_then(|day| day.and_hms_opt(d.hour() as u32, d.minute() as u32, d.second() as u32))
        .and_then(|t| t.and_local_timezone(chrono::Local).earliest())
        .map_or(0, |t| t.timestamp())
}

/// A tar stream from a file, decompressed as its format needs.
fn tar_reader(archive: &Path, fmt: Format) -> io::Result<tar::Archive<Box<dyn Read>>> {
    let f = io::BufReader::new(fs::File::open(archive)?);
    let r: Box<dyn Read> = match fmt {
        Format::TarGz => Box::new(flate2::read::MultiGzDecoder::new(f)),
        Format::TarXz => Box::new(lzma_rust2::XzReader::new(f, true)),
        Format::TarBz2 => Box::new(bzip2::read::MultiBzDecoder::new(f)),
        Format::TarZst => Box::new(Zst::new(f)?),
        _ => Box::new(f),
    };
    Ok(tar::Archive::new(r))
}

#[derive(Default)]
struct Raw {
    items: Vec<Item>,
    unsafe_names: usize,
    encrypted: usize,
}

fn read_items(archive: &Path, fmt: Format) -> Result<Raw, String> {
    let mut raw = Raw::default();
    let out = &mut raw.items;
    match fmt {
        Format::Zip => {
            let mut z = zip::ZipArchive::new(io::BufReader::new(fs::File::open(archive).map_err(|e| e.to_string())?)).map_err(|e| e.to_string())?;
            for i in 0..z.len() {
                let f = z.by_index_raw(i).map_err(|e| e.to_string())?;
                let Some(path) = f.name().ok().and_then(|n| clean(&n)) else {
                    raw.unsafe_names += 1;
                    continue;
                };
                raw.encrypted += usize::from(f.encrypted());
                out.push(Item { path, is_dir: f.is_dir(), size: f.size(), modified: zip_time(f.last_modified()), packed: Some(f.compressed_size()) });
            }
        }
        Format::SevenZ => {
            let r = sevenz_rust2::ArchiveReader::new(fs::File::open(archive).map_err(|e| e.to_string())?, sevenz_rust2::Password::empty()).map_err(|e| e.to_string())?;
            for e in &r.archive().files {
                let Some(path) = clean(e.name()) else {
                    raw.unsafe_names += 1;
                    continue;
                };
                let t: std::time::SystemTime = e.last_modified_date().into();
                let modified = t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
                out.push(Item { path, is_dir: e.is_directory(), size: e.size(), modified, packed: None });
            }
        }
        Format::Rar => return rar::list(archive),
        _ => {
            let mut t = tar_reader(archive, fmt).map_err(|e| e.to_string())?;
            for e in t.entries().map_err(|e| e.to_string())? {
                let e = e.map_err(|e| e.to_string())?;
                let h = e.header();
                let kind = h.entry_type();
                if !(kind.is_dir() || kind.is_file()) {
                    continue;
                }
                let Some(path) = e.path().ok().and_then(|p| clean(&p.to_string_lossy())) else {
                    raw.unsafe_names += 1;
                    continue;
                };
                out.push(Item { path, is_dir: kind.is_dir(), size: h.size().unwrap_or(0), modified: h.mtime().unwrap_or(0) as i64, packed: None });
            }
        }
    }
    Ok(raw)
}

/// What's directly inside `inner` ("" for the top) of an archive, as listing entries.
pub fn list(archive: &Path, inner: &str) -> Result<Vec<Entry>, String> {
    let ix = index(archive)?;
    if !inner.is_empty() && !ix.get(inner).is_some_and(|i| i.is_dir) {
        return Err(format!("{inner} isn't a folder in this archive."));
    }
    let prefix = if inner.is_empty() { String::new() } else { format!("{inner}/") };
    Ok(ix
        .items
        .iter()
        .filter_map(|it| {
            let rest = it.path.strip_prefix(&prefix)?;
            (!rest.is_empty() && !rest.contains('/')).then(|| Entry {
                name: rest.into(),
                is_dir: it.is_dir,
                is_link: false,
                hidden: rest.starts_with('.'),
                size: it.size,
                alloc: it.size,
                flags: crate::scan::store::NO_ALLOC,
                modified: it.modified,
                bundle: 0,
            })
        })
        .collect())
}

/// An item inside an archive, by its full path: (is a folder, size of all it holds, modified).
pub fn item(path: &Path) -> Option<(bool, u64, i64)> {
    let (archive, inner) = split(path)?;
    if inner.is_empty() || !archive.is_file() {
        return None;
    }
    let ix = index(&archive).ok()?;
    let it = ix.get(&inner)?;
    let prefix = format!("{inner}/");
    let size = if it.is_dir { ix.items.iter().filter(|i| !i.is_dir && i.path.starts_with(&prefix)).map(|i| i.size).sum() } else { it.size };
    Some((it.is_dir, size, it.modified))
}

/// `path` + a cleaned relative name, refusing anything that isn't a plain name.
fn safe_join(dest: &Path, rel: &str) -> io::Result<PathBuf> {
    let mut out = dest.to_path_buf();
    for p in rel.split('/') {
        let c = Path::new(p);
        let ok = matches!(c.components().collect::<Vec<_>>().as_slice(), [Component::Normal(_)]);
        if !ok || p.contains(':') && cfg!(windows) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("unsafe name in the archive: {rel}")));
        }
        out.push(p);
    }
    Ok(out)
}

/// Where an archive item goes when `inner` is extracted to `dest`, or None if it isn't part of it.
fn target(item: &str, inner: &str, dest: &Path) -> Option<io::Result<PathBuf>> {
    if inner.is_empty() {
        return Some(safe_join(dest, item));
    }
    if item == inner {
        return Some(Ok(dest.to_path_buf()));
    }
    let rest = item.strip_prefix(inner)?.strip_prefix('/')?;
    Some(safe_join(dest, rest))
}

/// What an extraction made (files and folders, with their identities where the system gives
/// one), so that a failed or stopped one removes that and nothing else (F-029).
#[derive(Default)]
struct Made(Vec<(PathBuf, Option<(u64, u64, u64)>)>);

impl Made {
    #[cfg(unix)]
    fn id(m: &fs::Metadata) -> Option<(u64, u64, u64)> {
        use std::os::unix::fs::MetadataExt;
        Some((m.dev(), m.ino(), crate::transfer::born(m)))
    }
    #[cfg(not(unix))]
    fn id(_: &fs::Metadata) -> Option<(u64, u64, u64)> {
        None
    }

    fn add(&mut self, p: &Path, m: Option<fs::Metadata>) {
        self.0.push((p.to_path_buf(), m.as_ref().and_then(Self::id)));
    }

    /// Whether `p` is still the file or folder this extraction made there: not a link, and the
    /// same one by identity. Where the identity wasn't known (the system gives none, or reading
    /// it failed) it can't be told from someone else's, so it isn't treated as ours (F-030).
    fn owns(&self, p: &Path) -> bool {
        let Some((_, Some(want))) = self.0.iter().rev().find(|(q, _)| q == p) else { return false };
        fs::symlink_metadata(p).is_ok_and(|m| !m.file_type().is_symlink() && Self::id(&m) == Some(*want))
    }

    /// Remove what this extraction made, newest first, leaving anything that isn't its own any
    /// more (and folders with someone else's things in them). Returns `e`, saying what was
    /// left where, if anything was.
    fn undo(&self, e: io::Error, dest: &Path) -> io::Error {
        let mut left = 0;
        for (i, (p, _)) in self.0.iter().enumerate().rev() {
            // Only the newest record of a name counts (a duplicate entry is made again).
            if self.0[i + 1..].iter().any(|(q, _)| q == p) {
                continue;
            }
            // Only NotFound is gone: a look that fails otherwise (denied, say) may hide partial
            // output, so it's counted as left (F-031).
            let absent = |p: &Path| matches!(fs::symlink_metadata(p), Err(x) if x.kind() == io::ErrorKind::NotFound);
            let gone = match fs::symlink_metadata(p) {
                Err(x) => x.kind() == io::ErrorKind::NotFound,
                Ok(_) if !self.owns(p) => false,
                Ok(m) if m.is_dir() => fs::remove_dir(p).is_ok(),
                Ok(_) => fs::remove_file(p).is_ok(),
            };
            if !gone && !absent(p) {
                left += 1;
            }
        }
        if left == 0 {
            return e;
        }
        io::Error::new(e.kind(), format!("{e} (left at {}: {left} item(s) it couldn't safely remove)", dest.display()))
    }
}

/// Make the folders from `root` (made already) down to `dir`, each only if it isn't there.
/// A folder that's there is used; a link or file in the way is refused, never followed.
fn make_dirs(root: &Path, dir: &Path, made: &mut Made) -> io::Result<()> {
    let Ok(rel) = dir.strip_prefix(root) else { return Err(io::Error::other(format!("{} isn't in {}", dir.display(), root.display()))) };
    let mut at = root.to_path_buf();
    for c in rel.components() {
        at.push(c);
        match fs::create_dir(&at) {
            Ok(()) => made.add(&at, fs::symlink_metadata(&at).ok()),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if !fs::symlink_metadata(&at).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink()) {
                    return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} is in the way", at.display())));
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Write one file from an archive, honouring pause and stop.
fn write_file(r: &mut dyn Read, to: &Path, root: &Path, modified: i64, ctl: &Ctl, made: &mut Made) -> io::Result<()> {
    write_file_with(r, to, root, modified, ctl, ctl, made)
}

/// `write_file`, with the written bytes counted on `count` (pause and stop come from `ctl`).
/// `to` is `root` itself or inside it; it's made new, so whatever is at that name (a file,
/// folder or link put there by someone else) is never written over or through.
fn write_file_with(r: &mut dyn Read, to: &Path, root: &Path, modified: i64, ctl: &Ctl, count: &Ctl, made: &mut Made) -> io::Result<()> {
    #[cfg(test)]
    write_hook::fire(to);
    if to != root
        && let Some(p) = to.parent()
    {
        make_dirs(root, p, made)?;
    }
    if let Ok(mut c) = ctl.current.lock() {
        *c = to.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    }
    let new = || fs::OpenOptions::new().write(true).create_new(true).open(to);
    let mut f = match new() {
        // The same name twice in an archive: the later one wins, as before, but only over
        // the file this extraction made.
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && made.owns(to) && fs::symlink_metadata(to).is_ok_and(|m| m.is_file()) => {
            fs::remove_file(to)?;
            new()?
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} already exists", to.display())));
        }
        r => r?,
    };
    made.add(to, f.metadata().ok());
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if !ctl.go_on() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
        }
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        f.write_all(&buf[..n])?;
        count.bytes_done.fetch_add(n as u64, Ordering::Relaxed);
    }
    if modified > 0 {
        let _ = f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(modified as u64));
    }
    Ok(())
}

/// Extract `inner` (a file or folder in the archive; "" for everything) so that it becomes
/// `dest`. `dest` must not exist yet: anything there is refused and left alone, and a failed
/// or stopped extraction removes only what it made (F-029).
pub fn extract(archive: &Path, inner: &str, dest: &Path, ctl: &Ctl) -> io::Result<()> {
    let fmt = archive.file_name().and_then(|n| format_of(&n.to_string_lossy())).ok_or_else(|| io::Error::other("not an archive"))?;
    let ix = index(archive).map_err(io::Error::other)?;
    let whole = inner.is_empty() || ix.get(inner).is_some_and(|i| i.is_dir);
    if fmt == Format::Rar {
        if !inner.is_empty() && ix.get(inner).is_none() {
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("{inner} isn't in the archive")));
        }
        let total = if inner.is_empty() { ix.items.iter().map(|i| i.size).sum() } else { item(&archive.join(inner)).map_or(0, |i| i.1) };
        return rar::extract(archive, inner, dest, total, &ix, ctl);
    }
    if !whole && ix.get(inner).is_none() {
        return Err(io::Error::new(io::ErrorKind::NotFound, format!("{inner} isn't in the archive")));
    }
    if whole {
        // Fails if anything is at `dest` now, and then nothing is this extraction's to tidy.
        fs::create_dir(dest)?;
    }
    let mut made = Made::default();
    if whole {
        made.add(dest, fs::symlink_metadata(dest).ok());
    }
    extract_into(archive, fmt, &ix, inner, whole, dest, ctl, &mut made).map_err(|e| made.undo(e, dest))
}

/// `extract` once `dest` is claimed (a folder) or about to be (a file), recording in `made`
/// all it makes.
#[allow(clippy::too_many_arguments)]
fn extract_into(archive: &Path, fmt: Format, ix: &Index, inner: &str, whole: bool, dest: &Path, ctl: &Ctl, made: &mut Made) -> io::Result<()> {
    if whole {
        // Folders first, so empty ones come out too.
        for it in ix.items.iter().filter(|i| i.is_dir) {
            if let Some(t) = target(&it.path, inner, dest) {
                make_dirs(dest, &t?, made)?;
            }
        }
    }
    match fmt {
        Format::Zip => {
            let mut z = zip::ZipArchive::new(io::BufReader::new(fs::File::open(archive)?)).map_err(io::Error::other)?;
            for i in 0..z.len() {
                let mut f = z.by_index(i).map_err(io::Error::other)?;
                if f.is_dir() {
                    continue;
                }
                let Some(name) = f.name().ok().and_then(|n| clean(&n)) else { continue };
                let Some(to) = target(&name, inner, dest) else { continue };
                let modified = zip_time(f.last_modified());
                write_file(&mut f, &to?, dest, modified, ctl, made)?;
            }
        }
        Format::SevenZ => {
            let mut r = sevenz_rust2::ArchiveReader::new(fs::File::open(archive)?, sevenz_rust2::Password::empty()).map_err(io::Error::other)?;
            let mut err: Option<io::Error> = None;
            let res = r.for_each_entries(|e, rd| {
                if e.is_directory() {
                    return Ok(true);
                }
                let Some(name) = clean(e.name()) else { return Ok(true) };
                let Some(to) = target(&name, inner, dest) else {
                    // Read past it.
                    io::copy(rd, &mut io::sink())?;
                    return Ok(true);
                };
                let t: std::time::SystemTime = e.last_modified_date().into();
                let modified = t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
                match to.and_then(|to| write_file(rd, &to, dest, modified, ctl, made)) {
                    Ok(()) => Ok(true),
                    Err(e) => {
                        err = Some(e);
                        Ok(false)
                    }
                }
            });
            if let Some(e) = err {
                return Err(e);
            }
            res.map_err(io::Error::other)?;
        }
        _ => {
            let mut t = tar_reader(archive, fmt)?;
            for e in t.entries()? {
                let mut e = e?;
                if !e.header().entry_type().is_file() {
                    continue;
                }
                let Some(name) = e.path().ok().and_then(|p| clean(&p.to_string_lossy())) else { continue };
                let Some(to) = target(&name, inner, dest) else { continue };
                let modified = e.header().mtime().unwrap_or(0) as i64;
                write_file(&mut e, &to?, dest, modified, ctl, made)?;
            }
        }
    }
    Ok(())
}

/// Take archive `a` apart into the new folder `to`, or unpack the compressed file `a` into the
/// new file `to` (Extract). Something already at `to` is refused and left alone; a failed or
/// stopped extraction removes what it made and nothing else, so there's nothing to delete
/// after it (F-029).
pub fn extract_new(a: &Path, to: &Path, ctl: &Ctl) -> io::Result<()> {
    let packed = a.file_name().is_some_and(|n| packed_of(&n.to_string_lossy()).is_some());
    if packed { decompress(a, to, ctl) } else { extract_path(a, to, ctl) }
}

/// Tests run something just before a file is written (to put something at its name, or stop).
#[cfg(test)]
pub(crate) mod write_hook {
    use std::cell::RefCell;
    use std::path::Path;
    type Hook = Box<dyn FnMut(&Path)>;
    thread_local!(static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) });
    /// Clears the hook when dropped, also when a test fails.
    pub(crate) struct Set;
    impl Drop for Set {
        fn drop(&mut self) {
            HOOK.with(|c| *c.borrow_mut() = None);
        }
    }
    #[must_use]
    pub(crate) fn set(h: impl FnMut(&Path) + 'static) -> Set {
        HOOK.with(|c| *c.borrow_mut() = Some(Box::new(h)));
        Set
    }
    pub(super) fn fire(to: &Path) {
        HOOK.with(|c| {
            if let Some(h) = c.borrow_mut().as_mut() {
                h(to)
            }
        })
    }
}

/// Copy something out of an archive given its full path (see `split`).
pub fn extract_path(src: &Path, dest: &Path, ctl: &Ctl) -> io::Result<()> {
    let (archive, inner) = split(src).ok_or_else(|| io::Error::other("not in an archive"))?;
    extract(&archive, &inner, dest, ctl)
}

/// RAR archives, read by a tool the system has: 7-Zip (`7zz`/`7z`), bsdtar (libarchive, part of
/// macOS and of Windows 10 and later as `tar.exe`) or unar. The UnRAR source isn't included
/// because its licence isn't a permissive one.
mod rar {
    use super::*;
    use std::process::{Child, Command, Stdio};
    use std::sync::OnceLock;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub(super) enum Kind {
        SevenZip,
        BsdTar,
        Unar,
    }

    #[derive(Clone, Debug)]
    pub(super) struct Tool {
        pub kind: Kind,
        pub exe: PathBuf,
        /// unar's lister, `lsar`.
        pub lister: Option<PathBuf>,
    }

    fn on_path(name: &str) -> Option<PathBuf> {
        let name = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
        let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
        // Apps started from the Dock or Finder don't get Homebrew's folders on their PATH.
        if cfg!(target_os = "macos") {
            dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
        }
        dirs.into_iter().map(|d| d.join(&name)).find(|p| p.is_file())
    }

    /// A command that never opens a console window and never waits for typing.
    fn command(exe: &Path) -> Command {
        let mut c = Command::new(exe);
        c.stdin(Stdio::null());
        // bsdtar writes names in the C locale with octal escapes, which `unescape` reads back.
        c.env("LC_ALL", "C");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        c
    }

    pub(super) fn says(exe: &Path, arg: &str, what: &str) -> bool {
        command(exe).arg(arg).stderr(Stdio::null()).output().is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(what))
    }

    /// The 7-Zip programs on this computer, best first.
    fn sevens() -> Vec<PathBuf> {
        let mut sevens: Vec<PathBuf> = ["7zz", "7z"].iter().filter_map(|n| on_path(n)).collect();
        if cfg!(windows) {
            for v in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
                if let Some(d) = std::env::var_os(v) {
                    sevens.push(PathBuf::from(d).join("7-Zip").join("7z.exe"));
                }
            }
        }
        sevens.into_iter().filter(|p| p.is_file()).collect()
    }

    /// Any 7-Zip, looked for once (for disk images, which every build reads).
    pub(super) fn seven_zip() -> Option<PathBuf> {
        static SEVEN: OnceLock<Option<PathBuf>> = OnceLock::new();
        SEVEN.get_or_init(|| sevens().into_iter().next()).clone()
    }

    /// 7-Zip's `l -slt` listing of a file it can open.
    pub(super) fn seven_listing(exe: &Path, file: &Path) -> Result<String, String> {
        let o = command(exe).args(["l", "-slt", "-sccUTF-8", "-p", "--"]).arg(file).output().map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n");
        if !o.status.success() && !text.contains("\n----------") {
            return Err(failed(&o));
        }
        Ok(text)
    }

    /// The first tool here that reads RAR, looked for once.
    pub(super) fn tool() -> Option<Tool> {
        static TOOL: OnceLock<Option<Tool>> = OnceLock::new();
        TOOL.get_or_init(|| {
            // Some Linux 7-Zips are built without RAR: `7z i` lists the formats it has.
            if let Some(exe) = sevens().into_iter().find(|p| says(p, "i", "Rar")) {
                return Some(Tool { kind: Kind::SevenZip, exe, lister: None });
            }
            let bsd = if cfg!(windows) {
                std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32").join("tar.exe"))
            } else if cfg!(target_os = "macos") {
                Some(PathBuf::from("/usr/bin/bsdtar"))
            } else {
                on_path("bsdtar")
            };
            if let Some(exe) = bsd.filter(|p| p.is_file() && says(p, "--version", "libarchive")) {
                return Some(Tool { kind: Kind::BsdTar, exe, lister: None });
            }
            if let (Some(exe), Some(l)) = (on_path("unar"), on_path("lsar")) {
                return Some(Tool { kind: Kind::Unar, exe, lister: Some(l) });
            }
            None
        })
        .clone()
    }

    pub(super) fn missing() -> String {
        if cfg!(target_os = "linux") {
            "Opening RAR archives needs 7-Zip (7zip), bsdtar (libarchive-tools) or unar, and none of them is installed.".into()
        } else if cfg!(windows) {
            "Opening RAR archives needs 7-Zip, or the tar.exe that comes with Windows 10 and later, and neither was found.".into()
        } else {
            "Opening RAR archives needs bsdtar, which comes with macOS, and it wasn't found.".into()
        }
    }

    fn failed(o: &std::process::Output) -> String {
        let err = String::from_utf8_lossy(&o.stderr);
        let out = String::from_utf8_lossy(&o.stdout);
        let line = err.lines().chain(out.lines()).map(str::trim).rfind(|l| !l.is_empty() && !l.starts_with("Error exit delayed")).unwrap_or("it stopped with an error");
        line.to_string()
    }

    /// Read back bsdtar's escapes: `\ooo` octal bytes and `\\`.
    pub(super) fn unescape(s: &str) -> String {
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
                out.push(((b[i + 1] - b'0') << 6) | ((b[i + 2] - b'0') << 3) | (b[i + 3] - b'0'));
                i += 4;
            } else if b[i] == b'\\' && b.get(i + 1) == Some(&b'\\') {
                out.push(b'\\');
                i += 2;
            } else {
                out.push(b[i]);
                i += 1;
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    fn local_time(t: chrono::NaiveDateTime) -> i64 {
        t.and_local_timezone(chrono::Local).earliest().map_or(0, |t| t.timestamp())
    }

    /// One line of `bsdtar -tv`: kind, size, modified and name.
    pub(super) fn bsdtar_line(line: &str, this_year: i32) -> Option<(char, u64, i64, String)> {
        // "-rw-r--r--  0 user group  1234 Jun 26  2011 name" (or "Jun 26 14:53" this year).
        let mut rest = line;
        let mut f = Vec::new();
        for _ in 0..8 {
            rest = rest.trim_start_matches(' ');
            let end = rest.find(' ')?;
            f.push(&rest[..end]);
            rest = &rest[end..];
        }
        let name = rest.strip_prefix(' ')?;
        let kind = f[0].chars().next()?;
        let size = f[4].parse().ok()?;
        let (mon, day, ty) = (f[5], f[6], f[7]);
        let modified = if ty.contains(':') {
            chrono::NaiveDateTime::parse_from_str(&format!("{this_year} {mon} {day} {ty}"), "%Y %b %d %H:%M").ok().map_or(0, local_time)
        } else {
            chrono::NaiveDate::parse_from_str(&format!("{ty} {mon} {day}"), "%Y %b %d").ok().and_then(|d| d.and_hms_opt(0, 0, 0)).map_or(0, local_time)
        };
        Some((kind, size, modified, unescape(name)))
    }

    /// `7z l -slt`: one block of `Key = value` lines per item, after a line of dashes.
    pub(super) fn seven_list(text: &str) -> Vec<(String, bool, u64, i64, bool, bool)> {
        let Some((_, body)) = text.split_once("\n----------") else { return Vec::new() };
        let mut out = Vec::new();
        for block in body.split("\n\n") {
            let mut kv = BTreeMap::new();
            for l in block.lines() {
                if let Some((k, v)) = l.split_once(" = ").or_else(|| l.strip_suffix(" =").map(|k| (k, ""))) {
                    kv.insert(k.trim(), v.trim());
                }
            }
            let Some(path) = kv.get("Path") else { continue };
            // Resource forks and other named streams ("file:rsrc") aren't files of their own.
            if kv.get("Alternate Stream") == Some(&"+") {
                continue;
            }
            let mode = kv.get("Mode").copied().unwrap_or("");
            let dir = kv.get("Folder") == Some(&"+") || mode.starts_with('d');
            let size = kv.get("Size").and_then(|s| s.parse().ok()).unwrap_or(0);
            let modified = kv.get("Modified").and_then(|m| chrono::NaiveDateTime::parse_from_str(m.get(..19).unwrap_or(m), "%Y-%m-%d %H:%M:%S").ok()).map_or(0, local_time);
            let enc = kv.get("Encrypted") == Some(&"+");
            // Symbolic links have an "l" in their Unix attributes ("-rw ... lrwxrwxrwx").
            let link = kv.get("Attributes").is_some_and(|a| a.split(' ').any(|w| w.starts_with('l') && w.len() == 10))
                || mode.starts_with('l')
                || kv.get("Symbolic Link").is_some_and(|l| !l.is_empty());
            out.push((path.to_string(), dir, size, modified, enc, link));
        }
        out
    }

    pub(super) fn list(archive: &Path) -> Result<Raw, String> {
        let t = tool().ok_or_else(missing)?;
        let mut raw = Raw::default();
        let add = |raw: &mut Raw, name: &str, is_dir: bool, size: u64, modified: i64| match clean(name) {
            Some(path) => raw.items.push(Item { path, is_dir, size: if is_dir { 0 } else { size }, modified, packed: None }),
            None => raw.unsafe_names += 1,
        };
        match t.kind {
            Kind::SevenZip => {
                let text = seven_listing(&t.exe, archive)?;
                for (name, dir, size, modified, enc, link) in seven_list(&text) {
                    if link {
                        continue;
                    }
                    raw.encrypted += usize::from(enc && !dir);
                    add(&mut raw, &name, dir, size, modified);
                }
            }
            Kind::BsdTar => {
                let o = command(&t.exe).arg("-tvf").arg(archive).output().map_err(|e| e.to_string())?;
                if !o.status.success() {
                    return Err(failed(&o));
                }
                let year = chrono::Datelike::year(&chrono::Local::now());
                for line in String::from_utf8_lossy(&o.stdout).lines() {
                    let Some((kind, size, modified, name)) = bsdtar_line(line.trim_end_matches('\r'), year) else { continue };
                    // Links ('l', and hard links shown as "name link to other") are left out, as in tar.
                    if !(kind == '-' || kind == 'd') || name.contains(" link to ") {
                        continue;
                    }
                    add(&mut raw, &name, kind == 'd', size, modified);
                }
            }
            Kind::Unar => {
                let l = t.lister.as_ref().ok_or_else(missing)?;
                let o = command(l).arg("-j").arg(archive).output().map_err(|e| e.to_string())?;
                let v: serde_json::Value = serde_json::from_slice(&o.stdout).map_err(|_| failed(&o))?;
                for e in v["lsarContents"].as_array().into_iter().flatten() {
                    if e["XADIsLink"].as_i64() == Some(1) {
                        continue;
                    }
                    let Some(name) = e["XADFileName"].as_str() else { continue };
                    let dir = e["XADIsDirectory"].as_i64() == Some(1);
                    let size = e["XADFileSize"].as_u64().unwrap_or(0);
                    let modified = e["XADLastModificationDate"]
                        .as_str()
                        .and_then(|d| chrono::DateTime::parse_from_str(d, "%Y-%m-%d %H:%M:%S %z").ok())
                        .map_or(0, |d| d.timestamp());
                    raw.encrypted += usize::from(e["XADIsEncrypted"].as_i64() == Some(1));
                    add(&mut raw, name, dir, size, modified);
                }
            }
        }
        Ok(raw)
    }

    /// Bytes in the files under `p` (for progress while a tool extracts).
    fn bytes_in(p: &Path) -> u64 {
        let Ok(rd) = fs::read_dir(p) else { return 0 };
        rd.flatten()
            .map(|e| match e.file_type() {
                Ok(t) if t.is_dir() => bytes_in(&e.path()),
                Ok(t) if t.is_file() => e.metadata().map_or(0, |m| m.len()),
                _ => 0,
            })
            .sum()
    }

    /// Remove symbolic links that point outside `root` (or anywhere absolute), so nothing
    /// extracted leads out of the folder it went to.
    fn drop_outward_links(root: &Path, dir: &Path) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let Ok(t) = e.file_type() else { continue };
            let p = e.path();
            if t.is_symlink() {
                let ok = fs::read_link(&p).is_ok_and(|to| {
                    if to.is_absolute() {
                        return false;
                    }
                    let mut at = p.parent().unwrap_or(root).strip_prefix(root).map(Path::to_path_buf).unwrap_or_default();
                    for c in to.components() {
                        match c {
                            Component::Normal(n) => at.push(n),
                            Component::CurDir => {}
                            Component::ParentDir if at.pop() => {}
                            _ => return false,
                        }
                    }
                    true
                });
                if !ok {
                    let _ = fs::remove_file(&p);
                }
            } else if t.is_dir() {
                drop_outward_links(root, &p);
            }
        }
    }

    /// Run a tool to its end, stopping it if asked, and showing progress by what it has written.
    fn run(mut c: Command, watch: &Path, ctl: &Ctl, total: u64) -> io::Result<()> {
        let start = ctl.bytes_done.load(Ordering::Relaxed);
        let mut child: Child = c.stdout(Stdio::null()).stderr(Stdio::piped()).spawn()?;
        let mut err = child.stderr.take();
        let reader = std::thread::spawn(move || {
            let mut s = Vec::new();
            if let Some(e) = err.as_mut() {
                let _ = e.read_to_end(&mut s);
            }
            s
        });
        let mut ticks = 0u32;
        let status = loop {
            if !ctl.go_on() {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
            }
            if let Some(s) = child.try_wait()? {
                break s;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            ticks += 1;
            if ticks % 5 == 0 {
                ctl.bytes_done.store(start + bytes_in(watch).min(total), Ordering::Relaxed);
            }
        };
        let stderr = reader.join().unwrap_or_default();
        ctl.bytes_done.store(start + total, Ordering::Relaxed);
        if status.success() {
            return Ok(());
        }
        let o = std::process::Output { status, stdout: Vec::new(), stderr };
        Err(io::Error::other(failed(&o)))
    }

    /// Extract `inner` ("" for everything) so that it becomes `dest`, which mustn't exist yet.
    pub(super) fn extract(archive: &Path, inner: &str, dest: &Path, total: u64, ix: &Index, ctl: &Ctl) -> io::Result<()> {
        let t = tool().ok_or_else(|| io::Error::other(missing()))?;
        if ix.encrypted > 0 {
            return Err(io::Error::other("it needs a password, and Filescape can't ask for one yet"));
        }
        // bsdtar never writes outside the folder; with the others, an archive with such names
        // isn't extracted at all.
        if ix.unsafe_names > 0 && t.kind != Kind::BsdTar {
            return Err(io::Error::other("it has names that would land outside the folder it's extracted to"));
        }
        if fs::symlink_metadata(dest).is_ok() {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} already exists", dest.display())));
        }
        if let Ok(mut c) = ctl.current.lock() {
            *c = archive.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        }
        // Everything goes straight into `dest`; one item goes through a hidden folder beside it.
        let direct = inner.is_empty();
        let work = if direct {
            dest.to_path_buf()
        } else {
            let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
            dest.with_file_name(format!(".filescape-extract-{}-{stamp}", std::process::id()))
        };
        fs::create_dir(&work)?;
        let mut c = command(&t.exe);
        match t.kind {
            Kind::SevenZip => {
                c.args(["x", "-y", "-sccUTF-8", "-p"]).arg(format!("-o{}", work.display())).arg("--").arg(archive);
                if !direct {
                    c.arg(inner);
                }
            }
            Kind::BsdTar => {
                c.arg("-xf").arg(archive).arg("-C").arg(&work);
                if !direct {
                    c.arg(inner);
                }
            }
            // unar matches names as wildcards, so one item comes from extracting everything.
            Kind::Unar => {
                c.args(["-q", "-D", "-s", "-o"]).arg(&work).arg(archive);
            }
        }
        let r = run(c, &work, ctl, total).and_then(|()| {
            drop_outward_links(&work, &work);
            if direct {
                return Ok(());
            }
            let mut from = work.clone();
            for p in inner.split('/') {
                from.push(p);
            }
            // Never over something put at `dest` meanwhile (F-029).
            crate::transfer::rename_no_replace(&from, dest)
        });
        if !direct || r.is_err() {
            let _ = fs::remove_dir_all(&work);
        }
        r
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dirmap-archive-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn names_and_paths() {
        assert_eq!(format_of("Plates.ZIP"), Some(Format::Zip));
        assert_eq!(format_of("src.tar.gz"), Some(Format::TarGz));
        assert_eq!(format_of("x.tgz"), Some(Format::TarGz));
        assert_eq!(format_of("notes.txt"), None);
        assert_eq!(stem("plates.Tar.GZ"), "plates");
        assert_eq!(stem("a.b.zip"), "a.b");
        let (a, inner) = split(Path::new("/d/shots.zip/day1/a.exr")).unwrap();
        assert_eq!(a, Path::new("/d/shots.zip"));
        assert_eq!(inner, "day1/a.exr");
        assert_eq!(split(Path::new("/d/shots.zip")).unwrap().1, "");
        assert!(split(Path::new("/d/shots")).is_none());
        assert!(inside(Path::new("/d/a.7z/x")) && !inside(Path::new("/d/a.7z")));
        assert_eq!(clean("./a//b/"), Some("a/b".into()));
        assert_eq!(clean("a/../../etc"), None);
        assert!(safe_join(Path::new("/x"), "a/b").is_ok());
        assert!(safe_join(Path::new("/x"), "/etc/passwd").is_err() || safe_join(Path::new("/x"), "/etc/passwd").unwrap().starts_with("/x"));
    }

    #[test]
    fn zip_and_tar_list_and_extract() {
        let d = tmp("rw");
        // A zip with a folder, a nested file and a name trying to climb out.
        let zp = d.join("shots.zip");
        {
            let mut w = zip::ZipWriter::new(fs::File::create(&zp).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            w.start_file("day1/a.txt", o).unwrap();
            w.write_all(b"alpha").unwrap();
            w.start_file("day1/deep/b.txt", o).unwrap();
            w.write_all(b"beta!").unwrap();
            w.start_file("top.txt", o).unwrap();
            w.write_all(b"top").unwrap();
            w.start_file("../evil.txt", o).unwrap();
            w.write_all(b"no").unwrap();
            w.finish().unwrap();
        }
        let top = list(&zp, "").unwrap();
        let mut names: Vec<&str> = top.iter().map(|e| &*e.name).collect();
        names.sort();
        assert_eq!(names, ["day1", "top.txt"]);
        let day = list(&zp, "day1").unwrap();
        assert_eq!(day.len(), 2);
        assert!(day.iter().any(|e| &*e.name == "deep" && e.is_dir));
        assert_eq!(item(&zp.join("day1")).unwrap(), (true, 10, item(&zp.join("day1")).unwrap().2));
        // Extract a folder, a single file, and everything.
        let ctl = Ctl::default();
        extract(&zp, "day1", &d.join("out1"), &ctl).unwrap();
        assert_eq!(fs::read(d.join("out1/deep/b.txt")).unwrap(), b"beta!");
        extract_path(&zp.join("top.txt"), &d.join("one.txt"), &ctl).unwrap();
        assert_eq!(fs::read(d.join("one.txt")).unwrap(), b"top");
        extract(&zp, "", &d.join("all"), &ctl).unwrap();
        assert!(d.join("all/day1/a.txt").is_file());
        assert!(!d.join("evil.txt").exists());

        // A tar.gz of a folder.
        let src = d.join("src");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("sub/c.txt"), b"gamma").unwrap();
        let tp = d.join("src.tar.gz");
        {
            let gz = flate2::write::GzEncoder::new(fs::File::create(&tp).unwrap(), flate2::Compression::fast());
            let mut b = tar::Builder::new(gz);
            b.append_dir_all("src", &src).unwrap();
            b.into_inner().unwrap().finish().unwrap();
        }
        assert_eq!(list(&tp, "src/sub").unwrap()[0].name.as_ref(), "c.txt");
        extract(&tp, "src/sub/c.txt", &d.join("c.txt"), &ctl).unwrap();
        assert_eq!(fs::read(d.join("c.txt")).unwrap(), b"gamma");
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn new_names() {
        assert_eq!(format_of("a.tar.zst"), Some(Format::TarZst));
        assert_eq!(format_of("a.TZST"), Some(Format::TarZst));
        assert_eq!(format_of("films.rar"), Some(Format::Rar));
        assert_eq!(stem("films.rar"), "films");
        assert_eq!(packed_of("server.log.gz"), Some(Packed::Gz));
        assert_eq!(packed_of("a.tar.gz"), None);
        assert_eq!(packed_of(".gz"), None);
        assert_eq!(packed_of("x.zst"), Some(Packed::Zst));
        assert!(can_extract("a.zip") && can_extract("b.bz2") && !can_extract("c.txt"));
        assert_eq!(extracted_name("server.log.gz"), "server.log");
        assert_eq!(extracted_name("data.xz"), "data");
        assert_eq!(extracted_name("src.tar.zst"), "src");
    }

    #[test]
    fn compressed_files_unpack() {
        let d = tmp("packed");
        let body: Vec<u8> = (0..200_000u32).flat_map(|i| (i % 251).to_le_bytes()).collect();
        let ctl = Ctl::default();
        // gzip
        let gz = d.join("a.bin.gz");
        let mut w = flate2::write::GzEncoder::new(fs::File::create(&gz).unwrap(), flate2::Compression::fast());
        w.write_all(&body).unwrap();
        w.finish().unwrap();
        // xz
        let xz = d.join("b.bin.xz");
        let mut w = lzma_rust2::XzWriter::new(fs::File::create(&xz).unwrap(), lzma_rust2::XzOptions::with_preset(1)).unwrap();
        w.write_all(&body).unwrap();
        w.finish().unwrap();
        // bzip2
        let bz = d.join("c.bin.bz2");
        let mut w = bzip2::write::BzEncoder::new(fs::File::create(&bz).unwrap(), bzip2::Compression::fast());
        w.write_all(&body).unwrap();
        w.finish().unwrap();
        // zstd, as two frames one after the other
        let zs = d.join("d.bin.zst");
        let (a, b) = body.split_at(300_000);
        let mut z = ruzstd::encoding::compress_to_vec(a, ruzstd::encoding::CompressionLevel::Fastest);
        z.extend(ruzstd::encoding::compress_to_vec(b, ruzstd::encoding::CompressionLevel::Fastest));
        fs::write(&zs, z).unwrap();
        for src in [&gz, &xz, &bz, &zs] {
            let out = d.join(extracted_name(&src.file_name().unwrap().to_string_lossy()));
            decompress(src, &out, &ctl).unwrap();
            assert_eq!(fs::read(&out).unwrap(), body, "{}", src.display());
            // Never over something that's there.
            assert!(decompress(src, &out, &ctl).is_err());
        }
        // Progress counts what was read of the compressed files (once each).
        let read: u64 = [&gz, &xz, &bz, &zs].iter().map(|p| fs::metadata(p).unwrap().len()).sum();
        assert_eq!(ctl.bytes_done.load(Ordering::Relaxed), read);
        // A broken file leaves nothing behind.
        let bad = d.join("bad.txt.gz");
        fs::write(&bad, b"not gzip at all").unwrap();
        assert!(decompress(&bad, &d.join("bad.txt"), &ctl).is_err());
        assert!(!d.join("bad.txt").exists());
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn tar_zst_lists_and_extracts() {
        let d = tmp("tzst");
        let mut b = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_size(5);
        h.set_mode(0o644);
        h.set_cksum();
        b.append_data(&mut h, "pics/one.txt", &b"hello"[..]).unwrap();
        let t = b.into_inner().unwrap();
        let p = d.join("pics.tar.zst");
        fs::write(&p, ruzstd::encoding::compress_to_vec(&t[..], ruzstd::encoding::CompressionLevel::Fastest)).unwrap();
        assert_eq!(list(&p, "pics").unwrap()[0].name.as_ref(), "one.txt");
        extract(&p, "", &d.join("out"), &Ctl::default()).unwrap();
        assert_eq!(fs::read(d.join("out/pics/one.txt")).unwrap(), b"hello");
        fs::remove_dir_all(&d).ok();
    }

    // ---- F-029: Extract and copies out of archives never write over, follow or remove what
    // isn't theirs. Archives are generated here; `write_hook` puts something at a name just
    // before a file is written there (another job, say), or stops the job.

    /// A zip of `files`, stored (not compressed) so `damage` can break one entry's bytes.
    pub(crate) fn zip_of(p: &Path, files: &[(&str, &[u8])]) {
        let mut w = zip::ZipWriter::new(fs::File::create(p).unwrap());
        let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (n, b) in files {
            w.start_file(*n, o).unwrap();
            w.write_all(b).unwrap();
        }
        w.finish().unwrap();
    }

    /// Flip the last stored byte of the entry holding `body`: reading it then fails its
    /// checksum after all of it was read (a partial read failure).
    pub(crate) fn damage(p: &Path, body: &[u8]) {
        let mut z = fs::read(p).unwrap();
        let at = z.windows(body.len()).position(|w| w == body).unwrap();
        z[at + body.len() - 1] ^= 0xff;
        fs::write(p, z).unwrap();
    }

    fn gz_of(p: &Path, body: &[u8]) {
        let mut w = flate2::write::GzEncoder::new(fs::File::create(p).unwrap(), flate2::Compression::fast());
        w.write_all(body).unwrap();
        w.finish().unwrap();
    }

    /// Names in `d` (hidden work folders included), sorted.
    pub(crate) fn names(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        v.sort();
        v
    }

    #[derive(Clone, Copy, Debug)]
    pub(crate) enum Foreign {
        File,
        Folder,
        Link,
    }

    /// Put someone else's item at `at`: a file, a folder with a file in it, or a link to a file
    /// outside (`d/referent.txt`). `check` later says whether it's all untouched.
    pub(crate) fn foreign(kind: Foreign, at: &Path, d: &Path) {
        match kind {
            Foreign::File => fs::write(at, b"someone else's").unwrap(),
            Foreign::Folder => {
                fs::create_dir(at).unwrap();
                fs::write(at.join("theirs.txt"), b"someone else's").unwrap();
            }
            Foreign::Link => {
                fs::write(d.join("referent.txt"), b"the link's target").unwrap();
                #[cfg(unix)]
                std::os::unix::fs::symlink(d.join("referent.txt"), at).unwrap();
            }
        }
    }

    pub(crate) fn check(kind: Foreign, at: &Path, d: &Path) {
        let m = fs::symlink_metadata(at).unwrap_or_else(|e| panic!("{kind:?} at {} is gone: {e}", at.display()));
        match kind {
            Foreign::File => assert_eq!(fs::read(at).unwrap(), b"someone else's", "{kind:?}"),
            Foreign::Folder => {
                assert!(m.is_dir());
                assert_eq!(fs::read(at.join("theirs.txt")).unwrap(), b"someone else's", "{kind:?}");
            }
            Foreign::Link => {
                assert!(m.file_type().is_symlink());
                assert_eq!(fs::read_link(at).unwrap(), d.join("referent.txt"));
                assert_eq!(fs::read(d.join("referent.txt")).unwrap(), b"the link's target", "the link's target was written to");
            }
        }
    }

    const KINDS: [Foreign; 3] = [Foreign::File, Foreign::Folder, Foreign::Link];

    #[cfg(unix)]
    #[test]
    fn extract_works_and_leaves_nothing_else() {
        // Controls: ordinary success for a whole zip, one folder, one file, and a .gz.
        let d = tmp("f029ok");
        let zp = d.join("set.zip");
        zip_of(&zp, &[("day1/a.txt", b"alpha"), ("day1/deep/b.txt", b"beta!"), ("top.txt", b"top")]);
        let gz = d.join("log.txt.gz");
        gz_of(&gz, b"a log line\n");
        let ctl = Ctl::default();
        extract_new(&zp, &d.join("set"), &ctl).unwrap();
        assert_eq!(fs::read(d.join("set/day1/deep/b.txt")).unwrap(), b"beta!");
        assert_eq!(fs::read(d.join("set/top.txt")).unwrap(), b"top");
        extract_new(&gz, &d.join("log.txt"), &ctl).unwrap();
        assert_eq!(fs::read(d.join("log.txt")).unwrap(), b"a log line\n");
        extract_path(&zp.join("day1"), &d.join("day1"), &ctl).unwrap();
        assert_eq!(fs::read(d.join("day1/a.txt")).unwrap(), b"alpha");
        extract_path(&zp.join("top.txt"), &d.join("top.txt"), &ctl).unwrap();
        assert_eq!(fs::read(d.join("top.txt")).unwrap(), b"top");
        assert_eq!(names(&d), ["day1", "log.txt", "log.txt.gz", "set", "set.zip", "top.txt"]);
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(unix)]
    #[test]
    fn extract_to_a_taken_name_leaves_what_is_there() {
        // A name taken by a file, a folder or a link (between Extract's free-name check and
        // the extraction) is refused and left exactly as it was: never written through,
        // truncated or removed. Whole zip, one zip file, one zip folder, and a .gz.
        for kind in KINDS {
            let d = tmp(&format!("f029taken-{kind:?}"));
            let zp = d.join("set.zip");
            zip_of(&zp, &[("day1/a.txt", b"alpha"), ("top.txt", b"top")]);
            let gz = d.join("log.txt.gz");
            gz_of(&gz, b"a log line\n");
            let ctl = Ctl::default();
            let cases: [(&str, Box<dyn Fn(&Path) -> io::Result<()>>); 4] = [
                ("whole zip", Box::new(|to| extract_new(&zp, to, &ctl))),
                ("zip file", Box::new(|to| extract_path(&zp.join("top.txt"), to, &ctl))),
                ("zip folder", Box::new(|to| extract_path(&zp.join("day1"), to, &ctl))),
                ("gz", Box::new(|to| extract_new(&gz, to, &ctl))),
            ];
            for (what, run) in &cases {
                let to = d.join(format!("taken-{what}"));
                foreign(kind, &to, &d);
                let e = run(&to).expect_err(&format!("{what} over a {kind:?}"));
                assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{what} over a {kind:?}: {e}");
                check(kind, &to, &d);
            }
            assert!(names(&d).iter().all(|n| !n.starts_with(".filescape")), "{:?}", names(&d));
            fs::remove_dir_all(&d).ok();
        }
    }

    #[cfg(unix)]
    #[test]
    fn extract_never_writes_over_what_appears_meanwhile() {
        // Something put at the name just before the bytes are written (after the start of the
        // job) is left alone: a single file out of a zip, and a .gz.
        for kind in KINDS {
            let d = tmp(&format!("f029late-{kind:?}"));
            let zp = d.join("set.zip");
            zip_of(&zp, &[("top.txt", b"top")]);
            let gz = d.join("log.txt.gz");
            gz_of(&gz, b"a log line\n");
            let ctl = Ctl::default();
            for (what, to) in [("zip file", d.join("one.txt")), ("gz", d.join("log.txt"))] {
                let (dd, at) = (d.clone(), to.clone());
                let fired = std::rc::Rc::new(std::cell::Cell::new(false));
                let f2 = fired.clone();
                let _h = write_hook::set(move |p| {
                    if p == at && !f2.get() {
                        f2.set(true);
                        foreign(kind, &at, &dd);
                    }
                });
                let r = if what == "gz" { extract_new(&gz, &to, &ctl) } else { extract_path(&zp.join("top.txt"), &to, &ctl) };
                assert!(fired.get(), "{what}: the hook never ran");
                let e = r.expect_err(&format!("{what} with a {kind:?} put there meanwhile"));
                assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{what}, {kind:?}: {e}");
                check(kind, &to, &d);
            }
            fs::remove_dir_all(&d).ok();
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_extract_removes_only_its_own() {
        // A zip whose second file can't be read (its checksum fails after it was read):
        // what the extraction made goes, and nothing else does. Someone else's file put in
        // the new folder meanwhile stays, and so does the folder holding it.
        let d = tmp("f029fail");
        let zp = d.join("set.zip");
        zip_of(&zp, &[("day1/a.txt", b"alpha"), ("day1/b.txt", b"BROKEN-BODY"), ("top.txt", b"top")]);
        damage(&zp, b"BROKEN-BODY");
        let ctl = Ctl::default();
        // Control: nothing else there, so nothing is left at all.
        let e = extract_new(&zp, &d.join("set"), &ctl).unwrap_err();
        assert_ne!(e.kind(), io::ErrorKind::Interrupted);
        assert_eq!(names(&d), ["set.zip"]);
        let e = extract_path(&zp.join("day1"), &d.join("day1"), &ctl).unwrap_err();
        assert_ne!(e.kind(), io::ErrorKind::Interrupted);
        assert_eq!(names(&d), ["set.zip"]);
        // Someone else's file appears in the new folder while it's being filled.
        let at = d.join("set");
        let theirs = at.join("theirs.txt");
        let t2 = theirs.clone();
        let _h = write_hook::set(move |_| {
            if !t2.exists() {
                fs::write(&t2, b"someone else's").unwrap();
            }
        });
        let e = extract_new(&zp, &at, &ctl).unwrap_err();
        assert_eq!(fs::read(&theirs).unwrap(), b"someone else's", "{e}");
        assert_eq!(names(&at), ["theirs.txt"], "its own files are removed");
        assert!(e.to_string().contains(&at.display().to_string()), "says what was left where: {e}");
        assert!(names(&d).iter().all(|n| !n.starts_with(".filescape")), "{:?}", names(&d));
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_unpack_leaves_nothing() {
        // A .gz cut short: nothing is left, and a file someone put at the name isn't removed.
        let d = tmp("f029gzfail");
        let body: Vec<u8> = (0..400_000u32).flat_map(|i| (i % 251).to_le_bytes()).collect();
        let gz = d.join("big.bin.gz");
        gz_of(&gz, &body);
        let z = fs::read(&gz).unwrap();
        fs::write(&gz, &z[..z.len() / 2]).unwrap();
        let ctl = Ctl::default();
        assert!(extract_new(&gz, &d.join("big.bin"), &ctl).is_err());
        assert_eq!(names(&d), ["big.bin.gz"]);
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(unix)]
    #[test]
    fn a_stopped_extract_leaves_nothing() {
        // Stopped before the first file and after it: Interrupted, and nothing left.
        let d = tmp("f029stop");
        let zp = d.join("set.zip");
        zip_of(&zp, &[("day1/a.txt", b"alpha"), ("day1/b.txt", b"beta"), ("top.txt", b"top")]);
        let gz = d.join("log.txt.gz");
        gz_of(&gz, b"a log line\n");
        let ctl = Ctl::default();
        ctl.stop.store(true, Ordering::Relaxed);
        assert_eq!(extract_new(&zp, &d.join("set"), &ctl).unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(extract_new(&gz, &d.join("log.txt"), &ctl).unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(names(&d), ["log.txt.gz", "set.zip"]);
        let ctl = Arc::new(Ctl::default());
        let (c2, n) = (ctl.clone(), std::rc::Rc::new(std::cell::Cell::new(0)));
        let n2 = n.clone();
        let _h = write_hook::set(move |_| {
            n2.set(n2.get() + 1);
            if n2.get() == 2 {
                c2.stop.store(true, Ordering::Relaxed);
            }
        });
        assert_eq!(extract_new(&zp, &d.join("set"), &ctl).unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(n.get(), 2);
        assert_eq!(names(&d), ["log.txt.gz", "set.zip"]);
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn an_unknown_identity_never_removes_or_replaces() {
        // F-030: where what an extraction made couldn't be identified (the system gave no
        // identity, or reading it failed), whatever is at that name now may be someone else's:
        // a failed extraction leaves it and says so, and a second entry of the same name
        // doesn't replace it.
        let d = tmp("f030");
        let at = d.join("x.txt");
        fs::write(&at, b"someone else's").unwrap();
        let mut made = Made(vec![(at.clone(), None)]);
        let e = made.undo(io::Error::other("read failed"), &d);
        assert_eq!(fs::read(&at).unwrap(), b"someone else's", "{e}");
        assert_eq!(e.kind(), io::ErrorKind::Other);
        assert!(e.to_string().contains("left at") && e.to_string().contains("1 item"), "says what was left where: {e}");
        let ctl = Ctl::default();
        let e = write_file_with(&mut &b"later entry"[..], &at, &d, 0, &ctl, &ctl, &mut made).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&at).unwrap(), b"someone else's");
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(unix)]
    #[test]
    fn a_denied_look_is_left_not_gone() {
        // F-031: only NotFound means gone. A file that can't be looked at (permission denied)
        // may still hold partial output, so a failed extraction counts it as left there.
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("f031");
        let sub = d.join("sub");
        fs::create_dir(&sub).unwrap();
        let part = sub.join("part.bin");
        fs::write(&part, b"partial").unwrap();
        let mut made = Made::default();
        made.add(&part, fs::symlink_metadata(&part).ok());
        fs::set_permissions(&sub, fs::Permissions::from_mode(0o000)).unwrap();
        let denied = fs::symlink_metadata(&part).map(|_| ()).map_err(|e| e.kind());
        let e = made.undo(io::Error::new(io::ErrorKind::InvalidData, "read failed"), &d);
        fs::set_permissions(&sub, fs::Permissions::from_mode(0o755)).unwrap();
        if denied != Err(io::ErrorKind::PermissionDenied) {
            eprintln!("Permissions aren't enforced here ({denied:?}): skipped.");
        } else {
            assert_eq!(e.kind(), io::ErrorKind::InvalidData);
            assert!(e.to_string().contains("left at") && e.to_string().contains("1 item"), "says what was left where: {e}");
        }
        assert_eq!(fs::read(&part).unwrap(), b"partial");
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn reading_rar_tools() {
        assert_eq!(rar::unescape(r"\360\237\221\213.txt"), "👋.txt");
        assert_eq!(rar::unescape(r"a\\b"), r"a\b");
        let year = 2026;
        let (k, size, _, name) = rar::bsdtar_line("-rw-r--r--  0 0      0          20 Jun 26  2011 test dir/a b.txt", year).unwrap();
        assert_eq!((k, size, name.as_str()), ('-', 20, "test dir/a b.txt"));
        let (k, _, m, name) = rar::bsdtar_line("drwxr-xr-x  0 rich   staff       0 Nov 28 14:53 photos", year).unwrap();
        assert_eq!((k, name.as_str()), ('d', "photos"));
        assert!(m > 0);
        let text = "Listing archive: a.rar\n--\nPath = a.rar\nType = Rar\n\n----------\nPath = dir\nFolder = +\nSize = 0\nModified = 2011-06-26 14:53:46.0000000\nAttributes = D\nEncrypted = -\n\nPath = dir/f.txt\nFolder = -\nSize = 20\nModified = 2011-06-26 14:53:46.0000000\nAttributes = A -rw-r--r--\nEncrypted = +\n\nPath = link\nFolder = -\nSize = 8\nAttributes =  lrwxrwxrwx\nEncrypted = -\n";
        let l = rar::seven_list(text);
        assert_eq!(l.len(), 3);
        assert!(l[0].1 && !l[1].1);
        assert_eq!((l[1].0.as_str(), l[1].2, l[1].4), ("dir/f.txt", 20, true));
        assert!(l[2].5 && !l[1].5);
    }

    /// A small RAR 4 archive (from libarchive's tests, BSD licence): test.txt, testlink (a link to
    /// it), testdir/test.txt and the empty folder testemptydir.
    const SAMPLE_RAR: &[u8] = &[
        82, 97, 114, 33, 26, 7, 0, 207, 144, 115, 0, 0, 13, 0, 0, 0, 0, 0, 0, 0, 132, 82, 116, 32,
        144, 50, 0, 20, 0, 0, 0, 20, 0, 0, 0, 3, 66, 162, 200, 190, 183, 118, 218, 62, 20, 48, 8, 0,
        164, 129, 0, 0, 116, 101, 115, 116, 46, 116, 120, 116, 128, 8, 183, 118, 218, 62, 183, 118, 218, 62, 116, 101,
        115, 116, 32, 116, 101, 120, 116, 32, 100, 111, 99, 117, 109, 101, 110, 116, 13, 10, 157, 47, 116, 32, 144, 50,
        0, 8, 0, 0, 0, 8, 0, 0, 0, 3, 123, 68, 201, 182, 209, 76, 216, 62, 20, 48, 8, 0, 255, 161,
        0, 0, 116, 101, 115, 116, 108, 105, 110, 107, 192, 8, 209, 76, 216, 62, 80, 95, 218, 62, 116, 101, 115, 116,
        46, 116, 120, 116, 205, 224, 116, 32, 144, 58, 0, 20, 0, 0, 0, 20, 0, 0, 0, 3, 66, 162, 200, 190,
        99, 119, 218, 62, 20, 48, 16, 0, 164, 129, 0, 0, 116, 101, 115, 116, 100, 105, 114, 92, 116, 101, 115, 116,
        46, 116, 120, 116, 192, 204, 99, 119, 218, 62, 99, 119, 218, 62, 116, 101, 115, 116, 32, 116, 101, 120, 116, 32,
        100, 111, 99, 117, 109, 101, 110, 116, 13, 10, 161, 200, 116, 224, 144, 49, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 3, 0, 0, 0, 0, 99, 119, 218, 62, 20, 48, 7, 0, 237, 65, 0, 0, 116, 101, 115, 116, 100, 105,
        114, 192, 204, 99, 119, 218, 62, 100, 119, 218, 62, 230, 231, 116, 224, 144, 54, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 3, 0, 0, 0, 0, 157, 171, 213, 62, 20, 48, 12, 0, 237, 65, 0, 0, 116, 101, 115, 116, 101,
        109, 112, 116, 121, 100, 105, 114, 128, 204, 157, 171, 213, 62, 197, 93, 218, 62, 196, 61, 123, 0, 64, 7, 0,
    ];

    #[test]
    fn rar_through_the_system() {
        if rar::tool().is_none() {
            eprintln!("No RAR tool here (7-Zip, bsdtar or unar): skipped.");
            return;
        }
        let d = tmp("rar");
        let p = d.join("sample.rar");
        fs::write(&p, SAMPLE_RAR).unwrap();
        let mut names: Vec<String> = list(&p, "").unwrap().iter().map(|e| e.name.to_string()).collect();
        names.sort();
        // 7-Zip doesn't say which RAR 4 items are links, so testlink may be listed as a file.
        names.retain(|n| n != "testlink");
        assert_eq!(names, ["test.txt", "testdir", "testemptydir"]);
        let ctl = Ctl::default();
        extract(&p, "", &d.join("all"), &ctl).unwrap();
        assert_eq!(fs::read(d.join("all/testdir/test.txt")).unwrap().len(), 20);
        assert!(d.join("all/testemptydir").is_dir());
        extract(&p, "testdir", &d.join("one"), &ctl).unwrap();
        assert!(d.join("one/test.txt").is_file());
        extract_path(&p.join("testdir/test.txt"), &d.join("single.txt"), &ctl).unwrap();
        assert_eq!(fs::read(d.join("single.txt")).unwrap(), fs::read(d.join("all/test.txt")).unwrap());
        // No hidden work folders are left beside it.
        assert!(fs::read_dir(&d).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with(".filescape-extract")));
        assert!(extract(&p, "", &d.join("all"), &ctl).is_err());
        fs::remove_dir_all(&d).ok();
    }
}
