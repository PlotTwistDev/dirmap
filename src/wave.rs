//! The shape of a sound, for drawing a waveform on its tile and in the preview: how loud each
//! stretch is.
//!
//! - Uncompressed WAV (also RF64/BW64) and AIFF: read here, straight from the file. A file up
//!   to [`FULL_READ`] is read once from start to end in large blocks; a bigger one is sampled at
//!   [`FINE`] evenly spaced short windows, read in order, so a long recording on a slow external
//!   drive still takes only a moment.
//! - Everything else, through the system's own decoders on a worker thread:
//!   - macOS: AVFoundation (see `macaudio.rs`).
//!   - Windows: Media Foundation.
//!   - Linux and other systems: `ffmpeg`, when it's installed.
//!
//! The levels are kept for the last few sounds (see [`fine`]), so the preview and the map tile
//! asking for the same file at once read it only once.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

/// Samples per second the sound is read at (system decoders): plenty for a picture of it.
const RATE: u32 = 2000;
/// Only the first this many seconds are read by the system decoders (a long recording's shape
/// is still clear). Files read here are read to the end.
const MAX_SECS: f64 = 20.0 * 60.0;
/// The levels kept for a sound: this many stretches, which the 240 bars of a tile and the 320 of
/// the preview both divide evenly.
const FINE: usize = 960;
/// Files whose sound is at most this big are read whole; bigger ones are sampled.
const FULL_READ: u64 = 96 << 20;
/// Bytes read at each sampled window of a big file.
const WINDOW: u64 = 32 << 10;
/// Sounds whose levels are kept.
const KEEP: usize = 48;

/// Loudness (0..1, the loudest stretch is 1) of `buckets` equal stretches of the sound.
pub fn peaks(path: &Path, buckets: usize) -> Result<Vec<f32>, String> {
    if buckets == 0 {
        return Err("No sound".into());
    }
    let fine = fine(path)?;
    if fine.is_empty() {
        return Err("No sound".into());
    }
    Ok(fold(&fine, buckets))
}

/// Mean square level of [`FINE`] equal stretches of the sound (fewer for a very short one),
/// worked out once per file version and shared between callers.
fn fine(path: &Path) -> Result<Arc<[f32]>, String> {
    type Slot = Arc<OnceLock<Result<Arc<[f32]>, String>>>;
    static KEPT: Mutex<Vec<((PathBuf, u64, Option<SystemTime>), Slot)>> = Mutex::new(Vec::new());
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let key = (path.to_path_buf(), meta.len(), meta.modified().ok());
    let slot: Slot = {
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        match kept.iter().position(|(k, _)| *k == key) {
            Some(i) => {
                // Most recent last.
                let e = kept.remove(i);
                let s = e.1.clone();
                kept.push(e);
                s
            }
            None => {
                if kept.len() >= KEEP {
                    kept.remove(0);
                }
                let s: Slot = Default::default();
                kept.push((key, s.clone()));
                s
            }
        }
    };
    // A second caller for the same file waits here for the first one's result.
    slot.get_or_init(|| match pcm::levels(path) {
        Some(r) => r.map(Into::into),
        None => {
            let s = imp::samples(path, RATE, MAX_SECS)?;
            Ok(squares(&s).into())
        }
    })
    .clone()
}

/// Mean squares of up to [`FINE`] equal stretches of decoded levels.
fn squares(s: &[i16]) -> Vec<f32> {
    let n = s.len();
    let k = FINE.min(n);
    (0..k)
        .map(|b| {
            let (lo, hi) = (b * n / k, ((b + 1) * n / k).max(b * n / k + 1).min(n));
            let sum: f64 = s[lo..hi].iter().map(|&v| (v as f64 / 32768.0).powi(2)).sum();
            (sum / (hi - lo).max(1) as f64) as f32
        })
        .collect()
}

/// `buckets` loudness values from fine mean squares: the root of each stretch's mean, scaled so
/// the loudest is 1.
fn fold(fine: &[f32], buckets: usize) -> Vec<f32> {
    let n = fine.len();
    let mut out: Vec<f32> = (0..buckets)
        .map(|b| {
            let (lo, hi) = (b * n / buckets, ((b + 1) * n / buckets).max(b * n / buckets + 1).min(n));
            if lo >= hi {
                return 0.0;
            }
            (fine[lo..hi].iter().map(|&v| v as f64).sum::<f64>() / (hi - lo) as f64).sqrt() as f32
        })
        .collect();
    let top = out.iter().cloned().fold(0.0f32, f32::max);
    if top > 0.0 {
        out.iter_mut().for_each(|v| *v /= top);
    }
    out
}

/// A video's sound for its timeline: `buckets` loudness values (as `peaks`) and how many seconds
/// from the start they cover (all of it, unless it's longer than two hours).
pub fn timeline(path: &Path, buckets: usize) -> Result<(Vec<f32>, f64), String> {
    let s = imp::samples(path, RATE, 2.0 * 3600.0)?;
    if s.is_empty() || buckets == 0 {
        return Err("No sound".into());
    }
    Ok((to_peaks(&s, buckets), s.len() as f64 / RATE as f64))
}

/// Mean loudness of each stretch, scaled so the loudest is 1.
pub fn to_peaks(s: &[i16], buckets: usize) -> Vec<f32> {
    let n = s.len();
    let mut out: Vec<f32> = (0..buckets)
        .map(|b| {
            let (lo, hi) = (b * n / buckets, ((b + 1) * n / buckets).max(b * n / buckets + 1).min(n));
            if lo >= hi {
                return 0.0;
            }
            let sum: f64 = s[lo..hi].iter().map(|&v| (v as f64 / 32768.0).powi(2)).sum();
            (sum / (hi - lo) as f64).sqrt() as f32
        })
        .collect();
    let top = out.iter().cloned().fold(0.0f32, f32::max);
    if top > 0.0 {
        out.iter_mut().for_each(|v| *v /= top);
    }
    out
}

#[cfg(target_os = "macos")]
mod imp {
    pub use crate::macaudio::samples;
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    use std::io::Read;
    use std::path::Path;
    use std::process::{Command, Stdio};

    pub fn samples(path: &Path, rate: u32, max_secs: f64) -> Result<Vec<i16>, String> {
        let ffmpeg = std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|d| d.join("ffmpeg")).find(|p| p.is_file())).ok_or("Needs ffmpeg")?;
        let mut child = Command::new(ffmpeg)
            .args(["-nostdin", "-loglevel", "error", "-i"])
            .arg(path)
            .args(["-vn", "-ac", "1", "-ar", &rate.to_string(), "-t", &format!("{max_secs}"), "-f", "s16le", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        child.stdout.take().ok_or("no output")?.read_to_end(&mut buf).map_err(|e| e.to_string())?;
        let _ = child.wait();
        Ok(buf.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect())
    }
}

#[cfg(windows)]
mod imp {
    use std::path::Path;
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
    use windows::core::HSTRING;

    const FIRST_AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

    pub fn samples(path: &Path, rate: u32, max_secs: f64) -> Result<Vec<i16>, String> {
        let e = |x: windows::core::Error| x.message().to_string();
        // SAFETY: Media Foundation and COM calls with valid arguments; every result is checked,
        // and each buffer is read only within the length it reports, while locked.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(e)?;
            let url = HSTRING::from(path.as_os_str());
            let reader = MFCreateSourceReaderFromURL(&url, None).map_err(e)?;
            let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
            reader.SetStreamSelection(FIRST_AUDIO, true).map_err(|_| "No sound in this file".to_string())?;
            let mt = MFCreateMediaType().map_err(e)?;
            mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).map_err(e)?;
            mt.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM).map_err(e)?;
            mt.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).map_err(e)?;
            reader.SetCurrentMediaType(FIRST_AUDIO, None, &mt).map_err(e)?;
            let cur = reader.GetCurrentMediaType(FIRST_AUDIO).map_err(e)?;
            let ch = cur.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(2).max(1) as usize;
            let sr = cur.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).unwrap_or(44_100).max(1);
            // Each output sample is the loudest of this many frames.
            let step = (sr / rate).max(1) as usize;
            let cap = (rate as f64 * max_secs) as usize;
            let mut out = Vec::new();
            let (mut peak, mut k) = (0i16, 0usize);
            while out.len() < cap {
                let mut flags = 0u32;
                let mut sample: Option<IMFSample> = None;
                reader.ReadSample(FIRST_AUDIO, 0, None, Some(&mut flags), None, Some(&mut sample)).map_err(e)?;
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    break;
                }
                let Some(sample) = sample else { continue };
                let buf = sample.ConvertToContiguousBuffer().map_err(e)?;
                let (mut p, mut len) = (std::ptr::null_mut(), 0u32);
                buf.Lock(&mut p, None, Some(&mut len)).map_err(e)?;
                let data = std::slice::from_raw_parts(p as *const i16, len as usize / 2);
                for frame in data.chunks_exact(ch) {
                    let v = frame.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0).min(i16::MAX as u16) as i16;
                    peak = peak.max(v);
                    k += 1;
                    if k == step {
                        out.push(peak);
                        peak = 0;
                        k = 0;
                    }
                }
                let _ = buf.Unlock();
            }
            out.truncate(cap);
            Ok(out)
        }
    }
}

/// Uncompressed sound read straight from WAV and AIFF files.
mod pcm {
    use super::{FINE, FULL_READ, WINDOW};
    use std::fs::File;
    use std::io::{Read, Seek, SeekFrom};
    use std::path::Path;

    /// How one sample is stored.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub(super) enum Enc {
        /// Whole numbers of `bytes` bytes; 8-bit WAV is unsigned.
        Int {
            bytes: usize,
            big: bool,
            unsigned: bool,
        },
        Float {
            bytes: usize,
            big: bool,
        },
    }

    #[derive(Debug, PartialEq)]
    pub(super) struct Layout {
        pub enc: Enc,
        pub channels: usize,
        /// Where the sound starts and how many bytes of it there are.
        pub start: u64,
        pub len: u64,
    }

    impl Layout {
        fn frame(&self) -> usize {
            self.channels
                * match self.enc {
                    Enc::Int { bytes, .. } | Enc::Float { bytes, .. } => bytes,
                }
        }
    }

    /// The loudest channel's level (0..1) of each frame in `b`, squared, handed to `f`.
    fn each_square(l: &Layout, b: &[u8], f: impl FnMut(f32)) {
        // One loop per encoding, so the sample conversion isn't decided again for every sample.
        match l.enc {
            Enc::Int { bytes: 1, unsigned: true, .. } => frames(b, l.channels, 1, f, |s| (s[0] as i32 - 128) as f32 / 128.0),
            Enc::Int { bytes: 1, .. } => frames(b, l.channels, 1, f, |s| s[0] as i8 as f32 / 128.0),
            Enc::Int { bytes: 2, big: false, .. } => frames(b, l.channels, 2, f, |s| i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0),
            Enc::Int { bytes: 2, big: true, .. } => frames(b, l.channels, 2, f, |s| i16::from_be_bytes([s[0], s[1]]) as f32 / 32768.0),
            Enc::Int { bytes: 3, big: false, .. } => frames(b, l.channels, 3, f, |s| i32::from_le_bytes([0, s[0], s[1], s[2]]) as f32 / 2147483648.0),
            Enc::Int { bytes: 3, big: true, .. } => frames(b, l.channels, 3, f, |s| i32::from_be_bytes([s[0], s[1], s[2], 0]) as f32 / 2147483648.0),
            Enc::Int { big: false, .. } => frames(b, l.channels, 4, f, |s| i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f32 / 2147483648.0),
            Enc::Int { big: true, .. } => frames(b, l.channels, 4, f, |s| i32::from_be_bytes([s[0], s[1], s[2], s[3]]) as f32 / 2147483648.0),
            Enc::Float { bytes: 4, big: false } => frames(b, l.channels, 4, f, |s| f32::from_le_bytes([s[0], s[1], s[2], s[3]])),
            Enc::Float { bytes: 4, big: true } => frames(b, l.channels, 4, f, |s| f32::from_be_bytes([s[0], s[1], s[2], s[3]])),
            Enc::Float { big, .. } => frames(b, l.channels, 8, f, |s| {
                let x = [s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]];
                (if big { f64::from_be_bytes(x) } else { f64::from_le_bytes(x) }) as f32
            }),
        }
    }

    #[inline(always)]
    fn frames(b: &[u8], channels: usize, bytes: usize, mut f: impl FnMut(f32), level: impl Fn(&[u8]) -> f32) {
        for frame in b.chunks_exact(channels * bytes) {
            let mut top = 0.0f32;
            for s in frame.chunks_exact(bytes) {
                let a = level(s).abs();
                // NaN (a damaged float file) counts as silence.
                if a > top {
                    top = a;
                }
            }
            let top = top.min(1.0);
            f(top * top);
        }
    }

    /// Mean square levels of [`FINE`] equal stretches of a WAV or AIFF file's sound; `None` when
    /// it isn't one this can read (compressed, or another kind of file).
    pub fn levels(path: &Path) -> Option<Result<Vec<f32>, String>> {
        let mut f = File::open(path).ok()?;
        let size = f.metadata().ok()?.len();
        let l = layout(&mut f, size)?;
        Some(read(&mut f, &l, FULL_READ).map_err(|e| e.to_string()))
    }

    pub(super) fn read(f: &mut File, l: &Layout, full_read: u64) -> std::io::Result<Vec<f32>> {
        let fr = l.frame() as u64;
        let frames = l.len / fr;
        if frames == 0 {
            return Ok(Vec::new());
        }
        let k = (FINE as u64).min(frames);
        let mut out = vec![0f32; k as usize];
        if l.len <= full_read || frames <= k * (WINDOW / fr).max(1) * 2 {
            // Read it all, in large blocks.
            f.seek(SeekFrom::Start(l.start))?;
            let block = ((1u64 << 20) / fr).max(1) * fr;
            let mut buf = vec![0u8; block as usize];
            let (mut frame, mut b, mut sum, mut n) = (0u64, 0u64, 0f64, 0u64);
            let mut edge = frames / k;
            let mut left = frames * fr;
            while left > 0 {
                let want = left.min(block) as usize;
                let got = read_some(f, &mut buf[..want])?;
                if got < fr as usize {
                    break;
                }
                let got = got - got % fr as usize;
                left -= got as u64;
                each_square(l, &buf[..got], |v| {
                    sum += v as f64;
                    n += 1;
                    frame += 1;
                    if frame >= edge && b < k {
                        out[b as usize] = (sum / n.max(1) as f64) as f32;
                        b += 1;
                        edge = (b + 1) * frames / k;
                        (sum, n) = (0.0, 0);
                    }
                });
            }
            return Ok(out);
        }
        // Too big to read whole: a short window from the middle of each stretch, in order.
        let per = (WINDOW / fr).max(1);
        let mut buf = vec![0u8; (per * fr) as usize];
        for b in 0..k {
            let (lo, hi) = (b * frames / k, (b + 1) * frames / k);
            let at = lo + (hi - lo).saturating_sub(per) / 2;
            f.seek(SeekFrom::Start(l.start + at * fr))?;
            let got = read_some(f, &mut buf)?;
            let (mut sum, mut n) = (0f64, 0u64);
            each_square(l, &buf[..got - got % fr as usize], |v| {
                sum += v as f64;
                n += 1;
            });
            out[b as usize] = (sum / n.max(1) as f64) as f32;
        }
        Ok(out)
    }

    /// Fill as much of `buf` as the file has.
    fn read_some(f: &mut File, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut got = 0;
        while got < buf.len() {
            match f.read(&mut buf[got..]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(got)
    }

    /// Where a WAV or AIFF file's sound is and how it's stored, from its chunk headers.
    pub(super) fn layout(f: &mut (impl Read + Seek), size: u64) -> Option<Layout> {
        let mut head = [0u8; 12];
        f.seek(SeekFrom::Start(0)).ok()?;
        f.read_exact(&mut head).ok()?;
        let riff = matches!(&head[0..4], b"RIFF" | b"RF64" | b"BW64") && &head[8..12] == b"WAVE";
        let aiff = &head[0..4] == b"FORM" && matches!(&head[8..12], b"AIFF" | b"AIFC");
        if !riff && !aiff {
            return None;
        }
        let (mut enc, mut channels, mut data, mut big_data) = (None, 0usize, None, None);
        let mut at = 12u64;
        for _ in 0..512 {
            if at + 8 > size {
                break;
            }
            f.seek(SeekFrom::Start(at)).ok()?;
            let mut ch = [0u8; 8];
            f.read_exact(&mut ch).ok()?;
            let id = [ch[0], ch[1], ch[2], ch[3]];
            let sz = [ch[4], ch[5], ch[6], ch[7]];
            let csize = if riff { u32::from_le_bytes(sz) } else { u32::from_be_bytes(sz) } as u64;
            let body = at + 8;
            match (riff, &id) {
                (true, b"ds64") => {
                    if csize < 16 {
                        return None;
                    }
                    let mut b = [0u8; 16];
                    f.read_exact(&mut b).ok()?;
                    big_data = Some(u64::from_le_bytes(b[8..16].try_into().ok()?));
                }
                (true, b"fmt ") => {
                    let mut b = vec![0u8; csize.min(40) as usize];
                    if b.len() < 16 {
                        return None;
                    }
                    f.read_exact(&mut b).ok()?;
                    let u16le = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
                    let mut tag = u16le(0);
                    channels = u16le(2) as usize;
                    let align = u16le(12) as usize;
                    let bits = u16le(14) as usize;
                    if tag == 0xFFFE && b.len() >= 26 {
                        tag = u16le(24); // the sub-format GUID starts with the real tag
                    }
                    if channels == 0 || align == 0 || align % channels != 0 {
                        return None;
                    }
                    let bytes = align / channels;
                    enc = match (tag, bytes) {
                        (1, 1..=4) if bits <= bytes * 8 => Some(Enc::Int { bytes, big: false, unsigned: bytes == 1 }),
                        (3, 4 | 8) => Some(Enc::Float { bytes, big: false }),
                        _ => return None,
                    };
                }
                (true, b"data") => {
                    let len = if csize == 0xFFFF_FFFF { big_data.unwrap_or(size - body) } else { csize };
                    data = Some((body, len));
                    if enc.is_some() {
                        break;
                    }
                }
                (false, b"COMM") => {
                    let mut b = vec![0u8; csize.min(26) as usize];
                    if b.len() < 18 {
                        return None;
                    }
                    f.read_exact(&mut b).ok()?;
                    channels = u16::from_be_bytes([b[0], b[1]]) as usize;
                    let bits = u16::from_be_bytes([b[6], b[7]]) as usize;
                    let comp = if &head[8..12] == b"AIFC" && b.len() >= 22 { [b[18], b[19], b[20], b[21]] } else { *b"NONE" };
                    let bytes = bits.div_ceil(8);
                    if channels == 0 {
                        return None;
                    }
                    enc = match &comp {
                        b"NONE" | b"twos" if (1..=4).contains(&bytes) => Some(Enc::Int { bytes, big: true, unsigned: false }),
                        b"sowt" if (1..=4).contains(&bytes) => Some(Enc::Int { bytes, big: false, unsigned: false }),
                        b"fl32" | b"FL32" => Some(Enc::Float { bytes: 4, big: true }),
                        b"fl64" | b"FL64" => Some(Enc::Float { bytes: 8, big: true }),
                        _ => return None,
                    };
                }
                (false, b"SSND") => {
                    let mut b = [0u8; 8];
                    f.read_exact(&mut b).ok()?;
                    let off = u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as u64;
                    data = Some((body + 8 + off, csize.saturating_sub(8 + off)));
                    if enc.is_some() {
                        break;
                    }
                }
                _ => {}
            }
            // A chunk whose size runs past the end (a recording still being written): stop.
            at = match body.checked_add(csize + (csize & 1)) {
                Some(n) => n,
                None => break,
            };
        }
        let (start, len) = data?;
        let len = len.min(size.saturating_sub(start));
        Some(Layout { enc: enc?, channels, start, len })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peaks_follow_loudness() {
        let mut s = vec![0i16; 4000];
        for (i, v) in s.iter_mut().enumerate().skip(2000) {
            *v = if i % 2 == 0 { 16000 } else { -16000 };
        }
        let p = to_peaks(&s, 4);
        assert_eq!(p.len(), 4);
        assert!(p[0] < 0.01 && p[1] < 0.01);
        assert!((p[2] - 1.0).abs() < 1e-6 && (p[3] - 1.0).abs() < 1e-6);
    }

    /// A WAV file: `frames` frames, quiet for the first half and loud for the second.
    fn wav(tag: u16, ch: u16, bytes: u16, frames: usize, sample: impl Fn(bool) -> Vec<u8>) -> Vec<u8> {
        let mut data = Vec::new();
        for i in 0..frames {
            for _ in 0..ch {
                data.extend(sample(i >= frames / 2));
            }
        }
        let mut w = Vec::new();
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&tag.to_le_bytes());
        w.extend_from_slice(&ch.to_le_bytes());
        w.extend_from_slice(&48000u32.to_le_bytes());
        w.extend_from_slice(&(48000 * (ch * bytes) as u32).to_le_bytes());
        w.extend_from_slice(&(ch * bytes).to_le_bytes());
        w.extend_from_slice(&(bytes * 8).to_le_bytes());
        // A chunk the reader must step over.
        w.extend_from_slice(b"LIST\x03\0\0\0abc\0");
        w.extend_from_slice(b"data");
        w.extend_from_slice(&(data.len() as u32).to_le_bytes());
        w.extend_from_slice(&data);
        w
    }

    fn check(name: &str, bytes: &[u8]) {
        let p = std::env::temp_dir().join(format!("fs-wave-{}-{name}", std::process::id()));
        std::fs::write(&p, bytes).unwrap();
        let fine = pcm::levels(&p).expect("read here").unwrap();
        let mut f = std::fs::File::open(&p).unwrap();
        let l = pcm::layout(&mut f, bytes.len() as u64).unwrap();
        // The same file read in sampled windows rather than whole.
        let sampled = pcm::read(&mut f, &l, 0).unwrap();
        let _ = std::fs::remove_file(&p);
        for fine in [fine, sampled] {
            let p = fold(&fine, 4);
            assert!(p[0] < 0.3 && p[1] < 0.3, "{name}: {p:?}");
            assert!((p[2] - 1.0).abs() < 1e-3 && (p[3] - 1.0).abs() < 1e-3, "{name}: {p:?}");
        }
    }

    #[test]
    fn reads_wav_and_aiff_levels_directly() {
        let frames = 200_000;
        check("16.wav", &wav(1, 2, 2, frames, |loud| (if loud { -20000i16 } else { 3000 }).to_le_bytes().to_vec()));
        check("8.wav", &wav(1, 1, 1, frames, |loud| vec![if loud { 20 } else { 140 }]));
        check("24.wav", &wav(1, 2, 3, frames, |loud| (if loud { -4_000_000i32 } else { 500_000 }).to_le_bytes()[..3].to_vec()));
        check("f32.wav", &wav(3, 2, 4, frames, |loud| (if loud { 0.7f32 } else { -0.1 }).to_le_bytes().to_vec()));
        // Extensible: the same 16-bit sound with the tag in the sub-format.
        let mut ext = wav(1, 1, 2, frames, |loud| (if loud { 20000i16 } else { 100 }).to_le_bytes().to_vec());
        ext[20..22].copy_from_slice(&0xFFFEu16.to_le_bytes());
        ext[16..20].copy_from_slice(&40u32.to_le_bytes());
        let mut extra = vec![0u8; 24];
        extra[0..2].copy_from_slice(&22u16.to_le_bytes());
        extra[8..10].copy_from_slice(&1u16.to_le_bytes());
        ext.splice(36..36, extra);
        check("ext.wav", &ext);
        // AIFF: big-endian 16-bit mono.
        let mut data = Vec::new();
        for i in 0..frames {
            data.extend((if i >= frames / 2 { 20000i16 } else { -2000 }).to_be_bytes());
        }
        let mut a = Vec::new();
        a.extend_from_slice(b"FORM\0\0\0\0AIFFCOMM");
        a.extend_from_slice(&18u32.to_be_bytes());
        a.extend_from_slice(&1u16.to_be_bytes());
        a.extend_from_slice(&(frames as u32).to_be_bytes());
        a.extend_from_slice(&16u16.to_be_bytes());
        a.extend_from_slice(&[0x40, 0x0E, 0xBB, 0x80, 0, 0, 0, 0, 0, 0]);
        a.extend_from_slice(b"SSND");
        a.extend_from_slice(&(8 + data.len() as u32).to_be_bytes());
        a.extend_from_slice(&[0u8; 8]);
        a.extend_from_slice(&data);
        check("16.aiff", &a);
    }

    #[test]
    fn leaves_other_files_to_the_system() {
        let p = std::env::temp_dir().join(format!("fs-wave-{}-x.mp3", std::process::id()));
        std::fs::write(&p, b"ID3\x04\0\0\0\0\0\0").unwrap();
        assert!(pcm::levels(&p).is_none());
        // A compressed WAV (IMA ADPCM) too.
        let mut w = wav(0x11, 1, 2, 100, |_| vec![0, 0]);
        w[20..22].copy_from_slice(&0x11u16.to_le_bytes());
        std::fs::write(&p, &w).unwrap();
        assert!(pcm::levels(&p).is_none());
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn folds_to_any_bar_count() {
        let fine: Vec<f32> = (0..FINE).map(|i| if i < FINE / 2 { 0.0 } else { 0.25 }).collect();
        for bars in [240, 320, 7] {
            let p = fold(&fine, bars);
            assert_eq!(p.len(), bars);
            assert_eq!(p[bars - 1], 1.0);
            assert_eq!(p[0], 0.0);
        }
    }

    /// `WAVE_BENCH=file.wav cargo test --release wave::tests::bench -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench() {
        let Some(p) = std::env::var_os("WAVE_BENCH") else {
            return;
        };
        let p = std::path::PathBuf::from(p);
        let t = std::time::Instant::now();
        let s = imp::samples(&p, RATE, MAX_SECS).unwrap();
        let _ = to_peaks(&s, 320);
        println!("system decoder: {:?}", t.elapsed());
        let t = std::time::Instant::now();
        let _ = fold(&pcm::levels(&p).unwrap().unwrap(), 320);
        println!("read here: {:?}", t.elapsed());
    }
}
