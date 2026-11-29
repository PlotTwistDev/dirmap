//! Lock Focus and the treemap's focus actions (Focus on Item, Centre, Fit Item to View, Return to
//! Previous View), offered from the ⏷ beside Zoom to selection and from a tile's right-click menu
//! in the Files dock. Locking pins an item: whenever the map changes shape it is the one kept in
//! view (see `crate::focus`). It never pulls the view back while you pan or zoom; it only decides
//! what a new layout keeps on screen. Free, like the rest of the map's navigation.

use super::*;
use crate::kit::Icon;
use egui::containers::menu::{MenuButton, MenuConfig};

impl App {
    /// The locked item, made to fit the tree on show: something gone (deleted, filtered out of
    /// "matches only") falls back to the nearest folder above it that's still there.
    pub(super) fn checked_focus_lock(&mut self, tree: &Node) -> Option<Vec<u32>> {
        let p = self.focus_lock.as_mut()?;
        while !p.is_empty() && tree.at(p).is_none() {
            p.pop();
        }
        if p.is_empty() {
            self.focus_lock = None;
        }
        self.focus_lock.clone()
    }

    /// The focus actions for `target` (a path from the scan root), as menu items.
    pub(super) fn focus_items(&mut self, ui: &mut egui::Ui, target: Option<Vec<u32>>) {
        let feel = self.feel();
        let Some(tree) = self.shown_tree() else { return };
        let has = target.is_some();
        let t = || target.clone().unwrap_or_default();
        if ui.add_enabled(has, egui::Button::new(style::mi("Focus on Item"))).on_hover_text("Zoom to the item with a little room around it").clicked() {
            self.map.frame_path(&tree, &t(), &feel);
            ui.close();
        }
        if ui.add_enabled(has, egui::Button::new(style::mi("Centre on Item"))).on_hover_text("Move the item to the middle without changing the zoom").clicked() {
            self.map.centre_on(&tree, &t(), &feel);
            ui.close();
        }
        if ui.add_enabled(has, egui::Button::new(style::mi("Fit Item to View"))).on_hover_text("Zoom until the item fills the map").clicked() {
            self.map.fit_item(&tree, &t(), &feel);
            ui.close();
        }
        if ui.add_enabled(self.map.can_go_back(), egui::Button::new(style::mi("Return to Previous View"))).on_hover_text("Back (Alt+←)").clicked() {
            self.map.back(&tree, &feel);
            ui.close();
        }
        ui.separator();
        let locked = self.focus_lock.is_some() && self.focus_lock == target;
        if locked || (self.focus_lock.is_some() && !has) {
            if ui.add(egui::Button::new(style::mi("Unlock Focus"))).clicked() {
                self.focus_lock = None;
                ui.close();
            }
        } else {
            let tip = "Keep this item in view whenever the map changes shape: resizing, panels, Files and Storage Analysis";
            if ui.add_enabled(has, egui::Button::new(style::mi("Lock Focus"))).on_hover_text(tip).clicked() {
                self.focus_lock = target.clone();
                ui.close();
            }
        }
    }

    /// The ⏷ beside Zoom to selection: the focus actions for the selection.
    pub(super) fn focus_menu_button(&mut self, ui: &mut egui::Ui) {
        let config = MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        let sel = self.selected.clone();
        let resp = MenuButton::new("⏷").config(config).ui(ui, |ui| {
            ui.set_min_width(190.0);
            self.focus_items(ui, sel);
        });
        resp.0.on_hover_text("Focus: centre, fit, go back, lock focus on the selection");
    }

    /// Lock Focus on the map: a lock on the locked tile and a chip that unlocks it, in the bottom
    /// left corner (above the zoom chip when that shows).
    pub(super) fn draw_focus_lock(&mut self, ui: &mut egui::Ui, painter: &egui::Painter, tree: &Node, bounds: Rect, above_zoom: bool) {
        let Some(lock) = self.focus_lock.clone() else { return };
        if !self.map.in_transition()
            && let Some(r) = self.map.screen_rect_of(tree, bounds, &lock).filter(|r| r.intersects(bounds) && r.width() >= 6.0 && r.height() >= 6.0)
        {
            let p = painter.with_clip_rect(bounds);
            p.rect_stroke(r, 0.0, egui::Stroke::new(1.0, Color32::from_white_alpha(170)), egui::StrokeKind::Inside);
            if r.width() >= 26.0 && r.height() >= 26.0 {
                let vis = r.intersect(bounds);
                let at = Rect::from_min_size(pos2(vis.right() - 22.0, vis.top() + 4.0), vec2(18.0, 18.0));
                p.circle_filled(at.center(), 9.5, Color32::from_black_alpha(150));
                crate::kit::icons::paint(&p, at.shrink(3.5), Icon::Lock, Color32::from_white_alpha(235));
            }
        }
        let name = tree.at(&lock).map(|n| n.name.to_string()).unwrap_or_default();
        let font = egui::FontId::proportional(11.5);
        let g = painter.layout_no_wrap(format!("Focus locked: {name}   ×"), font, Color32::WHITE);
        let w = (g.size().x + 30.0).min(bounds.width() - 16.0);
        let y = bounds.bottom() - 8.0 - (if above_zoom { 2.0 * (g.size().y + 6.0) + 4.0 } else { g.size().y + 6.0 });
        let chip = Rect::from_min_size(pos2(bounds.left() + 8.0, y), vec2(w, g.size().y + 6.0));
        let resp = ui.interact(chip, ui.id().with("focus-lock-chip"), Sense::click()).on_hover_text("Click to unlock focus");
        let fill = if resp.hovered() { 190 } else { 150 };
        painter.rect_filled(chip, 4.0, Color32::from_black_alpha(fill));
        crate::kit::icons::paint(painter, Rect::from_min_size(chip.min + vec2(6.0, 3.0), vec2(13.0, 13.0)), Icon::Lock, Color32::from_white_alpha(225));
        painter.with_clip_rect(chip).galley_with_override_text_color(chip.min + vec2(23.0, 3.0), g, Color32::from_white_alpha(225));
        if resp.clicked() {
            self.focus_lock = None;
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }
}
