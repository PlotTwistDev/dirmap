//! Optional detection of numbered file sequences (render frames, simulation caches):
//! `shot010_comp.1001.exr`, `shot010_comp.1002.exr`, … become one entry,
//! `shot010_comp.####.exr — 3 frames`. Only run when asked for.
//!
//! Rules, chosen so unrelated numbered files don't get lumped together:
//! * Only files in the same folder are grouped.
//! * The frame number is the last run of digits, right before the extension
//!   (`name.1001.exr`, `name_1001.exr`, `name1001.exr`); everything before it must be identical,
//!   so `shot010_v1.1001.exr` and `shot010_v2.1001.exr` are two sequences, and numbered names
//!   like `rock_12_diffuse.tif` aren't treated as frames.
//! * Padded numbers (with leading zeros) are grouped by digit count; unpadded ones of varying
//!   length (`a.9.png`, `a.10.png`) form one sequence.
//! * There must be at least `min_frames` frames, and the frames must be reasonably dense on
//!   their step (a camera's timestamped photos aren't a sequence).

use crate::scan::Node;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Debug, PartialEq)]
pub struct Sequence {
    /// The folder holding it, as a path of child indices from the scan root.
    pub folder: Vec<u32>,
    pub prefix: String,
    pub suffix: String,
    /// Digit count for padded sequences; None when the numbers aren't padded.
    pub padding: Option<u8>,
    pub frames: u64,
    pub first: u64,
    pub last: u64,
    /// Frame step (1 normally; 2 when rendered on twos, …).
    pub step: u64,
    pub bytes: u64,
    /// Frames missing between first and last, on the step.
    pub missing: u64,
    /// The first few runs of missing frames, inclusive.
    pub gaps: Vec<(u64, u64)>,
}

impl Sequence {
    /// `shot010_comp.####.exr`, or `a.{frame}.png` when unpadded.
    pub fn display(&self) -> String {
        format!("{}{}{}", self.prefix, self.token(), self.suffix)
    }

    /// A Custom filter pattern matching exactly this sequence's file names.
    pub fn pattern(&self) -> String {
        format!("{}{}{}", escape(&self.prefix), self.token(), escape(&self.suffix))
    }

    fn token(&self) -> String {
        match self.padding {
            Some(w) => "#".repeat(w as usize),
            None => "{frame}".into(),
        }
    }

    pub fn extension(&self) -> &str {
        self.suffix.rsplit_once('.').map_or("", |(_, e)| e)
    }

    /// Made of pictures (renders, scans, stills), so it's a run of frames: a gap is a missing
    /// frame. Numbered data files (`.npz`, `.json`, simulation caches…) still group, but as a
    /// plain numbered set.
    pub fn is_pictures(&self) -> bool {
        is_picture_ext(self.extension())
    }

    /// The frame player can show it: pictures in a format it decodes.
    pub fn playable(&self) -> bool {
        self.is_pictures() && crate::player::can_play(self.extension())
    }

    /// "frames" for pictures, "files" for a numbered set.
    pub fn unit(&self) -> &'static str {
        if self.is_pictures() { "frames" } else { "files" }
    }

    /// The note for the numbers missing between first and last: "1,233 missing" for frames,
    /// "1,233 numbers skipped" for a numbered set, where gaps are often expected.
    pub fn missing_text(&self, count: &str) -> String {
        if self.is_pictures() { format!("{count} missing") } else { format!("{count} numbers skipped") }
    }

    pub fn average(&self) -> u64 {
        self.bytes / self.frames.max(1)
    }

    /// "1001-1100", "1001-1100 (+2)" for a step of 2.
    pub fn range_text(&self) -> String {
        let step = if self.step > 1 { format!(" by {}", self.step) } else { String::new() };
        format!("{}–{}{step}", self.first, self.last)
    }

    /// "1004, 1010–1012, …" for the gaps.
    pub fn gaps_text(&self) -> String {
        let mut s: Vec<String> =
            self.gaps.iter().map(|&(a, b)| if a == b { a.to_string() } else { format!("{a}–{b}") }).collect();
        if (self.gaps.len() as u64) < self.missing && s.len() == MAX_GAPS {
            s.push("…".into());
        }
        s.join(", ")
    }
}

const MAX_GAPS: usize = 20;

/// Picture formats render, scan and photo sequences come in, playable or not.
const PICTURE_EXTS: &[&str] = &[
    "exr", "sxr", "dpx", "cin", "png", "jpg", "jpeg", "jpe", "tif", "tiff", "tx", "tga", "bmp", "gif", "webp", "hdr",
    "rgbe", "pic", "sgi", "rgb", "rgba", "bw", "iff", "jp2", "j2k", "j2c", "jpx", "psd", "heic", "heif", "avif", "jxl",
    "dng", "cr2", "cr3", "nef", "arw", "orf", "raf", "rw2", "ppm", "pgm", "pbm", "pnm", "pfm", "qoi", "ari", "r3d",
    "dcm", "fits", "fit", "ktx", "dds",
];

/// Whether an extension (without the dot, any case) is a picture format.
pub fn is_picture_ext(ext: &str) -> bool {
    PICTURE_EXTS.iter().any(|e| e.eq_ignore_ascii_case(ext))
}

/// Make a literal name part safe to use in a pattern.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, c) in s.chars().enumerate() {
        if matches!(c, '\\' | '*' | '?' | '#' | ',' | '[' | '{') || (i == 0 && c == '!') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Find the sequences under `root`, largest first. None if cancelled.
pub fn detect(root: &Node, min_frames: usize, cancel: &AtomicBool) -> Option<Vec<Sequence>> {
    let mut out = Vec::new();
    walk(root, &[], min_frames.max(2), cancel, &mut out)?;
    out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.display().cmp(&b.display())));
    Some(out)
}

fn walk(dir: &Node, path: &[u32], min: usize, cancel: &AtomicBool, out: &mut Vec<Sequence>) -> Option<()> {
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    out.extend(in_folder(dir, path, min));
    let subdirs: Vec<(u32, &Node)> =
        dir.children.iter().enumerate().filter(|(_, c)| c.is_dir).map(|(i, c)| (i as u32, c)).collect();
    let found: Vec<Vec<Sequence>> = subdirs
        .par_iter()
        .map(|&(i, c)| {
            let mut p = path.to_vec();
            p.push(i);
            let mut v = Vec::new();
            walk(c, &p, min, cancel, &mut v).map(|_| v)
        })
        .collect::<Option<_>>()?;
    out.extend(found.into_iter().flatten());
    Some(())
}

/// One numbered file: (value, digit count, has leading zero, size, index in the list).
type Frame = (u64, u8, bool, u64, usize);

fn in_folder(dir: &Node, path: &[u32], min: usize) -> Vec<Sequence> {
    let files: Vec<(&str, u64)> = dir.children.iter().filter(|c| !c.is_dir).map(|c| (&*c.name, c.size)).collect();
    in_names(&files, min)
        .into_iter()
        .map(|(mut s, _)| {
            s.folder = path.to_vec();
            s
        })
        .collect()
}

/// The sequences among one folder's files, given as (name, size): each with the indices of its
/// frames in `files`. For the file list, which groups frames without a scan.
pub fn in_names(files: &[(&str, u64)], min: usize) -> Vec<(Sequence, Vec<usize>)> {
    let min = min.max(2);
    if files.len() < min {
        return Vec::new();
    }
    let mut groups: HashMap<(&str, &str), Vec<Frame>> = HashMap::new();
    for (i, &(name, size)) in files.iter().enumerate() {
        if let Some((pre, digits, suf)) = last_number(name) {
            if digits.len() > 18 || !is_extension(suf) {
                continue;
            }
            let v: u64 = digits.parse().unwrap_or(0);
            groups.entry((pre, suf)).or_default().push((v, digits.len() as u8, digits.len() > 1 && digits.starts_with('0'), size, i));
        }
    }
    let mut out = Vec::new();
    for ((pre, suf), frames) in groups {
        if frames.len() < min {
            continue;
        }
        let same_width = frames.iter().all(|f| f.1 == frames[0].1);
        let padded = frames.iter().any(|f| f.2);
        if same_width {
            out.extend(build(pre, suf, Some(frames[0].1), &frames, min));
        } else if !padded {
            out.extend(build(pre, suf, None, &frames, min));
        } else {
            // Mixed: padded frames of different widths are different sequences.
            let mut by_width: HashMap<u8, Vec<Frame>> = HashMap::new();
            for f in frames {
                by_width.entry(f.1).or_default().push(f);
            }
            for (w, fs) in by_width {
                if fs.len() >= min {
                    out.extend(build(pre, suf, Some(w), &fs, min));
                }
            }
        }
    }
    out
}

fn build(pre: &str, suf: &str, padding: Option<u8>, frames: &[Frame], min: usize) -> Option<(Sequence, Vec<usize>)> {
    let mut values: Vec<u64> = frames.iter().map(|f| f.0).collect();
    values.sort_unstable();
    values.dedup();
    if values.len() < min {
        return None;
    }
    let step = values.windows(2).map(|w| w[1] - w[0]).fold(0, gcd).max(1);
    let (first, last) = (values[0], *values.last().unwrap());
    let expected = (last - first) / step + 1;
    // Mostly holes, or a huge step: numbered files, but not a sequence (timestamps, ids).
    if expected > values.len() as u64 * 4 || step > 100 {
        return None;
    }
    let mut gaps = Vec::new();
    for w in values.windows(2) {
        if w[1] - w[0] > step && gaps.len() < MAX_GAPS {
            gaps.push((w[0] + step, w[1] - step));
        }
    }
    let mut members: Vec<(u64, usize)> = frames.iter().map(|f| (f.0, f.4)).collect();
    members.sort_unstable();
    let seq = Sequence {
        folder: Vec::new(),
        prefix: pre.to_string(),
        suffix: suf.to_string(),
        padding,
        frames: frames.len() as u64,
        first,
        last,
        step,
        bytes: frames.iter().map(|f| f.3).sum(),
        missing: expected - values.len() as u64,
        gaps,
    };
    Some((seq, members.into_iter().map(|m| m.1).collect()))
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// ".exr", ".bgeo", ".tar" (empty too: a bare `frame0001`), but not "_diffuse.tif".
fn is_extension(s: &str) -> bool {
    s.is_empty() || s.strip_prefix('.').is_some_and(|e| !e.is_empty() && e.len() <= 10 && e.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// Split a name around its last run of ASCII digits.
fn last_number(name: &str) -> Option<(&str, &str, &str)> {
    let b = name.as_bytes();
    let end = b.iter().rposition(u8::is_ascii_digit)? + 1;
    let start = b[..end].iter().rposition(|c| !c.is_ascii_digit()).map_or(0, |i| i + 1);
    Some((&name[..start], &name[start..end], &name[end..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pattern::{Filter, Options};

    fn dir(name: &str, files: &[&str]) -> Node {
        let children = files
            .iter()
            .map(|f| Node { name: (*f).into(), size: 10, logical: 10, alloc: 10, flags: 0, files: 1, modified: 0, is_dir: false, linked: false, children: Vec::new() })
            .collect::<Vec<_>>();
        Node { name: name.into(), size: 10 * files.len() as u64, logical: 10 * files.len() as u64, alloc: 10 * files.len() as u64, flags: 0, files: files.len() as u64, modified: 0, is_dir: true, linked: false, children }
    }

    fn detect_in(files: &[&str]) -> Vec<Sequence> {
        detect(&dir("d", files), 3, &AtomicBool::new(false)).unwrap()
    }

    #[test]
    fn groups_a_render() {
        let s = detect_in(&["shot010_comp.1001.exr", "shot010_comp.1002.exr", "shot010_comp.1003.exr", "notes.txt"]);
        assert_eq!(s.len(), 1);
        let s = &s[0];
        assert_eq!(s.display(), "shot010_comp.####.exr");
        assert_eq!((s.frames, s.first, s.last, s.missing, s.bytes, s.average()), (3, 1001, 1003, 0, 30, 10));
        assert_eq!(s.extension(), "exr");
        assert_eq!(s.padding, Some(4));
        // Its pattern finds exactly its own files.
        let f = Filter::compile(&s.pattern(), Options::default()).unwrap();
        assert!(f.matches("shot010_comp.1002.exr"));
        assert!(!f.matches("shot010_comp.10002.exr"));
        assert!(!f.matches("shot011_comp.1002.exr"));
    }

    #[test]
    fn pictures_and_numbered_data() {
        let names = |ext: &str| (1..=4).map(|i| (format!("a.{i:04}.{ext}"), 1u64)).collect::<Vec<_>>();
        let kind = |ext: &str| {
            let n = names(ext);
            let r: Vec<(&str, u64)> = n.iter().map(|(a, b)| (a.as_str(), *b)).collect();
            let s = in_names(&r, 3).remove(0).0;
            (s.is_pictures(), s.playable(), s.unit())
        };
        assert_eq!(kind("exr"), (true, true, "frames"));
        assert_eq!(kind("DPX"), (true, true, "frames"));
        assert_eq!(kind("png"), (true, true, "frames"));
        // A picture format the player can't decode: frames, but no player.
        assert_eq!(kind("cin"), (true, false, "frames"));
        assert_eq!(kind("npz"), (false, false, "files"));
        assert_eq!(kind("json"), (false, false, "files"));
        assert_eq!(kind("bgeo"), (false, false, "files"));
    }

    #[test]
    fn missing_frames_and_steps() {
        let s = detect_in(&["a.0001.png", "a.0002.png", "a.0005.png", "a.0006.png", "a.0008.png"]);
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].missing, s[0].gaps.clone()), (3, vec![(3, 4), (7, 7)]));
        assert_eq!(s[0].gaps_text(), "3–4, 7");
        let s = detect_in(&["b.0010.png", "b.0012.png", "b.0014.png", "b.0018.png"]);
        assert_eq!((s[0].step, s[0].missing), (2, 1));
    }

    #[test]
    fn keeps_unrelated_files_apart() {
        // Different versions, different extensions, too few frames, timestamps.
        let s = detect_in(&[
            "sh_v1.1001.exr",
            "sh_v1.1002.exr",
            "sh_v1.1003.exr",
            "sh_v2.1001.exr",
            "sh_v2.1002.exr",
            "sh_v2.1003.exr",
            "sh_v1.1001.png",
            "sh_v1.1002.png",
            "IMG_20240101_093012.jpg",
            "IMG_20240101_101544.jpg",
            "IMG_20240101_174405.jpg",
            "rock_1_diffuse.tif",
            "rock_2_diffuse.tif",
            "rock_3_diffuse.tif",
        ]);
        let mut names: Vec<String> = s.iter().map(|s| s.display()).collect();
        names.sort();
        assert_eq!(names, ["sh_v1.####.exr", "sh_v2.####.exr"]);
        // Same names in different folders are different sequences.
        let root = Node {
            name: "r".into(),
            size: 60,
            logical: 60,
            alloc: 60,
            flags: 0,
            files: 6,
            modified: 0,
            is_dir: true,
            linked: false,
            children: vec![dir("x", &["f.1.png", "f.2.png", "f.3.png"]), dir("y", &["f.1.png", "f.2.png", "f.3.png"])],
        };
        let s = detect(&root, 3, &AtomicBool::new(false)).unwrap();
        assert_eq!(s.len(), 2);
        assert_ne!(s[0].folder, s[1].folder);
    }

    #[test]
    fn padding_widths() {
        // Unpadded numbers of varying length are one sequence.
        let s = detect_in(&["a.8.png", "a.9.png", "a.10.png", "a.11.png"]);
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].padding, s[0].display()), (None, "a.{frame}.png".to_string()));
        // Padded to different widths: separate sequences.
        let mut s = detect_in(&["r.0001.exr", "r.0002.exr", "r.0003.exr", "r.000001.exr", "r.000002.exr", "r.000003.exr"]);
        s.sort_by_key(|s| s.padding);
        assert_eq!(s.iter().map(|s| s.display()).collect::<Vec<_>>(), ["r.####.exr", "r.######.exr"]);
    }

    #[test]
    fn escapes_special_characters() {
        let s = detect_in(&["[v2] take#1_001.wav", "[v2] take#1_002.wav", "[v2] take#1_003.wav"]);
        assert_eq!(s.len(), 1);
        let f = Filter::compile(&s[0].pattern(), Options::default()).unwrap();
        assert!(f.matches("[v2] take#1_002.wav"));
        assert!(!f.matches("[v2] take#2_002.wav"));
        assert_eq!(escape("!a,b"), "\\!a\\,b");
    }
}
