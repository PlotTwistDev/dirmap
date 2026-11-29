//! Apple Core Image colour cubes (`.scube`): 3D colour look-up tables, shown as a test picture
//! before and after, with slices through the cube, and exported as standard `.cube` files.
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

/// A colour cube.
pub struct Lut {
    /// Points along each side.
    pub n: usize,
    /// RGB at each point, red changing fastest, then green, then blue.
    pub data: Vec<[u8; 3]>,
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
    pub fn parse(bytes: &[u8]) -> Result<Lut, String> {
        let n = side_for(bytes.len() as u64).ok_or_else(|| format!("{} bytes isn't the size of a colour cube (N × N × N points of 4 bytes)", bytes.len()))?;
        let data = bytes.chunks_exact(4).map(|c| [c[0], c[1], c[2]]).collect();
        Ok(Lut { n, data })
    }

    fn at(&self, r: usize, g: usize, b: usize) -> [u8; 3] {
        self.data[(b * self.n + g) * self.n + r]
    }

    /// A colour through the cube, blending the eight points around it.
    pub fn apply(&self, rgb: [u8; 3]) -> [u8; 3] {
        let last = (self.n - 1) as f32;
        let pos = rgb.map(|v| v as f32 / 255.0 * last);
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
                out[i] += w * c[i] as f32;
            }
        }
        out.map(|v| v.round().clamp(0.0, 255.0) as u8)
    }

    /// Every point gives a grey: the effect makes pictures black and white.
    pub fn is_mono(&self) -> bool {
        self.data.iter().all(|c| c[0] == c[1] && c[1] == c[2])
    }

    /// The cube as a `.cube` file.
    pub fn to_cube(&self, title: &str) -> String {
        let title: String = title.chars().filter(|c| *c != '"' && !c.is_control()).collect();
        let mut s = format!("# Exported by Filescape from an Apple Core Image colour cube\nTITLE \"{title}\"\nLUT_3D_SIZE {}\nDOMAIN_MIN 0 0 0\nDOMAIN_MAX 1 1 1\n", self.n);
        s.reserve(self.data.len() * 27);
        for c in &self.data {
            let v = c.map(|x| x as f32 / 255.0);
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
                    put(left + x, top + y, self.at(r, g, b));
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
        let mut f = vec![("Colour cube", format!("{0} × {0} × {0} points, 8 bits a channel", self.n))];
        if let Some(effect) = apple_effect(name) {
            f.push(("Effect", effect));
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

/// Read a colour cube file.
pub fn read(path: &Path) -> Result<Lut, String> {
    let len = std::fs::metadata(path).map_err(|e| format!("Couldn't read it: {e}"))?.len();
    if side_for(len).is_none() {
        return Err(format!("This isn't a colour cube Filescape can read: {len} bytes isn't the size of one (N × N × N points of 4 bytes)"));
    }
    Lut::parse(&std::fs::read(path).map_err(|e| format!("Couldn't read it: {e}"))?)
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
        assert_eq!(lut.data[1], [8, 0, 0]);
        assert_eq!(lut.data[32], [0, 8, 0]);
        assert_eq!(lut.data[32 * 32], [0, 0, 8]);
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
}
