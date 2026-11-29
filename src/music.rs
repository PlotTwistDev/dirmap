//! Instrument, tuning and haptics files, drawn: SFZ sampler instruments as a key map, Scala
//! tunings (.scl) as a chart against equal steps, and Apple haptic patterns (.ahap) as their
//! intensity and sharpness over time. Each also gets a table and its text.
//!
//! These are text files read whole (with a size cap). SFZ `#include` lines aren't followed;
//! sample files are only checked for, never opened.

use crate::numbers::{Data, Plot, Series, Tab};
use crate::sheets::{Book, Sheet};
use std::path::Path;

const MAX_FILE: u64 = 8 << 20;
/// The most regions or events listed.
const MAX_ROWS: usize = 5000;

/// One region of a sampler instrument: the keys and velocities it plays, and its sample.
#[derive(Debug, Clone)]
pub struct KeyRegion {
    pub keys: (u8, u8),
    pub vels: (u8, u8),
    pub root: Option<u8>,
    pub sample: String,
    pub missing: bool,
}

/// Read an SFZ, Scala or AHAP file. Runs on worker threads.
pub fn read(path: &Path) -> Result<Data, String> {
    let size = std::fs::metadata(path).map_err(|e| format!("Couldn't open it: {e}"))?.len();
    if size > MAX_FILE {
        return Err(format!("Too big to preview ({}).", crate::scan::human(size)));
    }
    let b = std::fs::read(path).map_err(|e| format!("Couldn't read it: {e}"))?;
    let text = String::from_utf8_lossy(&b).into_owned();
    let name = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut d = if name.ends_with(".sfz") {
        sfz(&text, &|p| dir.join(p).exists())?
    } else if name.ends_with(".scl") {
        scala(&text)?
    } else if name.ends_with(".ahap") {
        ahap(&text)?
    } else {
        return Err("Not an instrument, tuning or haptics file.".into());
    };
    d.text = Some((text, false));
    Ok(d)
}

fn sheet(name: &str, heads: &[&str], rows: Vec<Vec<String>>, total: usize) -> Book {
    let sheet = Sheet { name: name.into(), size: (total, heads.len()), rows, heads: heads.iter().map(|h| h.to_string()).collect(), rows_known: true, bytes: None };
    Book { sheets: vec![sheet], total: 1, noun: "tables", facts: Vec::new() }
}

// ---------------------------------------------------------------------------------------------
// SFZ.

const NOTES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

/// A MIDI note's name, with middle C (60) as C4.
pub fn note_name(n: u8) -> String {
    format!("{}{}", NOTES[n as usize % 12], n as i32 / 12 - 1)
}

/// An SFZ key value: a number, or a note name such as "c#4" or "eb3" (C4 is 60).
fn key(v: &str) -> Option<u8> {
    let v = v.trim();
    if let Ok(n) = v.parse::<i32>() {
        return (0..=127).contains(&n).then_some(n as u8);
    }
    let lower = v.to_ascii_lowercase();
    let mut chars = lower.chars();
    let base = match chars.next()? {
        'c' => 0,
        'd' => 2,
        'e' => 4,
        'f' => 5,
        'g' => 7,
        'a' => 9,
        'b' => 11,
        _ => return None,
    };
    let rest: String = chars.collect();
    let (shift, octave) = if let Some(o) = rest.strip_prefix('#').or_else(|| rest.strip_prefix('♯')) {
        (1, o)
    } else if let Some(o) = rest.strip_prefix('b').or_else(|| rest.strip_prefix('♭')) {
        (-1, o)
    } else {
        (0, rest.as_str())
    };
    let octave: i32 = octave.parse().ok()?;
    let n = (octave + 1) * 12 + base + shift;
    (0..=127).contains(&n).then_some(n as u8)
}

/// Remove // and /* */ comments.
fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let line = rest.find("//");
        let block = rest.find("/*");
        match (line, block) {
            (Some(l), b) if b.is_none_or(|b| l < b) => {
                out.push_str(&rest[..l]);
                rest = rest[l..].find('\n').map_or("", |e| &rest[l + e..]);
            }
            (_, Some(b)) => {
                out.push_str(&rest[..b]);
                rest = rest[b + 2..].find("*/").map_or("", |e| &rest[b + 2 + e + 2..]);
            }
            _ => {
                out.push_str(rest);
                rest = "";
            }
        }
    }
    out
}

/// Split a run of opcodes ("lokey=c3 hikey=c4 sample=My Piano C3.wav") into pairs: a value
/// runs until the next `name=`, so sample names can hold spaces.
fn opcodes(s: &str) -> Vec<(String, String)> {
    let bytes = s.as_bytes();
    let mut starts = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if (i == 0 || bytes[i - 1].is_ascii_whitespace()) && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') {
            let mut j = i;
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_' || bytes[j] == b'$') {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'=' {
                starts.push((i, j));
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    starts
        .iter()
        .enumerate()
        .map(|(k, &(a, eq))| {
            let end = starts.get(k + 1).map_or(s.len(), |n| n.0);
            (s[a..eq].to_string(), s[eq + 1..end].trim().to_string())
        })
        .collect()
}

pub fn sfz(text: &str, exists: &dyn Fn(&str) -> bool) -> Result<Data, String> {
    let mut text = strip_comments(text);
    // #define $NAME value, applied before reading.
    let mut includes = 0;
    let mut defines: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("#define") {
            let mut it = rest.split_whitespace();
            if let (Some(k), Some(v)) = (it.next(), it.next()) {
                defines.push((k.to_string(), v.to_string()));
            }
        } else if t.starts_with("#include") {
            includes += 1;
        }
    }
    defines.sort_by_key(|(k, _)| std::cmp::Reverse(k.len()));
    for (k, v) in &defines {
        text = text.replace(k.as_str(), v);
    }
    let text: String = text.lines().filter(|l| !l.trim_start().starts_with('#')).collect::<Vec<_>>().join("\n");

    // Headers and the opcodes after each.
    let mut sections: Vec<(String, String)> = Vec::new();
    let mut rest = text.as_str();
    let mut current = String::from("global");
    while let Some(open) = rest.find('<') {
        let Some(close) = rest[open..].find('>') else { break };
        sections.push((current, rest[..open].to_string()));
        current = rest[open + 1..open + close].trim().to_ascii_lowercase();
        rest = &rest[open + close + 1..];
    }
    sections.push((current, rest.to_string()));

    type Ops = Vec<(String, String)>;
    let (mut control, mut global, mut master, mut group): (Ops, Ops, Ops, Ops) = Default::default();
    let mut regions = Vec::new();
    let mut groups = 0;
    for (header, body) in sections {
        let ops = opcodes(&body.replace(['\n', '\r'], " "));
        match header.as_str() {
            "control" => control.extend(ops),
            "global" => {
                global = ops;
                master.clear();
                group.clear();
            }
            "master" => {
                master = ops;
                group.clear();
            }
            "group" => {
                groups += 1;
                group = ops;
            }
            "region" => {
                if regions.len() >= MAX_ROWS {
                    continue;
                }
                let all: Vec<&(String, String)> = global.iter().chain(&master).chain(&group).chain(&ops).collect();
                let get = |k: &str| all.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
                let mut lo = get("lokey").and_then(key).unwrap_or(0);
                let mut hi = get("hikey").and_then(key).unwrap_or(127);
                let mut root = get("pitch_keycenter").and_then(key);
                if let Some(k) = get("key").and_then(key) {
                    // A later lokey/hikey still wins only if it comes after key=; keep it simple.
                    if !ops.iter().any(|(n, _)| n == "lokey" || n == "hikey") {
                        lo = k;
                        hi = k;
                    }
                    root = root.or(Some(k));
                }
                let vlo = get("lovel").and_then(|v| v.parse::<u8>().ok()).unwrap_or(1).min(127);
                let vhi = get("hivel").and_then(|v| v.parse::<u8>().ok()).unwrap_or(127).min(127);
                let base = control.iter().rev().find(|(n, _)| n == "default_path").map(|(_, v)| v.replace('\\', "/")).unwrap_or_default();
                let sample = get("sample").map(|s| if s.starts_with('*') { s.to_string() } else { format!("{base}{}", s.replace('\\', "/")) }).unwrap_or_default();
                // Built-in generators (*sine, *noise) aren't files.
                let missing = !sample.is_empty() && !sample.starts_with('*') && !exists(&sample);
                regions.push(KeyRegion { keys: (lo.min(hi), hi.max(lo)), vels: (vlo.min(vhi), vhi.max(vlo)), root, sample, missing });
            }
            _ => {}
        }
    }
    if regions.is_empty() {
        return Err("This SFZ file has no regions.".into());
    }
    let mut samples: Vec<&str> = regions.iter().map(|r| r.sample.as_str()).filter(|s| !s.is_empty()).collect();
    samples.sort_unstable();
    samples.dedup();
    let missing: Vec<&str> = {
        let mut m: Vec<&str> = regions.iter().filter(|r| r.missing).map(|r| r.sample.as_str()).collect();
        m.sort_unstable();
        m.dedup();
        m
    };
    let lo = regions.iter().map(|r| r.keys.0).min().unwrap_or(0);
    let hi = regions.iter().map(|r| r.keys.1).max().unwrap_or(127);
    let mut facts = vec![("Format", "SFZ instrument".to_string()), ("Regions", regions.len().to_string()), ("Samples", samples.len().to_string()), ("Keys", format!("{} to {}", note_name(lo), note_name(hi)))];
    if groups > 0 {
        facts.push(("Groups", groups.to_string()));
    }
    let layers = regions.iter().map(|r| r.vels).collect::<std::collections::BTreeSet<_>>().len();
    if layers > 1 {
        facts.push(("Velocity layers", layers.to_string()));
    }
    if !missing.is_empty() {
        facts.push(("Missing samples", format!("{} (first: {})", missing.len(), missing[0])));
    }
    if includes > 0 {
        facts.push(("Includes", format!("{includes} other files, not read")));
    }
    let rows = regions
        .iter()
        .map(|r| {
            vec![
                r.sample.rsplit('/').next().unwrap_or("").to_string(),
                if r.keys.0 == r.keys.1 { note_name(r.keys.0) } else { format!("{} to {}", note_name(r.keys.0), note_name(r.keys.1)) },
                format!("{} to {}", r.vels.0, r.vels.1),
                r.root.map(note_name).unwrap_or_default(),
                if r.sample.is_empty() || r.sample.starts_with('*') { String::new() } else if r.missing { "Missing".into() } else { "Found".into() },
            ]
        })
        .collect();
    let n = regions.len();
    let note = (!missing.is_empty()).then(|| format!("{} sample{} not found next to the file (outlined in red)", missing.len(), if missing.len() == 1 { "" } else { "s" }));
    Ok(Data { plot: Some(Plot::Keys { regions, note }), book: Some(sheet("Regions", &["Sample", "Keys", "Velocity", "Root", "File"], rows, n)), text: None, facts, note: None, first: Tab::Chart })
}

// ---------------------------------------------------------------------------------------------
// Scala tunings.

pub fn scala(text: &str) -> Result<Data, String> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.starts_with('!'));
    let description = lines.next().ok_or("This tuning file is empty.")?.to_string();
    let count: usize = lines.next().and_then(|l| l.split_whitespace().next()?.parse().ok()).ok_or("This tuning file doesn't say how many notes it has.")?;
    if count == 0 || count > 4096 {
        return Err("This tuning file's note count is damaged.".into());
    }
    let mut pitches: Vec<(f64, String)> = Vec::new();
    for l in lines.filter(|l| !l.is_empty()).take(count) {
        let tok = l.split_whitespace().next().unwrap_or("");
        let cents = if tok.contains('.') {
            tok.parse::<f64>().ok()
        } else if let Some((a, b)) = tok.split_once('/') {
            match (a.parse::<f64>(), b.parse::<f64>()) {
                (Ok(a), Ok(b)) if a > 0.0 && b > 0.0 => Some(1200.0 * (a / b).log2()),
                _ => None,
            }
        } else {
            tok.parse::<f64>().ok().filter(|v| *v > 0.0).map(|v| 1200.0 * v.log2())
        };
        let cents = cents.ok_or_else(|| format!("This tuning has a pitch Filescape can't read: {tok}"))?;
        pitches.push((cents, tok.to_string()));
    }
    if pitches.len() < count {
        return Err(format!("This tuning says it has {count} notes but lists {}.", pitches.len()));
    }
    let period = pitches.last().map_or(1200.0, |p| p.0);
    let step = period / count as f64;
    let mut rows = vec![vec!["0".into(), "0".into(), "1/1".into(), "0".into()]];
    let mut off = vec![0f32];
    for (i, (c, written)) in pitches.iter().enumerate() {
        let e = step * (i + 1) as f64;
        off.push((c - e) as f32);
        rows.push(vec![(i + 1).to_string(), crate::numbers::num((c * 100.0).round() / 100.0), written.clone(), format!("{:+.1}", c - e)]);
    }
    let steps: Vec<f64> = std::iter::once(0.0).chain(pitches.iter().map(|p| p.0)).collect::<Vec<_>>().windows(2).map(|w| w[1] - w[0]).collect();
    let (small, large) = steps.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &s| (a.min(s), b.max(s)));
    let mut facts = Vec::new();
    if !description.is_empty() {
        facts.push(("Description", description.chars().take(200).collect()));
    }
    facts.push(("Notes", format!("{count} per {}", if (period - 1200.0).abs() < 0.01 { "octave".to_string() } else { format!("period of {} cents", crate::numbers::num((period * 100.0).round() / 100.0)) })));
    facts.push(("Steps", format!("{:.1} to {:.1} cents", small, large)));
    let xs = (0..=count).map(|i| i as f64).collect();
    let plot = Plot::Lines {
        xs,
        x_name: "Degree".into(),
        series: vec![Series { name: format!("Cents off {count} equal steps"), lo: off.clone(), hi: off }],
        note: None,
    };
    let n = rows.len();
    Ok(Data { plot: Some(plot), book: Some(sheet("Degrees", &["Degree", "Cents", "As written", "Off equal steps by"], rows, n)), text: None, facts, note: None, first: Tab::Chart })
}

// ---------------------------------------------------------------------------------------------
// Apple haptic patterns.

struct Event {
    time: f64,
    kind: String,
    duration: f64,
    intensity: f64,
    sharpness: f64,
}

/// A control curve's value at `t`: straight lines between its points, holding its ends.
fn curve_at(points: &[(f64, f64)], t: f64, default: f64) -> f64 {
    if points.is_empty() || t < points[0].0 {
        return default;
    }
    for w in points.windows(2) {
        if t >= w[0].0 && t <= w[1].0 {
            let f = if w[1].0 > w[0].0 { (t - w[0].0) / (w[1].0 - w[0].0) } else { 0.0 };
            return w[0].1 + (w[1].1 - w[0].1) * f;
        }
    }
    points.last().unwrap().1
}

pub fn ahap(text: &str) -> Result<Data, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("Couldn't read the haptic pattern: {e}"))?;
    let pattern = v.get("Pattern").and_then(|p| p.as_array()).ok_or("This file has no haptic pattern.")?;
    let num = |v: Option<&serde_json::Value>| v.and_then(|x| x.as_f64()).unwrap_or(0.0);
    let mut events = Vec::new();
    let mut curves: Vec<(String, Vec<(f64, f64)>)> = Vec::new();
    for item in pattern.iter().take(100_000) {
        if let Some(e) = item.get("Event") {
            let params = e.get("EventParameters").and_then(|p| p.as_array()).cloned().unwrap_or_default();
            let param = |id: &str, def: f64| params.iter().find(|p| p.get("ParameterID").and_then(|x| x.as_str()) == Some(id)).map_or(def, |p| num(p.get("ParameterValue")));
            events.push(Event {
                time: num(e.get("Time")),
                kind: e.get("EventType").and_then(|x| x.as_str()).unwrap_or("?").to_string(),
                duration: num(e.get("EventDuration")),
                intensity: param("HapticIntensity", 1.0),
                sharpness: param("HapticSharpness", 0.5),
            });
        } else if let Some(c) = item.get("ParameterCurve") {
            let id = c.get("ParameterID").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let start = num(c.get("Time"));
            let mut pts: Vec<(f64, f64)> = c.get("ParameterCurveControlPoints").and_then(|p| p.as_array()).map(|a| a.iter().map(|p| (start + num(p.get("Time")), num(p.get("ParameterValue")))).collect()).unwrap_or_default();
            pts.sort_by(|a, b| a.0.total_cmp(&b.0));
            curves.push((id, pts));
        } else if let Some(p) = item.get("Parameter") {
            let id = p.get("ParameterID").and_then(|x| x.as_str()).unwrap_or("").to_string();
            curves.push((id, vec![(num(p.get("Time")), num(p.get("ParameterValue")))]));
        }
    }
    if events.is_empty() {
        return Err("This haptic pattern has no events.".into());
    }
    const TAP: f64 = 0.03;
    let haptic = |e: &Event| e.kind.starts_with("Haptic");
    let end = events.iter().map(|e| e.time + if e.kind == "HapticTransient" { TAP } else { e.duration }).chain(curves.iter().filter_map(|c| c.1.last().map(|p| p.0))).fold(0.0, f64::max).max(0.1);
    let control = |name: &str| -> Vec<(f64, f64)> { curves.iter().filter(|c| c.0 == name).flat_map(|c| c.1.clone()).collect() };
    let (ic, sc) = (control("HapticIntensityControl"), control("HapticSharpnessControl"));
    let n = 800;
    let xs: Vec<f64> = (0..n).map(|i| end * 1.02 * i as f64 / (n - 1) as f64).collect();
    let mut inten = Vec::with_capacity(n);
    let mut sharp = Vec::with_capacity(n);
    for &t in &xs {
        let mut best: Option<(f64, f64)> = None;
        for e in events.iter().filter(|e| haptic(e)) {
            let len = if e.kind == "HapticTransient" { TAP } else { e.duration };
            if t >= e.time && t <= e.time + len {
                let i = (e.intensity * curve_at(&ic, t, 1.0)).clamp(0.0, 1.0);
                let s = (e.sharpness + curve_at(&sc, t, 0.0)).clamp(0.0, 1.0);
                if best.is_none_or(|b| i > b.0) {
                    best = Some((i, s));
                }
            }
        }
        let (i, s) = best.map_or((0.0, f32::NAN as f64), |b| b);
        inten.push(i as f32);
        sharp.push(s as f32);
    }
    let count = |k: &str| events.iter().filter(|e| e.kind == k).count();
    let mut parts = Vec::new();
    for (k, word) in [("HapticTransient", "taps"), ("HapticContinuous", "continuous"), ("AudioCustom", "custom sounds"), ("AudioContinuous", "audio")] {
        let c = count(k);
        if c > 0 {
            parts.push(format!("{c} {word}"));
        }
    }
    let mut facts = vec![("Format", "Apple haptic pattern (AHAP)".to_string()), ("Events", parts.join(", ")), ("Length", format!("{:.2} seconds", end))];
    if !curves.is_empty() {
        facts.push(("Curves", curves.len().to_string()));
    }
    if let Some(m) = v.get("Metadata").and_then(|m| m.get("Project").or_else(|| m.get("Description"))).and_then(|x| x.as_str()) {
        facts.push(("About", m.chars().take(200).collect()));
    }
    let rows: Vec<Vec<String>> = events
        .iter()
        .take(MAX_ROWS)
        .map(|e| {
            let kind = match e.kind.as_str() {
                "HapticTransient" => "Tap",
                "HapticContinuous" => "Continuous",
                "AudioCustom" => "Custom sound",
                "AudioContinuous" => "Audio",
                k => k,
            };
            vec![format!("{:.3}", e.time), kind.to_string(), if e.duration > 0.0 { format!("{:.3}", e.duration) } else { String::new() }, format!("{:.2}", e.intensity), format!("{:.2}", e.sharpness)]
        })
        .collect();
    let total = events.len();
    let plot = Plot::Lines { xs, x_name: "Seconds".into(), series: vec![Series { name: "Intensity".into(), lo: inten.clone(), hi: inten }, Series { name: "Sharpness".into(), lo: sharp.clone(), hi: sharp }], note: None };
    Ok(Data { plot: Some(plot), book: Some(sheet("Events", &["Time (s)", "Kind", "Length (s)", "Intensity", "Sharpness"], rows, total)), text: None, facts, note: None, first: Tab::Chart })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_sfz() {
        let text = "// piano\n<control> default_path=Samples\\\n#define $VEL 64\n<global> ampeg_release=0.5\n<group> lovel=1 hivel=$VEL\n<region> sample=Soft C3.wav lokey=c3 hikey=e3 pitch_keycenter=c3\n<region> sample=Soft F3.wav key=f3 /* one key */\n<group> lovel=65\n<region> sample=Loud C3.wav lokey=48 hikey=52\n<region> sample=*sine key=100\n";
        let d = sfz(text, &|p| p == "Samples/Soft C3.wav").unwrap();
        let Some(Plot::Keys { regions, note }) = &d.plot else { panic!() };
        assert_eq!(regions.len(), 4);
        assert_eq!((regions[0].keys, regions[0].vels, regions[0].root), ((48, 52), (1, 64), Some(48)));
        assert_eq!(regions[0].sample, "Samples/Soft C3.wav");
        assert!(!regions[0].missing && regions[1].missing && !regions[3].missing);
        assert_eq!((regions[1].keys, regions[2].vels), ((53, 53), (65, 127)));
        assert!(note.as_ref().unwrap().starts_with("2 samples"));
        assert!(d.facts.iter().any(|(k, v)| *k == "Keys" && v == "C3 to E7"));
        assert_eq!(d.book.unwrap().sheets[0].rows[1][1], "F3");
        assert!(sfz("<control> default_path=x", &|_| true).is_err());
    }

    #[test]
    fn reads_scala() {
        let d = scala("! meantone.scl\n!\n1/4-comma meantone\n 3\n!\n 386.31371\n 5/4\n 2/1\n").unwrap();
        assert!(d.facts.iter().any(|(k, v)| *k == "Notes" && v == "3 per octave"));
        let b = d.book.unwrap();
        assert_eq!(b.sheets[0].rows[2][1], "386.31");
        assert_eq!(b.sheets[0].rows[3][3], "+0.0");
        assert!(scala("x\n5\n100.0\n").unwrap_err().contains("lists 1"));
        assert!(scala("x\n2\n1/0\n2/1\n").is_err());
    }

    #[test]
    fn reads_ahap() {
        let text = r#"{"Version":1,"Pattern":[
            {"Event":{"Time":0.0,"EventType":"HapticTransient","EventParameters":[{"ParameterID":"HapticIntensity","ParameterValue":0.8},{"ParameterID":"HapticSharpness","ParameterValue":0.4}]}},
            {"Event":{"Time":0.5,"EventType":"HapticContinuous","EventDuration":1.0,"EventParameters":[{"ParameterID":"HapticIntensity","ParameterValue":1.0}]}},
            {"ParameterCurve":{"ParameterID":"HapticIntensityControl","Time":0.5,"ParameterCurveControlPoints":[{"Time":0,"ParameterValue":0.2},{"Time":1.0,"ParameterValue":1.0}]}}]}"#;
        let d = ahap(text).unwrap();
        assert!(d.facts.iter().any(|(k, v)| *k == "Events" && v == "1 taps, 1 continuous"));
        let Some(Plot::Lines { xs, series, .. }) = &d.plot else { panic!() };
        // Half way through the continuous event the control curve is at 0.6.
        let i = xs.iter().position(|&x| x >= 1.0).unwrap();
        assert!((series[0].lo[i] - 0.6).abs() < 0.02, "{}", series[0].lo[i]);
        assert_eq!(series[0].lo[0], 0.8);
        assert!(ahap("{\"Pattern\":[]}").is_err());
        assert!(ahap("not json").is_err());
    }
}
