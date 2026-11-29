//! What a sound file says about itself: its tags (title, artist, album…), its format (length,
//! sample rate, bit depth, channels, bit rate) and its cover picture, read with lofty (pure
//! Rust). Runs on worker threads.

use lofty::prelude::*;
use std::path::Path;

/// Tags and format, for the details, and the cover as RGBA.
#[derive(Default)]
pub struct SoundInfo {
    /// (label, value) rows: Title, Artist, Album, Year, Length, Format.
    pub facts: Vec<(&'static str, String)>,
    pub cover: Option<(u32, u32, Vec<u8>)>,
    /// Length in seconds, when the file says.
    pub secs: Option<f64>,
    /// "WAV · 48 kHz · 24-bit · mono": the format in one line, for the top of the preview.
    pub summary: String,
    /// Loops a sampler plays (WAV `smpl`), as (start, end) seconds.
    pub loops: Vec<(f64, f64)>,
    /// Cue points (WAV `cue `), in seconds.
    pub cues: Vec<f64>,
}

/// Covers are decoded no larger than this across.
const COVER_MAX: u32 = 512;

pub fn read(path: &Path) -> SoundInfo {
    let Ok(file) = lofty::read_from_path(path) else { return SoundInfo::default() };
    let mut facts = Vec::new();
    let tag = file.primary_tag().or_else(|| file.first_tag());
    if let Some(t) = tag {
        let mut add = |label: &'static str, v: Option<String>| {
            if let Some(v) = v.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
                facts.push((label, v));
            }
        };
        add("Title", t.title().map(|s| s.into_owned()));
        add("Artist", t.artist().map(|s| s.into_owned()));
        add("Album", t.album().map(|s| s.into_owned()));
        add("Year", t.date().map(|d| d.year.to_string()));
        add("Genre", t.genre().map(|s| s.into_owned()));
    }
    let p = file.properties();
    let secs = p.duration().as_secs_f64();
    if secs > 0.0 {
        facts.push(("Length", crate::media::clock(secs)));
    }
    let mut fmt = Vec::new();
    if let Some(r) = p.sample_rate() {
        fmt.push(if r % 1000 == 0 { format!("{} kHz", r / 1000) } else { format!("{:.1} kHz", r as f64 / 1000.0) });
    }
    if let Some(b) = p.bit_depth() {
        fmt.push(format!("{b}-bit"));
    }
    match p.channels() {
        Some(1) => fmt.push("mono".into()),
        Some(2) => fmt.push("stereo".into()),
        Some(n) if n > 2 => fmt.push(format!("{n} channels")),
        _ => {}
    }
    if let Some(k) = p.audio_bitrate().filter(|k| *k > 0) {
        fmt.push(format!("{k} kbps"));
    }
    if !fmt.is_empty() {
        facts.push(("Format", fmt.join(" · ")));
    }
    let ext = crate::scan::ext_of(&path.to_string_lossy()).to_ascii_uppercase();
    let summary = std::iter::once(ext).chain(fmt.iter().filter(|f| !f.ends_with("kbps")).cloned()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
    let (loops, cues) = match p.sample_rate() {
        Some(rate) if rate > 0 => wav_marks(path, rate).unwrap_or_default(),
        _ => Default::default(),
    };
    if !loops.is_empty() {
        let l = loops.iter().map(|(a, b)| format!("{}–{}", secs_text(*a), secs_text(*b))).collect::<Vec<_>>().join(", ");
        facts.push(("Loop", l));
    }
    if !cues.is_empty() {
        facts.push(("Cue points", cues.len().to_string()));
    }
    let cover = tag.and_then(|t| {
        // The front cover if it's marked, else the first picture.
        let pics = t.pictures();
        let pic = pics.iter().find(|p| p.pic_type() == lofty::picture::PictureType::CoverFront).or(pics.first())?;
        let img = image::load_from_memory(pic.data()).ok()?;
        let img = if img.width() > COVER_MAX || img.height() > COVER_MAX { img.thumbnail(COVER_MAX, COVER_MAX) } else { img };
        let rgba = img.to_rgba8();
        Some((rgba.width(), rgba.height(), rgba.into_raw()))
    });
    SoundInfo { facts, cover, secs: (secs > 0.0).then_some(secs), summary, loops, cues }
}

/// Seconds with a little precision: loop points are often a fraction of a second apart.
fn secs_text(s: f64) -> String {
    if s < 60.0 { format!("{s:.3} s") } else { crate::media::clock(s) }
}

/// A WAV file's sampler loops (`smpl`) and cue points (`cue `), in seconds. Only the chunk
/// headers are read, walking from the start; files that aren't RIFF WAVE give nothing.
pub fn wav_marks(path: &Path, rate: u32) -> std::io::Result<(Vec<(f64, f64)>, Vec<f64>)> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    let mut head = [0u8; 12];
    f.read_exact(&mut head)?;
    if &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return Ok(Default::default());
    }
    let len = f.metadata()?.len();
    let (mut loops, mut cues) = (Vec::new(), Vec::new());
    let r = rate as f64;
    let mut at = 12u64;
    // A few hundred chunks at most: a damaged file can't keep this busy.
    for _ in 0..512 {
        if at + 8 > len {
            break;
        }
        f.seek(SeekFrom::Start(at))?;
        let mut ch = [0u8; 8];
        f.read_exact(&mut ch)?;
        let size = u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]) as u64;
        let id = &ch[0..4];
        if (id == b"smpl" || id == b"cue ") && size <= 1 << 20 {
            let mut b = vec![0u8; size as usize];
            f.read_exact(&mut b)?;
            let u = |o: usize| b.get(o..o + 4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]));
            if id == b"smpl" {
                // 36 bytes of header, the loop count at 28, then 24 bytes a loop.
                let n = u(28).unwrap_or(0).min(64) as usize;
                for k in 0..n {
                    let o = 36 + k * 24;
                    if let (Some(start), Some(end)) = (u(o + 8), u(o + 12))
                        && end > start
                    {
                        loops.push((start as f64 / r, end as f64 / r));
                    }
                }
            } else {
                // The count, then 24 bytes a point; the sample offset is at 20.
                let n = u(0).unwrap_or(0).min(1024) as usize;
                for k in 0..n {
                    if let Some(off) = u(4 + k * 24 + 20) {
                        cues.push(off as f64 / r);
                    }
                }
                cues.sort_by(|a, b| a.total_cmp(b));
            }
        }
        at += 8 + size + (size & 1);
    }
    Ok((loops, cues))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_wav_loops_and_cues() {
        let rate = 1000u32;
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF\0\0\0\0WAVE");
        let mut smpl = vec![0u8; 36 + 24];
        smpl[28..32].copy_from_slice(&1u32.to_le_bytes());
        smpl[36 + 8..36 + 12].copy_from_slice(&250u32.to_le_bytes());
        smpl[36 + 12..36 + 16].copy_from_slice(&750u32.to_le_bytes());
        wav.extend_from_slice(b"smpl");
        wav.extend_from_slice(&(smpl.len() as u32).to_le_bytes());
        wav.extend_from_slice(&smpl);
        let mut cue = vec![0u8; 4 + 24 * 2];
        cue[0..4].copy_from_slice(&2u32.to_le_bytes());
        cue[4 + 20..4 + 24].copy_from_slice(&500u32.to_le_bytes());
        cue[28 + 20..28 + 24].copy_from_slice(&100u32.to_le_bytes());
        wav.extend_from_slice(b"cue ");
        wav.extend_from_slice(&(cue.len() as u32).to_le_bytes());
        wav.extend_from_slice(&cue);
        let p = std::env::temp_dir().join(format!("fs-marks-{}.wav", std::process::id()));
        std::fs::write(&p, &wav).unwrap();
        let (loops, cues) = wav_marks(&p, rate).unwrap();
        let _ = std::fs::remove_file(&p);
        assert_eq!(loops, vec![(0.25, 0.75)]);
        assert_eq!(cues, vec![0.1, 0.5]);
    }

    #[test]
    fn reads_a_wav() {
        // One second of 16-bit mono silence at 8 kHz.
        let rate = 8000u32;
        let data = vec![0u8; rate as usize * 2];
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&rate.to_le_bytes());
        wav.extend_from_slice(&(rate * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
        wav.extend_from_slice(&data);
        let p = std::env::temp_dir().join(format!("fs-sound-{}.wav", std::process::id()));
        std::fs::write(&p, &wav).unwrap();
        let info = read(&p);
        let _ = std::fs::remove_file(&p);
        let get = |k| info.facts.iter().find(|f| f.0 == k).map(|f| f.1.clone());
        assert_eq!(get("Length").as_deref(), Some("0:01"));
        assert_eq!(get("Format").as_deref(), Some("8 kHz · 16-bit · mono · 128 kbps"));
        assert!(info.cover.is_none());
        assert_eq!(info.secs, Some(1.0));
        assert!(read(Path::new("/no/such/file.mp3")).facts.is_empty());
    }
}
