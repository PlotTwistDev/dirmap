//! Colour palettes and swatch files: Mac colour lists (`.clr`), Adobe Swatch Exchange
//! (`.ase`), Photoshop swatches (`.aco`) and colour tables (`.act`), GIMP palettes (`.gpl`) and
//! Xcode colour themes (`.xccolortheme`). Each is read into named colours and drawn as swatches.
//!
//! Every format is read from its documented or observed layout, with each length checked against
//! the file before it's used. Colours are shown as sRGB; CMYK, Lab and HSB swatches are
//! converted with the plain textbook formulas (no colour profile is applied), so they're close
//! rather than exact.

use std::path::Path;

/// The largest palette file read. Real ones are a few KB.
pub const MAX_FILE: u64 = 4 << 20;
/// The most swatches kept from one file.
pub const MAX_SWATCHES: usize = 4096;

/// One colour in a palette.
#[derive(Clone, Debug, PartialEq)]
pub struct Swatch {
    pub name: String,
    /// sRGB, 0–255, with alpha.
    pub rgba: [u8; 4],
    /// The colour as the file stores it, when that isn't RGB ("CMYK 0 50 100 0").
    pub stored: Option<String>,
    /// The group it's in, for formats that have groups (Adobe Swatch Exchange).
    pub group: Option<String>,
}

impl Swatch {
    pub fn hex(&self) -> String {
        let [r, g, b, a] = self.rgba;
        if a == 255 { format!("#{r:02X}{g:02X}{b:02X}") } else { format!("#{r:02X}{g:02X}{b:02X}{a:02X}") }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Palette {
    /// What kind of file it is ("Adobe Swatch Exchange").
    pub format: &'static str,
    /// The palette's own name, when it has one.
    pub title: Option<String>,
    pub swatches: Vec<Swatch>,
    /// Swatches past [`MAX_SWATCHES`] that weren't kept.
    pub more: usize,
    /// Something to know about how the colours are shown.
    pub note: Option<String>,
    /// Details for the preview pane, filled in by [`parse`].
    pub facts: Vec<(&'static str, String)>,
}

impl Palette {
    fn make_facts(&self) -> Vec<(&'static str, String)> {
        let mut f = vec![("Format", self.format.to_string())];
        if let Some(t) = &self.title {
            f.push(("Name", t.clone()));
        }
        let n = self.swatches.len() + self.more;
        f.push(("Colours", if self.more > 0 { format!("{n} ({} shown)", self.swatches.len()) } else { n.to_string() }));
        let mut groups: Vec<&str> = self.swatches.iter().filter_map(|s| s.group.as_deref()).collect();
        groups.dedup();
        if !groups.is_empty() {
            f.push(("Groups", groups.join(", ")));
        }
        if let Some(n) = &self.note {
            f.push(("Note", n.clone()));
        }
        let converted = self.swatches.iter().filter(|s| s.stored.is_some()).count();
        if converted > 0 {
            f.push(("Note", format!("{converted} stored as CMYK, Lab or HSB, shown converted without a colour profile")));
        }
        f
    }

    /// The swatches as a picture: a grid of squares, `side` across. RGBA.
    pub fn picture(&self, w: u32, h: u32) -> Vec<u8> {
        let mut px = vec![0u8; (w * h * 4) as usize];
        for c in px.chunks_exact_mut(4) {
            c.copy_from_slice(&[22, 26, 32, 255]);
        }
        let n = self.swatches.len().max(1);
        // The squarest grid that fits n cells in w×h.
        let mut cols = 1;
        while cols < n && (cols as f32 / w as f32) < ((n as f32 / cols as f32).ceil() / h as f32) {
            cols += 1;
        }
        let rows = n.div_ceil(cols);
        let (cw, ch) = (w as f32 / cols as f32, h as f32 / rows as f32);
        let gap = if cw.min(ch) >= 8.0 { 1.0 } else { 0.0 };
        for (i, s) in self.swatches.iter().enumerate() {
            let (cx, cy) = ((i % cols) as f32 * cw, (i / cols) as f32 * ch);
            let (x0, y0, x1, y1) = ((cx + gap) as u32, (cy + gap) as u32, ((cx + cw - gap) as u32).min(w), ((cy + ch - gap) as u32).min(h));
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = ((y * w + x) * 4) as usize;
                    // Transparent colours over a checkerboard.
                    let bg = if ((x / 6) + (y / 6)) % 2 == 0 { 200u32 } else { 150 };
                    let a = s.rgba[3] as u32;
                    for k in 0..3 {
                        px[i + k] = ((s.rgba[k] as u32 * a + bg * (255 - a)) / 255) as u8;
                    }
                    px[i + 3] = 255;
                }
            }
        }
        px
    }
}

/// Whether a file of this name is a palette that [`read`] understands.
pub fn is_palette(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [".clr", ".ase", ".aco", ".act", ".gpl", ".xccolortheme"].iter().any(|e| n.ends_with(e))
}

pub fn read(path: &Path) -> Result<Palette, String> {
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > MAX_FILE {
        return Err(format!("Too large for a palette ({})", crate::scan::human(len)));
    }
    let b = std::fs::read(path).map_err(|e| e.to_string())?;
    let name = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let ext = name.rsplit('.').next().unwrap_or("");
    parse(ext, &b)
}

pub fn parse(ext: &str, b: &[u8]) -> Result<Palette, String> {
    let mut p = match ext {
        "ase" => ase(b),
        "aco" => aco(b),
        "act" => act(b),
        "gpl" => gpl(b),
        "clr" => clr(b),
        "xccolortheme" => xcode_theme(b),
        // Found by its contents under another name.
        _ if b.starts_with(b"ASEF") => ase(b),
        _ => Err("Not a palette this app reads".into()),
    }?;
    if p.swatches.is_empty() {
        return Err("The palette has no colours".into());
    }
    if p.swatches.len() > MAX_SWATCHES {
        p.more = p.swatches.len() - MAX_SWATCHES;
        p.swatches.truncate(MAX_SWATCHES);
    }
    p.facts = p.make_facts();
    Ok(p)
}

fn unit(v: f64) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// sRGB from CMYK, each 0–1 (the naive formula; a profile would be needed to be exact).
fn from_cmyk(c: f64, m: f64, y: f64, k: f64) -> [u8; 3] {
    [unit((1.0 - c) * (1.0 - k)), unit((1.0 - m) * (1.0 - k)), unit((1.0 - y) * (1.0 - k))]
}

/// sRGB from CIE L*a*b* (D50, as Adobe stores it), adapted to D65 with Bradford.
fn from_lab(l: f64, a: f64, b: f64) -> [u8; 3] {
    let fy = (l + 16.0) / 116.0;
    let (fx, fz) = (fy + a / 500.0, fy - b / 200.0);
    let inv = |t: f64| if t > 6.0 / 29.0 { t * t * t } else { 3.0 * (6.0f64 / 29.0).powi(2) * (t - 4.0 / 29.0) };
    let (x, y, z) = (0.9642 * inv(fx), inv(fy), 0.8249 * inv(fz));
    // Bradford D50 → D65, then XYZ → linear sRGB.
    let (x, y, z) = (0.9555766 * x - 0.0230393 * y + 0.0631636 * z, -0.0282895 * x + 1.0099416 * y + 0.0210077 * z, 0.0122982 * x - 0.0204830 * y + 1.3299098 * z);
    let lin = [3.2404542 * x - 1.5371385 * y - 0.4985314 * z, -0.9692660 * x + 1.8760108 * y + 0.0415560 * z, 0.0556434 * x - 0.2040259 * y + 1.0572252 * z];
    lin.map(|v| unit(if v <= 0.0031308 { 12.92 * v } else { 1.055 * v.max(0.0).powf(1.0 / 2.4) - 0.055 }))
}

/// sRGB from hue (0–360), saturation and brightness (0–1).
fn from_hsb(h: f64, s: f64, v: f64) -> [u8; 3] {
    let h = (h.rem_euclid(360.0)) / 60.0;
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    [unit(r + m), unit(g + m), unit(b + m)]
}

fn opaque([r, g, b]: [u8; 3]) -> [u8; 4] {
    [r, g, b, 255]
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.b.len()).ok_or("The file ends early")?;
        let s = &self.b[self.at..end];
        self.at = end;
        Ok(s)
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn f32(&mut self) -> Result<f64, String> {
        Ok(f32::from_be_bytes(self.take(4)?.try_into().unwrap()) as f64)
    }
    /// A UTF-16BE string of `chars` code units, ending at the first NUL.
    fn utf16(&mut self, chars: usize) -> Result<String, String> {
        let raw = self.take(chars.checked_mul(2).ok_or("Bad name length")?)?;
        let units: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).take_while(|&u| u != 0).collect();
        Ok(String::from_utf16_lossy(&units))
    }
}

/// Adobe Swatch Exchange: "ASEF", version, block count, then blocks of colours and groups.
fn ase(b: &[u8]) -> Result<Palette, String> {
    if !b.starts_with(b"ASEF") {
        return Err("Not an Adobe Swatch Exchange file".into());
    }
    let mut r = Reader { b, at: 4 };
    r.take(4)?;
    let blocks = r.u32()? as usize;
    let mut out = Palette { format: "Adobe Swatch Exchange", ..Default::default() };
    let mut group: Option<String> = None;
    for _ in 0..blocks.min(1 << 20) {
        let Ok(kind) = r.u16() else { break };
        let len = r.u32()? as usize;
        let body = r.take(len)?;
        let mut br = Reader { b: body, at: 0 };
        match kind {
            0xC001 => {
                let n = br.u16()? as usize;
                group = Some(br.utf16(n)?);
            }
            0xC002 => group = None,
            0x0001 => {
                let n = br.u16()? as usize;
                let name = br.utf16(n)?;
                let model = br.take(4)?;
                let (rgb, stored) = match model {
                    b"RGB " => ([br.f32()?, br.f32()?, br.f32()?].map(unit), None),
                    b"CMYK" => {
                        let (c, m, y, k) = (br.f32()?, br.f32()?, br.f32()?, br.f32()?);
                        (from_cmyk(c, m, y, k), Some(format!("CMYK {:.0} {:.0} {:.0} {:.0}", c * 100.0, m * 100.0, y * 100.0, k * 100.0)))
                    }
                    b"LAB " => {
                        // L is stored 0–1, a and b as themselves.
                        let (l, a, bb) = (br.f32()? * 100.0, br.f32()?, br.f32()?);
                        (from_lab(l, a, bb), Some(format!("Lab {l:.0} {a:.0} {bb:.0}")))
                    }
                    b"Gray" => {
                        let g = unit(br.f32()?);
                        ([g, g, g], None)
                    }
                    _ => continue,
                };
                out.swatches.push(Swatch { name, rgba: opaque(rgb), stored, group: group.clone() });
            }
            _ => {}
        }
    }
    Ok(out)
}

/// One Photoshop colour (space and four 16-bit values), as sRGB and how it was stored.
fn ps_colour(space: u16, w: [u16; 4]) -> Option<([u8; 3], Option<String>)> {
    let f = |v: u16| v as f64 / 65535.0;
    Some(match space {
        0 => ([unit(f(w[0])), unit(f(w[1])), unit(f(w[2]))], None),
        1 => (from_hsb(f(w[0]) * 360.0, f(w[1]), f(w[2])), Some(format!("HSB {:.0} {:.0} {:.0}", f(w[0]) * 360.0, f(w[1]) * 100.0, f(w[2]) * 100.0))),
        // Photoshop stores CMYK inverted: 0 is full ink.
        2 => {
            let (c, m, y, k) = (1.0 - f(w[0]), 1.0 - f(w[1]), 1.0 - f(w[2]), 1.0 - f(w[3]));
            (from_cmyk(c, m, y, k), Some(format!("CMYK {:.0} {:.0} {:.0} {:.0}", c * 100.0, m * 100.0, y * 100.0, k * 100.0)))
        }
        7 => {
            let (l, a, b) = (w[0] as f64 / 100.0, w[1] as i16 as f64 / 100.0, w[2] as i16 as f64 / 100.0);
            (from_lab(l, a, b), Some(format!("Lab {l:.0} {a:.0} {b:.0}")))
        }
        8 => {
            let g = unit(1.0 - (w[0] as f64 / 10000.0).min(1.0));
            ([g, g, g], None)
        }
        _ => return None,
    })
}

/// Photoshop swatches: a version 1 list of colours, usually followed by a version 2 list of
/// the same colours with names.
fn aco(b: &[u8]) -> Result<Palette, String> {
    let mut r = Reader { b, at: 0 };
    let mut out = Palette { format: "Photoshop swatches", ..Default::default() };
    let mut best: Vec<Swatch> = Vec::new();
    while r.at < b.len() {
        let Ok(version) = r.u16() else { break };
        if version != 1 && version != 2 {
            if best.is_empty() {
                return Err("Not a Photoshop swatches file".into());
            }
            break;
        }
        let count = r.u16()? as usize;
        let mut list = Vec::with_capacity(count.min(MAX_SWATCHES));
        for i in 0..count {
            let space = r.u16()?;
            let w = [r.u16()?, r.u16()?, r.u16()?, r.u16()?];
            let name = if version == 2 {
                let n = r.u32()? as usize;
                r.utf16(n)?
            } else {
                format!("Colour {}", i + 1)
            };
            if let Some((rgb, stored)) = ps_colour(space, w) {
                list.push(Swatch { name, rgba: opaque(rgb), stored, group: None });
            }
        }
        // The named list wins.
        if version == 2 || best.is_empty() {
            best = list;
        }
    }
    out.swatches = best;
    Ok(out)
}

/// Photoshop colour table: 256 RGB triples, optionally followed by the number in use and the
/// transparent one.
fn act(b: &[u8]) -> Result<Palette, String> {
    if b.len() != 768 && b.len() != 772 {
        return Err("Not a Photoshop colour table (it should be 768 or 772 bytes)".into());
    }
    let (count, clear) = if b.len() == 772 {
        let n = u16::from_be_bytes([b[768], b[769]]) as usize;
        let t = u16::from_be_bytes([b[770], b[771]]) as usize;
        (if n == 0 || n > 256 { 256 } else { n }, (t < 256).then_some(t))
    } else {
        (256, None)
    };
    let swatches = (0..count)
        .map(|i| Swatch {
            name: format!("{i}"),
            rgba: [b[i * 3], b[i * 3 + 1], b[i * 3 + 2], if clear == Some(i) { 0 } else { 255 }],
            stored: None,
            group: None,
        })
        .collect();
    Ok(Palette { format: "Photoshop colour table", swatches, ..Default::default() })
}

/// GIMP palette: "GIMP Palette", optional Name: and Columns: lines, then "R G B name" lines.
fn gpl(b: &[u8]) -> Result<Palette, String> {
    let text = String::from_utf8_lossy(b);
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("GIMP Palette") {
        return Err("Not a GIMP palette".into());
    }
    let mut out = Palette { format: "GIMP palette", ..Default::default() };
    for line in lines {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if let Some(n) = t.strip_prefix("Name:") {
            out.title = Some(n.trim().to_string()).filter(|s| !s.is_empty());
            continue;
        }
        if t.starts_with("Columns:") {
            continue;
        }
        let mut parts = t.split_whitespace();
        let nums: Vec<u8> = parts.by_ref().take(3).filter_map(|p| p.parse::<u16>().ok().map(|v| v.min(255) as u8)).collect();
        if nums.len() == 3 {
            let name: Vec<&str> = parts.collect();
            out.swatches.push(Swatch { name: name.join(" "), rgba: [nums[0], nums[1], nums[2], 255], stored: None, group: None });
        }
    }
    Ok(out)
}

/// Floats from a string like "0.5 0.25 1 1".
fn floats(s: &[u8]) -> Vec<f64> {
    String::from_utf8_lossy(s).trim_end_matches('\0').split_whitespace().filter_map(|p| p.parse().ok()).collect()
}

/// A Mac colour list: an NSKeyedArchiver property list with NSKeys (names) and NSColors.
fn clr(b: &[u8]) -> Result<Palette, String> {
    use plist::Value;
    let root = Value::from_reader(std::io::Cursor::new(b)).map_err(|_| "Not a colour list this app reads (older colour lists use a format it doesn't)".to_string())?;
    let d = root.as_dictionary().ok_or("Not a colour list")?;
    let objects = d.get("$objects").and_then(Value::as_array).ok_or("Not a colour list")?;
    let top = d.get("$top").and_then(Value::as_dictionary).ok_or("Not a colour list")?;
    fn resolve<'a>(objects: &'a [Value], v: &'a Value) -> Option<&'a Value> {
        match v {
            Value::Uid(u) => objects.get(u.get() as usize),
            other => Some(other),
        }
    }
    let get = |v| resolve(objects, v);
    let list = |key: &str| -> Vec<&Value> {
        top.get(key)
            .and_then(get)
            .and_then(Value::as_dictionary)
            .and_then(|a| a.get("NS.objects"))
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(get).collect())
            .unwrap_or_default()
    };
    let names = list("NSKeys");
    let colours = list("NSColors");
    if colours.is_empty() {
        return Err("Not a colour list".into());
    }
    fn colour(v: &Value, objects: &[Value], depth: u8) -> Option<[u8; 4]> {
        let c = v.as_dictionary()?;
        let get = |v| resolve(objects, v);
        let data = |k: &str| c.get(k).and_then(get).and_then(Value::as_data).map(floats);
        let space = c.get("NSColorSpace").and_then(Value::as_unsigned_integer).unwrap_or(0);
        // Colours saved with their own colour space (sRGB, as a rule) carry their components in
        // it; the NSRGB and NSWhite values beside them are in Apple's generic space, which looks
        // different on screen.
        let own = c.contains_key("NSCustomColorSpace").then(|| data("NSComponents")).flatten();
        match space {
            1 | 2 => {
                let v = own.filter(|v| v.len() >= 3).or_else(|| data("NSRGB"))?;
                (v.len() >= 3).then(|| [unit(v[0]), unit(v[1]), unit(v[2]), v.get(3).map_or(255, |a| unit(*a))])
            }
            3 | 4 => {
                let v = own.filter(|v| !v.is_empty()).or_else(|| data("NSWhite"))?;
                let g = unit(*v.first()?);
                Some([g, g, g, v.get(1).map_or(255, |a| unit(*a))])
            }
            5 => {
                let v = data("NSCMYK")?;
                (v.len() >= 4).then(|| opaque(from_cmyk(v[0], v[1], v[2], v[3])))
            }
            // A named (catalog) colour, with its current colour inside.
            6 if depth < 4 => colour(c.get("NSColor").and_then(get)?, objects, depth + 1),
            _ => None,
        }
    }
    let mut out = Palette { format: "Mac colour list", ..Default::default() };
    // System colours (labelColor, systemTealColor) change with the appearance and are looked up
    // when used; the list holds stand-ins.
    if colours.iter().any(|c| c.as_dictionary().and_then(|d| d.get("NSCatalogName")).and_then(get).and_then(Value::as_string) == Some("System")) {
        out.note = Some("System colours: the file holds stand-ins, as the real ones depend on light or dark appearance and are looked up by name".into());
    }
    for (i, c) in colours.iter().enumerate() {
        let name = names.get(i).and_then(|n| n.as_string()).map(str::to_string).unwrap_or_else(|| format!("Colour {}", i + 1));
        if let Some(rgba) = colour(c, objects, 0) {
            out.swatches.push(Swatch { name, rgba, stored: None, group: None });
        }
    }
    Ok(out)
}

/// An Xcode colour theme: a property list whose colours are strings like "0.1 0.2 0.3 1".
fn xcode_theme(b: &[u8]) -> Result<Palette, String> {
    use plist::Value;
    let root = Value::from_reader(std::io::Cursor::new(b)).map_err(|_| "Not an Xcode colour theme".to_string())?;
    let d = root.as_dictionary().ok_or("Not an Xcode colour theme")?;
    let mut out = Palette { format: "Xcode colour theme", ..Default::default() };
    let tidy = |k: &str| -> String {
        let k = k.trim_start_matches("DVTSourceTextSyntaxColors.").trim_start_matches("DVT").trim_start_matches("xcode.syntax.");
        k.replace(['.', '_'], " ")
    };
    let mut push = |name: String, s: &str, group: Option<&str>| {
        let v = floats(s.as_bytes());
        if v.len() >= 3 && v.iter().all(|x| (0.0..=1.0).contains(x)) {
            out.swatches.push(Swatch { name, rgba: [unit(v[0]), unit(v[1]), unit(v[2]), v.get(3).map_or(255, |a| unit(*a))], stored: None, group: group.map(str::to_string) });
        }
    };
    for (k, v) in d {
        match v {
            Value::String(s) => push(tidy(k), s, Some("Editor")),
            Value::Dictionary(inner) if k.ends_with("Colors") => {
                for (ik, iv) in inner {
                    if let Some(s) = iv.as_string() {
                        push(tidy(ik), s, Some(if k.contains("Console") { "Console" } else { "Syntax" }));
                    }
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn be16(v: u16) -> [u8; 2] {
        v.to_be_bytes()
    }

    fn utf16z(s: &str) -> Vec<u8> {
        let mut v: Vec<u8> = s.encode_utf16().chain([0]).flat_map(|u| u.to_be_bytes()).collect();
        v.shrink_to_fit();
        v
    }

    #[test]
    fn reads_adobe_swatch_exchange() {
        let mut b = b"ASEF".to_vec();
        b.extend(be16(1));
        b.extend(be16(0));
        b.extend(4u32.to_be_bytes());
        // Group start "Brand".
        let g = [be16(6).to_vec(), utf16z("Brand")].concat();
        b.extend(be16(0xC001));
        b.extend((g.len() as u32).to_be_bytes());
        b.extend(&g);
        // An RGB colour.
        let mut c = [be16(4).to_vec(), utf16z("Red")].concat();
        c.extend(b"RGB ");
        for f in [1.0f32, 0.0, 0.0] {
            c.extend(f.to_be_bytes());
        }
        c.extend(be16(2));
        b.extend(be16(1));
        b.extend((c.len() as u32).to_be_bytes());
        b.extend(&c);
        // A CMYK colour.
        let mut c = [be16(5).to_vec(), utf16z("Cyan")].concat();
        c.extend(b"CMYK");
        for f in [1.0f32, 0.0, 0.0, 0.0] {
            c.extend(f.to_be_bytes());
        }
        c.extend(be16(2));
        b.extend(be16(1));
        b.extend((c.len() as u32).to_be_bytes());
        b.extend(&c);
        b.extend(be16(0xC002));
        b.extend(0u32.to_be_bytes());
        let p = parse("ase", &b).unwrap();
        assert_eq!(p.swatches.len(), 2);
        assert_eq!(p.swatches[0], Swatch { name: "Red".into(), rgba: [255, 0, 0, 255], stored: None, group: Some("Brand".into()) });
        assert_eq!(p.swatches[1].rgba, [0, 255, 255, 255]);
        assert_eq!(p.swatches[1].stored.as_deref(), Some("CMYK 100 0 0 0"));
        assert!(p.facts.iter().any(|(k, v)| *k == "Groups" && v == "Brand"));
        // Cut short: an error, not a panic.
        assert!(parse("ase", &b[..30]).is_err() || parse("ase", &b[..30]).unwrap().swatches.len() < 2);
    }

    #[test]
    fn reads_photoshop_swatches_with_names() {
        let mut b = Vec::new();
        // Version 1: two colours, no names.
        b.extend(be16(1));
        b.extend(be16(2));
        for w in [[0u16, 65535, 0, 0, 0], [8, 0, 0, 0, 0]] {
            for v in w {
                b.extend(be16(v));
            }
        }
        // Version 2: the same with names.
        b.extend(be16(2));
        b.extend(be16(2));
        for (w, n) in [([0u16, 65535, 0, 0, 0], "Red"), ([8, 0, 0, 0, 0], "White")] {
            for v in w {
                b.extend(be16(v));
            }
            b.extend((n.encode_utf16().count() as u32 + 1).to_be_bytes());
            b.extend(utf16z(n));
        }
        let p = parse("aco", &b).unwrap();
        assert_eq!(p.swatches.iter().map(|s| (s.name.as_str(), s.rgba)).collect::<Vec<_>>(), vec![("Red", [255, 0, 0, 255]), ("White", [255, 255, 255, 255])]);
        // Only version 1.
        let p = parse("aco", &b[..24]).unwrap();
        assert_eq!(p.swatches[0].name, "Colour 1");
    }

    #[test]
    fn reads_colour_tables_and_gimp_palettes() {
        let mut b: Vec<u8> = (0..256).flat_map(|i| [i as u8, 0, 255 - i as u8]).collect();
        assert_eq!(parse("act", &b).unwrap().swatches.len(), 256);
        b.extend(be16(16));
        b.extend(be16(0));
        let p = parse("act", &b).unwrap();
        assert_eq!(p.swatches.len(), 16);
        assert_eq!(p.swatches[0].rgba[3], 0);
        assert!(parse("act", &b[..100]).is_err());

        let g = "GIMP Palette\nName: Sunset\nColumns: 4\n# comment\n255 128   0\tOrange peel\n  0   0 255 Blue\nbad line\n";
        let p = parse("gpl", g.as_bytes()).unwrap();
        assert_eq!(p.title.as_deref(), Some("Sunset"));
        assert_eq!(p.swatches.iter().map(|s| (s.name.as_str(), s.hex())).collect::<Vec<_>>(), vec![("Orange peel", "#FF8000".into()), ("Blue", "#0000FF".into())]);
        assert!(parse("gpl", b"not a palette").is_err());
    }

    #[test]
    fn reads_mac_colour_lists() {
        use plist::{Dictionary, Uid, Value};
        let dict = |pairs: Vec<(&str, Value)>| Value::Dictionary(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect::<Dictionary>());
        let uid = |n: u64| Value::Uid(Uid::new(n));
        let objects = vec![
            Value::String("$null".into()),
            dict(vec![("NS.objects", Value::Array(vec![uid(2), uid(3), uid(4)]))]),
            Value::String("Black".into()),
            Value::String("Half grey".into()),
            Value::String("Accent".into()),
            dict(vec![("NS.objects", Value::Array(vec![uid(6), uid(7), uid(8)]))]),
            dict(vec![("NSColorSpace", Value::Integer(1.into())), ("NSRGB", Value::Data(b"0 0 0\0".to_vec()))]),
            dict(vec![("NSColorSpace", Value::Integer(3.into())), ("NSWhite", Value::Data(b"0.5 0.5\0".to_vec()))]),
            dict(vec![("NSColorSpace", Value::Integer(6.into())), ("NSCatalogName", Value::String("System".into())), ("NSColor", dict(vec![("NSColorSpace", Value::Integer(1.into())), ("NSRGB", Value::Data(b"0 0 1\0".to_vec())), ("NSComponents", Value::Data(b"0 0.5 1 1".to_vec())), ("NSCustomColorSpace", dict(vec![("NSID", Value::Integer(7.into()))]))]))]),
        ];
        let root = dict(vec![("$archiver", Value::String("NSKeyedArchiver".into())), ("$objects", Value::Array(objects)), ("$top", dict(vec![("NSKeys", uid(1)), ("NSColors", uid(5))]))]);
        let mut b = Vec::new();
        root.to_writer_binary(&mut b).unwrap();
        let p = parse("clr", &b).unwrap();
        assert_eq!(p.swatches.iter().map(|s| (s.name.as_str(), s.rgba)).collect::<Vec<_>>(), vec![("Black", [0, 0, 0, 255]), ("Half grey", [128, 128, 128, 128]), ("Accent", [0, 128, 255, 255])]);
        assert!(p.facts.iter().any(|(k, v)| *k == "Note" && v.starts_with("System colours")));
        assert!(parse("clr", b"streamtyped garbage").is_err());
    }

    #[test]
    fn reads_xcode_themes() {
        let x = br#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>
            <key>DVTSourceTextBackground</key><string>0.1 0.1 0.1 1</string>
            <key>DVTFontAndColorVersion</key><integer>1</integer>
            <key>DVTSourceTextSyntaxColors</key><dict>
              <key>xcode.syntax.keyword</key><string>1 0 0.5 1</string>
              <key>xcode.syntax.comment</key><string>0.4 0.4 0.4 1</string>
            </dict></dict></plist>"#;
        let p = parse("xccolortheme", x).unwrap();
        assert_eq!(p.swatches.len(), 3);
        assert!(p.swatches.iter().any(|s| s.name == "keyword" && s.rgba == [255, 0, 128, 255] && s.group.as_deref() == Some("Syntax")));
        assert!(p.swatches.iter().any(|s| s.name == "SourceTextBackground"));
    }

    #[test]
    fn converts_other_colour_models() {
        assert_eq!(from_lab(100.0, 0.0, 0.0), [255, 255, 255]);
        assert_eq!(from_lab(0.0, 0.0, 0.0), [0, 0, 0]);
        let red = from_lab(54.29, 80.81, 69.89);
        assert!(red[0] > 240 && red[1] < 30 && red[2] < 30, "{red:?}");
        assert_eq!(from_hsb(120.0, 1.0, 1.0), [0, 255, 0]);
        assert_eq!(from_cmyk(0.0, 0.0, 0.0, 1.0), [0, 0, 0]);
    }

    #[test]
    fn draws_a_grid() {
        let p = Palette { swatches: vec![Swatch { name: "a".into(), rgba: [255, 0, 0, 255], stored: None, group: None }; 9], ..Default::default() };
        let px = p.picture(90, 90);
        assert_eq!(px.len(), 90 * 90 * 4);
        // The middle of the first cell is red.
        assert_eq!(&px[(15 * 90 + 15) * 4..(15 * 90 + 15) * 4 + 4], &[255, 0, 0, 255]);
    }
}
