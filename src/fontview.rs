//! Fonts: a specimen drawn in the font itself (ab_glyph), and its names from the font's own
//! tables (ttf-parser). TrueType, OpenType and collections of them, and WOFF and WOFF2 web
//! fonts, unpacked first (wuff).

use ab_glyph::{Font as _, FontRef, PxScale, ScaleFont, point};
use eframe::egui;
use std::path::Path;

/// Larger files aren't read.
pub const MAX_FILE: u64 = 64 << 20;

/// What a font says about itself.
#[derive(Debug, Clone, PartialEq)]
pub struct About {
    pub family: String,
    pub style: String,
    pub glyphs: u16,
    /// Fonts in the file (a .ttc collection holds several; the first is shown).
    pub faces: u32,
    pub variable: bool,
    /// A web font: its kind ("WOFF2") and its packed size, in bytes.
    pub packed: Option<(&'static str, usize)>,
    /// The font's own size, in bytes (unpacked, for a web font).
    pub unpacked: usize,
}

impl About {
    /// "Inter Bold · 2,548 glyphs · variable · 1 of 4 in the collection"
    pub fn line(&self) -> String {
        let mut s = format!("{} {}", self.family, self.style).trim().to_string();
        s.push_str(&format!(" · {} glyphs", self.glyphs));
        if self.variable {
            s.push_str(" · variable");
        }
        if self.faces > 1 {
            s.push_str(&format!(" · the first of {} in the collection", self.faces));
        }
        if let Some((kind, _)) = self.packed {
            s.push_str(&format!(" · {kind} web font"));
        }
        s
    }
}

/// A picture of the font: RGBA, width, height.
pub struct Specimen {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub about: About,
}

/// A font file read for the preview: its own bytes (unpacked, for a web font) and what it says
/// about itself. The specimen is drawn from it at the size the pane needs (see [`Font::draw`]).
pub struct Font {
    pub data: Vec<u8>,
    pub about: About,
}

/// Read a font for the preview pane. Runs on worker threads.
pub fn read(path: &Path) -> Result<Font, String> {
    let data = read_file(path)?;
    let (data, packed) = match unpack(&data)? {
        Some((kind, font)) => (font, Some((kind, data.len()))),
        None => (data, None),
    };
    let mut about = about(&data)?;
    about.packed = packed;
    FontRef::try_from_slice_and_index(&data, 0).map_err(|_| "Couldn't read the font's outlines".to_string())?;
    Ok(Font { data, about })
}

fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    let size = std::fs::metadata(path).map_err(|e| format!("Couldn't open it: {e}"))?.len();
    if size > MAX_FILE {
        return Err(format!("Too big to preview ({}).", crate::scan::human(size)));
    }
    std::fs::read(path).map_err(|e| format!("Couldn't open it: {e}"))
}

/// A small square picture of the font, `max` pixels across: a large "Aa" and the family's name,
/// for treemap tiles and icons. Runs on worker threads.
pub fn specimen(path: &Path, max: u32) -> Result<Specimen, String> {
    let data = read_file(path)?;
    match unpack(&data)? {
        Some((kind, font)) => {
            let mut s = specimen_data(&font, max)?;
            s.about.packed = Some((kind, data.len()));
            Ok(s)
        }
        None => specimen_data(&data, max),
    }
}

/// A WOFF or WOFF2 web font as the ordinary font inside it, with which kind it was; `None` for
/// anything else.
pub fn unpack(data: &[u8]) -> Result<Option<(&'static str, Vec<u8>)>, String> {
    if data.starts_with(b"wOFF") {
        wuff::decompress_woff1(data).map(|f| Some(("WOFF", f))).map_err(|e| format!("Couldn't unpack the web font: {e:?}"))
    } else if data.starts_with(b"wOF2") {
        wuff::decompress_woff2(data).map(|f| Some(("WOFF2", f))).map_err(|e| format!("Couldn't unpack the web font: {e:?}"))
    } else {
        Ok(None)
    }
}

/// What the font's own tables say about it.
pub fn about(data: &[u8]) -> Result<About, String> {
    let faces = ttf_parser::fonts_in_collection(data).unwrap_or(1);
    let face = ttf_parser::Face::parse(data, 0).map_err(|e| format!("Couldn't read the font: {e}"))?;
    let name = |ids: &[u16]| {
        ids.iter().find_map(|id| face.names().into_iter().filter(|n| n.name_id == *id && n.is_unicode()).find_map(|n| n.to_string())).unwrap_or_default()
    };
    use ttf_parser::name_id;
    Ok(About {
        family: name(&[name_id::TYPOGRAPHIC_FAMILY, name_id::FAMILY]),
        style: name(&[name_id::TYPOGRAPHIC_SUBFAMILY, name_id::SUBFAMILY]),
        glyphs: face.number_of_glyphs(),
        faces,
        variable: face.is_variable(),
        packed: None,
        unpacked: data.len(),
    })
}

/// Whether the font has Latin letters; if not, up to 60 of the characters it does have
/// (symbols, other scripts), to show instead.
fn own_chars(data: &[u8], font: &FontRef) -> (bool, Vec<char>) {
    let latin = font.glyph_id('a').0 != 0 && font.glyph_id('A').0 != 0;
    if latin {
        return (true, Vec::new());
    }
    let mut chars = Vec::new();
    if let Ok(face) = ttf_parser::Face::parse(data, 0)
        && let Some(cmap) = face.tables().cmap
    {
        for t in cmap.subtables.into_iter().filter(|t| t.is_unicode()) {
            t.codepoints(|c| {
                if chars.len() < 400 && let Some(ch) = char::from_u32(c) && !ch.is_control() && !ch.is_whitespace() {
                    chars.push(ch);
                }
            });
        }
    }
    chars.sort_unstable();
    chars.dedup();
    (false, chars.into_iter().filter(|c| font.glyph_id(*c).0 != 0).take(60).collect())
}

/// How wide a line of text is at `px`.
fn line_width(font: &FontRef, text: &str, px: f32) -> f32 {
    let sc = font.as_scaled(PxScale::from(px));
    let mut prev = None;
    let mut w = 0.0;
    for c in text.chars() {
        let id = font.glyph_id(c);
        if let Some(p) = prev {
            w += sc.kern(p, id);
        }
        prev = Some(id);
        w += sc.h_advance(id);
    }
    w
}

/// Draw a line of text with its top at `y`, as coverage into `mask` (`w` × `h`, one byte a pixel).
fn draw_line(font: &FontRef, mask: &mut [u8], w: u32, h: u32, text: &str, px: f32, x0: f32, y: f32) {
    let scaled = font.as_scaled(PxScale::from(px));
    let baseline = y + scaled.ascent();
    let mut x = x0;
    let mut prev = None;
    for c in text.chars() {
        let id = font.glyph_id(c);
        if let Some(p) = prev {
            x += scaled.kern(p, id);
        }
        prev = Some(id);
        if let Some(g) = font.outline_glyph(id.with_scale_and_position(px, point(x, baseline))) {
            let b = g.px_bounds();
            g.draw(|gx, gy, cov| {
                let (px_x, px_y) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
                if px_x >= 0 && px_y >= 0 && (px_x as u32) < w && (px_y as u32) < h {
                    let i = (px_y as u32 * w + px_x as u32) as usize;
                    let v = (cov.clamp(0.0, 1.0) * 255.0).round() as u16 + mask[i] as u16;
                    mask[i] = v.min(255) as u8;
                }
            });
        }
        x += scaled.h_advance(id);
    }
}

pub fn specimen_data(data: &[u8], max: u32) -> Result<Specimen, String> {
    let about = about(data)?;
    let font = FontRef::try_from_slice_and_index(data, 0).map_err(|_| "Couldn't read the font's outlines".to_string())?;
    let (latin, own) = own_chars(data, &font);
    let w = max.max(64);
    let h = w;
    let aa: String = if latin { "Aa".to_string() } else { own.iter().take(2).collect() };
    let lines = [(aa, w as f32 * 0.42), (about.family.clone(), w as f32 * 0.09)];
    let mut mask = vec![0u8; (w * h) as usize];
    let pad = (w as f32 * 0.04).max(4.0);
    let mut y = h as f32 * 0.12;
    for (text, px) in &lines {
        // Centred, down the middle.
        let x = ((w as f32 - line_width(&font, text, *px)) / 2.0).max(pad / 2.0);
        draw_line(&font, &mut mask, w, h, text, *px, x, y);
        y += font.as_scaled(PxScale::from(*px)).height() * 1.15;
    }
    // Dark ink on white.
    let rgba = mask.iter().flat_map(|&a| {
        let v = 255 - ((255 - 30) * a as u32 / 255) as u8;
        [v, v, v, 255]
    });
    Ok(Specimen { width: w, height: h, rgba: rgba.collect(), about })
}

/// One way of laying the specimen out: its lines, each with its size (in units where the body
/// text is 44) and how much of the font it shows.
type Layout = Vec<(String, f32, u32)>;

/// The ways to lay the specimen out: the alphabet in halves (for a narrow pane) or whole lines
/// (for a wide one). The lines come most important first, so a short pane drops from the end.
fn layouts(about: &About, latin: bool, own: &[char]) -> Vec<Layout> {
    let title = format!("{} {}", about.family, about.style).trim().to_string();
    if !latin {
        return [10usize, 20]
            .iter()
            .map(|n| own.chunks(*n).map(|c| (c.iter().map(|ch| format!("{ch} ")).collect::<String>().trim_end().to_string(), 44.0, c.len() as u32)).collect())
            .collect();
    }
    let s = |t: &str, px: f32, wt: u32| (t.to_string(), px, wt);
    vec![
        vec![
            (title.clone(), 44.0, 1),
            s("AaBbCcDdEeFf", 80.0, 2),
            s("ABCDEFGHIJKLM", 44.0, 1),
            s("NOPQRSTUVWXYZ", 44.0, 1),
            s("abcdefghijklm", 44.0, 1),
            s("nopqrstuvwxyz", 44.0, 1),
            s("0123456789 &@?!", 44.0, 1),
            s("The quick brown fox", 30.0, 1),
            s("jumps over the lazy dog.", 30.0, 1),
            s("The quick brown fox jumps over the lazy dog.", 16.0, 1),
        ],
        vec![
            (title, 44.0, 1),
            s("AaBbCcDdEeFfGg", 80.0, 2),
            s("ABCDEFGHIJKLMNOPQRSTUVWXYZ", 44.0, 2),
            s("abcdefghijklmnopqrstuvwxyz", 44.0, 2),
            s("0123456789 &@?!", 44.0, 1),
            s("The quick brown fox jumps over the lazy dog.", 30.0, 2),
            s("The quick brown fox jumps over the lazy dog.", 16.0, 1),
        ],
    ]
}

impl Font {
    /// The specimen drawn to fill a `w` × `h` pixel box, as coverage (white, its alpha the ink),
    /// so it's drawn in the theme's text colour. `ppp` is the screen's pixels per point: the
    /// body text is kept at least 20 points (dropping lines from the end when the box is too
    /// short) and at most 72.
    pub fn draw(&self, w: u32, h: u32, ppp: f32) -> egui::ColorImage {
        let (w, h) = (w.max(1), h.max(1));
        let mut mask = vec![0u8; (w * h) as usize];
        let Ok(font) = FontRef::try_from_slice_and_index(&self.data, 0) else {
            return egui::ColorImage::new([w as usize, h as usize], vec![egui::Color32::TRANSPARENT; (w * h) as usize]);
        };
        let (latin, own) = own_chars(&self.data, &font);
        let pad = (12.0 * ppp).min(w as f32 * 0.04).max(2.0);
        let (bw, bh) = ((w as f32 - pad * 2.0).max(1.0), (h as f32 - pad * 2.0).max(1.0));
        let (min_body, max_body) = (20.0 * ppp, 72.0 * ppp);
        // Every layout, and every start of one, at the largest size that fits the box; the one
        // showing the most of the font with readable text wins, then the largest.
        let mut best: Option<(bool, u32, f32, Layout)> = None;
        for layout in layouts(&self.about, latin, &own) {
            for n in 1..=layout.len() {
                let lines = &layout[..n];
                let nat_w = lines.iter().map(|(t, px, _)| line_width(&font, t, *px)).fold(0.0, f32::max).max(1.0);
                let nat_h: f32 = lines.iter().map(|(_, px, _)| font.as_scaled(PxScale::from(*px)).height() * 1.15).sum::<f32>().max(1.0);
                let scale = (bw / nat_w).min(bh / nat_h).min(max_body / 44.0);
                let readable = scale * 44.0 >= min_body || n == 1;
                let weight: u32 = lines.iter().map(|l| l.2).sum();
                let key = (readable, if readable { weight } else { 0 }, scale);
                let better = match &best {
                    None => true,
                    Some((r, wt, sc, _)) => (key.0, key.1) > (*r, *wt) || ((key.0, key.1) == (*r, *wt) && key.2 > *sc),
                };
                if better {
                    best = Some((key.0, key.1, key.2, lines.to_vec()));
                }
            }
        }
        if let Some((_, _, scale, lines)) = best {
            let heights: Vec<f32> = lines.iter().map(|(_, px, _)| font.as_scaled(PxScale::from(px * scale)).height() * 1.15).collect();
            // Upright in the box, a little above the middle when there's room to spare.
            let spare = (bh - heights.iter().sum::<f32>()).max(0.0);
            let mut y = pad + spare * 0.35;
            for ((text, px, _), lh) in lines.iter().zip(&heights) {
                draw_line(&font, &mut mask, w, h, text, px * scale, pad, y.round());
                y += lh;
            }
        }
        egui::ColorImage::from_rgba_premultiplied([w as usize, h as usize], &mask.iter().flat_map(|&a| [a, a, a, a]).collect::<Vec<u8>>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A font that's sure to be there: the one egui is built with.
    fn some_font() -> Vec<u8> {
        let fonts = eframe::egui::FontDefinitions::default();
        let (_, data) = fonts.font_data.iter().find(|(n, _)| n.contains("Ubuntu")).or(fonts.font_data.iter().next()).unwrap();
        data.font.to_vec()
    }

    #[test]
    fn specimen_and_names() {
        let data = some_font();
        let t = specimen_data(&data, 256).unwrap();
        assert!(!t.about.family.is_empty() && t.about.glyphs > 100);
        assert_eq!((t.width, t.height), (256, 256));
        assert_eq!(t.rgba.len(), (t.width * t.height * 4) as usize);
        assert!(t.rgba.chunks_exact(4).any(|p| p[0] < 100), "some ink");
        assert!(specimen_data(b"not a font", 256).is_err());
        assert!(t.about.line().contains("glyphs"));
    }

    #[test]
    fn fills_the_pane() {
        let data = some_font();
        let f = Font { about: about(&data).unwrap(), data };
        let ink_rows = |img: &egui::ColorImage| {
            let [w, h] = img.size;
            (0..h).filter(|y| (0..w).any(|x| img.pixels[y * w + x].a() > 128)).collect::<Vec<_>>()
        };
        let ink_cols = |img: &egui::ColorImage| {
            let [w, h] = img.size;
            (0..w).filter(|x| (0..h).any(|y| img.pixels[y * w + x].a() > 128)).count()
        };
        // Drawn at exactly the size asked for, ink reaching across most of it.
        for (w, h) in [(1070, 360), (600, 1200), (2000, 1400)] {
            let img = f.draw(w, h, 2.0);
            assert_eq!(img.size, [w as usize, h as usize]);
            let rows = ink_rows(&img);
            let used = (rows.last().unwrap() - rows.first().unwrap()) as f32 / h as f32;
            let across = ink_cols(&img) as f32 / w as f32;
            assert!(used > 0.6 || across > 0.6, "{w}×{h}: {used} down, {across} across");
        }
        // A short, wide pane: fewer lines, but body text still at least 20 points.
        let short = f.draw(1070, 360, 2.0);
        let tall = f.draw(1070, 2000, 2.0);
        assert!(ink_rows(&short).len() < ink_rows(&tall).len());
        // Tiny boxes don't panic.
        let _ = f.draw(1, 1, 1.0);
        let _ = f.draw(40, 10, 2.0);
    }

    #[test]
    fn unpacks_web_fonts() {
        // WOFF2: the site's own Inter subset.
        let w2 = include_bytes!("../licensing/site-src/fonts/inter-latin.woff2");
        let (kind, font) = unpack(w2).unwrap().unwrap();
        assert_eq!(kind, "WOFF2");
        let s = specimen_data(&font, 256).unwrap();
        assert!(s.about.family.starts_with("Inter"), "{:?}", s.about);
        // WOFF 1: an ordinary font's tables, each zlib-compressed, behind a WOFF header.
        let sfnt = some_font();
        let n = u16::from_be_bytes([sfnt[4], sfnt[5]]) as usize;
        let mut dir = Vec::new();
        let mut body = Vec::new();
        let base = 44 + 20 * n;
        for t in 0..n {
            let r = &sfnt[12 + 16 * t..28 + 16 * t];
            let (off, len) = (u32::from_be_bytes(r[8..12].try_into().unwrap()) as usize, u32::from_be_bytes(r[12..16].try_into().unwrap()) as usize);
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            std::io::Write::write_all(&mut z, &sfnt[off..off + len]).unwrap();
            let mut packed = z.finish().unwrap();
            if packed.len() >= len {
                packed = sfnt[off..off + len].to_vec();
            }
            dir.extend_from_slice(&r[0..4]);
            dir.extend(((base + body.len()) as u32).to_be_bytes());
            dir.extend((packed.len() as u32).to_be_bytes());
            dir.extend((len as u32).to_be_bytes());
            dir.extend_from_slice(&r[4..8]);
            body.extend(&packed);
            while body.len() % 4 != 0 {
                body.push(0);
            }
        }
        let mut w1 = b"wOFF".to_vec();
        w1.extend_from_slice(&sfnt[0..4]);
        w1.extend(((base + body.len()) as u32).to_be_bytes());
        w1.extend((n as u16).to_be_bytes());
        w1.extend([0, 0]);
        w1.extend((sfnt.len() as u32).to_be_bytes());
        w1.extend([0u8; 24]);
        w1.extend(dir);
        w1.extend(body);
        let (kind, font) = unpack(&w1).unwrap().unwrap();
        assert_eq!(kind, "WOFF");
        assert_eq!(specimen_data(&font, 400).unwrap().about.family, specimen_data(&sfnt, 400).unwrap().about.family);
        // Not a web font, or a broken one.
        assert!(unpack(&sfnt).unwrap().is_none());
        assert!(unpack(&w2[..200]).is_err());
    }
}
