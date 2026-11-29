//! Documents you can page through: the pages of a PDF, one at a time, drawn at the size asked
//! for. One place for every multi-page format, so the treemap's tiles (and anything else that
//! shows one page at a time) don't each need their own reader.
//!
//! A format joins in here only when its pages can be drawn reliably: a control that offers
//! "next page" on a file whose pages can't really be shown would mislead. Nothing a document
//! carries is run (no macros, scripts or links), and only files on this computer are opened.

use std::path::Path;
use std::sync::Arc;

/// What a document's parts are called.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    Page,
}

/// Which kind of pageable document a file name is, if any.
pub fn unit_of(name: &str) -> Option<Unit> {
    match crate::media::media_of(name) {
        Some(crate::media::Media::Pdf) => Some(Unit::Page),
        _ => None,
    }
}

/// RGBA pixels, not premultiplied, with their size.
pub struct Picture {
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
}

/// An open document whose pages are drawn on worker threads while it's held.
pub trait Source: Send + Sync {
    fn unit(&self) -> Unit;
    fn count(&self) -> usize;
    /// Page `i` (from 0) drawn to fit inside `max` × `max` pixels, keeping its shape.
    fn draw(&self, i: usize, max: u32) -> Result<Picture, String>;
    /// Memory held while it's open, so the caller can keep only a few big ones.
    fn bytes(&self) -> usize;
}

/// Open a document to page through. Runs on a worker thread (it reads the whole file).
pub fn open(path: &Path) -> Result<Arc<dyn Source>, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match unit_of(&name) {
        Some(Unit::Page) => Ok(Arc::new(Pdf::open(path)?)),
        None => Err("Not a document Filescape can page through.".into()),
    }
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
    fn draw(&self, i: usize, max: u32) -> Result<Picture, String> {
        let [w, h] = *self.doc.sizes.get(i).ok_or("No such page")?;
        let width = if h > w { (max as f32 * w / h).round().max(1.0) as u32 } else { max };
        let (pw, ph, rgba) = self.doc.page(i, width)?;
        // Drawn on white, so the premultiplied pixels are already plain ones.
        Ok(Picture { size: [pw, ph], rgba })
    }
    fn bytes(&self) -> usize {
        self.bytes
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
        let tall = doc.draw(0, 400).unwrap();
        assert_eq!(tall.size[1], 400);
        assert!(tall.size[0] < 300);
        let wide = doc.draw(1, 400).unwrap();
        assert_eq!(wide.size[0], 400);
        assert!(wide.size[1] < 300);
        assert!(doc.draw(9, 400).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn only_pageable_formats() {
        assert_eq!(unit_of("Paper.PDF"), Some(Unit::Page));
        assert_eq!(unit_of("notes.txt"), None);
        assert_eq!(unit_of("photo.jpg"), None);
        assert!(open(Path::new("/nonexistent/x.txt")).is_err());
    }
}
