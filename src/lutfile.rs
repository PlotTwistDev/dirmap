//! Colour look-up tables (LUTs), shown as a test picture before and after, with slices through
//! the cube, and exported as standard `.cube` files. Read here:
//!
//! - Apple Core Image colour cubes, `.scube` (below) and `.zcube` (the same, raw-deflated);
//! - headerless 16-bit cubes, `.3dlut` (camera makers' LUTs in macOS frameworks: N³ entries of
//!   three big-endian 16-bit values, red fastest, N 17, 33 or 65);
//! - Adobe/Resolve `.cube` (1D or 3D), Autodesk `.3dl` (blue fastest, 10 to 16-bit integers),
//!   Sony Imageworks `.spi1d` and `.spi3d`, and Cinespace `.csp`.
//!
//! A 1D LUT (a curve per channel) is shown as the cube it makes. Every reader checks counts and
//! sizes before it trusts them; nothing in a file is run.
//!
//! The format isn't documented. Worked out from the 53 that ship in CoreImage.framework (the
//! Photo effects: Noir, Chrome, Instant, Fade…): there's no header or signature, just a cube of
//! N×N×N entries, each four bytes (red, green, blue and alpha, 0–255, alpha always 255), with
//! red changing fastest, then green, then blue. Apple's are all 32 points a side (131,072
//! bytes), so a file is accepted when its size is N³×4 for some N from 2 to 128. Inputs are
//! taken as ordinary (sRGB-encoded) values, as Core Image's photo effects use them.
//!
//! Red-fastest is also the order of the `.cube` format (Adobe, DaVinci Resolve), so exporting
//! is writing each entry out as three numbers from 0 to 1.

use std::path::Path;

/// The largest file read: a 128-point cube.
const MAX_FILE: u64 = 128 * 128 * 128 * 4;
/// The largest text LUT read (a 65-point .cube is about 8 MB).
const MAX_TEXT: u64 = 48 << 20;
/// The largest cube kept, points a side.
const MAX_SIDE: usize = 129;
/// The side of the cube a 1D LUT is shown as.
const SIDE_1D: usize = 33;

/// A colour cube.
pub struct Lut {
    /// Points along each side.
    pub n: usize,
    /// RGB at each point (0–1 for most LUTs), red changing fastest, then green, then blue.
    pub data: Vec<[f32; 3]>,
    /// The input range the cube spans (`.cube` DOMAIN_MIN and DOMAIN_MAX).
    pub domain: [[f32; 3]; 2],
    /// What kind of file it came from ("Adobe .cube").
    pub format: &'static str,
    /// The values' precision as stored ("16-bit integers").
    pub depth: &'static str,
    /// The file's title, when it gives one.
    pub title: Option<String>,
    /// For a 1D LUT: entries per channel.
    pub one_d: Option<usize>,
    /// Something to know about how it's shown.
    pub note: Option<String>,
}

/// The cube's side, for a file of `len` bytes, if it's the size of one.
pub fn side_for(len: u64) -> Option<usize> {
    if len % 4 != 0 || len > MAX_FILE {
        return None;
    }
    let cells = len / 4;
    let n = (cells as f64).cbrt().round() as u64;
    (n >= 2 && n * n * n == cells).then_some(n as usize)
}

impl Lut {
    /// A cube of `n` points a side, values 0–1, red fastest.
    fn cube(n: usize, data: Vec<[f32; 3]>, format: &'static str, depth: &'static str) -> Lut {
        Lut { n, data, domain: [[0.0; 3], [1.0; 3]], format, depth, title: None, one_d: None, note: None }
    }

    /// An Apple Core Image colour cube (.scube): N³ entries of RGBA, 8 bits each.
    pub fn parse(bytes: &[u8]) -> Result<Lut, String> {
        let n = side_for(bytes.len() as u64).ok_or_else(|| format!("{} bytes isn't the size of a colour cube (N × N × N points of 4 bytes)", bytes.len()))?;
        let data = bytes.chunks_exact(4).map(|c| [c[0], c[1], c[2]].map(|v| v as f32 / 255.0)).collect();
        Ok(Lut::cube(n, data, "Apple Core Image colour cube", "8-bit"))
    }

    /// The cube a 1D LUT makes: each channel through its own curve.
    fn from_curves(curves: &[[f32; 3]], format: &'static str, depth: &'static str) -> Lut {
        let n = SIDE_1D;
        let m = curves.len();
        let at = |c: usize, x: f32| {
            let p = x * (m - 1) as f32;
            let i = (p.floor() as usize).min(m - 2);
            let f = p - i as f32;
            curves[i][c] * (1.0 - f) + curves[i + 1][c] * f
        };
        let mut data = Vec::with_capacity(n * n * n);
        for b in 0..n {
            for g in 0..n {
                for r in 0..n {
                    let s = |i: usize| i as f32 / (n - 1) as f32;
                    data.push([at(0, s(r)), at(1, s(g)), at(2, s(b))]);
                }
            }
        }
        let mut lut = Lut::cube(n, data, format, depth);
        lut.one_d = Some(m);
        lut
    }

    fn at(&self, r: usize, g: usize, b: usize) -> [f32; 3] {
        self.data[(b * self.n + g) * self.n + r]
    }

    /// A colour through the cube, blending the eight points around it.
    pub fn apply(&self, rgb: [u8; 3]) -> [u8; 3] {
        let last = (self.n - 1) as f32;
        let [lo_d, hi_d] = self.domain;
        let mut pos = [0f32; 3];
        for i in 0..3 {
            let x = rgb[i] as f32 / 255.0;
            pos[i] = ((x - lo_d[i]) / (hi_d[i] - lo_d[i]).max(1e-6)).clamp(0.0, 1.0) * last;
        }
        let lo = pos.map(|p| (p.floor() as usize).min(self.n - 2));
        let f = [pos[0] - lo[0] as f32, pos[1] - lo[1] as f32, pos[2] - lo[2] as f32];
        let mut out = [0f32; 3];
        for corner in 0..8 {
            let d = [corner & 1, (corner >> 1) & 1, (corner >> 2) & 1];
            let w: f32 = (0..3).map(|i| if d[i] == 1 { f[i] } else { 1.0 - f[i] }).product();
            if w == 0.0 {
                continue;
            }
            let c = self.at(lo[0] + d[0], lo[1] + d[1], lo[2] + d[2]);
            for i in 0..3 {
                out[i] += w * c[i];
            }
        }
        out.map(byte)
    }

    /// Every point gives a grey: the effect makes pictures black and white.
    pub fn is_mono(&self) -> bool {
        self.data.iter().all(|c| (c[0] - c[1]).abs() < 1e-4 && (c[1] - c[2]).abs() < 1e-4)
    }

    /// The cube as a `.cube` file.
    pub fn to_cube(&self, title: &str) -> String {
        let title: String = title.chars().filter(|c| *c != '"' && !c.is_control()).collect();
        let [lo, hi] = self.domain;
        let mut s = format!(
            "# Exported by Filescape from {}\nTITLE \"{title}\"\nLUT_3D_SIZE {}\nDOMAIN_MIN {} {} {}\nDOMAIN_MAX {} {} {}\n",
            a_an(self.format),
            self.n,
            lo[0], lo[1], lo[2], hi[0], hi[1], hi[2]
        );
        s.reserve(self.data.len() * 27);
        for v in &self.data {
            s.push_str(&format!("{:.6} {:.6} {:.6}\n", v[0], v[1], v[2]));
        }
        s
    }

    /// The preview: the test picture as it is (top) and through the cube (below it), and under
    /// them eight slices through the cube from no blue to full blue (red across, green down).
    /// Taller than wide, to suit the preview pane beside the file list. RGBA.
    pub fn preview(&self) -> (u32, u32, Vec<u8>) {
        const W: usize = 400;
        const PH: usize = 200;
        const GAP: usize = 6;
        const SLICES: usize = 8;
        let sw = (W - GAP * (SLICES - 1)) / SLICES;
        let h = PH * 2 + GAP * 2 + sw;
        let mut px = vec![0u8; W * h * 4];
        let mut put = |x: usize, y: usize, c: [u8; 3]| {
            let i = (y * W + x) * 4;
            px[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
        };
        for y in 0..PH {
            for x in 0..W {
                let c = test_colour(x, y, W, PH);
                put(x, y, c);
                put(x, PH + GAP + y, self.apply(c));
            }
        }
        let top = PH * 2 + GAP * 2;
        for s in 0..SLICES {
            let b = s * (self.n - 1) / (SLICES - 1);
            let left = s * (sw + GAP);
            for y in 0..sw {
                for x in 0..sw {
                    let r = x * self.n / sw;
                    let g = (sw - 1 - y) * self.n / sw;
                    put(left + x, top + y, self.at(r, g, b).map(byte));
                }
            }
        }
        (W as u32, h as u32, px)
    }

    /// The test picture through the cube alone, `w` pixels across (for thumbnails). RGBA.
    pub fn after(&self, w: usize) -> (usize, usize, Vec<u8>) {
        let w = w.max(3);
        let h = w * 2 / 3;
        let mut px = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let c = self.apply(test_colour(x, y, w, h));
                px.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
        (w, h, px)
    }

    /// What the details show.
    pub fn facts(&self, name: &str) -> Vec<(&'static str, String)> {
        let mut f = vec![("Format", self.format.to_string())];
        if let Some(t) = &self.title {
            f.push(("Title", t.clone()));
        }
        f.push(match self.one_d {
            Some(m) => ("LUT", format!("1D: {m} entries a channel, {}; shown as the cube it makes", self.depth)),
            None => ("Colour cube", format!("{0} × {0} × {0} points, {1}", self.n, self.depth)),
        });
        let [lo, hi] = self.domain;
        if lo != [0.0; 3] || hi != [1.0; 3] {
            f.push(("Input range", format!("{} to {}", lo[0], hi[0])));
        }
        let out_hi = self.data.iter().flat_map(|c| c.iter()).cloned().fold(f32::MIN, f32::max);
        if out_hi > 1.001 {
            f.push(("Output range", format!("Up to {out_hi:.2}: values above 1 show as white")));
        }
        if let Some(effect) = apple_effect(name) {
            f.push(("Effect", effect));
        }
        if let Some(n) = &self.note {
            f.push(("Note", n.clone()));
        }
        // "AppleLog2ToRec709", "CanonLog2-to-BT.709", "LogC4": made for log footage.
        let lower = name.to_ascii_lowercase();
        if lower.contains("log") && !lower.contains("catalog") {
            f.push(("For", "Log footage, by its name: the test picture isn't log, so it looks harsher here than on the footage it's made for".into()));
        }
        f.push(("Result", if self.is_mono() { "Black and white".into() } else { "Colour".into() }));
        f.push(("Preview", "A test picture as it is (top) and through the cube (middle); along the bottom, slices through the cube from no blue to full blue".into()));
        f
    }
}

/// "Noir (version 1)" for `CIPhotoEffectNoir.1.scube`: the name Apple's filters go by.
fn apple_effect(name: &str) -> Option<String> {
    let stem = name.get(..name.len().checked_sub(6)?).filter(|_| name.to_ascii_lowercase().ends_with(".scube"))?;
    let (base, ver) = match stem.rsplit_once('.') {
        Some((b, v)) if !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()) => (b, Some(v)),
        _ => (stem, None),
    };
    let short = base.strip_prefix("CIPhotoEffect").or_else(|| base.strip_prefix("CI"))?;
    if short.is_empty() {
        return None;
    }
    // "3DVividWarmBG" → "3D Vivid Warm BG"
    let mut words = String::new();
    let cs: Vec<char> = short.chars().collect();
    for (i, &c) in cs.iter().enumerate() {
        let new_word = i > 0 && c.is_ascii_uppercase() && (cs[i - 1].is_ascii_lowercase() || cs.get(i + 1).is_some_and(|n| n.is_ascii_lowercase()));
        if new_word {
            words.push(' ');
        }
        words.push(c);
    }
    Some(match ver {
        Some(v) => format!("{words} (version {v}), Apple Core Image"),
        None => format!("{words}, Apple Core Image"),
    })
}

/// The test picture: hues across, from white at the top through full colour to dark, over a grey
/// ramp and a row of everyday colours (skin tones, sky, leaves, a sunny yellow, red, paper).
fn test_colour(x: usize, y: usize, w: usize, h: usize) -> [u8; 3] {
    let (xf, yf) = (x as f32 / (w - 1) as f32, y as f32 / h as f32);
    let to8 = |c: [f32; 3]| c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    if yf < 0.6 {
        let hue = hsv(xf, 1.0, 1.0);
        let c = if yf < 0.3 {
            let t = yf / 0.3;
            hue.map(|v| 1.0 - t + t * v)
        } else {
            let t = 1.0 - (yf - 0.3) / 0.3 * 0.85;
            hue.map(|v| v * t)
        };
        to8(c)
    } else if yf < 0.78 {
        to8([xf; 3])
    } else {
        const PATCHES: [[u8; 3]; 8] = [[224, 172, 140], [198, 134, 103], [141, 85, 62], [96, 150, 214], [60, 110, 50], [230, 200, 60], [200, 40, 40], [240, 240, 235]];
        PATCHES[(x * PATCHES.len() / w).min(PATCHES.len() - 1)]
    }
}

fn hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h6 = (h.fract() * 6.0).min(5.999);
    let i = h6.floor();
    let f = h6 - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i as u32 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

fn byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn a_an(s: &str) -> String {
    let vowel = s.starts_with(['A', 'E', 'I', 'O', 'U', 'a', 'e', 'i', 'o', 'u']);
    format!("{} {s}", if vowel { "an" } else { "a" })
}

/// Read a LUT file, by its extension.
pub fn read(path: &Path) -> Result<Lut, String> {
    let len = std::fs::metadata(path).map_err(|e| format!("Couldn't read it: {e}"))?.len();
    let ext = path.extension().map(|x| x.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let limit = match ext.as_str() {
        "scube" => {
            if side_for(len).is_none() {
                return Err(format!("This isn't a colour cube Filescape can read: {len} bytes isn't the size of one (N × N × N points of 4 bytes)"));
            }
            MAX_FILE
        }
        "zcube" => 8 << 20,
        "3dlut" => (MAX_SIDE * MAX_SIDE * MAX_SIDE * 6) as u64,
        _ => MAX_TEXT,
    };
    if len > limit {
        return Err(format!("Too large for a LUT ({})", crate::scan::human(len)));
    }
    let b = std::fs::read(path).map_err(|e| format!("Couldn't read it: {e}"))?;
    parse_as(&ext, &b)
}

/// A LUT from its bytes, read as the format `ext` names.
pub fn parse_as(ext: &str, b: &[u8]) -> Result<Lut, String> {
    let text = || std::str::from_utf8(b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b)).map_err(|_| "The LUT isn't text".to_string());
    let lut = match ext {
        "scube" => Lut::parse(b),
        "zcube" => zcube(b),
        "3dlut" => raw16(b),
        "cube" => cube_text(text()?),
        "3dl" => three_dl(text()?),
        "spi3d" => spi3d(text()?),
        "spi1d" => spi1d(text()?),
        "csp" => csp(text()?),
        _ => Err("Not a LUT Filescape reads".into()),
    }?;
    if lut.data.iter().any(|c| c.iter().any(|v| !v.is_finite())) {
        return Err("The LUT has values that aren't numbers".into());
    }
    Ok(lut)
}

/// The side of a cube of `cells` entries.
fn side_of(cells: usize) -> Option<usize> {
    let n = (cells as f64).cbrt().round() as usize;
    (2..=MAX_SIDE).contains(&n).then_some(n).filter(|n| n * n * n == cells)
}

/// `.zcube`: an Apple colour cube compressed with raw deflate (no zlib header).
fn zcube(b: &[u8]) -> Result<Lut, String> {
    use std::io::Read;
    let mut out = Vec::new();
    flate2::read::DeflateDecoder::new(b).take(MAX_FILE + 1).read_to_end(&mut out).map_err(|_| "Couldn't unpack the colour cube".to_string())?;
    let mut lut = Lut::parse(&out)?;
    lut.format = "Apple Core Image colour cube (compressed)";
    Ok(lut)
}

/// `.3dlut`: N³ entries of three big-endian 16-bit values, red fastest, no header.
fn raw16(b: &[u8]) -> Result<Lut, String> {
    let n = (b.len() % 6 == 0).then(|| side_of(b.len() / 6)).flatten().ok_or_else(|| format!("{} bytes isn't the size of a 16-bit colour cube (N × N × N points of 6 bytes)", b.len()))?;
    let data = b.chunks_exact(6).map(|c| [0, 2, 4].map(|i| u16::from_be_bytes([c[i], c[i + 1]]) as f32 / 65535.0)).collect();
    Ok(Lut::cube(n, data, "16-bit colour cube (.3dlut)", "16-bit integers"))
}

fn three(line: &str) -> Option<[f32; 3]> {
    let mut w = line.split_whitespace().map(|x| x.parse::<f32>());
    let v = [w.next()?.ok()?, w.next()?.ok()?, w.next()?.ok()?];
    w.next().is_none().then_some(v)
}

/// Adobe / DaVinci Resolve `.cube`: keywords, then rows of three numbers.
fn cube_text(t: &str) -> Result<Lut, String> {
    let (mut n3, mut n1, mut title) = (0usize, 0usize, None);
    let (mut lo, mut hi) = ([0.0f32; 3], [1.0f32; 3]);
    let mut rows = Vec::new();
    for (no, line) in t.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut w = line.split_whitespace();
        let first = w.next().unwrap_or("");
        let size = |w: &mut std::str::SplitWhitespace| w.next().and_then(|x| x.parse::<usize>().ok());
        match first {
            "TITLE" => title = Some(line[5..].trim().trim_matches('"').to_string()).filter(|s| !s.is_empty()),
            "LUT_3D_SIZE" => n3 = size(&mut w).filter(|n| (2..=MAX_SIDE).contains(n)).ok_or("The cube's size isn't one Filescape can use")?,
            "LUT_1D_SIZE" => n1 = size(&mut w).filter(|n| (2..=65536).contains(n)).ok_or("The 1D LUT's size isn't one Filescape can use")?,
            "DOMAIN_MIN" => lo = three(&line[first.len()..]).ok_or(format!("Line {} isn't three numbers", no + 1))?,
            "DOMAIN_MAX" => hi = three(&line[first.len()..]).ok_or(format!("Line {} isn't three numbers", no + 1))?,
            "LUT_1D_INPUT_RANGE" | "LUT_3D_INPUT_RANGE" => {
                let v: Vec<f32> = w.filter_map(|x| x.parse().ok()).collect();
                if let [a, b] = v[..] {
                    (lo, hi) = ([a; 3], [b; 3]);
                }
            }
            _ if first.parse::<f32>().is_ok() => {
                rows.push(three(line).ok_or(format!("Line {} isn't three numbers", no + 1))?);
                if rows.len() > MAX_SIDE * MAX_SIDE * MAX_SIDE + 65536 {
                    return Err("Too many entries for a LUT".into());
                }
            }
            _ => {}
        }
    }
    let mut lut = if n3 > 0 {
        // A Resolve file can hold a 1D shaper before its cube: the cube is the last N³ rows.
        let want = n3 * n3 * n3;
        if rows.len() < want {
            return Err(format!("This isn't a complete .cube LUT ({} of {want} entries)", rows.len()));
        }
        let shaper = rows.len() > want;
        let mut lut = Lut::cube(n3, rows.split_off(rows.len() - want), "Adobe .cube", "decimal numbers");
        if shaper {
            lut.note = Some("Its 1D shaper isn't applied in the preview".into());
        }
        lut
    } else if n1 > 0 {
        if rows.len() != n1 {
            return Err(format!("This isn't a complete .cube LUT ({} of {n1} entries)", rows.len()));
        }
        Lut::from_curves(&rows, "Adobe .cube", "decimal numbers")
    } else {
        return Err("Not a .cube LUT (no LUT_3D_SIZE or LUT_1D_SIZE)".into());
    };
    lut.domain = [lo, hi];
    lut.title = title;
    Ok(lut)
}

/// Autodesk `.3dl` (Lustre, Flame, Nuke): a line of input steps (its count is the cube's side),
/// then N³ rows of integers with blue changing fastest.
fn three_dl(t: &str) -> Result<Lut, String> {
    let mut mesh: Option<usize> = None;
    let mut out_bits: Option<u32> = None;
    let mut rows: Vec<[f32; 3]> = Vec::new();
    for line in t.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        if words[0].eq_ignore_ascii_case("mesh") {
            // "Mesh 5 12": 2⁵ + 1 points, 12-bit output.
            if let (Some(a), Some(b)) = (words.get(1).and_then(|x| x.parse::<u32>().ok()), words.get(2).and_then(|x| x.parse::<u32>().ok())) {
                mesh = (a <= 7).then(|| (1usize << a) + 1);
                out_bits = (b <= 16).then_some(b);
            }
            continue;
        }
        if words[0].parse::<f32>().is_err() {
            continue;
        }
        if mesh.is_none() && words.len() > 3 {
            mesh = Some(words.len());
            continue;
        }
        if mesh.is_none() && rows.is_empty() && words.len() != 3 {
            continue;
        }
        rows.push(three(line).ok_or("A row of the LUT isn't three numbers")?);
        if rows.len() > MAX_SIDE * MAX_SIDE * MAX_SIDE {
            return Err("Too many entries for a LUT".into());
        }
    }
    let n = side_of(rows.len()).ok_or_else(|| format!("{} rows isn't a whole cube", rows.len()))?;
    if mesh.is_some_and(|m| m != n) {
        return Err("The LUT's rows don't match its input steps".into());
    }
    let top = rows.iter().flat_map(|r| r.iter()).cloned().fold(0.0f32, f32::max);
    let (scale, depth) = match out_bits {
        Some(b) => ((1u32 << b) as f32 - 1.0, bits_name(b)),
        None if top <= 1.0 => (1.0, "decimal numbers"),
        None if top <= 1023.0 => (1023.0, "10-bit integers"),
        None if top <= 4095.0 => (4095.0, "12-bit integers"),
        None => (65535.0, "16-bit integers"),
    };
    // Blue fastest: reorder to red fastest.
    let mut data = vec![[0f32; 3]; n * n * n];
    for (i, row) in rows.iter().enumerate() {
        let (r, g, b) = (i / (n * n), (i / n) % n, i % n);
        data[(b * n + g) * n + r] = row.map(|v| v / scale);
    }
    Ok(Lut::cube(n, data, "Autodesk .3dl", depth))
}

fn bits_name(b: u32) -> &'static str {
    match b {
        8 => "8-bit integers",
        10 => "10-bit integers",
        12 => "12-bit integers",
        14 => "14-bit integers",
        16 => "16-bit integers",
        _ => "integers",
    }
}

/// Sony Imageworks `.spi3d`: "SPILUT 1.0", "3 3", the sizes, then rows of "r g b  R G B" with
/// the indices given.
fn spi3d(t: &str) -> Result<Lut, String> {
    let mut lines = t.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
    if !lines.next().is_some_and(|l| l.starts_with("SPILUT")) {
        return Err("Not an .spi3d LUT".into());
    }
    lines.next();
    let sizes: Vec<usize> = lines.next().ok_or("No cube size")?.split_whitespace().filter_map(|x| x.parse().ok()).collect();
    let n = match sizes[..] {
        [a, b, c] if a == b && b == c && (2..=MAX_SIDE).contains(&a) => a,
        _ => return Err("The cube's size isn't one Filescape can use".into()),
    };
    let mut data = vec![[0f32; 3]; n * n * n];
    let mut seen = 0usize;
    for l in lines {
        let v: Vec<&str> = l.split_whitespace().collect();
        if v.len() != 6 {
            return Err("A row of the LUT isn't six numbers".into());
        }
        let idx: Vec<usize> = v[..3].iter().filter_map(|x| x.parse().ok()).collect();
        let val = three(&v[3..].join(" ")).ok_or("A row of the LUT isn't six numbers")?;
        match idx[..] {
            [r, g, b] if r < n && g < n && b < n => data[(b * n + g) * n + r] = val,
            _ => return Err("A row's position is outside the cube".into()),
        }
        seen += 1;
    }
    if seen != n * n * n {
        return Err(format!("This isn't a complete .spi3d LUT ({seen} of {} entries)", n * n * n));
    }
    Ok(Lut::cube(n, data, "Sony Imageworks .spi3d", "decimal numbers"))
}

/// Sony Imageworks `.spi1d`: Version, From, Length, Components, then the values in braces.
fn spi1d(t: &str) -> Result<Lut, String> {
    let (mut from, mut len, mut comps) = ([0.0f32, 1.0], 0usize, 1usize);
    let mut values = Vec::new();
    let mut inside = false;
    for l in t.lines().map(str::trim) {
        if inside {
            if l.starts_with('}') {
                break;
            }
            let v: Vec<f32> = l.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            if !v.is_empty() {
                values.push(v);
            }
            if values.len() > 65536 {
                return Err("Too many entries for a LUT".into());
            }
            continue;
        }
        let mut w = l.split_whitespace();
        match w.next() {
            Some("From") => {
                let v: Vec<f32> = w.filter_map(|x| x.parse().ok()).collect();
                if let [a, b] = v[..] {
                    from = [a, b];
                }
            }
            Some("Length") => len = w.next().and_then(|x| x.parse().ok()).unwrap_or(0),
            Some("Components") => comps = w.next().and_then(|x| x.parse().ok()).unwrap_or(1),
            Some(x) if x.starts_with('{') => inside = true,
            _ => {}
        }
    }
    if len < 2 || values.len() != len || !(1..=3).contains(&comps) {
        return Err("This isn't a complete .spi1d LUT".into());
    }
    let curves: Vec<[f32; 3]> = values.iter().map(|v| if comps == 1 || v.len() < 3 { [v[0]; 3] } else { [v[0], v[1], v[2]] }).collect();
    let mut lut = Lut::from_curves(&curves, "Sony Imageworks .spi1d", "decimal numbers");
    lut.domain = [[from[0]; 3], [from[1]; 3]];
    Ok(lut)
}

/// Cinespace `.csp`: "CSPLUTV100", 1D or 3D, optional metadata, a pre-LUT per channel, then the
/// LUT (3D: its sizes and N³ rows, red fastest).
fn csp(t: &str) -> Result<Lut, String> {
    let mut lines = t.lines().map(str::trim).filter(|l| !l.is_empty());
    if lines.next() != Some("CSPLUTV100") {
        return Err("Not a Cinespace LUT".into());
    }
    let three_d = match lines.next() {
        Some("3D") => true,
        Some("1D") => false,
        _ => return Err("Not a Cinespace LUT".into()),
    };
    let mut rest: Vec<&str> = lines.collect();
    if rest.first() == Some(&"BEGIN METADATA") {
        let end = rest.iter().position(|l| *l == "END METADATA").ok_or("The LUT's metadata doesn't end")?;
        rest.drain(..=end);
    }
    let mut it = rest.into_iter();
    // The pre-LUT: for each channel, a count, then that many inputs and outputs.
    let mut identity = true;
    for _ in 0..3 {
        let count: usize = it.next().and_then(|l| l.parse().ok()).ok_or("The LUT's pre-LUT is incomplete")?;
        let ins: Vec<f32> = it.next().ok_or("The LUT's pre-LUT is incomplete")?.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        let outs: Vec<f32> = it.next().ok_or("The LUT's pre-LUT is incomplete")?.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        if ins.len() != count || outs.len() != count {
            return Err("The LUT's pre-LUT is incomplete".into());
        }
        let span = |v: &[f32]| (v.first().copied().unwrap_or(0.0), v.last().copied().unwrap_or(1.0));
        let (a, b) = span(&ins);
        let straight = ins.iter().zip(&outs).all(|(i, o)| ((i - a) / (b - a).max(1e-6) - o).abs() < 1e-3);
        identity &= straight;
    }
    let mut lut = if three_d {
        let sizes: Vec<usize> = it.next().ok_or("No cube size")?.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        let n = match sizes[..] {
            [a, b, c] if a == b && b == c && (2..=MAX_SIDE).contains(&a) => a,
            _ => return Err("The cube's size isn't one Filescape can use".into()),
        };
        let data: Vec<[f32; 3]> = it.take(n * n * n).map(three).collect::<Option<_>>().ok_or("A row of the LUT isn't three numbers")?;
        if data.len() != n * n * n {
            return Err(format!("This isn't a complete Cinespace LUT ({} of {} entries)", data.len(), n * n * n));
        }
        Lut::cube(n, data, "Cinespace .csp", "decimal numbers")
    } else {
        let m: usize = it.next().and_then(|l| l.parse().ok()).filter(|m| (2..=65536).contains(m)).ok_or("The 1D LUT's size isn't one Filescape can use")?;
        let curves: Vec<[f32; 3]> = it.take(m).map(three).collect::<Option<_>>().ok_or("A row of the LUT isn't three numbers")?;
        if curves.len() != m {
            return Err("This isn't a complete Cinespace LUT".into());
        }
        Lut::from_curves(&curves, "Cinespace .csp", "decimal numbers")
    };
    if !identity {
        lut.note = Some("Its pre-LUT (input curve) isn't applied in the preview".into());
    }
    Ok(lut)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cube that leaves colours as they are, or makes them grey.
    fn cube(n: usize, grey: bool) -> Vec<u8> {
        let mut v = Vec::new();
        for b in 0..n {
            for g in 0..n {
                for r in 0..n {
                    let s = |i: usize| (i * 255 / (n - 1)) as u8;
                    let c = if grey { [s((r + g + b) / 3); 3] } else { [s(r), s(g), s(b)] };
                    v.extend_from_slice(&[c[0], c[1], c[2], 255]);
                }
            }
        }
        v
    }

    #[test]
    fn sizes() {
        assert_eq!(side_for(131_072), Some(32));
        assert_eq!(side_for(16 * 16 * 16 * 4), Some(16));
        assert_eq!(side_for(64 * 64 * 64 * 4), Some(64));
        assert_eq!(side_for(131_076), None);
        assert_eq!(side_for(100_000), None);
        assert_eq!(side_for(4), None);
        assert_eq!(side_for(MAX_FILE * 8), None);
    }

    #[test]
    fn red_changes_fastest() {
        let lut = Lut::parse(&cube(32, false)).unwrap();
        assert_eq!(lut.n, 32);
        assert_eq!(lut.data[1].map(byte), [8, 0, 0]);
        assert_eq!(lut.data[32].map(byte), [0, 8, 0]);
        assert_eq!(lut.data[32 * 32].map(byte), [0, 0, 8]);
        // An identity cube leaves colours (nearly) as they are.
        for c in [[0, 0, 0], [255, 255, 255], [200, 40, 40], [17, 130, 251]] {
            let out = lut.apply(c);
            for i in 0..3 {
                assert!((out[i] as i32 - c[i] as i32).abs() <= 1, "{c:?} → {out:?}");
            }
        }
        assert!(!lut.is_mono());
        assert!(Lut::parse(&cube(17, true)).unwrap().is_mono());
        assert!(Lut::parse(&[0u8; 1000]).is_err());
    }

    #[test]
    fn exports_and_reads_back_as_cube() {
        let lut = Lut::parse(&cube(8, false)).unwrap();
        let text = lut.to_cube("Te\"st");
        assert!(text.contains("TITLE \"Test\"\nLUT_3D_SIZE 8\n"));
        let back = crate::player::Cube::parse(&text).unwrap();
        assert_eq!(back.title, "Test");
        // The second line of data is red's second step.
        let rows: Vec<&str> = text.lines().filter(|l| l.starts_with(|c: char| c.is_ascii_digit())).collect();
        assert_eq!(rows.len(), 512);
        assert_eq!(rows[1], "0.141176 0.000000 0.000000");
        assert_eq!(rows[8], "0.000000 0.141176 0.000000");
    }

    #[test]
    fn preview_and_names() {
        let lut = Lut::parse(&cube(32, false)).unwrap();
        let (w, h, px) = lut.preview();
        assert_eq!(px.len(), (w * h * 4) as usize);
        assert_eq!(apple_effect("CIPhotoEffectNoir.1.scube").as_deref(), Some("Noir (version 1), Apple Core Image"));
        assert_eq!(apple_effect("CIPhotoEffect3DVividWarmBG.scube").as_deref(), Some("3D Vivid Warm BG, Apple Core Image"));
        assert_eq!(apple_effect("CIStudioPreview.scube").as_deref(), Some("Studio Preview, Apple Core Image"));
        assert_eq!(apple_effect("mine.scube"), None);
    }

    /// An identity cube of side `n` as text rows, red fastest.
    fn rows(n: usize, blue_fastest: bool, scale: f32) -> String {
        let mut out = String::new();
        for a in 0..n {
            for b in 0..n {
                for c in 0..n {
                    let (r, g, bl) = if blue_fastest { (a, b, c) } else { (c, b, a) };
                    let s = |i: usize| i as f32 / (n - 1) as f32 * scale;
                    if scale > 1.0 {
                        out += &format!("{} {} {}\n", s(r).round(), s(g).round(), s(bl).round());
                    } else {
                        out += &format!("{} {} {}\n", s(r), s(g), s(bl));
                    }
                }
            }
        }
        out
    }

    fn near_identity(lut: &Lut) {
        for c in [[0, 0, 0], [255, 255, 255], [200, 40, 40], [17, 130, 251]] {
            let out = lut.apply(c);
            for i in 0..3 {
                assert!((out[i] as i32 - c[i] as i32).abs() <= 2, "{} {c:?} → {out:?}", lut.format);
            }
        }
    }

    #[test]
    fn reads_text_luts() {
        let cube = format!("# c\nTITLE \"Ident\"\nLUT_3D_SIZE 5\n{}", rows(5, false, 1.0));
        let lut = parse_as("cube", cube.as_bytes()).unwrap();
        assert_eq!((lut.n, lut.title.as_deref()), (5, Some("Ident")));
        near_identity(&lut);
        // A 1D .cube that inverts.
        let inv = "LUT_1D_SIZE 2\n1 1 1\n0 0 0\n";
        let lut = parse_as("cube", inv.as_bytes()).unwrap();
        assert_eq!(lut.one_d, Some(2));
        assert_eq!(lut.apply([0, 255, 100]), [255, 0, 155]);
        assert!(parse_as("cube", b"LUT_3D_SIZE 5\n0 0 0\n").is_err());

        // .3dl: an input-steps line, then 10-bit rows with blue fastest.
        let steps: Vec<String> = (0..5).map(|i| (i * 1023 / 4).to_string()).collect();
        let tdl = format!("{}\n{}", steps.join(" "), rows(5, true, 1023.0));
        let lut = parse_as("3dl", tdl.as_bytes()).unwrap();
        assert_eq!(lut.depth, "10-bit integers");
        near_identity(&lut);
        // Red fastest would be wrong: the second stored row is blue's second step.
        assert!(lut.at(0, 0, 1)[2] > 0.2 && lut.at(0, 0, 1)[0] < 0.01);

        let spi: String = (0..27).map(|i| { let (r, g, b) = (i % 3, (i / 3) % 3, i / 9); format!("{r} {g} {b} {} {} {}\n", r as f32 / 2.0, g as f32 / 2.0, b as f32 / 2.0) }).collect();
        let lut = parse_as("spi3d", format!("SPILUT 1.0\n3 3\n3 3 3\n{spi}").as_bytes()).unwrap();
        near_identity(&lut);
        let lut = parse_as("spi1d", b"Version 1\nFrom 0.0 1.0\nLength 3\nComponents 1\n{\n0\n0.5\n1\n}\n").unwrap();
        near_identity(&lut);

        let csp = format!("CSPLUTV100\n3D\n\nBEGIN METADATA\nx\nEND METADATA\n2\n0 1\n0 1\n2\n0 1\n0 1\n2\n0 1\n0 1\n\n5 5 5\n{}", rows(5, false, 1.0));
        let lut = parse_as("csp", csp.as_bytes()).unwrap();
        assert!(lut.note.is_none());
        near_identity(&lut);
    }

    #[test]
    fn reads_binary_luts() {
        // .3dlut: 16-bit big-endian, red fastest.
        let n = 5;
        let mut b = Vec::new();
        for bl in 0..n {
            for g in 0..n {
                for r in 0..n {
                    for v in [r, g, bl] {
                        b.extend(((v * 65535 / (n - 1)) as u16).to_be_bytes());
                    }
                }
            }
        }
        let lut = parse_as("3dlut", &b).unwrap();
        assert_eq!(lut.n, 5);
        near_identity(&lut);
        assert!(parse_as("3dlut", &b[..b.len() - 6]).is_err());
        // .zcube: an .scube, raw-deflated.
        use std::io::Write;
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&cube(16, false)).unwrap();
        let lut = parse_as("zcube", &z.finish().unwrap()).unwrap();
        assert_eq!(lut.n, 16);
        near_identity(&lut);
        assert!(parse_as("zcube", b"not deflate at all").is_err());
        // Exported as .cube and read back.
        let back = parse_as("cube", lut.to_cube("z").as_bytes()).unwrap();
        assert_eq!(back.n, 16);
        near_identity(&back);
    }
}
