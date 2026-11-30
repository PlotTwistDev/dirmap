//! Compress: make an archive from files and folders.
//!
//! Three kinds: Zip (opens anywhere), 7z (smaller; executables get the x86 or
//! ARM64 filter and already-compressed files are stored, all in a standard 7z
//! any 7-Zip opens) and Filescape Max (`fspack`, smallest, opens only here).

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use super::fspack;
use crate::transfer::Ctl;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Zip,
    SevenZ,
    Max,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Zip, Kind::SevenZ, Kind::Max];

    pub fn ext(self) -> &'static str {
        match self {
            Kind::Zip => "zip",
            Kind::SevenZ => "7z",
            Kind::Max => fspack::EXT,
        }
    }

    /// The menu item.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Zip => "Zip",
            Kind::SevenZ => "7z (Smaller)",
            Kind::Max => "Filescape Max (Smallest)",
        }
    }

    /// What it's good for, for the menu's hover text.
    pub fn about(self) -> &'static str {
        match self {
            Kind::Zip => "Opens on any computer without extra apps.",
            Kind::SevenZ => "Usually 10 to 20% smaller than zip. Opens in Filescape, 7-Zip, Keka and The Unarchiver.",
            Kind::Max => "The smallest archive, often 5 to 35% smaller than 7z, but slow: about 1 to 2 MB a second, \
                          and as slow to open again. Only Filescape opens it. Best for folders you keep but rarely open.",
        }
    }
}

struct Item {
    abs: PathBuf,
    rel: String,
    is_dir: bool,
    size: u64,
}

fn walk(abs: &Path, rel: String, out: &mut Vec<Item>, ctl: &Ctl) -> io::Result<()> {
    if !ctl.go_on() {
        return Err(stopped());
    }
    let md = fs::symlink_metadata(abs)?;
    if md.file_type().is_symlink() {
        return Ok(());
    }
    let is_dir = md.is_dir();
    out.push(Item { abs: abs.to_path_buf(), rel: rel.clone(), is_dir, size: if is_dir { 0 } else { md.len() } });
    if is_dir {
        let mut kids: Vec<_> = fs::read_dir(abs)?.flatten().map(|e| e.file_name()).collect();
        kids.sort();
        for k in kids {
            walk(&abs.join(&k), format!("{rel}/{}", k.to_string_lossy()), out, ctl)?;
        }
    }
    Ok(())
}

fn stopped() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "stopped")
}

fn items(sources: &[PathBuf], ctl: &Ctl) -> io::Result<Vec<Item>> {
    ctl.counting.store(true, Ordering::Relaxed);
    let mut out = Vec::new();
    for s in sources {
        let name = s.file_name().ok_or_else(|| io::Error::other("can't compress a drive's root"))?.to_string_lossy().to_string();
        walk(s, name, &mut out, ctl)?;
    }
    ctl.bytes_total.store(out.iter().map(|i| i.size).sum(), Ordering::Relaxed);
    ctl.counting.store(false, Ordering::Relaxed);
    Ok(out)
}

/// A reader that counts what passes through it and stops when asked.
struct Counted<'a, R> {
    inner: R,
    ctl: &'a Ctl,
}
impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.ctl.go_on() {
            return Err(stopped());
        }
        let n = self.inner.read(buf)?;
        self.ctl.bytes_done.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

/// The archive name for these sources: the item's own name, or the folder they're in.
pub fn default_name(sources: &[PathBuf], kind: Kind) -> String {
    let stem = match sources {
        [one] => one.file_name().map(|n| n.to_string_lossy().to_string()),
        many => many.first().and_then(|p| p.parent()).and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()),
    }
    .unwrap_or_else(|| "Archive".into());
    format!("{stem}.{}", kind.ext())
}

/// What compressing did: bytes in, bytes in the archive.
pub struct Made {
    pub files: usize,
    pub bytes_in: u64,
    pub bytes_out: u64,
}

/// Make `dest` from `sources`. A half-made archive is removed when this fails or is stopped.
pub fn create(sources: &[PathBuf], dest: &Path, kind: Kind, ctl: &Ctl) -> io::Result<Made> {
    let r = match kind {
        Kind::Max => fspack::pack(sources, dest, ctl).map(|s| Made { files: s.files, bytes_in: s.bytes_in, bytes_out: s.bytes_out }),
        Kind::Zip => zip(sources, dest, ctl),
        Kind::SevenZ => seven_z(sources, dest, ctl),
    };
    if r.is_err() {
        let _ = fs::remove_file(dest);
    }
    r
}

fn modified(p: &Path) -> Option<std::time::SystemTime> {
    fs::metadata(p).and_then(|m| m.modified()).ok()
}

fn zip(sources: &[PathBuf], dest: &Path, ctl: &Ctl) -> io::Result<Made> {
    use zip::write::SimpleFileOptions;
    let list = items(sources, ctl)?;
    let mut w = zip::ZipWriter::new(io::BufWriter::new(fs::File::create(dest)?));
    for it in &list {
        let mut o = SimpleFileOptions::default().large_file(it.size >= u32::MAX as u64);
        if let Some(t) = modified(&it.abs).map(chrono::DateTime::<chrono::Local>::from)
            && let Ok(dt) = {
                use chrono::{Datelike, Timelike};
                zip::DateTime::from_date_and_time(t.year().clamp(1980, 2107) as u16, t.month() as u8, t.day() as u8, t.hour() as u8, t.minute() as u8, t.second() as u8)
            }
        {
            o = o.last_modified_time(dt);
        }
        #[cfg(unix)]
        if let Ok(md) = fs::metadata(&it.abs) {
            o = o.unix_permissions(std::os::unix::fs::PermissionsExt::mode(&md.permissions()) & 0o777);
        }
        if it.is_dir {
            w.add_directory(&it.rel, o).map_err(io::Error::other)?;
            continue;
        }
        if let Ok(mut c) = ctl.current.lock() {
            *c = it.rel.rsplit('/').next().unwrap_or(&it.rel).to_string();
        }
        // Photos, video and other packed files gain nothing from deflate: store them.
        let method = if fspack::already_packed(&it.abs, it.size) { zip::CompressionMethod::Stored } else { zip::CompressionMethod::Deflated };
        w.start_file(&it.rel, o.compression_method(method)).map_err(io::Error::other)?;
        io::copy(&mut Counted { inner: fs::File::open(&it.abs)?, ctl }, &mut w)?;
    }
    let f = w.finish().map_err(io::Error::other)?;
    let bytes_out = f.get_ref().metadata()?.len();
    Ok(Made { files: list.iter().filter(|i| !i.is_dir).count(), bytes_in: list.iter().map(|i| i.size).sum(), bytes_out })
}

fn seven_z(sources: &[PathBuf], dest: &Path, ctl: &Ctl) -> io::Result<Made> {
    use sevenz_rust2::encoder_options::Lzma2Options;
    use sevenz_rust2::{ArchiveEntry, ArchiveWriter, EncoderConfiguration, EncoderMethod, SourceReader};
    let list = items(sources, ctl)?;
    let mut w = ArchiveWriter::create(dest).map_err(io::Error::other)?;
    for it in list.iter().filter(|i| i.is_dir) {
        w.push_archive_entry::<&[u8]>(ArchiveEntry::from_path(&it.abs, it.rel.clone()), None).map_err(io::Error::other)?;
    }
    // Groups that share a method: executables with their filter, packed files stored, the rest.
    let mut groups: [Vec<&Item>; 4] = Default::default();
    for it in list.iter().filter(|i| !i.is_dir) {
        let g = if fspack::already_packed(&it.abs, it.size) {
            3
        } else {
            let mut head = [0u8; 64];
            let n = fs::File::open(&it.abs).and_then(|mut f| f.read(&mut head)).unwrap_or(0);
            fspack::filter_of(&head[..n]) as usize
        };
        groups[g].push(it);
    }
    // Similar files sit together in a solid block: sort by extension, then name.
    for g in &mut groups {
        g.sort_by_cached_key(|i| {
            let p = Path::new(&i.rel);
            (p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()), p.file_name().map(|n| n.to_os_string()))
        });
    }
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 8) as u32;
    let lzma: EncoderConfiguration = Lzma2Options::from_level_mt(9, threads, 32 << 20).into();
    for (g, files) in groups.iter().enumerate() {
        if files.is_empty() {
            continue;
        }
        let methods = match g {
            1 => vec![EncoderConfiguration::new(EncoderMethod::BCJ_X86_FILTER), lzma.clone()],
            2 => vec![EncoderConfiguration::new(EncoderMethod::BCJ_ARM64_FILTER), lzma.clone()],
            3 => vec![EncoderConfiguration::new(EncoderMethod::COPY)],
            _ => vec![lzma.clone()],
        };
        w.set_content_methods(methods);
        // Solid blocks of up to 256 MB, so one damaged block doesn't take everything.
        let mut start = 0;
        while start < files.len() {
            let mut end = start;
            let mut bytes = 0u64;
            while end < files.len() && (end == start || bytes + files[end].size <= 256 << 20) {
                bytes += files[end].size;
                end += 1;
            }
            let chunk = &files[start..end];
            let entries: Vec<ArchiveEntry> = chunk.iter().map(|i| ArchiveEntry::from_path(&i.abs, i.rel.clone())).collect();
            let mut readers = Vec::with_capacity(chunk.len());
            for i in chunk {
                readers.push(SourceReader::new(Counted { inner: io::BufReader::new(fs::File::open(&i.abs)?), ctl }));
            }
            if let Some(last) = chunk.last()
                && let Ok(mut c) = ctl.current.lock()
            {
                *c = last.rel.rsplit('/').next().unwrap_or(&last.rel).to_string();
            }
            w.push_archive_entries(entries, readers).map_err(|e| match e {
                sevenz_rust2::Error::Io(e, _) => e,
                e => io::Error::other(e),
            })?;
            if !ctl.go_on() {
                return Err(stopped());
            }
            start = end;
        }
    }
    let f = w.finish()?;
    let bytes_out = f.metadata()?.len();
    Ok(Made { files: list.iter().filter(|i| !i.is_dir).count(), bytes_in: list.iter().map(|i| i.size).sum(), bytes_out })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_archives_filescape_reads_back() {
        let tmp = std::env::temp_dir().join(format!("makearchive-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let src = tmp.join("Notes");
        fs::create_dir_all(src.join("sub/empty")).unwrap();
        let text: String = (0..20_000).map(|i| format!("note {i}: {}\n", i * 13 % 17)).collect();
        fs::write(src.join("a.txt"), &text).unwrap();
        fs::write(src.join("sub/b.md"), text.to_uppercase()).unwrap();
        for kind in Kind::ALL {
            let dest = tmp.join(default_name(std::slice::from_ref(&src), kind));
            let made = create(std::slice::from_ref(&src), &dest, kind, &Ctl::default()).unwrap();
            assert_eq!(made.files, 2, "{kind:?}");
            assert!(made.bytes_out < made.bytes_in / 3, "{kind:?}: {} of {}", made.bytes_out, made.bytes_in);
            let out = tmp.join(format!("out-{}", kind.ext()));
            super::super::archive::extract(&dest, "", &out, &Ctl::default()).unwrap();
            assert_eq!(fs::read(out.join("Notes/a.txt")).unwrap(), text.as_bytes(), "{kind:?}");
            assert_eq!(fs::read_to_string(out.join("Notes/sub/b.md")).unwrap(), text.to_uppercase(), "{kind:?}");
            assert!(out.join("Notes/sub/empty").is_dir(), "{kind:?}");
        }
        let _ = fs::remove_dir_all(&tmp);
    }
}
