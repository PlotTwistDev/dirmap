//! Pictures in Apple and game formats: GPU textures (DDS, KTX, KTX2, ASTC, PVR), Apple icon
//! files (.icns) and Xcode asset catalogs (.xcassets folders).
//!
//! Compressed textures (BC1 to BC7, ETC1/ETC2/EAC, ASTC, PVRTC) are decoded with
//! texture2ddecoder (pure Rust). Only the largest picture is drawn: the first mipmap level, the
//! first face of a cube map and the first layer of an array. Every size a header declares is
//! checked against the data before decoding, and the decoders run behind a panic guard, since
//! the files are untrusted.

use std::io::Read;
use std::path::Path;

/// Largest file read.
const MAX_FILE: u64 = 256 << 20;
/// Largest side decoded.
const MAX_SIDE: u32 = 16384;

/// A texture or icon, decoded.
#[derive(Debug)]
pub struct Picture {
    pub image: image::RgbaImage,
    pub facts: Vec<(&'static str, String)>,
    /// A line about what's shown ("BC7, level 1 of 11").
    pub info: String,
}

/// Whether a file's first bytes are one of the formats read here.
pub fn signed(head: &[u8]) -> bool {
    head.starts_with(b"DDS ")
        || head.starts_with(b"\xabKTX 11\xbb\r\n\x1a\n")
        || head.starts_with(b"\xabKTX 20\xbb\r\n\x1a\n")
        || head.starts_with(&[0x13, 0xab, 0xa1, 0x5c])
        || head.starts_with(b"PVR\x03")
        || head.starts_with(b"icns")
}

/// Read a texture or icon file. Runs on worker threads.
pub fn read(path: &Path) -> Result<Picture, String> {
    let size = std::fs::metadata(path).map_err(|e| format!("Couldn't open it: {e}"))?.len();
    if size > MAX_FILE {
        return Err(format!("Too big to preview ({}).", crate::scan::human(size)));
    }
    let mut b = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(MAX_FILE).read_to_end(&mut b)).map_err(|e| format!("Couldn't read it: {e}"))?;
    parse(&b)
}

pub fn parse(b: &[u8]) -> Result<Picture, String> {
    if b.starts_with(b"DDS ") {
        dds(b)
    } else if b.starts_with(b"\xabKTX 11\xbb\r\n\x1a\n") {
        ktx1(b)
    } else if b.starts_with(b"\xabKTX 20\xbb\r\n\x1a\n") {
        ktx2(b)
    } else if b.starts_with(&[0x13, 0xab, 0xa1, 0x5c]) {
        astc_file(b)
    } else if b.starts_with(b"PVR\x03") {
        pvr(b)
    } else if b.starts_with(b"icns") {
        icns(b)
    } else {
        Err("Not a texture or icon file Filescape reads.".into())
    }
}

/// How a texture's pixels are stored.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Enc {
    Bc1,
    Bc2,
    Bc3,
    Bc4,
    Bc5,
    Bc6(bool),
    Bc7,
    Etc1,
    Etc2Rgb,
    Etc2A1,
    Etc2Rgba,
    EacR,
    EacRg,
    Astc(u8, u8),
    Pvrtc(bool),
    /// Uncompressed: bytes per pixel and where R, G, B and A are (None for absent).
    Raw { bpp: u8, r: Option<u8>, g: Option<u8>, b: Option<u8>, a: Option<u8> },
    /// Uncompressed with bit masks (old DDS files): bytes per pixel and the four masks.
    Masks { bpp: u8, m: [u32; 4] },
    /// Half floats, four channels.
    Rgba16F,
    Rgba32F,
}

impl Enc {
    /// Bytes for a `w` × `h` picture, and the block size.
    fn bytes(&self, w: usize, h: usize) -> Option<usize> {
        let blocks = |bw: usize, bh: usize, n: usize| w.div_ceil(bw).checked_mul(h.div_ceil(bh))?.checked_mul(n);
        match self {
            Enc::Bc1 | Enc::Bc4 | Enc::Etc1 | Enc::Etc2Rgb | Enc::Etc2A1 | Enc::EacR => blocks(4, 4, 8),
            Enc::Bc2 | Enc::Bc3 | Enc::Bc5 | Enc::Bc6(_) | Enc::Bc7 | Enc::Etc2Rgba | Enc::EacRg => blocks(4, 4, 16),
            Enc::Astc(bw, bh) => blocks(*bw as usize, *bh as usize, 16),
            Enc::Pvrtc(two) => {
                // PVRTC needs at least 2 × 2 blocks.
                let (bw, bh) = if *two { (8, 4) } else { (4, 4) };
                w.div_ceil(bw).max(2).checked_mul(h.div_ceil(bh).max(2))?.checked_mul(8)
            }
            Enc::Raw { bpp, .. } | Enc::Masks { bpp, .. } => w.checked_mul(h)?.checked_mul(*bpp as usize),
            Enc::Rgba16F => w.checked_mul(h)?.checked_mul(8),
            Enc::Rgba32F => w.checked_mul(h)?.checked_mul(16),
        }
    }

    fn name(&self) -> String {
        match self {
            Enc::Bc1 => "BC1 (DXT1)".into(),
            Enc::Bc2 => "BC2 (DXT3)".into(),
            Enc::Bc3 => "BC3 (DXT5)".into(),
            Enc::Bc4 => "BC4 (one channel)".into(),
            Enc::Bc5 => "BC5 (two channels, often a normal map)".into(),
            Enc::Bc6(_) => "BC6H (HDR)".into(),
            Enc::Bc7 => "BC7".into(),
            Enc::Etc1 => "ETC1".into(),
            Enc::Etc2Rgb => "ETC2 RGB".into(),
            Enc::Etc2A1 => "ETC2 RGB with 1-bit alpha".into(),
            Enc::Etc2Rgba => "ETC2 RGBA".into(),
            Enc::EacR => "EAC R11".into(),
            Enc::EacRg => "EAC RG11".into(),
            Enc::Astc(w, h) => format!("ASTC {w}×{h}"),
            Enc::Pvrtc(two) => format!("PVRTC {} bits per pixel", if *two { 2 } else { 4 }),
            Enc::Raw { bpp, a, .. } => format!("Uncompressed, {} bits per pixel{}", bpp * 8, if a.is_some() { " with alpha" } else { "" }),
            Enc::Masks { bpp, .. } => format!("Uncompressed, {} bits per pixel", bpp * 8),
            Enc::Rgba16F => "16-bit float RGBA (HDR)".into(),
            Enc::Rgba32F => "32-bit float RGBA (HDR)".into(),
        }
    }
}

/// Decode one picture: `w` × `h` from the start of `data`.
fn decode(enc: Enc, data: &[u8], w: u32, h: u32) -> Result<image::RgbaImage, String> {
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return Err(format!("A {w} × {h} picture is too large to preview."));
    }
    let (wu, hu) = (w as usize, h as usize);
    let need = enc.bytes(wu, hu).ok_or("The texture's size is damaged.")?;
    let data = data.get(..need).ok_or("The file ends before the picture does.")?;
    let rgba: Vec<u8> = match enc {
        Enc::Raw { bpp, r, g, b, a } => {
            let get = |px: &[u8], i: Option<u8>, def: u8| i.map_or(def, |i| px[i as usize]);
            data.chunks_exact(bpp as usize)
                .flat_map(|px| {
                    let rv = get(px, r, 0);
                    let gv = if g.is_none() && b.is_none() { rv } else { get(px, g, 0) };
                    let bv = if g.is_none() && b.is_none() { rv } else { get(px, b, 0) };
                    [rv, gv, bv, get(px, a, 255)]
                })
                .collect()
        }
        Enc::Masks { bpp, m } => {
            let chan = |v: u32, mask: u32, def: u8| {
                if mask == 0 {
                    return def;
                }
                let shift = mask.trailing_zeros();
                let max = mask >> shift;
                (((v & mask) >> shift) as u64 * 255 / max as u64) as u8
            };
            data.chunks_exact(bpp as usize)
                .flat_map(|px| {
                    let mut v = [0u8; 4];
                    v[..px.len().min(4)].copy_from_slice(&px[..px.len().min(4)]);
                    let v = u32::from_le_bytes(v);
                    let r = chan(v, m[0], 0);
                    let (g, b) = if m[1] == 0 && m[2] == 0 { (r, r) } else { (chan(v, m[1], 0), chan(v, m[2], 0)) };
                    [r, g, b, chan(v, m[3], 255)]
                })
                .collect()
        }
        Enc::Rgba16F | Enc::Rgba32F => {
            let size = if enc == Enc::Rgba16F { 2 } else { 4 };
            let f = |c: &[u8]| if size == 2 { half(u16::from_le_bytes([c[0], c[1]])) } else { f32::from_le_bytes([c[0], c[1], c[2], c[3]]) };
            // Shown with the sRGB curve, values over 1 clipped.
            let tone = |v: f32| (srgb(v.clamp(0.0, 1.0)) * 255.0).round() as u8;
            data.chunks_exact(size * 4).flat_map(|px| [tone(f(&px[..size])), tone(f(&px[size..2 * size])), tone(f(&px[2 * size..3 * size])), (f(&px[3 * size..]).clamp(0.0, 1.0) * 255.0) as u8]).collect()
        }
        _ => {
            let mut out = vec![0u32; wu * hu];
            let run = || -> Result<(), &'static str> {
                use texture2ddecoder as t;
                match enc {
                    Enc::Bc1 => t::decode_bc1a(data, wu, hu, &mut out),
                    Enc::Bc2 => t::decode_bc2(data, wu, hu, &mut out),
                    Enc::Bc3 => t::decode_bc3(data, wu, hu, &mut out),
                    Enc::Bc4 => t::decode_bc4(data, wu, hu, &mut out),
                    Enc::Bc5 => t::decode_bc5(data, wu, hu, &mut out),
                    Enc::Bc6(signed) => t::decode_bc6(data, wu, hu, &mut out, signed),
                    Enc::Bc7 => t::decode_bc7(data, wu, hu, &mut out),
                    Enc::Etc1 => t::decode_etc1(data, wu, hu, &mut out),
                    Enc::Etc2Rgb => t::decode_etc2_rgb(data, wu, hu, &mut out),
                    Enc::Etc2A1 => t::decode_etc2_rgba1(data, wu, hu, &mut out),
                    Enc::Etc2Rgba => t::decode_etc2_rgba8(data, wu, hu, &mut out),
                    Enc::EacR => t::decode_eacr(data, wu, hu, &mut out),
                    Enc::EacRg => t::decode_eacrg(data, wu, hu, &mut out),
                    Enc::Astc(bw, bh) => t::decode_astc(data, wu, hu, bw as usize, bh as usize, &mut out),
                    Enc::Pvrtc(two) => t::decode_pvrtc(data, wu, hu, &mut out, two),
                    _ => Err("unsupported"),
                }
            };
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)) {
                Ok(Ok(())) => {}
                Ok(Err(e)) => return Err(format!("Couldn't decode the texture: {e}")),
                Err(_) => return Err("Couldn't decode the texture: it's damaged.".into()),
            }
            // texture2ddecoder gives BGRA in each u32's bytes (little-endian).
            out.iter().flat_map(|p| { let [b, g, r, a] = p.to_le_bytes(); [r, g, b, a] }).collect()
        }
    };
    image::RgbaImage::from_raw(w, h, rgba).ok_or_else(|| "Couldn't decode the texture.".into())
}

fn half(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = ((h >> 10) & 0x1f) as i32;
    let frac = (h & 0x3ff) as f32;
    match exp {
        0 => sign * frac * 2f32.powi(-24),
        31 => sign * f32::INFINITY,
        _ => sign * (1.0 + frac / 1024.0) * 2f32.powi(exp - 15),
    }
}

fn srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

fn u32le(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |s| u32::from_le_bytes(s.try_into().unwrap()))
}

fn u64le(b: &[u8], at: usize) -> u64 {
    b.get(at..at + 8).map_or(0, |s| u64::from_le_bytes(s.try_into().unwrap()))
}

/// The details every texture gets.
fn texture_facts(container: &str, enc: Enc, srgb: bool, w: u32, h: u32, depth: u32, levels: u32, faces: u32, layers: u32) -> (Vec<(&'static str, String)>, String) {
    let _ = (w, h);
    let mut facts = vec![("Format", format!("{container}{}", if srgb { ", sRGB colours" } else { "" }))];
    if depth > 1 {
        facts.push(("Depth", format!("{depth} slices")));
    }
    if levels > 1 {
        facts.push(("Mipmaps", format!("{levels} levels")));
    }
    if faces == 6 {
        facts.push(("Cube map", "6 faces".into()));
    }
    if layers > 1 {
        facts.push(("Layers", layers.to_string()));
    }
    let mut parts = vec![enc.name()];
    if levels > 1 {
        parts.push("largest mipmap".into());
    }
    if faces == 6 {
        parts.push("first face".into());
    }
    if layers > 1 {
        parts.push("first layer".into());
    }
    if depth > 1 {
        parts.push("first slice".into());
    }
    (facts, parts.join(", "))
}

// ---------------------------------------------------------------------------------------------
// DDS.

/// A DXGI format number's encoding, and whether it's sRGB.
fn dxgi(f: u32) -> Option<(Enc, bool)> {
    let raw = |r, g, b, a| Enc::Raw { bpp: 4, r: Some(r), g: Some(g), b: Some(b), a };
    Some(match f {
        2 => (Enc::Rgba32F, false),
        10 => (Enc::Rgba16F, false),
        28 => (raw(0, 1, 2, Some(3)), false),
        29 => (raw(0, 1, 2, Some(3)), true),
        87 => (raw(2, 1, 0, Some(3)), false),
        91 => (raw(2, 1, 0, Some(3)), true),
        88 => (raw(2, 1, 0, None), false),
        93 => (raw(2, 1, 0, None), true),
        61 => (Enc::Raw { bpp: 1, r: Some(0), g: None, b: None, a: None }, false),
        65 => (Enc::Raw { bpp: 1, r: None, g: None, b: None, a: Some(0) }, false),
        49 => (Enc::Raw { bpp: 2, r: Some(0), g: Some(1), b: None, a: None }, false),
        70 | 71 => (Enc::Bc1, false),
        72 => (Enc::Bc1, true),
        73 | 74 => (Enc::Bc2, false),
        75 => (Enc::Bc2, true),
        76 | 77 => (Enc::Bc3, false),
        78 => (Enc::Bc3, true),
        79..=81 => (Enc::Bc4, false),
        82..=84 => (Enc::Bc5, false),
        94 | 95 => (Enc::Bc6(false), false),
        96 => (Enc::Bc6(true), false),
        97 | 98 => (Enc::Bc7, false),
        99 => (Enc::Bc7, true),
        _ => return None,
    })
}

fn dds(b: &[u8]) -> Result<Picture, String> {
    if b.len() < 128 {
        return Err("The DDS file is too short.".into());
    }
    let h = u32le(b, 12);
    let w = u32le(b, 16);
    let depth = u32le(b, 24).max(1);
    let levels = u32le(b, 28).max(1);
    let pf_flags = u32le(b, 80);
    let four = &b[84..88];
    let caps2 = u32le(b, 112);
    let mut faces = if caps2 & 0x200 != 0 { 6 } else { 1 };
    let mut layers = 1;
    let mut at = 128;
    let (enc, srgb) = if pf_flags & 4 != 0 {
        match four {
            b"DXT1" => (Enc::Bc1, false),
            b"DXT2" | b"DXT3" => (Enc::Bc2, false),
            b"DXT4" | b"DXT5" => (Enc::Bc3, false),
            b"ATI1" | b"BC4U" | b"BC4S" => (Enc::Bc4, false),
            b"ATI2" | b"BC5U" | b"BC5S" => (Enc::Bc5, false),
            b"DX10" => {
                let f = u32le(b, 128);
                if u32le(b, 136) & 4 != 0 {
                    faces = 6;
                }
                layers = u32le(b, 140).max(1);
                at = 148;
                dxgi(f).ok_or_else(|| format!("This DDS file's format (DXGI {f}) isn't one Filescape decodes."))?
            }
            _ if u32::from_le_bytes(four.try_into().unwrap()) == 113 => (Enc::Rgba16F, false),
            _ if u32::from_le_bytes(four.try_into().unwrap()) == 116 => (Enc::Rgba32F, false),
            _ => return Err(format!("This DDS file's compression ({}) isn't one Filescape decodes.", String::from_utf8_lossy(four))),
        }
    } else {
        let bits = u32le(b, 88);
        if !matches!(bits, 8 | 16 | 24 | 32) {
            return Err("This DDS file's pixel layout isn't one Filescape decodes.".into());
        }
        let alpha = if pf_flags & 1 != 0 || pf_flags & 2 != 0 { u32le(b, 104) } else { 0 };
        (Enc::Masks { bpp: (bits / 8) as u8, m: [u32le(b, 92), u32le(b, 96), u32le(b, 100), alpha] }, false)
    };
    let image = decode(enc, &b[at.min(b.len())..], w, h)?;
    let (facts, info) = texture_facts("DDS", enc, srgb, w, h, depth, levels, faces, layers);
    Ok(Picture { image, facts, info })
}

// ---------------------------------------------------------------------------------------------
// KTX 1 and 2.

/// An OpenGL internal format's encoding.
fn gl(internal: u32, format: u32, ty: u32) -> Option<(Enc, bool)> {
    Some(match internal {
        0x83F0 | 0x83F1 => (Enc::Bc1, false),
        0x8C4C | 0x8C4D => (Enc::Bc1, true),
        0x83F2 => (Enc::Bc2, false),
        0x8C4E => (Enc::Bc2, true),
        0x83F3 => (Enc::Bc3, false),
        0x8C4F => (Enc::Bc3, true),
        0x8DBB | 0x8DBC => (Enc::Bc4, false),
        0x8DBD | 0x8DBE => (Enc::Bc5, false),
        0x8E8C => (Enc::Bc7, false),
        0x8E8D => (Enc::Bc7, true),
        0x8E8E => (Enc::Bc6(true), false),
        0x8E8F => (Enc::Bc6(false), false),
        0x8D64 => (Enc::Etc1, false),
        0x9274 => (Enc::Etc2Rgb, false),
        0x9275 => (Enc::Etc2Rgb, true),
        0x9276 => (Enc::Etc2A1, false),
        0x9277 => (Enc::Etc2A1, true),
        0x9278 => (Enc::Etc2Rgba, false),
        0x9279 => (Enc::Etc2Rgba, true),
        0x9270 | 0x9271 => (Enc::EacR, false),
        0x9272 | 0x9273 => (Enc::EacRg, false),
        0x8C00 | 0x8C02 => (Enc::Pvrtc(false), false),
        0x8C01 | 0x8C03 => (Enc::Pvrtc(true), false),
        0x93B0..=0x93BD | 0x93D0..=0x93DD => {
            let i = (internal & 0xf) as usize;
            let (bw, bh) = ASTC_BLOCKS[i];
            (Enc::Astc(bw, bh), internal >= 0x93D0)
        }
        // Uncompressed bytes.
        _ if ty == 0x1401 => {
            let srgb = matches!(internal, 0x8C41 | 0x8C43);
            let enc = match format {
                0x1908 => Enc::Raw { bpp: 4, r: Some(0), g: Some(1), b: Some(2), a: Some(3) },
                0x80E1 => Enc::Raw { bpp: 4, r: Some(2), g: Some(1), b: Some(0), a: Some(3) },
                0x1907 => Enc::Raw { bpp: 3, r: Some(0), g: Some(1), b: Some(2), a: None },
                0x1903 | 0x1909 => Enc::Raw { bpp: 1, r: Some(0), g: None, b: None, a: None },
                0x8227 => Enc::Raw { bpp: 2, r: Some(0), g: Some(1), b: None, a: None },
                0x190A => Enc::Raw { bpp: 2, r: Some(0), g: None, b: None, a: Some(1) },
                _ => return None,
            };
            (enc, srgb)
        }
        _ if ty == 0x140B && format == 0x1908 => (Enc::Rgba16F, false),
        _ if ty == 0x1406 && format == 0x1908 => (Enc::Rgba32F, false),
        _ => return None,
    })
}

/// ASTC block sizes in the order the formats number them.
const ASTC_BLOCKS: [(u8, u8); 14] = [(4, 4), (5, 4), (5, 5), (6, 5), (6, 6), (8, 5), (8, 6), (8, 8), (10, 5), (10, 6), (10, 8), (10, 10), (12, 10), (12, 12)];

fn ktx1(b: &[u8]) -> Result<Picture, String> {
    if b.len() < 64 {
        return Err("The KTX file is too short.".into());
    }
    let big = u32le(b, 12) == 0x0102_0304;
    let u = |at: usize| if big { b.get(at..at + 4).map_or(0, |s| u32::from_be_bytes(s.try_into().unwrap())) } else { u32le(b, at) };
    let (ty, format, internal) = (u(16), u(24), u(28));
    let (w, h, depth) = (u(36), u(40).max(1), u(44).max(1));
    let (layers, faces, levels, kv) = (u(48).max(1), u(52).max(1), u(56).max(1), u(60) as usize);
    if big && ty != 0x1401 && ty != 0 {
        return Err("This KTX file stores big-endian data, which Filescape doesn't decode.".into());
    }
    let (enc, srgb) = gl(internal, format, ty).ok_or_else(|| format!("This KTX file's format (0x{internal:04X}) isn't one Filescape decodes."))?;
    let at = 64usize.checked_add(kv).ok_or("The KTX file is damaged.")? + 4;
    let image = decode(enc, b.get(at..).ok_or("The file ends before the picture does.")?, w, h)?;
    let (facts, info) = texture_facts("KTX", enc, srgb, w, h, depth, levels, faces, layers);
    Ok(Picture { image, facts, info })
}

/// A Vulkan format number's encoding.
fn vk(f: u32) -> Option<(Enc, bool)> {
    let rgba = Enc::Raw { bpp: 4, r: Some(0), g: Some(1), b: Some(2), a: Some(3) };
    let bgra = Enc::Raw { bpp: 4, r: Some(2), g: Some(1), b: Some(0), a: Some(3) };
    Some(match f {
        9 => (Enc::Raw { bpp: 1, r: Some(0), g: None, b: None, a: None }, false),
        16 => (Enc::Raw { bpp: 2, r: Some(0), g: Some(1), b: None, a: None }, false),
        23 => (Enc::Raw { bpp: 3, r: Some(0), g: Some(1), b: Some(2), a: None }, false),
        29 => (Enc::Raw { bpp: 3, r: Some(0), g: Some(1), b: Some(2), a: None }, true),
        37 => (rgba, false),
        43 => (rgba, true),
        44 => (bgra, false),
        50 => (bgra, true),
        97 => (Enc::Rgba16F, false),
        109 => (Enc::Rgba32F, false),
        131 | 133 => (Enc::Bc1, false),
        132 | 134 => (Enc::Bc1, true),
        135 => (Enc::Bc2, false),
        136 => (Enc::Bc2, true),
        137 => (Enc::Bc3, false),
        138 => (Enc::Bc3, true),
        139 | 140 => (Enc::Bc4, false),
        141 | 142 => (Enc::Bc5, false),
        143 => (Enc::Bc6(false), false),
        144 => (Enc::Bc6(true), false),
        145 => (Enc::Bc7, false),
        146 => (Enc::Bc7, true),
        147 => (Enc::Etc2Rgb, false),
        148 => (Enc::Etc2Rgb, true),
        149 => (Enc::Etc2A1, false),
        150 => (Enc::Etc2A1, true),
        151 => (Enc::Etc2Rgba, false),
        152 => (Enc::Etc2Rgba, true),
        153 | 154 => (Enc::EacR, false),
        155 | 156 => (Enc::EacRg, false),
        157..=184 => {
            let i = (f - 157) as usize;
            let (bw, bh) = ASTC_BLOCKS[i / 2];
            (Enc::Astc(bw, bh), i % 2 == 1)
        }
        1_000_054_000..=1_000_054_007 => {
            let two = matches!(f % 4, 0 | 2);
            (Enc::Pvrtc(two), f >= 1_000_054_004)
        }
        _ => return None,
    })
}

fn ktx2(b: &[u8]) -> Result<Picture, String> {
    if b.len() < 104 {
        return Err("The KTX2 file is too short.".into());
    }
    let format = u32le(b, 12);
    let (w, h, depth) = (u32le(b, 20), u32le(b, 24).max(1), u32le(b, 28).max(1));
    let (layers, faces, levels, scheme) = (u32le(b, 32).max(1), u32le(b, 36).max(1), u32le(b, 40).max(1), u32le(b, 44));
    let (off, len, raw_len) = (u64le(b, 80) as usize, u64le(b, 88) as usize, u64le(b, 96));
    let mut facts_extra = Vec::new();
    let scheme_word = match scheme {
        0 => None,
        1 => Some("BasisLZ"),
        2 => Some("Zstandard"),
        3 => Some("zlib"),
        _ => Some("an unknown scheme"),
    };
    if let Some(s) = scheme_word {
        facts_extra.push(("Supercompression", s.to_string()));
    }
    let Some((enc, srgb)) = vk(format) else {
        let why = if format == 0 { "It's a Basis Universal texture, which needs transcoding first" } else { "Its format isn't one Filescape decodes" };
        return Err(format!("{why} (KTX2, Vulkan format {format})."));
    };
    let level = b.get(off..off.checked_add(len).ok_or("The KTX2 file is damaged.")?).ok_or("The file ends before the picture does.")?;
    let unpacked;
    let data: &[u8] = match scheme {
        0 => level,
        2 => {
            let mut out = Vec::new();
            let mut d = ruzstd::decoding::StreamingDecoder::new(level).map_err(|e| format!("Couldn't unpack the texture: {e}"))?;
            (&mut d).take(raw_len.min(MAX_FILE)).read_to_end(&mut out).map_err(|e| format!("Couldn't unpack the texture: {e}"))?;
            unpacked = out;
            &unpacked
        }
        3 => {
            let mut out = Vec::new();
            flate2::read::ZlibDecoder::new(level).take(raw_len.min(MAX_FILE)).read_to_end(&mut out).map_err(|e| format!("Couldn't unpack the texture: {e}"))?;
            unpacked = out;
            &unpacked
        }
        _ => return Err(format!("This KTX2 file is packed with {}, which Filescape doesn't unpack.", scheme_word.unwrap_or("?"))),
    };
    let image = decode(enc, data, w, h)?;
    let (mut facts, info) = texture_facts("KTX2", enc, srgb, w, h, depth, levels, faces, layers);
    facts.extend(facts_extra);
    Ok(Picture { image, facts, info })
}

// ---------------------------------------------------------------------------------------------
// ASTC and PVR files.

fn astc_file(b: &[u8]) -> Result<Picture, String> {
    if b.len() < 16 {
        return Err("The ASTC file is too short.".into());
    }
    let (bw, bh, bd) = (b[4], b[5], b[6]);
    if !ASTC_BLOCKS.contains(&(bw, bh)) || bd != 1 {
        return Err(format!("ASTC blocks of {bw}×{bh}×{bd} aren't ones Filescape decodes."));
    }
    let side = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], 0]);
    let (w, h, d) = (side(7), side(10), side(13).max(1));
    let enc = Enc::Astc(bw, bh);
    let image = decode(enc, &b[16..], w, h)?;
    let (facts, info) = texture_facts("ASTC file", enc, false, w, h, d, 1, 1, 1);
    Ok(Picture { image, facts, info })
}

fn pvr(b: &[u8]) -> Result<Picture, String> {
    if b.len() < 52 {
        return Err("The PVR file is too short.".into());
    }
    let pf = u64le(b, 8);
    let srgb = u32le(b, 16) == 1;
    let (h, w, depth) = (u32le(b, 24), u32le(b, 28), u32le(b, 32).max(1));
    let (layers, faces, levels, meta) = (u32le(b, 36).max(1), u32le(b, 40).max(1), u32le(b, 44).max(1), u32le(b, 48) as usize);
    let enc = if pf >> 32 != 0 {
        // Uncompressed: channel names in the low four bytes, bits per channel in the high.
        let names = (pf as u32).to_le_bytes();
        let bits = ((pf >> 32) as u32).to_le_bytes();
        let n = names.iter().take_while(|c| **c != 0).count();
        if bits[..n].iter().any(|&b| b != 8) {
            return Err("This PVR file's pixel layout isn't one Filescape decodes.".into());
        }
        let at = |c: u8| names[..n].iter().position(|&x| x == c).map(|i| i as u8);
        Enc::Raw { bpp: n as u8, r: at(b'r').or(at(b'l')), g: at(b'g'), b: at(b'b'), a: at(b'a') }
    } else {
        match pf {
            0 | 1 => Enc::Pvrtc(true),
            2 | 3 => Enc::Pvrtc(false),
            6 => Enc::Etc1,
            7 | 8 => Enc::Bc1,
            9 | 10 => Enc::Bc2,
            11 | 12 => Enc::Bc3,
            13 => Enc::Bc4,
            14 => Enc::Bc5,
            15 => Enc::Bc7,
            22 => Enc::Etc2Rgb,
            23 => Enc::Etc2Rgba,
            24 => Enc::Etc2A1,
            25 => Enc::EacR,
            26 => Enc::EacRg,
            27..=40 => {
                let (bw, bh) = ASTC_BLOCKS[(pf - 27) as usize];
                Enc::Astc(bw, bh)
            }
            _ => return Err(format!("This PVR file's format ({pf}) isn't one Filescape decodes.")),
        }
    };
    let at = 52usize.checked_add(meta).ok_or("The PVR file is damaged.")?;
    let image = decode(enc, b.get(at..).ok_or("The file ends before the picture does.")?, w, h)?;
    let (facts, info) = texture_facts("PVR", enc, srgb, w, h, depth, levels, faces, layers);
    Ok(Picture { image, facts, info })
}

// ---------------------------------------------------------------------------------------------
// Apple icons.

/// Apple's PackBits-style run-length coding in icon files: a byte under 0x80 is followed by
/// that many plus one literal bytes; one at 0x80 or over repeats the next byte (it − 125) times.
fn unrle(data: &[u8], want: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(want);
    let mut i = 0;
    while out.len() < want && i < data.len() {
        let n = data[i] as usize;
        i += 1;
        if n < 0x80 {
            out.extend_from_slice(data.get(i..i + n + 1)?);
            i += n + 1;
        } else {
            let v = *data.get(i)?;
            i += 1;
            out.extend(std::iter::repeat_n(v, n - 125));
        }
    }
    (out.len() >= want).then(|| {
        out.truncate(want);
        out
    })
}

/// One entry in an icon file.
struct IconEntry<'a> {
    kind: [u8; 4],
    body: &'a [u8],
}

/// An entry's pixel size, whether it's a Retina (@2x) entry, and how it's stored.
fn icon_kind(k: &[u8; 4]) -> Option<(u32, bool, &'static str)> {
    Some(match k {
        b"icp4" => (16, false, "png"),
        b"icp5" => (32, false, "png"),
        b"icp6" => (64, false, "png"),
        b"ic07" => (128, false, "png"),
        b"ic08" => (256, false, "png"),
        b"ic09" => (512, false, "png"),
        b"ic10" => (1024, true, "png"),
        b"ic11" => (32, true, "png"),
        b"ic12" => (64, true, "png"),
        b"ic13" => (256, true, "png"),
        b"ic14" => (512, true, "png"),
        b"ic04" => (16, false, "argb"),
        b"ic05" => (32, false, "argb"),
        b"is32" => (16, false, "rle"),
        b"il32" => (32, false, "rle"),
        b"ih32" => (48, false, "rle"),
        b"it32" => (128, false, "rle"),
        _ => return None,
    })
}

fn icon_image(e: &IconEntry, all: &[IconEntry]) -> Option<image::RgbaImage> {
    let (px, _, how) = icon_kind(&e.kind)?;
    match how {
        "png" if e.body.starts_with(b"\x89PNG") => image::load_from_memory_with_format(e.body, image::ImageFormat::Png).ok().map(|i| i.into_rgba8()),
        "png" => crate::sciimage::jpeg2000(e.body, 2048).ok(),
        "argb" => {
            let n = (px * px) as usize;
            let planes = unrle(e.body.strip_prefix(b"ARGB")?, n * 4)?;
            let rgba = (0..n).flat_map(|i| [planes[n + i], planes[2 * n + i], planes[3 * n + i], planes[i]]).collect();
            image::RgbaImage::from_raw(px, px, rgba)
        }
        _ => {
            let n = (px * px) as usize;
            let body = if &e.kind == b"it32" { e.body.get(4..)? } else { e.body };
            // Uncompressed when the size is exact, run-length coded otherwise.
            let planes = if body.len() == n * 4 { body.chunks_exact(4).flat_map(|p| [p[1], p[2], p[3]]).collect::<Vec<_>>().pipe_planes(n) } else { unrle(body, n * 3)? };
            let mask_kind: &[u8; 4] = match &e.kind {
                b"is32" => b"s8mk",
                b"il32" => b"l8mk",
                b"ih32" => b"h8mk",
                _ => b"t8mk",
            };
            let mask = all.iter().find(|m| &m.kind == mask_kind).map(|m| m.body).filter(|m| m.len() >= n);
            let rgba = (0..n).flat_map(|i| [planes[i], planes[n + i], planes[2 * n + i], mask.map_or(255, |m| m[i])]).collect();
            image::RgbaImage::from_raw(px, px, rgba)
        }
    }
}

trait Planes {
    fn pipe_planes(self, n: usize) -> Vec<u8>;
}
impl Planes for Vec<u8> {
    /// Interleaved RGB to three planes.
    fn pipe_planes(self, n: usize) -> Vec<u8> {
        let mut out = vec![0; n * 3];
        for (i, p) in self.chunks_exact(3).enumerate().take(n) {
            out[i] = p[0];
            out[n + i] = p[1];
            out[2 * n + i] = p[2];
        }
        out
    }
}

fn icns(b: &[u8]) -> Result<Picture, String> {
    let mut entries = Vec::new();
    let mut at = 8;
    while at + 8 <= b.len() && entries.len() < 256 {
        let kind: [u8; 4] = b[at..at + 4].try_into().unwrap();
        let len = u32::from_be_bytes(b[at + 4..at + 8].try_into().unwrap()) as usize;
        if len < 8 || at + len > b.len() {
            break;
        }
        entries.push(IconEntry { kind, body: &b[at + 8..at + len] });
        at += len;
    }
    // The largest entry that decodes.
    let mut sized: Vec<(u32, bool, &IconEntry)> = entries.iter().filter_map(|e| icon_kind(&e.kind).map(|(px, two, _)| (px, two, e))).collect();
    sized.sort_by_key(|(px, two, _)| std::cmp::Reverse((*px, *two)));
    let (px, image) = sized.iter().find_map(|(px, _, e)| icon_image(e, &entries).map(|i| (*px, i))).ok_or("This icon file has no picture Filescape can read.")?;
    let mut sizes: Vec<String> = sized
        .iter()
        .map(|(px, two, _)| if *two { format!("{}@2x", px / 2) } else { px.to_string() })
        .collect();
    sizes.dedup();
    sizes.reverse();
    let mut facts = vec![("Format", "Apple icon (.icns)".into()), ("Sizes", sizes.join(", "))];
    if entries.iter().any(|e| &e.kind == b"icnV") {
        facts.push(("Made by", "Icon Composer or iconutil".into()));
    }
    if entries.iter().any(|e| &e.kind == b"sbtp" || &e.kind == b"slct") {
        facts.push(("Variants", "Template or selected versions included".into()));
    }
    let info = format!("The {px} × {px} picture, the largest of {}", sized.len());
    Ok(Picture { image, facts, info })
}

// ---------------------------------------------------------------------------------------------
// Xcode asset catalogs.

/// One item in an asset catalog.
pub struct Asset {
    pub name: String,
    /// "Image", "App icon", "Colour", "Symbol", "Data".
    pub kind: &'static str,
    /// Its picture, made small.
    pub picture: Option<image::RgbaImage>,
    /// A colour set's colour.
    pub colour: Option<[u8; 4]>,
}

/// An asset catalog's items, and details.
pub struct Catalog {
    pub assets: Vec<Asset>,
    pub facts: Vec<(&'static str, String)>,
    /// More items than were read.
    pub more: usize,
}

/// The most items read from a catalog.
const MAX_ASSETS: usize = 400;
/// The side pictures are made for the grid.
const CELL: u32 = 128;

pub fn is_catalog(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".xcassets")
}

/// A colour component in an asset catalog: "0.5", "128" or "0x80".
fn component(v: &serde_json::Value) -> Option<f32> {
    let s = match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        _ => return None,
    };
    let s = s.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return u8::from_str_radix(hex, 16).ok().map(|v| v as f32 / 255.0);
    }
    let v: f32 = s.parse().ok()?;
    Some(if s.contains('.') { v } else { v / 255.0 })
}

fn set_colour(dir: &Path) -> Option<[u8; 4]> {
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("Contents.json")).ok()?).ok()?;
    let colours = json.get("colors")?.as_array()?;
    // The plain (light, any device) colour first.
    let c = colours.iter().find(|c| c.get("appearances").is_none()).or_else(|| colours.first())?;
    let comps = c.get("color")?.get("components")?;
    let get = |k: &str| comps.get(k).and_then(component);
    let (r, g, b) = match (get("red"), get("green"), get("blue")) {
        (Some(r), Some(g), Some(b)) => (r, g, b),
        _ => {
            let w = get("white")?;
            (w, w, w)
        }
    };
    let a = get("alpha").unwrap_or(1.0);
    Some([r, g, b, a].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8))
}

/// The best picture in an image or icon set: the largest scale that reads.
fn set_picture(dir: &Path) -> Option<image::RgbaImage> {
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("Contents.json")).ok()?).ok()?;
    let images = json.get("images")?.as_array()?;
    let mut files: Vec<(f32, String)> = images
        .iter()
        .filter_map(|i| {
            let f = i.get("filename")?.as_str()?;
            // Only plain names: a set's files are inside it.
            if f.contains('/') || f.contains('\\') || f.starts_with('.') {
                return None;
            }
            let scale: f32 = i.get("scale").and_then(|s| s.as_str()).and_then(|s| s.trim_end_matches('x').parse().ok()).unwrap_or(1.0);
            let size: f32 = i.get("size").and_then(|s| s.as_str()).and_then(|s| s.split('x').next()?.parse().ok()).unwrap_or(1.0);
            Some((scale * size, f.to_string()))
        })
        .collect();
    files.sort_by(|a, b| b.0.total_cmp(&a.0));
    files.iter().find_map(|(_, f)| {
        let p = dir.join(f);
        let meta = std::fs::symlink_metadata(&p).ok()?;
        if !meta.is_file() || meta.len() > 64 << 20 {
            return None;
        }
        let lower = f.to_ascii_lowercase();
        let img = if lower.ends_with(".svg") {
            let d = crate::svg::render(&p, CELL * 2).ok()?;
            image::RgbaImage::from_raw(d.width, d.height, d.rgba)?
        } else if lower.ends_with(".pdf") {
            return None;
        } else {
            image::open(&p).ok()?.into_rgba8()
        };
        Some(if img.width() > CELL * 2 || img.height() > CELL * 2 { image::DynamicImage::ImageRgba8(img).thumbnail(CELL * 2, CELL * 2).into_rgba8() } else { img })
    })
}

/// Read an Xcode asset catalog: its sets, with pictures and colours. Groups (folders inside it)
/// are walked; symbolic links aren't followed.
pub fn catalog(path: &Path) -> Result<Catalog, String> {
    let mut assets = Vec::new();
    let mut more = 0;
    let mut counts = std::collections::BTreeMap::<&str, usize>::new();
    let mut stack = vec![(path.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let mut entries: Vec<_> = std::fs::read_dir(&dir).map_err(|e| format!("Couldn't read it: {e}"))?.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        let mut groups = Vec::new();
        for e in entries {
            let Ok(ft) = e.file_type() else { continue };
            if !ft.is_dir() {
                continue;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            let (stem, ext) = name.rsplit_once('.').map_or((name.as_str(), ""), |(s, x)| (s, x));
            let kind = match ext.to_ascii_lowercase().as_str() {
                "imageset" => "Image",
                "appiconset" => "App icon",
                "iconset" | "brandassets" | "imagestack" => "Icon",
                "colorset" => "Colour",
                "symbolset" => "Symbol",
                "dataset" => "Data",
                "textureset" | "cubetextureset" | "spriteatlas" => "Texture",
                "" => {
                    if depth < 8 {
                        groups.push((e.path(), depth + 1));
                    }
                    continue;
                }
                _ => "Other",
            };
            *counts.entry(kind).or_default() += 1;
            if assets.len() >= MAX_ASSETS {
                more += 1;
                continue;
            }
            let p = e.path();
            let (picture, colour) = match kind {
                "Colour" => (None, set_colour(&p)),
                "Image" | "App icon" => (set_picture(&p), None),
                _ => (None, None),
            };
            assets.push(Asset { name: stem.to_string(), kind, picture, colour });
        }
        // Depth first, in name order.
        stack.extend(groups.into_iter().rev());
    }
    if assets.is_empty() {
        return Err("This asset catalog is empty.".into());
    }
    let words = |k: &str, n: usize| {
        let noun = match k {
            "Image" => "image",
            "App icon" => "app icon",
            "Icon" => "icon",
            "Colour" => "colour",
            "Symbol" => "symbol",
            "Data" => "data set",
            "Texture" => "texture",
            _ => "other set",
        };
        format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
    };
    let facts = vec![("Format", "Xcode asset catalog".into()), ("Contents", counts.iter().map(|(k, n)| words(k, *n)).collect::<Vec<_>>().join(", "))];
    Ok(Catalog { assets, facts, more })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dds_header(w: u32, h: u32, four: &[u8; 4]) -> Vec<u8> {
        let mut b = vec![0u8; 128];
        b[..4].copy_from_slice(b"DDS ");
        b[4..8].copy_from_slice(&124u32.to_le_bytes());
        b[12..16].copy_from_slice(&h.to_le_bytes());
        b[16..20].copy_from_slice(&w.to_le_bytes());
        b[76..80].copy_from_slice(&32u32.to_le_bytes());
        b[80..84].copy_from_slice(&4u32.to_le_bytes());
        b[84..88].copy_from_slice(four);
        b
    }

    #[test]
    fn reads_dds() {
        // One BC1 block: colour 0 pure red, colour 1 pure blue, every pixel index 0.
        let mut b = dds_header(4, 4, b"DXT1");
        b.extend([0x00, 0xf8, 0x1f, 0x00, 0, 0, 0, 0]);
        let p = parse(&b).unwrap();
        assert_eq!(p.image.get_pixel(1, 1).0, [255, 0, 0, 255]);
        assert_eq!((p.facts[0].1.as_str(), p.info.as_str()), ("DDS", "BC1 (DXT1)"));
        // Too short: an error, not a panic.
        assert!(parse(&b[..130]).is_err());
        // Uncompressed 32-bit BGRA with masks.
        let mut b = dds_header(2, 1, &[0; 4]);
        b[80..84].copy_from_slice(&0x41u32.to_le_bytes());
        b[88..92].copy_from_slice(&32u32.to_le_bytes());
        b[92..96].copy_from_slice(&0x00ff_0000u32.to_le_bytes());
        b[96..100].copy_from_slice(&0x0000_ff00u32.to_le_bytes());
        b[100..104].copy_from_slice(&0x0000_00ffu32.to_le_bytes());
        b[104..108].copy_from_slice(&0xff00_0000u32.to_le_bytes());
        b.extend([10, 20, 30, 40, 1, 2, 3, 4]);
        let p = parse(&b).unwrap();
        assert_eq!(p.image.get_pixel(0, 0).0, [30, 20, 10, 40]);
        // A huge declared size is refused before anything is allocated.
        let mut b = dds_header(1 << 20, 1 << 20, b"DXT1");
        b.extend([0; 8]);
        assert!(parse(&b).unwrap_err().contains("too large"));
    }

    #[test]
    fn reads_ktx_and_astc() {
        // KTX 1, 2 × 2 RGBA bytes.
        let mut b = b"\xabKTX 11\xbb\r\n\x1a\n".to_vec();
        for v in [0x0403_0201u32, 0x1401, 1, 0x1908, 0x8058, 0x1908, 2, 2, 0, 0, 1, 1, 16] {
            b.extend(v.to_le_bytes());
        }
        b.extend([0; 16]);
        b.extend(16u32.to_le_bytes());
        b.extend([255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 9, 9, 9, 128]);
        let p = parse(&b).unwrap();
        assert_eq!(p.image.get_pixel(1, 1).0, [9, 9, 9, 128]);
        assert_eq!(p.facts[0].1, "KTX");
        assert!(p.info.starts_with("Uncompressed, 32 bits"));

        // An ASTC file: one 4×4 void-extent block of solid colour (all channels 0xffff).
        let mut a = vec![0x13, 0xab, 0xa1, 0x5c, 4, 4, 1, 4, 0, 0, 4, 0, 0, 1, 0, 0];
        a.extend([0xfc, 0xfd, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]);
        let p = parse(&a).unwrap();
        assert_eq!((p.image.width(), p.image.height()), (4, 4));
        assert_eq!(p.image.get_pixel(2, 2).0, [255, 255, 255, 255]);
    }

    #[test]
    fn reads_icns() {
        // A legacy 16 × 16 icon: is32 run-length coded planes, all red, and an s8mk mask.
        let mut planes = Vec::new();
        for v in [200u8, 10, 20] {
            // 256 bytes each: two runs of 128.
            planes.extend([0xff, v, 0xff, v]);
        }
        let entry = |k: &[u8; 4], body: &[u8], out: &mut Vec<u8>| {
            out.extend(k);
            out.extend(((body.len() + 8) as u32).to_be_bytes());
            out.extend(body);
        };
        let mut body = Vec::new();
        entry(b"is32", &planes, &mut body);
        entry(b"s8mk", &[128u8; 256], &mut body);
        let mut b = b"icns".to_vec();
        b.extend(((body.len() + 8) as u32).to_be_bytes());
        b.extend(body);
        let p = parse(&b).unwrap();
        assert_eq!(p.image.get_pixel(5, 5).0, [200, 10, 20, 128]);
        assert!(p.facts.iter().any(|(k, v)| *k == "Sizes" && v == "16"));
        // Damaged run-length data: an error.
        let mut bad = b"icns".to_vec();
        bad.extend(20u32.to_be_bytes());
        bad.extend(b"is32");
        bad.extend(12u32.to_be_bytes());
        bad.extend([0x05, 1, 2, 3]);
        assert!(parse(&bad).is_err());
    }

    #[test]
    fn reads_asset_catalogs() {
        let root = std::env::temp_dir().join(format!("fs-xcassets-{}", std::process::id())).join("Assets.xcassets");
        let _ = std::fs::remove_dir_all(&root);
        let set = root.join("Brand/Logo.imageset");
        std::fs::create_dir_all(&set).unwrap();
        image::RgbaImage::from_pixel(8, 8, image::Rgba([0, 128, 255, 255])).save(set.join("logo@2x.png")).unwrap();
        std::fs::write(set.join("Contents.json"), r#"{"images":[{"idiom":"universal","scale":"1x"},{"filename":"logo@2x.png","idiom":"universal","scale":"2x"},{"filename":"../../escape.png","scale":"3x"}]}"#).unwrap();
        let col = root.join("Accent.colorset");
        std::fs::create_dir_all(&col).unwrap();
        std::fs::write(col.join("Contents.json"), r#"{"colors":[{"color":{"color-space":"srgb","components":{"red":"0xFF","green":"0.500","blue":"0","alpha":"1.000"}},"idiom":"universal"}]}"#).unwrap();
        let c = catalog(&root).unwrap();
        assert_eq!(c.assets.len(), 2);
        assert_eq!(c.assets[0].name, "Accent");
        assert_eq!(c.assets[0].colour, Some([255, 128, 0, 255]));
        assert_eq!(c.assets[1].name, "Logo");
        assert_eq!(c.assets[1].picture.as_ref().unwrap().get_pixel(0, 0).0, [0, 128, 255, 255]);
        assert!(c.facts.iter().any(|(k, v)| *k == "Contents" && v == "1 colour, 1 image"));
    }
}
