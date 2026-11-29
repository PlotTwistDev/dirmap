//! Documents you can page through, one part at a time: a PDF's pages, a multi-page TIFF's
//! pictures, a comic book's pages (CBZ), a workbook's sheets and a presentation's slides. One
//! place for every multi-page format, so the treemap's tiles (and anything else that shows one
//! part at a time) don't each need their own reader.
//!
//! A format joins in here only when its parts can be shown reliably: a control that offers
//! "next page" on a file whose pages can't really be shown would mislead. Word and OpenDocument
//! text have no pages until a word processor lays them out, so they aren't here. Sheets and
//! slides are shown as their text (slides aren't drawn). Nothing a document carries is run (no
//! macros, scripts or links), and only files on this computer are opened.

use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What a document's parts are called.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    Page,
    Slide,
    Sheet,
}

impl Unit {
    /// Shown as text rather than drawn.
    pub fn is_text(self) -> bool {
        matches!(self, Unit::Slide | Unit::Sheet)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Pdf,
    Tiff,
    Comic,
    Workbook,
    Slides,
}

fn kind_of(name: &str) -> Option<Kind> {
    if crate::media::media_of(name) == Some(crate::media::Media::Pdf) {
        return Some(Kind::Pdf);
    }
    let ext = crate::scan::ext_of(name).to_ascii_lowercase();
    match ext.as_str() {
        "tif" | "tiff" => return Some(Kind::Tiff),
        "cbz" => return Some(Kind::Comic),
        _ => {}
    }
    match crate::formats::by_name(name)?.id {
        "sheet" => Some(Kind::Workbook),
        "pptx" | "odp" => Some(Kind::Slides),
        _ => None,
    }
}

/// Which kind of pageable document a file name is, if any, by what its parts are called.
/// (Whether it has more than one is only known once it's open.)
pub fn unit_of(name: &str) -> Option<Unit> {
    Some(match kind_of(name)? {
        Kind::Pdf | Kind::Tiff | Kind::Comic => Unit::Page,
        Kind::Workbook => Unit::Sheet,
        Kind::Slides => Unit::Slide,
    })
}

/// A comic book archive (CBZ): a zip of pictures, one a page.
pub fn is_comic(name: &str) -> bool {
    kind_of(name) == Some(Kind::Comic)
}

/// RGBA pixels, not premultiplied, with their size.
pub struct Picture {
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
}

/// One part of a document, ready to show.
pub enum Shown {
    Picture(Picture),
    /// A sheet's first rows or a slide's title and points.
    Text(String),
}

/// An open document whose parts are drawn on worker threads while it's held.
pub trait Source: Send + Sync {
    fn unit(&self) -> Unit;
    fn count(&self) -> usize;
    /// Part `i` (from 0): a picture fitted inside `max` × `max` pixels, keeping its shape, or
    /// its text.
    fn draw(&self, i: usize, max: u32) -> Result<Shown, String>;
    /// Memory held while it's open, so the caller can keep only a few big ones.
    fn bytes(&self) -> usize;
}

/// Open a document to page through. Runs on a worker thread.
pub fn open(path: &Path) -> Result<Arc<dyn Source>, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match kind_of(&name) {
        Some(Kind::Pdf) => Ok(Arc::new(Pdf::open(path)?)),
        Some(Kind::Tiff) => Ok(Arc::new(Tiff::open(path)?)),
        Some(Kind::Comic) => Ok(Arc::new(Comic::open(path)?)),
        Some(Kind::Workbook) => Ok(Arc::new(Workbook::open(path)?)),
        Some(Kind::Slides) => Ok(Arc::new(Slides::open(path, &name)?)),
        None => Err("Not a document Filescape can page through.".into()),
    }
}

/// A picture made no larger than `max` on either side.
fn fit(img: image::DynamicImage, max: u32) -> Shown {
    let img = if img.width() > max || img.height() > max { img.thumbnail(max, max) } else { img };
    let rgba = img.to_rgba8();
    Shown::Picture(Picture { size: [rgba.width() as usize, rgba.height() as usize], rgba: rgba.into_raw() })
}

struct Pdf {
    doc: crate::pdfview::Doc,
    bytes: usize,
}

impl Pdf {
    fn open(path: &Path) -> Result<Pdf, String> {
        let bytes = std::fs::metadata(path).map(|m| m.len() as usize).unwrap_or(0);
        Ok(Pdf { doc: crate::pdfview::open(path)?, bytes })
    }
}

impl Source for Pdf {
    fn unit(&self) -> Unit {
        Unit::Page
    }
    fn count(&self) -> usize {
        self.doc.sizes.len()
    }
    fn draw(&self, i: usize, max: u32) -> Result<Shown, String> {
        let [w, h] = *self.doc.sizes.get(i).ok_or("No such page")?;
        let width = if h > w { (max as f32 * w / h).round().max(1.0) as u32 } else { max };
        let (pw, ph, rgba) = self.doc.page(i, width)?;
        // Drawn on white, so the premultiplied pixels are already plain ones.
        Ok(Shown::Picture(Picture { size: [pw, ph], rgba }))
    }
    fn bytes(&self) -> usize {
        self.bytes
    }
}

/// Pictures larger than this (pixels) aren't decoded.
const MAX_PIXELS: u64 = 200_000_000;

/// A TIFF with several pictures in it (scanned documents, faxes): each is a page. Only the
/// directory of pictures is read when it opens; each picture is decoded when it's shown.
struct Tiff {
    path: PathBuf,
    count: usize,
}

impl Tiff {
    fn open(path: &Path) -> Result<Tiff, String> {
        let f = std::io::BufReader::new(std::fs::File::open(path).map_err(|e| format!("Couldn't read it: {e}"))?);
        let mut d = tiff::decoder::Decoder::new(f).map_err(|_| "This TIFF couldn't be read.".to_string())?;
        let mut count = 1;
        while d.more_images() && count < 10_000 {
            if d.next_image().is_err() {
                break;
            }
            count += 1;
        }
        Ok(Tiff { path: path.to_path_buf(), count })
    }
}

impl Source for Tiff {
    fn unit(&self) -> Unit {
        Unit::Page
    }
    fn count(&self) -> usize {
        self.count
    }
    fn draw(&self, i: usize, max: u32) -> Result<Shown, String> {
        use tiff::ColorType as C;
        use tiff::decoder::DecodingResult as R;
        let bad = |e: tiff::TiffError| format!("This page couldn't be read: {e}");
        let f = std::io::BufReader::new(std::fs::File::open(&self.path).map_err(|e| format!("Couldn't read it: {e}"))?);
        let mut d = tiff::decoder::Decoder::new(f).map_err(bad)?;
        d.seek_to_image(i).map_err(bad)?;
        let (w, h) = d.dimensions().map_err(bad)?;
        if w as u64 * h as u64 > MAX_PIXELS {
            return Err("This page is too big to show.".into());
        }
        let ct = d.colortype().map_err(bad)?;
        let ch = match ct {
            C::Gray(8 | 16) => 1,
            C::GrayA(8 | 16) => 2,
            C::RGB(8 | 16) => 3,
            C::RGBA(8 | 16) | C::CMYK(8 | 16) => 4,
            _ => return Err("This page's colours can't be shown.".into()),
        };
        let data: Vec<u8> = match d.read_image().map_err(bad)? {
            R::U8(v) => v,
            R::U16(v) => v.iter().map(|x| (x >> 8) as u8).collect(),
            _ => return Err("This page's colours can't be shown.".into()),
        };
        let n = w as usize * h as usize;
        if data.len() < n * ch {
            return Err("This page is cut short.".into());
        }
        let mut rgba = Vec::with_capacity(n * 4);
        for px in data.chunks_exact(ch).take(n) {
            match (ct, ch) {
                (C::CMYK(_), _) => {
                    let k = 255 - px[3] as u32;
                    rgba.extend([((255 - px[0] as u32) * k / 255) as u8, ((255 - px[1] as u32) * k / 255) as u8, ((255 - px[2] as u32) * k / 255) as u8, 255]);
                }
                (_, 1) => rgba.extend([px[0], px[0], px[0], 255]),
                (_, 2) => rgba.extend([px[0], px[0], px[0], px[1]]),
                (_, 3) => rgba.extend([px[0], px[1], px[2], 255]),
                _ => rgba.extend([px[0], px[1], px[2], px[3]]),
            }
        }
        let img = image::RgbaImage::from_raw(w, h, rgba).ok_or("This page couldn't be read.")?;
        Ok(fit(image::DynamicImage::ImageRgba8(img), max))
    }
    fn bytes(&self) -> usize {
        0
    }
}

/// Pictures in a comic book larger than this aren't read.
const COMIC_PAGE_MAX: u64 = 64 << 20;

/// A comic book (CBZ): the pictures in the zip, in name order (page 2 before page 10).
struct Comic {
    path: PathBuf,
    pages: Vec<String>,
}

fn is_picture_name(n: &str) -> bool {
    let l = n.to_ascii_lowercase();
    !l.starts_with("__macosx/") && !l.rsplit('/').next().unwrap_or("").starts_with('.') && [".jpg", ".jpeg", ".png", ".webp", ".gif", ".bmp"].iter().any(|e| l.ends_with(e))
}

impl Comic {
    fn open(path: &Path) -> Result<Comic, String> {
        let zip = zip::ZipArchive::new(std::fs::File::open(path).map_err(|e| format!("Couldn't read it: {e}"))?).map_err(|_| "This comic book couldn't be read (it isn't a zip).".to_string())?;
        let mut pages: Vec<String> = zip.file_names().filter_map(|n| n.ok()).filter(|n| is_picture_name(n)).take(20_000).map(|n| n.to_string()).collect();
        pages.sort_by(|a, b| crate::inspect::natural(&a.to_lowercase(), &b.to_lowercase()));
        if pages.is_empty() {
            return Err("This comic book has no pages.".into());
        }
        Ok(Comic { path: path.to_path_buf(), pages })
    }
}

impl Source for Comic {
    fn unit(&self) -> Unit {
        Unit::Page
    }
    fn count(&self) -> usize {
        self.pages.len()
    }
    fn draw(&self, i: usize, max: u32) -> Result<Shown, String> {
        use std::io::Read;
        let name = self.pages.get(i).ok_or("No such page")?;
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&self.path).map_err(|e| format!("Couldn't read it: {e}"))?).map_err(|_| "This comic book couldn't be read.".to_string())?;
        let f = zip.by_name(name).map_err(|_| "This page is missing.".to_string())?;
        if f.size() > COMIC_PAGE_MAX {
            return Err("This page is too big to show.".into());
        }
        let mut buf = Vec::with_capacity(f.size() as usize);
        f.take(COMIC_PAGE_MAX).read_to_end(&mut buf).map_err(|e| format!("Couldn't read it: {e}"))?;
        let mut r = image::ImageReader::new(std::io::Cursor::new(buf)).with_guessed_format().map_err(|e| e.to_string())?;
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(MAX_PIXELS * 4);
        r.limits(limits);
        let img = r.decode().map_err(|_| "This page couldn't be read.".to_string())?;
        Ok(fit(img, max))
    }
    fn bytes(&self) -> usize {
        0
    }
}

/// A workbook (Excel, OpenDocument, Numbers saved as xlsx): each sheet's first rows, as text.
struct Workbook {
    book: crate::sheets::Book,
}

impl Workbook {
    fn open(path: &Path) -> Result<Workbook, String> {
        Ok(Workbook { book: crate::sheets::read(path, 40, 12)? })
    }
}

impl Source for Workbook {
    fn unit(&self) -> Unit {
        Unit::Sheet
    }
    fn count(&self) -> usize {
        self.book.sheets.len()
    }
    fn draw(&self, i: usize, _: u32) -> Result<Shown, String> {
        let s = self.book.sheets.get(i).ok_or("No such sheet")?;
        let one = crate::sheets::Book { sheets: vec![crate::sheets::Sheet { name: s.name.clone(), rows: s.rows.clone(), size: s.size, heads: s.heads.clone(), rows_known: s.rows_known, bytes: s.bytes }], total: 1, noun: self.book.noun, facts: Vec::new() };
        Ok(Shown::Text(format!("▦ {}\n{}", s.name, crate::sheets::snippet(&one))))
    }
    fn bytes(&self) -> usize {
        0
    }
}

/// A presentation (PowerPoint, OpenDocument): each slide's title and points, as text.
struct Slides {
    slides: Vec<String>,
}

impl Slides {
    fn open(path: &Path, name: &str) -> Result<Slides, String> {
        use crate::help::doc::Block;
        let kind = crate::officedoc::kind_of(name).ok_or("Not a presentation")?;
        let blocks = crate::officedoc::read(path, kind)?;
        // Each slide starts with its heading ("Slide 3: Title").
        let mut groups: Vec<Vec<Block>> = Vec::new();
        for b in blocks {
            if matches!(&b, Block::Heading { level: 2, .. }) || groups.is_empty() {
                groups.push(Vec::new());
            }
            groups.last_mut().unwrap().push(b);
        }
        let slides: Vec<String> = groups.iter().map(|g| crate::officedoc::plain_text(g)).collect();
        if slides.is_empty() {
            return Err("This presentation has no slides.".into());
        }
        Ok(Slides { slides })
    }
}

impl Source for Slides {
    fn unit(&self) -> Unit {
        Unit::Slide
    }
    fn count(&self) -> usize {
        self.slides.len()
    }
    fn draw(&self, i: usize, _: u32) -> Result<Shown, String> {
        self.slides.get(i).map(|t| Shown::Text(t.clone())).ok_or_else(|| "No such slide".into())
    }
    fn bytes(&self) -> usize {
        0
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A PDF of `n` pages, the even ones landscape, each with a filled square.
    pub(crate) fn sample_pdf(n: usize) -> Vec<u8> {
        let mut objs: Vec<String> = Vec::new();
        let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 3 + i * 2)).collect();
        objs.push("<< /Type /Catalog /Pages 2 0 R >>".into());
        objs.push(format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kids.join(" ")));
        for i in 0..n {
            let (w, h) = if i % 2 == 1 { (842, 595) } else { (595, 842) };
            objs.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Contents {} 0 R >>", 4 + i * 2));
            let s = format!("0 0 0 rg {} 100 100 100 re f", 100 + i * 10);
            objs.push(format!("<< /Length {} >>\nstream\n{s}\nendstream", s.len()));
        }
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offs = Vec::new();
        for (k, o) in objs.iter().enumerate() {
            offs.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", k + 1).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for o in offs {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
        out
    }

    #[test]
    fn pdf_pages_keep_their_shape() {
        let dir = std::env::temp_dir().join(format!("filescape-pages-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("five.pdf");
        std::fs::write(&p, sample_pdf(5)).unwrap();
        let doc = open(&p).unwrap();
        assert_eq!(doc.count(), 5);
        assert_eq!(doc.unit(), Unit::Page);
        let tall = picture(doc.draw(0, 400).unwrap());
        assert_eq!(tall.size[1], 400);
        assert!(tall.size[0] < 300);
        let wide = picture(doc.draw(1, 400).unwrap());
        assert_eq!(wide.size[0], 400);
        assert!(wide.size[1] < 300);
        assert!(doc.draw(9, 400).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    fn picture(s: Shown) -> Picture {
        match s {
            Shown::Picture(p) => p,
            Shown::Text(_) => panic!("expected a picture"),
        }
    }

    #[test]
    fn tiff_pages_and_comic_pages() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("filescape-pages2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A TIFF of three pages: grey, RGB, then a wide RGB one.
        let t = dir.join("scan.tif");
        {
            let mut e = tiff::encoder::TiffEncoder::new(std::fs::File::create(&t).unwrap()).unwrap();
            e.write_image::<tiff::encoder::colortype::Gray8>(40, 60, &vec![128u8; 40 * 60]).unwrap();
            e.write_image::<tiff::encoder::colortype::RGB8>(40, 60, &vec![200u8; 40 * 60 * 3]).unwrap();
            e.write_image::<tiff::encoder::colortype::RGB8>(90, 30, &vec![10u8; 90 * 30 * 3]).unwrap();
        }
        let doc = open(&t).unwrap();
        assert_eq!((doc.count(), doc.unit()), (3, Unit::Page));
        let p = picture(doc.draw(0, 512).unwrap());
        assert_eq!(p.size, [40, 60]);
        assert_eq!(&p.rgba[..4], &[128, 128, 128, 255]);
        let p = picture(doc.draw(2, 45).unwrap());
        assert_eq!(p.size, [45, 15]);
        assert!(doc.draw(3, 64).is_err());
        // A comic book: pages in number order, whatever order the zip has them in.
        let c = dir.join("issue.cbz");
        {
            let mut z = zip::ZipWriter::new(std::fs::File::create(&c).unwrap());
            let opt = zip::write::SimpleFileOptions::default();
            for (name, w) in [("p10.png", 30u32), ("p2.png", 20), ("__MACOSX/._p2.png", 5), ("notes.txt", 0)] {
                z.start_file(name, opt).unwrap();
                if w > 0 && !name.starts_with("__") {
                    let mut png = Vec::new();
                    image::RgbaImage::from_pixel(w, 10, image::Rgba([1, 2, 3, 255])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
                    z.write_all(&png).unwrap();
                } else {
                    z.write_all(b"x").unwrap();
                }
            }
            z.finish().unwrap();
        }
        let doc = open(&c).unwrap();
        assert_eq!(doc.count(), 2);
        assert_eq!(picture(doc.draw(0, 512).unwrap()).size, [20, 10]);
        assert_eq!(picture(doc.draw(1, 512).unwrap()).size, [30, 10]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn only_pageable_formats() {
        assert_eq!(unit_of("Paper.PDF"), Some(Unit::Page));
        assert_eq!(unit_of("notes.txt"), None);
        assert_eq!(unit_of("photo.jpg"), None);
        assert_eq!(unit_of("scan.TIFF"), Some(Unit::Page));
        assert_eq!(unit_of("issue.cbz"), Some(Unit::Page));
        assert_eq!(unit_of("budget.xlsx"), Some(Unit::Sheet));
        assert_eq!(unit_of("talk.pptx"), Some(Unit::Slide));
        assert_eq!(unit_of("letter.docx"), None, "Word has no pages until it's laid out");
        assert_eq!(unit_of("data.csv"), None);
        assert!(open(Path::new("/nonexistent/x.txt")).is_err());
    }
}
