//! Marquee selection in the Files workspace: drag a box from empty space in the list or the
//! icon grid and the items it touches are selected, as in Finder and Explorer.
//!
//! - In Details, a drag that starts away from an item's icon and name (the Size, Kind and Date
//!   columns, or below the last row) draws a box; a drag on the icon or name still moves the
//!   items. In Icons, the gaps around each picture and name start a box. In Columns, the empty
//!   space below the rows does.
//! - Shift adds what the box touches to the selection; Ctrl (⌘ on a Mac) flips those items in
//!   or out of it. With no key, the box replaces the selection.
//! - Holding the pointer past the top or bottom edge scrolls the list, faster further out.
//! - Esc during the drag puts the old selection back.
//!
//! Positions are kept in the list's content coordinates (x from the left of the scrolled area,
//! y from the top of its content), so the box stays put while the list scrolls under it.

use super::views::{self, GroupHead};
use super::*;
use egui::Pos2;
use std::collections::BTreeSet;
use std::path::Path;

/// How the box combines with what was selected before.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Mode {
    Replace,
    Add,
    Toggle,
}

impl Mode {
    pub(super) fn of(m: egui::Modifiers) -> Self {
        if m.command {
            Mode::Toggle
        } else if m.shift {
            Mode::Add
        } else {
            Mode::Replace
        }
    }
}

/// A box being dragged.
pub(super) struct Marquee {
    pub(super) pane: usize,
    pub(super) dir: PathBuf,
    /// Where the drag started, in content coordinates.
    start: Pos2,
    mode: Mode,
    /// The selection, cursor and anchor before the drag (combined with, or put back on Esc).
    base: BTreeSet<Box<str>>,
    base_cursor: Option<Box<str>>,
    base_anchor: Option<Box<str>>,
    /// Scroll the list by this much next frame (the pointer is past an edge).
    pub(super) scroll: f32,
}

/// Where a view puts its items, in content coordinates.
pub(super) enum Geom {
    /// Details and Columns: one row per line, group headings taking a line each.
    List { row_h: f32, heads: Vec<GroupHead>, items: usize },
    /// Icons: `cols` cells per row, each `cell_w` by `cell_h`, pictures `size` across.
    Grid { cols: usize, cell_w: f32, cell_h: f32, size: f32, items: usize },
}

/// The left margin of the icon grid.
pub(super) const GRID_LEFT: f32 = 4.0;

/// Icon `k`'s cell, in content coordinates (as the grid draws it).
pub(super) fn grid_cell(k: usize, cols: usize, cell_w: f32, cell_h: f32) -> Rect {
    let (row, col) = (k / cols.max(1), k % cols.max(1));
    Rect::from_min_size(pos2(GRID_LEFT + col as f32 * cell_w, row as f32 * cell_h), vec2(cell_w, cell_h)).shrink(3.0)
}

/// The parts of an icon cell that are the item: its picture and the name under it. A drag on
/// these moves the item; anywhere else in the cell starts a box.
pub(super) fn grid_parts(cell: Rect, size: f32) -> [Rect; 2] {
    let pic = Rect::from_center_size(pos2(cell.center().x, cell.top() + 6.0 + size / 2.0), vec2(size, size));
    let name_w = (cell.width() - 10.0).max(1.0);
    let name = Rect::from_min_size(pos2(cell.center().x - name_w / 2.0, pic.bottom() + 4.0), vec2(name_w, 34.0));
    [pic, name]
}

impl Geom {
    /// The display positions of the items `area` touches, in order.
    pub(super) fn hits(&self, area: Rect) -> Vec<usize> {
        match self {
            Geom::List { row_h, heads, items } => {
                let lines = items + heads.len();
                if lines == 0 || area.max.y < 0.0 || *row_h <= 0.0 {
                    return Vec::new();
                }
                let first = (area.min.y.max(0.0) / row_h).floor() as usize;
                let last = ((area.max.y / row_h).floor() as usize).min(lines - 1);
                if first > last {
                    return Vec::new();
                }
                (first..=last)
                    .filter_map(|r| match views::line_at(heads, r) {
                        views::Line::Item(p) => Some(p),
                        views::Line::Head(_) => None,
                    })
                    .collect()
            }
            &Geom::Grid { cols, cell_w, cell_h, size, items } => {
                if items == 0 || area.max.y < 0.0 || cell_h <= 0.0 {
                    return Vec::new();
                }
                let rows = items.div_ceil(cols.max(1));
                let first = (area.min.y.max(0.0) / cell_h).floor() as usize;
                let last = ((area.max.y / cell_h).floor() as usize).min(rows.saturating_sub(1));
                if first > last {
                    return Vec::new();
                }
                (first * cols..((last + 1) * cols).min(items))
                    .filter(|&k| grid_parts(grid_cell(k, cols, cell_w, cell_h), size).iter().any(|r| r.intersects(area)))
                    .collect()
            }
        }
    }
}

/// The new selection: what the box touches, combined with what was there before.
pub(super) fn combine(mode: Mode, base: &BTreeSet<Box<str>>, hits: impl IntoIterator<Item = Box<str>>) -> BTreeSet<Box<str>> {
    match mode {
        Mode::Replace => hits.into_iter().collect(),
        Mode::Add => {
            let mut s = base.clone();
            s.extend(hits);
            s
        }
        Mode::Toggle => {
            let mut s = base.clone();
            for h in hits {
                if !s.remove(&h) {
                    s.insert(h);
                }
            }
            s
        }
    }
}

/// How far to scroll this frame with the pointer `d` points past an edge (negative: up).
pub(super) fn edge_speed(d: f32, dt: f32) -> f32 {
    if d == 0.0 {
        return 0.0;
    }
    d.signum() * (d.abs() * 12.0).clamp(120.0, 4000.0) * dt.clamp(0.0, 0.1)
}

impl App {
    /// How far the list in `pane` should scroll this frame for a box being dragged there.
    pub(super) fn marquee_scroll(&self, pane: usize) -> f32 {
        self.files.marquee.as_ref().filter(|m| m.pane == pane).map_or(0.0, |m| m.scroll)
    }

    /// After a list or grid is drawn: start a box (`from`, a screen position), follow the one
    /// being dragged, or end it. `inner` is the scrolled area on screen, `offset` its scroll.
    pub(super) fn marquee_step(&mut self, ui: &egui::Ui, pane: usize, dir: &Path, inner: Rect, offset: f32, geom: Geom, from: Option<Pos2>) {
        let to_content = |p: Pos2| pos2(p.x - inner.left(), p.y - inner.top() + offset);
        // Only from inside the list itself (not its headings).
        if let Some(p) = from.filter(|p| inner.contains(*p)) {
            let mode = Mode::of(ui.input(|i| i.modifiers));
            let t = self.files.panes[pane].tab();
            self.files.marquee = Some(Marquee {
                pane,
                dir: dir.to_path_buf(),
                start: to_content(p),
                mode,
                base: t.selected.clone(),
                base_cursor: t.cursor.clone(),
                base_anchor: t.anchor.clone(),
                scroll: 0.0,
            });
        }
        let Some(m) = self.files.marquee.as_mut().filter(|m| m.pane == pane) else { return };
        let (down, pos, esc, dt) = ui.input(|i| (i.pointer.primary_down(), i.pointer.latest_pos(), i.key_down(egui::Key::Escape), i.stable_dt));
        if m.dir != dir || !down || esc {
            if esc && m.dir == dir {
                let t = self.files.panes[pane].tab_mut();
                t.selected = std::mem::take(&mut m.base);
                t.cursor = m.base_cursor.take();
                t.anchor = m.base_anchor.take();
            }
            self.files.marquee = None;
            return;
        }
        let Some(pos) = pos else { return };
        // Past the top or bottom edge (or just inside it): scroll that way.
        let band = 6.0;
        let d = if pos.y < inner.top() + band {
            pos.y - (inner.top() + band)
        } else if pos.y > inner.bottom() - band {
            pos.y - (inner.bottom() - band)
        } else {
            0.0
        };
        m.scroll = edge_speed(d, dt);
        if m.scroll != 0.0 {
            ui.ctx().request_repaint();
        }
        let now = to_content(pos);
        let area = Rect::from_two_pos(m.start, now);
        let hits = geom.hits(area);
        let (mode, upward) = (m.mode, now.y < m.start.y);
        let base = std::mem::take(&mut m.base);
        let t = self.files.panes[pane].tab_mut();
        if let Some(l) = t.listing.as_ref() {
            let names: Vec<Box<str>> = hits.iter().filter_map(|&p| t.order.get(p)).map(|&i| l.entries[i as usize].name.clone()).collect();
            t.selected = combine(mode, &base, names.iter().cloned());
            // The keyboard carries on from the item nearest the pointer; Shift ranges from the other end.
            let (near, far) = if upward { (names.first(), names.last()) } else { (names.last(), names.first()) };
            if let (Some(n), Some(f)) = (near, far) {
                t.cursor = Some(n.clone());
                t.anchor = Some(f.clone());
            }
        }
        if let Some(m) = self.files.marquee.as_mut() {
            m.base = base;
        }
        // The box itself, over the items.
        let screen = area.translate(vec2(inner.left(), inner.top() - offset));
        let pal = style::pal(ui);
        let p = ui.painter_at(inner);
        p.rect_filled(screen, 2.0, pal.accent.gamma_multiply(0.16));
        p.rect_stroke(screen, 2.0, Stroke::new(1.0, pal.accent.gamma_multiply(0.85)), egui::StrokeKind::Inside);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> BTreeSet<Box<str>> {
        v.iter().map(|s| Box::from(*s)).collect()
    }

    #[test]
    fn list_rows_under_the_box() {
        let g = Geom::List { row_h: 20.0, heads: Vec::new(), items: 10 };
        assert_eq!(g.hits(Rect::from_min_max(pos2(5.0, 25.0), pos2(300.0, 65.0))), vec![1, 2, 3]);
        // Above the first row and past the last: clamped.
        assert_eq!(g.hits(Rect::from_min_max(pos2(5.0, -40.0), pos2(30.0, 5.0))), vec![0]);
        assert_eq!(g.hits(Rect::from_min_max(pos2(5.0, 190.0), pos2(30.0, 900.0))), vec![9]);
        assert!(g.hits(Rect::from_min_max(pos2(5.0, 210.0), pos2(30.0, 900.0))).is_empty());
    }

    #[test]
    fn list_skips_group_headings() {
        // Lines: head 0, items 0-1, head 1, items 2-3.
        let heads = vec![GroupHead { start: 0, label: "A".into() }, GroupHead { start: 2, label: "B".into() }];
        let g = Geom::List { row_h: 10.0, heads, items: 4 };
        assert_eq!(g.hits(Rect::from_min_max(pos2(0.0, 0.0), pos2(10.0, 59.0))), vec![0, 1, 2, 3]);
        assert_eq!(g.hits(Rect::from_min_max(pos2(0.0, 30.0), pos2(10.0, 39.0))), Vec::<usize>::new());
    }

    #[test]
    fn grid_touches_pictures_and_names_not_gaps() {
        let g = Geom::Grid { cols: 4, cell_w: 120.0, cell_h: 116.0, size: 64.0, items: 10 };
        // A thin box down the gap between the first two columns' pictures touches nothing...
        let gap_x = GRID_LEFT + 120.0 - 2.0;
        assert!(g.hits(Rect::from_min_max(pos2(gap_x - 1.0, 10.0), pos2(gap_x + 1.0, 60.0))).is_empty());
        // ...one over two pictures in the first row touches both.
        assert_eq!(g.hits(Rect::from_min_max(pos2(50.0, 30.0), pos2(200.0, 40.0))), vec![0, 1]);
        // Down the first column, across all three rows (the last row has two icons).
        assert_eq!(g.hits(Rect::from_min_max(pos2(60.0, 10.0), pos2(64.0, 400.0))), vec![0, 4, 8]);
        // Past the last icon of a short row: nothing there.
        assert!(g.hits(Rect::from_min_max(pos2(300.0, 250.0), pos2(400.0, 300.0))).is_empty());
    }

    #[test]
    fn modes_combine_with_the_old_selection() {
        let base = names(&["a", "b"]);
        let hits = || names(&["b", "c"]);
        assert_eq!(combine(Mode::Replace, &base, hits()), names(&["b", "c"]));
        assert_eq!(combine(Mode::Add, &base, hits()), names(&["a", "b", "c"]));
        assert_eq!(combine(Mode::Toggle, &base, hits()), names(&["a", "c"]));
    }

    #[test]
    fn modifier_keys() {
        assert_eq!(Mode::of(egui::Modifiers::NONE), Mode::Replace);
        assert_eq!(Mode::of(egui::Modifiers::SHIFT), Mode::Add);
        assert_eq!(Mode::of(egui::Modifiers::COMMAND), Mode::Toggle);
    }

    #[test]
    fn scrolls_faster_further_out() {
        assert_eq!(edge_speed(0.0, 0.016), 0.0);
        let near = edge_speed(5.0, 0.016);
        let far = edge_speed(100.0, 0.016);
        assert!(near > 0.0 && far > near);
        assert!(edge_speed(-50.0, 0.016) < 0.0);
    }
}
