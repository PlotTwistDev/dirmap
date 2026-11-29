//! Keeping the item you're looking at in place when the treemap is laid out again.
//!
//! A treemap fills its space, so a map of a new shape (a resized window, a panel opened or
//! closed, the map moved between Storage Analysis and the Files dock) is a new layout: tiles
//! change place and shape. A camera that only remembers which fraction of the old layout was on
//! screen then shows an unrelated part of the new one, and deep in, the file you were looking at
//! is gone. Instead the view notes *what* it was looking at, by its path in the tree (stable
//! across layouts), how big that was on screen and where, and after the new layout finds the
//! item again and shows it at the same size in the same place, as far as the new shape allows.
//! Like looking at the same spot through a differently sized window.

use crate::camera::{self, MAX_ZOOM};
use crate::treemap::DRect;

/// What the view is looking at.
#[derive(Clone, Debug, PartialEq)]
pub enum Focus {
    /// The whole folder: stay showing all of it.
    Whole,
    Item {
        /// Path from the scan root.
        path: Vec<u32>,
        /// Its area on screen, in square points.
        area: f64,
        /// Its centre as fractions of the viewport (may be outside 0..1 for an item bigger than
        /// the view).
        at: (f64, f64),
        /// It was all on screen: keep it all on screen.
        whole: bool,
    },
}

/// Where a candidate for the focus came from, most important first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    /// Lock Focus.
    Pinned,
    /// The selected item.
    Selected,
    /// The tile under the pointer at the last wheel zoom.
    Zoomed,
    /// The tile in the middle of the view.
    Centre,
}

/// Room kept around an item that must stay all on screen, as a fraction of the viewport.
pub const PAD: f64 = 0.04;

/// `r` (world) in viewport points when `view` fills a viewport of `vp` points.
pub fn on_screen(view: &DRect, vp: (f64, f64), r: &DRect) -> DRect {
    let sx = vp.0 / view.w();
    let sy = vp.1 / view.h();
    DRect::new((r.x0 - view.x0) * sx, (r.y0 - view.y0) * sy, (r.x1 - view.x0) * sx, (r.y1 - view.y0) * sy)
}

/// The item at `path`, laid out at `rect`, as the focus of `view` (on a viewport of `vp`), or
/// None if it isn't a fair subject of the view: the selection or the tile zoomed towards only
/// count while mostly on screen and no bigger than the view. A pinned item always counts.
pub fn note(path: Vec<u32>, rect: &DRect, view: &DRect, vp: (f64, f64), source: Source) -> Option<Focus> {
    let s = on_screen(view, vp, rect);
    let area = s.w() * s.h();
    if !(area > 0.0) || !area.is_finite() {
        return None;
    }
    let vis = s.intersect(&DRect::from_size(vp.0, vp.1));
    let shown = if vis.w() > 0.0 && vis.h() > 0.0 { vis.w() * vis.h() / area } else { 0.0 };
    let fits = s.w() <= vp.0 * 1.02 && s.h() <= vp.1 * 1.02;
    match source {
        Source::Pinned => {}
        Source::Selected | Source::Zoomed => {
            if shown < 0.5 || !fits || area < 4.0 {
                return None;
            }
        }
        Source::Centre => {
            if shown <= 0.0 {
                return None;
            }
        }
    }
    let (cx, cy) = s.center();
    let mut at = (cx / vp.0, cy / vp.1);
    if source == Source::Pinned {
        // Pinned but scrolled off: bring it back to the nearest edge.
        at = (at.0.clamp(0.0, 1.0), at.1.clamp(0.0, 1.0));
    }
    Some(Focus::Item { path, area, at, whole: fits })
}

/// The view of `world` that shows the focused item, now laid out at `rect`, as `focus` noted it:
/// the same size on screen (so the zoom feels the same) with its centre in the same place in the
/// viewport, both as far as a viewport of `vp` allows. An item that was all on screen stays all on
/// screen, zooming out if the viewport got too small for it.
pub fn place(rect: &DRect, focus: &Focus, world: &DRect, vp: (f64, f64)) -> DRect {
    let Focus::Item { area, at, whole, .. } = focus else { return *world };
    let (vw, vh) = vp;
    if vw <= 0.0 || vh <= 0.0 || rect.w() <= 0.0 || rect.h() <= 0.0 {
        return *world;
    }
    // World units per point.
    let keep = (rect.w() * rect.h() / area.max(1e-12)).sqrt();
    let fit = if *whole { (rect.w() / (vw * (1.0 - 2.0 * PAD))).max(rect.h() / (vh * (1.0 - 2.0 * PAD))) } else { 0.0 };
    let least = world.w() / vw / MAX_ZOOM;
    let most = (world.w() / vw).min(world.h() / vh);
    let upp = keep.max(fit).max(least);
    if upp >= most * 0.999 {
        // No zoom left: the whole folder.
        return *world;
    }
    let (w, h) = (vw * upp, vh * upp);
    let (cx, cy) = rect.center();
    let mut x0 = cx - at.0 * w;
    let mut y0 = cy - at.1 * h;
    if *whole {
        let (px, py) = (PAD * w, PAD * h);
        x0 = x0.clamp((rect.x1 + px - w).min(rect.x0 - px), rect.x0 - px);
        y0 = y0.clamp((rect.y1 + py - h).min(rect.y0 - py), rect.y0 - py);
    }
    camera::clamp_view(world, DRect::new(x0, y0, x0 + w, y0 + h))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol * a.abs().max(b.abs()).max(1e-9)
    }

    #[test]
    fn same_size_same_place_after_a_new_layout() {
        // Zoomed in on a small file in a 1200 x 800 map.
        let vp = (1200.0, 800.0);
        let world = DRect::from_size(1200.0, 800.0);
        let view = DRect::new(400.0, 300.0, 460.0, 340.0);
        let file = DRect::new(420.0, 310.0, 430.0, 318.0);
        let f = note(vec![1, 2, 3], &file, &view, vp, Source::Selected).unwrap();
        let before = on_screen(&view, vp, &file);
        // Narrower map: laid out again, the file is elsewhere and another shape.
        let vp2 = (700.0, 800.0);
        let world2 = DRect::from_size(700.0, 800.0);
        let file2 = DRect::new(100.0, 600.0, 106.0, 613.0);
        let v2 = place(&file2, &f, &world2, vp2);
        let after = on_screen(&v2, vp2, &file2);
        assert!(close(after.w() * after.h(), before.w() * before.h(), 1e-6), "same area on screen");
        let (bx, by) = before.center();
        let (ax, ay) = after.center();
        assert!(close(ax / vp2.0, bx / vp.0, 1e-6) && close(ay / vp2.1, by / vp.1, 1e-6), "same place in the view");
        assert!(world2.contains_rect(&v2));
    }

    #[test]
    fn stays_on_screen_when_the_view_gets_small() {
        let vp = (1200.0, 800.0);
        let view = DRect::new(0.0, 0.0, 120.0, 80.0);
        let file = DRect::new(10.0, 10.0, 90.0, 70.0);
        let f = note(vec![0], &file, &view, vp, Source::Zoomed).unwrap();
        // A tiny, very wide strip.
        let vp2 = (900.0, 60.0);
        let world2 = DRect::from_size(900.0, 60.0);
        let file2 = DRect::new(300.0, 20.0, 310.0, 30.0);
        let v2 = place(&file2, &f, &world2, vp2);
        assert!(v2.contains_rect(&file2), "the file is all on screen");
    }

    #[test]
    fn near_an_edge_it_is_pulled_on_screen() {
        let vp = (1000.0, 1000.0);
        let world = DRect::from_size(1000.0, 1000.0);
        let view = DRect::new(0.0, 0.0, 100.0, 100.0);
        // Most of it on screen, its centre near the right edge.
        let file = DRect::new(80.0, 40.0, 99.0, 60.0);
        let f = note(vec![0], &file, &view, vp, Source::Selected).unwrap();
        let file2 = DRect::new(500.0, 500.0, 540.0, 520.0);
        let v2 = place(&file2, &f, &world, vp);
        assert!(v2.contains_rect(&file2));
    }

    #[test]
    fn selection_off_screen_or_too_big_is_not_the_subject() {
        let vp = (1000.0, 1000.0);
        let view = DRect::new(0.0, 0.0, 100.0, 100.0);
        assert!(note(vec![0], &DRect::new(200.0, 200.0, 210.0, 210.0), &view, vp, Source::Selected).is_none());
        assert!(note(vec![0], &DRect::new(-10.0, -10.0, 300.0, 300.0), &view, vp, Source::Selected).is_none());
        // Pinned always counts, brought back on screen.
        let Some(Focus::Item { at, .. }) = note(vec![0], &DRect::new(200.0, 200.0, 210.0, 210.0), &view, vp, Source::Pinned) else { panic!() };
        assert!(at.0 <= 1.0 && at.1 <= 1.0);
    }

    #[test]
    fn inside_a_big_file_the_zoom_is_kept() {
        // Zoomed into a corner of one huge file that fills the view.
        let vp = (1000.0, 800.0);
        let view = DRect::new(100.0, 100.0, 200.0, 180.0);
        let file = DRect::new(0.0, 0.0, 600.0, 500.0);
        let f = note(vec![4], &file, &view, vp, Source::Centre).unwrap();
        let world2 = DRect::from_size(800.0, 800.0);
        let file2 = DRect::new(0.0, 0.0, 500.0, 600.0);
        let v2 = place(&file2, &f, &world2, (800.0, 800.0));
        let s1 = on_screen(&view, vp, &file);
        let s2 = on_screen(&v2, (800.0, 800.0), &file2);
        assert!(close(s1.w() * s1.h(), s2.w() * s2.h(), 1e-6), "not zoomed out to fit the file");
    }

    #[test]
    fn whole_stays_whole() {
        let w = DRect::from_size(640.0, 480.0);
        assert_eq!(place(&DRect::new(0.0, 0.0, 1.0, 1.0), &Focus::Whole, &w, (640.0, 480.0)), w);
    }

    #[test]
    fn shrinking_then_growing_back_returns_to_the_same_view() {
        let vp = (1200.0, 800.0);
        let world = DRect::from_size(1200.0, 800.0);
        let view = DRect::new(300.0, 200.0, 360.0, 240.0);
        let file = DRect::new(320.0, 210.0, 330.0, 220.0);
        let f = note(vec![1], &file, &view, vp, Source::Selected).unwrap();
        // Placed for a small map, then (same note) for the original size and layout.
        let _ = place(&DRect::new(10.0, 10.0, 12.0, 14.0), &f, &DRect::from_size(200.0, 300.0), (200.0, 300.0));
        let back = place(&file, &f, &world, vp);
        assert!(close(back.x0, view.x0, 1e-9) && close(back.y1, view.y1, 1e-9));
    }
}
