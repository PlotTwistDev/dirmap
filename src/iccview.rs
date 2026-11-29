//! ICC colour profiles (`.icc`, `.icm`): what a profile describes, drawn as its primaries on a
//! chromaticity diagram beside the sRGB triangle, and its tone curves.
//!
//! Read from the ICC specification (ICC.1:2010 and the v2 profiles it replaced): a 128-byte
//! header, a tag table, and tags of a few documented types (`desc`, `mluc`, `text`, `XYZ `,
//! `curv`, `para`, `sf32`). Profiles built from lookup tables (most printer and camera ones) have
//! no primaries to draw; their details are still shown. Every offset is checked against the file
//! before it's read, and nothing in the profile is applied to anything.

use resvg::tiny_skia;

/// The largest profile read. Display profiles are a few KB; printer ones can reach a few MB.
pub const MAX_FILE: u64 = 16 << 20;

/// A tone curve: how input values (0–1) map to output.
#[derive(Clone, Debug, PartialEq)]
pub enum Curve {
    /// A straight line.
    Identity,
    /// A power curve.
    Gamma(f32),
    /// A parametric curve (ICC `para`): its function type and parameters.
    Param(u16, Vec<f32>),
    /// Points spread evenly over the input range, each 0–1.
    Table(Vec<f32>),
}

impl Curve {
    /// The output for an input from 0 to 1.
    pub fn eval(&self, x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        let y = match self {
            Curve::Identity => x,
            Curve::Gamma(g) => x.powf(*g),
            Curve::Param(kind, p) => {
                let at = |i: usize| p.get(i).copied().unwrap_or(0.0);
                let (g, a, b, c, d, e, f) = (at(0), at(1), at(2), at(3), at(4), at(5), at(6));
                let pow = |v: f32| if v > 0.0 { v.powf(g) } else { 0.0 };
                match kind {
                    0 => pow(x),
                    1 => if a != 0.0 && x >= -b / a { pow(a * x + b) } else { 0.0 },
                    2 => if a != 0.0 && x >= -b / a { pow(a * x + b) + c } else { c },
                    3 => if x >= d { pow(a * x + b) } else { c * x },
                    4 => if x >= d { pow(a * x + b) + e } else { c * x + f },
                    _ => x,
                }
            }
            Curve::Table(t) => match t.len() {
                0 => x,
                1 => t[0],
                n => {
                    let pos = x * (n - 1) as f32;
                    let i = (pos.floor() as usize).min(n - 2);
                    let f = pos - i as f32;
                    t[i] * (1.0 - f) + t[i + 1] * f
                }
            },
        };
        if y.is_finite() { y.clamp(0.0, 1.0) } else { 0.0 }
    }

    /// In a word or two: "Gamma 2.2", "sRGB-like curve", "Table of 1,024 points".
    pub fn describe(&self) -> String {
        match self {
            Curve::Identity => "Linear (gamma 1.0)".into(),
            Curve::Gamma(g) => format!("Gamma {}", trim(*g, 2)),
            Curve::Param(0, p) => format!("Gamma {}", trim(p.first().copied().unwrap_or(1.0), 2)),
            Curve::Param(3, p) if (p.first().copied().unwrap_or(0.0) - 2.4).abs() < 0.01 => "sRGB curve (gamma 2.4 with a linear toe)".into(),
            Curve::Param(_, p) => format!("Parametric, gamma {}", trim(p.first().copied().unwrap_or(1.0), 2)),
            Curve::Table(t) => format!("Table of {} points", t.len()),
        }
    }
}

fn trim(v: f32, places: usize) -> String {
    let s = format!("{v:.places$}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() { "0".into() } else { s.to_string() }
}

/// What a profile says about itself.
#[derive(Debug, Default)]
pub struct Profile {
    pub description: Option<String>,
    pub copyright: Option<String>,
    /// Display, Input, Output…
    pub class: String,
    /// RGB, CMYK, Gray, Lab…
    pub space: String,
    /// The profile connection space (XYZ or Lab).
    pub pcs: String,
    pub version: String,
    pub created: Option<String>,
    pub intent: String,
    /// The red, green and blue primaries' chromaticity (x, y), for matrix-based RGB profiles.
    pub primaries: Option<[[f64; 2]; 3]>,
    pub white: Option<[f64; 2]>,
    /// Red, green and blue curves; one for grey profiles.
    pub curves: Vec<Curve>,
    /// The lookup tables it holds (A2B0, B2A0…).
    pub tables: Vec<String>,
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(i..i + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?))
}
fn s15(b: &[u8], i: usize) -> Option<f64> {
    Some(i32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?) as f64 / 65536.0)
}
fn sig(b: &[u8], i: usize) -> String {
    b.get(i..i + 4).map(|s| String::from_utf8_lossy(s).trim().to_string()).unwrap_or_default()
}

/// Whether these bytes start like an ICC profile (its `acsp` signature at byte 36).
pub fn is_profile(head: &[u8]) -> bool {
    head.get(36..40) == Some(b"acsp")
}

/// Whether a file starts like an ICC profile.
pub fn looks_like(path: &std::path::Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 40];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok() && is_profile(&head)
}

/// Read a profile from its bytes.
pub fn parse(b: &[u8]) -> Result<Profile, String> {
    if b.len() < 132 || !is_profile(b) {
        return Err("Not an ICC colour profile (no acsp signature)".into());
    }
    let mut p = Profile {
        class: match &b[12..16] {
            b"mntr" => "Display".into(),
            b"scnr" => "Input (camera or scanner)".into(),
            b"prtr" => "Output (printer)".into(),
            b"link" => "Device link".into(),
            b"spac" => "Colour space".into(),
            b"abst" => "Abstract (an effect)".into(),
            b"nmcl" => "Named colours".into(),
            _ => sig(b, 12),
        },
        space: match sig(b, 16).as_str() {
            "GRAY" => "Grey".into(),
            s => s.to_string(),
        },
        pcs: sig(b, 20),
        version: format!("{}.{}", b[8], b[9] >> 4),
        intent: match u32_at(b, 64).unwrap_or(0) {
            0 => "Perceptual",
            1 => "Relative colorimetric",
            2 => "Saturation",
            3 => "Absolute colorimetric",
            _ => "Unknown",
        }
        .into(),
        ..Default::default()
    };
    let (y, mo, d) = (u16_at(b, 24).unwrap_or(0), u16_at(b, 26).unwrap_or(0), u16_at(b, 28).unwrap_or(0));
    if (1980..2200).contains(&y) && (1..=12).contains(&mo) && (1..=31).contains(&d) {
        p.created = Some(format!("{y}-{mo:02}-{d:02}"));
    }
    let count = u32_at(b, 128).unwrap_or(0) as usize;
    if count > 1000 {
        return Err(format!("A damaged profile: it claims {count} tags"));
    }
    let mut tags = std::collections::HashMap::new();
    for i in 0..count {
        let at = 132 + i * 12;
        let (Some(off), Some(len)) = (u32_at(b, at + 4), u32_at(b, at + 8)) else { break };
        let (off, len) = (off as usize, len as usize);
        if off.checked_add(len).is_some_and(|end| end <= b.len()) && len >= 8 {
            tags.insert(sig(b, at), &b[off..off + len]);
        }
    }
    let text = |t: &[u8]| -> Option<String> {
        let s = match &t[0..4] {
            b"desc" => {
                let n = u32_at(t, 8)? as usize;
                String::from_utf8_lossy(t.get(12..12 + n.min(t.len().saturating_sub(12)))?).to_string()
            }
            b"text" => String::from_utf8_lossy(&t[8..]).to_string(),
            b"mluc" => {
                let (n, size) = (u32_at(t, 8)? as usize, u32_at(t, 12)? as usize);
                // English if there is one, otherwise the first.
                let rec = (0..n.min(64)).map(|i| 16 + i * size).find(|&r| t.get(r..r + 2) == Some(b"en")).unwrap_or(16);
                let (len, off) = (u32_at(t, rec + 4)? as usize, u32_at(t, rec + 8)? as usize);
                let units: Vec<u16> = t.get(off..off.checked_add(len)?)?.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
                String::from_utf16_lossy(&units)
            }
            _ => return None,
        };
        let s = s.trim_matches(char::from(0)).trim().to_string();
        (!s.is_empty()).then_some(s)
    };
    p.description = tags.get("desc").and_then(|t| text(t));
    p.copyright = tags.get("cprt").and_then(|t| text(t));
    let xyz = |name: &str| -> Option<[f64; 3]> {
        let t = tags.get(name)?;
        (t.get(0..4)? == b"XYZ ").then_some([s15(t, 8)?, s15(t, 12)?, s15(t, 16)?])
    };
    // Version 4 profiles store primaries adapted to D50, with the adaptation in `chad`: undo it
    // to show where they really are.
    let chad = tags.get("chad").filter(|t| t.get(0..4) == Some(b"sf32")).and_then(|t| {
        let v: Option<Vec<f64>> = (0..9).map(|i| s15(t, 8 + i * 4)).collect();
        let m: [f64; 9] = v?.try_into().ok()?;
        invert(m)
    });
    let unadapt = |v: [f64; 3]| match chad {
        Some(m) => [m[0] * v[0] + m[1] * v[1] + m[2] * v[2], m[3] * v[0] + m[4] * v[1] + m[5] * v[2], m[6] * v[0] + m[7] * v[1] + m[8] * v[2]],
        None => v,
    };
    let xy = |v: [f64; 3]| {
        let s = v[0] + v[1] + v[2];
        (s > 1e-9).then(|| [v[0] / s, v[1] / s])
    };
    if let (Some(r), Some(g), Some(bl)) = (xyz("rXYZ"), xyz("gXYZ"), xyz("bXYZ")) {
        if let (Some(r), Some(g), Some(bl)) = (xy(unadapt(r)), xy(unadapt(g)), xy(unadapt(bl))) {
            p.primaries = Some([r, g, bl]);
        }
        // The white the primaries add up to, which is the display's own white once unadapted.
        p.white = xy(unadapt([r[0] + g[0] + bl[0], r[1] + g[1] + bl[1], r[2] + g[2] + bl[2]]));
    }
    if p.white.is_none() {
        p.white = xyz("wtpt").map(unadapt).and_then(xy);
    }
    let curve = |name: &str| -> Option<Curve> {
        let t = tags.get(name)?;
        match t.get(0..4)? {
            b"curv" => {
                let n = u32_at(t, 8)? as usize;
                match n {
                    0 => Some(Curve::Identity),
                    1 => Some(Curve::Gamma(u16_at(t, 12)? as f32 / 256.0)),
                    _ => {
                        let n = n.min(65536);
                        let v: Option<Vec<f32>> = (0..n).map(|i| u16_at(t, 12 + i * 2).map(|x| x as f32 / 65535.0)).collect();
                        v.map(Curve::Table)
                    }
                }
            }
            b"para" => {
                let kind = u16_at(t, 8)?;
                let n = [1, 3, 4, 5, 7].get(kind as usize).copied()?;
                let v: Option<Vec<f32>> = (0..n).map(|i| s15(t, 12 + i * 4).map(|x| x as f32)).collect();
                Some(Curve::Param(kind, v?))
            }
            _ => None,
        }
    };
    p.curves = match curve("kTRC") {
        Some(k) => vec![k],
        None => ["rTRC", "gTRC", "bTRC"].iter().filter_map(|n| curve(n)).collect(),
    };
    for t in ["A2B0", "A2B1", "A2B2", "B2A0", "B2A1", "B2A2", "D2B0", "B2D0", "gamt", "ncl2"] {
        if tags.contains_key(t) {
            p.tables.push(t.to_string());
        }
    }
    Ok(p)
}

fn invert(m: [f64; 9]) -> Option<[f64; 9]> {
    let det = m[0] * (m[4] * m[8] - m[5] * m[7]) - m[1] * (m[3] * m[8] - m[5] * m[6]) + m[2] * (m[3] * m[7] - m[4] * m[6]);
    if det.abs() < 1e-12 {
        return None;
    }
    let i = 1.0 / det;
    Some([
        (m[4] * m[8] - m[5] * m[7]) * i,
        (m[2] * m[7] - m[1] * m[8]) * i,
        (m[1] * m[5] - m[2] * m[4]) * i,
        (m[5] * m[6] - m[3] * m[8]) * i,
        (m[0] * m[8] - m[2] * m[6]) * i,
        (m[2] * m[3] - m[0] * m[5]) * i,
        (m[3] * m[7] - m[4] * m[6]) * i,
        (m[1] * m[6] - m[0] * m[7]) * i,
        (m[0] * m[4] - m[1] * m[3]) * i,
    ])
}

/// Read a profile file.
pub fn read(path: &std::path::Path) -> Result<Profile, String> {
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > MAX_FILE {
        return Err(format!("Too large for a colour profile ({})", crate::scan::human(len)));
    }
    parse(&std::fs::read(path).map_err(|e| e.to_string())?)
}

/// The CIE 1931 spectral locus, 380–700 nm every 5 nm (x, y).
const LOCUS: [[f64; 2]; 65] = [
    [0.1741, 0.0050], [0.1740, 0.0050], [0.1738, 0.0049], [0.1736, 0.0049], [0.1733, 0.0048], [0.1730, 0.0048], [0.1726, 0.0048], [0.1721, 0.0048],
    [0.1714, 0.0051], [0.1703, 0.0058], [0.1689, 0.0069], [0.1669, 0.0086], [0.1644, 0.0109], [0.1611, 0.0138], [0.1566, 0.0177], [0.1510, 0.0227],
    [0.1440, 0.0297], [0.1355, 0.0399], [0.1241, 0.0578], [0.1096, 0.0868], [0.0913, 0.1327], [0.0687, 0.2007], [0.0454, 0.2950], [0.0235, 0.4127],
    [0.0082, 0.5384], [0.0039, 0.6548], [0.0139, 0.7502], [0.0389, 0.8120], [0.0743, 0.8338], [0.1142, 0.8262], [0.1547, 0.8059], [0.1929, 0.7816],
    [0.2296, 0.7543], [0.2658, 0.7243], [0.3016, 0.6923], [0.3373, 0.6589], [0.3731, 0.6245], [0.4087, 0.5896], [0.4441, 0.5547], [0.4788, 0.5202],
    [0.5125, 0.4866], [0.5448, 0.4544], [0.5752, 0.4242], [0.6029, 0.3965], [0.6270, 0.3725], [0.6482, 0.3514], [0.6658, 0.3340], [0.6801, 0.3197],
    [0.6915, 0.3083], [0.7006, 0.2993], [0.7079, 0.2920], [0.7140, 0.2859], [0.7190, 0.2809], [0.7230, 0.2770], [0.7260, 0.2740], [0.7283, 0.2717],
    [0.7300, 0.2700], [0.7311, 0.2689], [0.7320, 0.2680], [0.7327, 0.2673], [0.7334, 0.2666], [0.7340, 0.2660], [0.7344, 0.2656], [0.7346, 0.2654],
    [0.7347, 0.2653],
];

/// sRGB's primaries and white, drawn for comparison.
pub const SRGB: [[f64; 2]; 3] = [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06]];

fn inside(p: [f64; 2], poly: &[[f64; 2]]) -> bool {
    let mut c = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            c = !c;
        }
        j = i;
    }
    c
}

/// The colour of a chromaticity, brightened to fit sRGB, for filling the diagram.
fn xy_colour(x: f64, y: f64) -> [u8; 3] {
    let (xx, zz) = (x / y, (1.0 - x - y) / y);
    let lin = [3.2406 * xx - 1.5372 - 0.4986 * zz, -0.9689 * xx + 1.8758 + 0.0415 * zz, 0.0557 * xx - 0.2040 + 1.0570 * zz];
    let lin = lin.map(|v| v.max(0.0));
    let m = lin.iter().cloned().fold(1e-9, f64::max);
    lin.map(|v| {
        let v = v / m;
        let s = if v <= 0.0031308 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        (s * 230.0 + 10.0).round() as u8
    })
}

impl Profile {
    /// Details for the preview pane.
    pub fn facts(&self) -> Vec<(&'static str, String)> {
        let mut f = Vec::new();
        if let Some(d) = &self.description {
            f.push(("Profile", d.clone()));
        }
        f.push(("Kind", self.class.clone()));
        f.push(("Colours", if self.pcs.is_empty() { self.space.clone() } else { format!("{} (connects through {})", self.space, self.pcs) }));
        if let Some([r, g, b]) = self.primaries {
            f.push(("Primaries", format!("R {:.3}, {:.3} · G {:.3}, {:.3} · B {:.3}, {:.3}", r[0], r[1], g[0], g[1], b[0], b[1])));
            f.push(("Gamut", format!("{:.0}% of sRGB's area", area(&[r, g, b]) / area(&SRGB) * 100.0)));
        }
        if let Some(w) = self.white {
            f.push(("White point", format!("x {:.4}, y {:.4}{}", w[0], w[1], named_white(w).map(|n| format!(" ({n})")).unwrap_or_default())));
        }
        if let Some(c) = self.curves.first() {
            let same = self.curves.windows(2).all(|w| w[0] == w[1]);
            f.push(("Tone curve", if same { c.describe() } else { format!("{} (red; green and blue differ)", c.describe()) }));
        }
        if !self.tables.is_empty() {
            f.push(("Lookup tables", self.tables.join(", ")));
        }
        f.push(("Rendering intent", self.intent.clone()));
        f.push(("ICC version", self.version.clone()));
        if let Some(c) = &self.created {
            f.push(("Created", c.clone()));
        }
        if let Some(c) = &self.copyright {
            f.push(("Copyright", c.clone()));
        }
        f
    }

    /// The preview: a chromaticity diagram with the profile's primaries (white) over sRGB's
    /// (dashed), and under it the tone curves. RGBA, `w` wide.
    pub fn draw(&self, w: u32) -> (u32, u32, Vec<u8>) {
        let side = w.max(64);
        let curve_h = if self.curves.is_empty() { 0 } else { side * 5 / 9 };
        let gap = if curve_h > 0 { side / 30 } else { 0 };
        let h = side + gap + curve_h;
        let Some(mut pix) = tiny_skia::Pixmap::new(side, h) else { return (1, 1, vec![0; 4]) };
        pix.fill(tiny_skia::Color::from_rgba8(22, 26, 32, 255));
        self.draw_diagram(&mut pix, 0, side);
        if curve_h > 0 {
            self.draw_curves(&mut pix, side + gap, side, curve_h);
        }
        (side, h, pix.take())
    }

    /// Only the diagram (or, for a profile with no primaries, the curves): for thumbnails.
    pub fn thumbnail(&self, side: u32) -> (u32, u32, Vec<u8>) {
        let side = side.max(32);
        let Some(mut pix) = tiny_skia::Pixmap::new(side, side) else { return (1, 1, vec![0; 4]) };
        pix.fill(tiny_skia::Color::from_rgba8(22, 26, 32, 255));
        if self.primaries.is_none() && !self.curves.is_empty() {
            self.draw_curves(&mut pix, 0, side, side);
        } else {
            self.draw_diagram(&mut pix, 0, side);
        }
        (side, side, pix.take())
    }

    fn draw_diagram(&self, pix: &mut tiny_skia::Pixmap, top: u32, side: u32) {
        let s = side as f64;
        let m = s * 0.06;
        // x from 0 to 0.8 and y from 0 to 0.9, square.
        let scale = (s - 2.0 * m) / 0.9;
        let to = |p: [f64; 2]| -> (f32, f32) { ((m + p[0] * scale + (s - 2.0 * m - 0.8 * scale) / 2.0) as f32, (top as f64 + s - m - p[1] * scale) as f32) };
        let from = |x: f64, y: f64| -> [f64; 2] { [(x - m - (s - 2.0 * m - 0.8 * scale) / 2.0) / scale, (top as f64 + s - m - y) / scale] };
        // The horseshoe of visible colours, filled with their (brightened) colour.
        let width = pix.width() as usize;
        let data = pix.data_mut();
        for py in top as usize..(top + side) as usize {
            for px in 0..side as usize {
                let p = from(px as f64 + 0.5, py as f64 + 0.5);
                if p[1] > 0.0 && inside(p, &LOCUS) {
                    let c = xy_colour(p[0], p[1]);
                    let i = (py * width + px) * 4;
                    // Dimmed, so the triangles stand out.
                    data[i..i + 4].copy_from_slice(&[(c[0] as u16 * 7 / 10) as u8, (c[1] as u16 * 7 / 10) as u8, (c[2] as u16 * 7 / 10) as u8, 255]);
                }
            }
        }
        let ident = tiny_skia::Transform::identity();
        let paint = |r, g, b, a| {
            let mut p = tiny_skia::Paint::default();
            p.set_color_rgba8(r, g, b, a);
            p.anti_alias = true;
            p
        };
        let poly = |pts: &[[f64; 2]], close: bool| {
            let mut pb = tiny_skia::PathBuilder::new();
            for (i, p) in pts.iter().enumerate() {
                let (x, y) = to(*p);
                if i == 0 { pb.move_to(x, y) } else { pb.line_to(x, y) }
            }
            if close {
                pb.close();
            }
            pb.finish()
        };
        let line = (s / 220.0).max(1.0) as f32;
        if let Some(path) = poly(&LOCUS, true) {
            pix.stroke_path(&path, &paint(200, 205, 212, 160), &tiny_skia::Stroke { width: line, ..Default::default() }, ident, None);
        }
        if let Some(path) = poly(&SRGB, true) {
            let dash = tiny_skia::StrokeDash::new(vec![line * 4.0, line * 3.0], 0.0);
            pix.stroke_path(&path, &paint(255, 255, 255, 150), &tiny_skia::Stroke { width: line, dash, ..Default::default() }, ident, None);
        }
        if let Some(pr) = self.primaries {
            if let Some(path) = poly(&pr, true) {
                pix.stroke_path(&path, &paint(255, 255, 255, 255), &tiny_skia::Stroke { width: line * 2.0, ..Default::default() }, ident, None);
            }
        }
        if let Some(w) = self.white {
            let (x, y) = to(w);
            if let Some(c) = tiny_skia::PathBuilder::from_circle(x, y, line * 3.0) {
                pix.fill_path(&c, &paint(255, 255, 255, 255), tiny_skia::FillRule::Winding, ident, None);
                pix.stroke_path(&c, &paint(0, 0, 0, 200), &tiny_skia::Stroke { width: line, ..Default::default() }, ident, None);
            }
        }
    }

    fn draw_curves(&self, pix: &mut tiny_skia::Pixmap, top: u32, w: u32, h: u32) {
        let m = w as f32 * 0.06;
        let (l, r, t, b) = (m, w as f32 - m, top as f32 + m * 0.6, (top + h) as f32 - m * 0.6);
        let side = (r - l).min(b - t);
        let (l, t) = (l + ((r - l) - side) / 2.0, t);
        let ident = tiny_skia::Transform::identity();
        let paint = |c: [u8; 4]| {
            let mut p = tiny_skia::Paint::default();
            p.set_color_rgba8(c[0], c[1], c[2], c[3]);
            p.anti_alias = true;
            p
        };
        let line = (w as f32 / 220.0).max(1.0);
        // Frame, quarter grid and the straight line for comparison.
        let mut pb = tiny_skia::PathBuilder::new();
        for i in 0..=4 {
            let v = i as f32 / 4.0 * side;
            pb.move_to(l + v, t);
            pb.line_to(l + v, t + side);
            pb.move_to(l, t + v);
            pb.line_to(l + side, t + v);
        }
        if let Some(p) = pb.finish() {
            pix.stroke_path(&p, &paint([255, 255, 255, 28]), &tiny_skia::Stroke { width: line, ..Default::default() }, ident, None);
        }
        let mut pb = tiny_skia::PathBuilder::new();
        pb.move_to(l, t + side);
        pb.line_to(l + side, t);
        if let Some(p) = pb.finish() {
            let dash = tiny_skia::StrokeDash::new(vec![line * 4.0, line * 3.0], 0.0);
            pix.stroke_path(&p, &paint([255, 255, 255, 70]), &tiny_skia::Stroke { width: line, dash, ..Default::default() }, ident, None);
        }
        let same = self.curves.windows(2).all(|w| w[0] == w[1]);
        let colours: &[[u8; 4]] = if self.curves.len() == 1 || same { &[[235, 238, 242, 255]] } else { &[[240, 90, 90, 230], [90, 210, 110, 230], [100, 150, 250, 230]] };
        for (c, col) in self.curves.iter().zip(colours) {
            let mut pb = tiny_skia::PathBuilder::new();
            let n = 128;
            for i in 0..=n {
                let x = i as f32 / n as f32;
                let (px, py) = (l + x * side, t + side - c.eval(x) * side);
                if i == 0 { pb.move_to(px, py) } else { pb.line_to(px, py) }
            }
            if let Some(p) = pb.finish() {
                pix.stroke_path(&p, &paint(*col), &tiny_skia::Stroke { width: line * 2.0, ..Default::default() }, ident, None);
            }
        }
    }
}

/// A triangle's area in the xy plane.
fn area(t: &[[f64; 2]; 3]) -> f64 {
    ((t[1][0] - t[0][0]) * (t[2][1] - t[0][1]) - (t[2][0] - t[0][0]) * (t[1][1] - t[0][1])).abs() / 2.0
}

/// The name of a standard white close to this one.
fn named_white(w: [f64; 2]) -> Option<&'static str> {
    [([0.3127, 0.3290], "D65"), ([0.3457, 0.3585], "D50"), ([0.3140, 0.3510], "DCI"), ([0.3101, 0.3162], "C"), ([0.32168, 0.33767], "ACES")]
        .into_iter()
        .find(|(p, _)| (p[0] - w[0]).abs() < 0.0025 && (p[1] - w[1]).abs() < 0.0025)
        .map(|(_, n)| n)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn tag_xyz(v: [f64; 3]) -> Vec<u8> {
        let mut t = b"XYZ \0\0\0\0".to_vec();
        for x in v {
            t.extend(((x * 65536.0).round() as i32).to_be_bytes());
        }
        t
    }

    /// A small matrix-and-curve RGB profile, version 2, like a display's.
    pub(crate) fn srgb_like(gamma: Option<f32>) -> Vec<u8> {
        let mut desc = b"desc\0\0\0\0".to_vec();
        let name = b"Test sRGB\0";
        desc.extend((name.len() as u32).to_be_bytes());
        desc.extend(name);
        desc.resize(desc.len() + 67, 0);
        let curv = match gamma {
            Some(g) => {
                let mut c = b"curv\0\0\0\0\0\0\0\x01".to_vec();
                c.extend(((g * 256.0).round() as u16).to_be_bytes());
                c.extend([0, 0]);
                c
            }
            None => {
                // The sRGB parametric curve.
                let mut c = b"para\0\0\0\0\0\x03\0\0".to_vec();
                for v in [2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045] {
                    c.extend(((v * 65536.0f64).round() as i32).to_be_bytes());
                }
                c
            }
        };
        // sRGB's primaries adapted to D50, as real sRGB profiles store them.
        let tags: Vec<(&[u8; 4], Vec<u8>)> = vec![
            (b"desc", desc),
            (b"rXYZ", tag_xyz([0.4361, 0.2225, 0.0139])),
            (b"gXYZ", tag_xyz([0.3851, 0.7169, 0.0971])),
            (b"bXYZ", tag_xyz([0.1431, 0.0606, 0.7141])),
            (b"wtpt", tag_xyz([0.9505, 1.0, 1.0891])),
            (b"rTRC", curv.clone()),
            (b"gTRC", curv.clone()),
            (b"bTRC", curv),
        ];
        let mut out = vec![0u8; 128];
        out[8] = 2;
        out[9] = 0x10;
        out[12..16].copy_from_slice(b"mntr");
        out[16..20].copy_from_slice(b"RGB ");
        out[20..24].copy_from_slice(b"XYZ ");
        out[24..30].copy_from_slice(&[0x07, 0xd2, 0, 5, 0, 13]);
        out[36..40].copy_from_slice(b"acsp");
        out.extend((tags.len() as u32).to_be_bytes());
        let mut off = 128 + 4 + tags.len() * 12;
        let mut body = Vec::new();
        for (sig, data) in &tags {
            out.extend(*sig);
            out.extend((off as u32).to_be_bytes());
            out.extend((data.len() as u32).to_be_bytes());
            body.extend(data);
            while body.len() % 4 != 0 {
                body.push(0);
            }
            off = 128 + 4 + tags.len() * 12 + body.len();
        }
        out.extend(body);
        let len = out.len() as u32;
        out[0..4].copy_from_slice(&len.to_be_bytes());
        out
    }

    #[test]
    fn reads_a_display_profile() {
        let p = parse(&srgb_like(None)).unwrap();
        assert_eq!(p.description.as_deref(), Some("Test sRGB"));
        assert_eq!(p.class, "Display");
        assert_eq!(p.space, "RGB");
        assert_eq!(p.version, "2.1");
        assert_eq!(p.created.as_deref(), Some("2002-05-13"));
        // No chad tag (version 2): primaries as stored, near sRGB's own even through D50.
        let [r, g, b] = p.primaries.unwrap();
        assert!((r[0] - 0.648).abs() < 0.01 && (g[1] - 0.598).abs() < 0.01 && (b[0] - 0.156).abs() < 0.01, "{r:?} {g:?} {b:?}");
        assert_eq!(p.curves.len(), 3);
        assert!(p.curves[0].describe().starts_with("sRGB curve"));
        // The parametric sRGB curve: 0.5 in is about 0.214 out.
        assert!((p.curves[0].eval(0.5) - 0.214).abs() < 0.002);
        let facts = p.facts();
        assert!(facts.iter().any(|f| f.0 == "Gamut"));
        let (w, h, px) = p.draw(240);
        assert_eq!(px.len(), (w * h * 4) as usize);
        assert!(h > w, "diagram with curves under it");
    }

    #[test]
    fn gamma_curves_and_damage() {
        let p = parse(&srgb_like(Some(2.2))).unwrap();
        assert_eq!(p.curves[0], Curve::Gamma(2.19921875));
        assert_eq!(p.curves[0].describe(), "Gamma 2.2");
        // Not a profile, cut short, or claiming a silly number of tags: an error, never a panic.
        assert!(parse(b"hello").is_err());
        let mut bad = srgb_like(None);
        bad[128..132].copy_from_slice(&5000u32.to_be_bytes());
        assert!(parse(&bad).is_err());
        let good = srgb_like(None);
        for cut in [133, 160, 300, good.len() - 5] {
            let _ = parse(&good[..cut]);
        }
        // Tag offsets pointing past the end are skipped.
        let mut off = srgb_like(None);
        off[136..140].copy_from_slice(&0xffff_fff0u32.to_be_bytes());
        assert!(parse(&off).unwrap().description.is_none());
    }

    #[test]
    fn curves_evaluate() {
        assert_eq!(Curve::Identity.eval(0.3), 0.3);
        assert!((Curve::Gamma(2.0).eval(0.5) - 0.25).abs() < 1e-6);
        assert!((Curve::Table(vec![0.0, 1.0]).eval(0.25) - 0.25).abs() < 1e-6);
        assert_eq!(Curve::Table(vec![]).eval(0.7), 0.7);
        assert!(Curve::Param(4, vec![f32::NAN; 7]).eval(0.5).is_finite());
    }
}
