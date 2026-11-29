//! Charts of numbers in the preview: lines with axes, a legend and the values under the
//! pointer, or a heat map with its colour scale.

use super::style;
use crate::numbers::{Plot, SERIES, num, viridis};
use eframe::egui;
use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, Vec2, pos2, vec2};
use std::path::Path;

/// Round tick steps: 1, 2 or 5 times a power of ten, about `n` of them over `span`.
fn ticks(lo: f64, hi: f64, n: f64) -> Vec<f64> {
    let span = hi - lo;
    if !(span > 0.0 && span.is_finite()) {
        return vec![lo];
    }
    let raw = span / n;
    let p = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0].into_iter().map(|m| m * p).find(|s| span / s <= n).unwrap_or(10.0 * p);
    let mut t = (lo / step).ceil() * step;
    let mut out = Vec::new();
    while t <= hi + step * 1e-9 && out.len() < 50 {
        out.push(if t.abs() < step * 1e-9 { 0.0 } else { t });
        t += step;
    }
    out
}

/// A value in four significant figures, for labels.
fn short(v: f64) -> String {
    if v == 0.0 || !v.is_finite() {
        return num(v);
    }
    let digits = (3 - v.abs().log10().floor() as i32).clamp(0, 8) as usize;
    num(format!("{v:.digits$}").parse().unwrap_or(v))
}

fn colour(i: usize) -> Color32 {
    let [r, g, b] = SERIES[i % SERIES.len()];
    Color32::from_rgb(r, g, b)
}

/// Draw `plot` filling `size`.
pub(super) fn chart(ui: &mut egui::Ui, path: &Path, plot: &Plot, size: Vec2) {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let pal = style::pal(ui);
    let painter = ui.painter_at(rect);
    let small = FontId::proportional(11.0);
    // A note under the chart when it's only part of the data.
    let mut area = rect;
    if let Some(note) = plot.note() {
        painter.text(pos2(rect.min.x + 4.0, rect.max.y - 2.0), Align2::LEFT_BOTTOM, note, small.clone(), pal.weak);
        area.max.y -= 18.0;
    }
    match plot {
        Plot::Lines { xs, x_name, series, .. } => {
            let hidden_id = egui::Id::new(("plot-hidden", path));
            let mut hidden: Vec<bool> = ui.data(|d| d.get_temp(hidden_id)).unwrap_or_default();
            hidden.resize(series.len(), false);
            // The legend along the top, each entry a click to hide or show its line.
            let mut x = area.min.x + 56.0;
            let legend_y = area.min.y + 9.0;
            if series.len() > 1 || !series[0].name.is_empty() {
                for (i, s) in series.iter().enumerate() {
                    let g = painter.layout_no_wrap(s.name.clone(), small.clone(), if hidden[i] { pal.weak.gamma_multiply(0.5) } else { ui.visuals().text_color() });
                    let r = Rect::from_min_size(pos2(x, legend_y - 7.0), vec2(16.0 + g.size().x, 14.0));
                    if r.max.x > area.max.x {
                        break;
                    }
                    painter.rect_filled(Rect::from_center_size(pos2(x + 5.0, legend_y), vec2(10.0, 3.0)), 1.0, if hidden[i] { colour(i).gamma_multiply(0.3) } else { colour(i) });
                    painter.galley(pos2(x + 14.0, legend_y - g.size().y / 2.0), g, Color32::WHITE);
                    if resp.clicked() && resp.interact_pointer_pos().is_some_and(|p| r.contains(p)) && (hidden.iter().filter(|h| !**h).count() > 1 || hidden[i]) {
                        hidden[i] = !hidden[i];
                    }
                    x = r.max.x + 14.0;
                }
            }
            ui.data_mut(|d| d.insert_temp(hidden_id, hidden.clone()));
            let plot_r = Rect::from_min_max(pos2(area.min.x + 56.0, area.min.y + 22.0), pos2(area.max.x - 10.0, area.max.y - 30.0));
            if plot_r.width() < 40.0 || plot_r.height() < 30.0 || xs.is_empty() {
                return;
            }
            let shown = || series.iter().enumerate().filter(|(i, _)| !hidden[*i]).map(|(_, s)| s);
            let lo = shown().flat_map(|s| s.lo.iter()).copied().filter(|v| v.is_finite()).fold(f32::INFINITY, f32::min) as f64;
            let hi = shown().flat_map(|s| s.hi.iter()).copied().filter(|v| v.is_finite()).fold(f32::NEG_INFINITY, f32::max) as f64;
            if !(lo.is_finite() && hi.is_finite()) {
                return;
            }
            let (lo, hi) = if hi > lo { let m = (hi - lo) * 0.04; (lo - m, hi + m) } else { (lo - 1.0, hi + 1.0) };
            let (x0, x1) = (xs[0], *xs.last().unwrap());
            let (x0, x1) = if x1 > x0 { (x0, x1) } else { (x0 - 1.0, x0 + 1.0) };
            let px = |x: f64| plot_r.min.x + ((x - x0) / (x1 - x0)) as f32 * plot_r.width();
            let py = |y: f64| plot_r.max.y - ((y - lo) / (hi - lo)) as f32 * plot_r.height();
            let grid = Stroke::new(1.0, pal.weak.gamma_multiply(0.18));
            for t in ticks(lo, hi, (plot_r.height() / 40.0).max(3.0) as f64) {
                let y = py(t);
                painter.line_segment([pos2(plot_r.min.x, y), pos2(plot_r.max.x, y)], grid);
                painter.text(pos2(plot_r.min.x - 6.0, y), Align2::RIGHT_CENTER, num(t), small.clone(), pal.weak);
            }
            for t in ticks(x0, x1, (plot_r.width() / 70.0).max(3.0) as f64) {
                let x = px(t);
                painter.line_segment([pos2(x, plot_r.min.y), pos2(x, plot_r.max.y)], grid);
                painter.text(pos2(x, plot_r.max.y + 4.0), Align2::CENTER_TOP, num(t), small.clone(), pal.weak);
            }
            painter.text(pos2(plot_r.center().x, area.max.y - 2.0), Align2::CENTER_BOTTOM, x_name, small.clone(), pal.weak);
            painter.rect_stroke(plot_r, 0.0, Stroke::new(1.0, pal.weak.gamma_multiply(0.35)), egui::StrokeKind::Inside);
            for (i, s) in series.iter().enumerate() {
                if hidden[i] {
                    continue;
                }
                let stroke = Stroke::new(1.5, colour(i));
                let envelope = s.lo.iter().zip(&s.hi).any(|(a, b)| a != b);
                let mut run: Vec<Pos2> = Vec::new();
                let flush = |run: &mut Vec<Pos2>| {
                    if run.len() > 1 {
                        painter.add(Shape::line(std::mem::take(run), stroke));
                    } else if run.len() == 1 {
                        painter.circle_filled(run[0], 1.5, colour(i));
                        run.clear();
                    }
                };
                for (k, &x) in xs.iter().enumerate() {
                    let (a, b) = (s.lo.get(k).copied().unwrap_or(f32::NAN), s.hi.get(k).copied().unwrap_or(f32::NAN));
                    if !a.is_finite() {
                        flush(&mut run);
                        continue;
                    }
                    let xp = px(x);
                    if envelope && a != b {
                        painter.line_segment([pos2(xp, py(a as f64)), pos2(xp, py(b as f64))], stroke);
                    }
                    run.push(pos2(xp, py(((a + b) / 2.0) as f64)));
                }
                flush(&mut run);
            }
            // The values under the pointer.
            if let Some(p) = resp.hover_pos().filter(|p| plot_r.contains(*p)) {
                let xv = x0 + ((p.x - plot_r.min.x) / plot_r.width()) as f64 * (x1 - x0);
                let k = xs.partition_point(|&x| x < xv).min(xs.len() - 1);
                let k = if k > 0 && (xv - xs[k - 1]).abs() < (xs[k] - xv).abs() { k - 1 } else { k };
                let xp = px(xs[k]);
                painter.line_segment([pos2(xp, plot_r.min.y), pos2(xp, plot_r.max.y)], Stroke::new(1.0, pal.weak.gamma_multiply(0.6)));
                let mut lines = vec![format!("{x_name} {}", short(xs[k]))];
                for (i, s) in series.iter().enumerate() {
                    if hidden[i] {
                        continue;
                    }
                    let (a, b) = (s.lo[k], s.hi[k]);
                    if a.is_finite() {
                        painter.circle_filled(pos2(xp, py(((a + b) / 2.0) as f64)), 3.0, colour(i));
                        let v = if a == b { num(a as f64) } else { format!("{} to {}", num(a as f64), num(b as f64)) };
                        lines.push(if series.len() > 1 { format!("{}: {v}", s.name) } else { v });
                    }
                }
                resp.clone().on_hover_text_at_pointer(lines.join("\n"));
            }
        }
        Plot::Keys { regions, .. } => {
            let lo = regions.iter().map(|r| r.keys.0).min().unwrap_or(0);
            let hi = regions.iter().map(|r| r.keys.1).max().unwrap_or(127);
            // Whole octaves, C to B.
            let (lo, hi) = (lo - lo % 12, (hi - hi % 12 + 11).min(127));
            let span = (hi - lo) as f32 + 1.0;
            let kb_h = 34.0;
            let plot_r = Rect::from_min_max(pos2(area.min.x + 40.0, area.min.y + 20.0), pos2(area.max.x - 8.0, area.max.y - kb_h - 22.0));
            if plot_r.width() < 40.0 || plot_r.height() < 30.0 {
                return;
            }
            let kx = |k: f32| plot_r.min.x + (k - lo as f32) / span * plot_r.width();
            let vy = |v: f32| plot_r.max.y - v / 127.0 * plot_r.height();
            let grid = Stroke::new(1.0, pal.weak.gamma_multiply(0.18));
            for v in [32.0, 64.0, 96.0, 127.0] {
                painter.line_segment([pos2(plot_r.min.x, vy(v)), pos2(plot_r.max.x, vy(v))], grid);
                painter.text(pos2(plot_r.min.x - 6.0, vy(v)), Align2::RIGHT_CENTER, format!("{}", v as u8), small.clone(), pal.weak);
            }
            let mut hovered = None;
            let hover = resp.hover_pos();
            for (i, r) in regions.iter().enumerate() {
                let rect = Rect::from_min_max(pos2(kx(r.keys.0 as f32), vy(r.vels.1 as f32)), pos2(kx(r.keys.1 as f32 + 1.0), vy(r.vels.0 as f32 - 1.0)));
                let c = colour(i);
                painter.rect_filled(rect.shrink(0.5), 2.0, c.gamma_multiply(0.55));
                let edge = if r.missing { Stroke::new(2.0, Color32::from_rgb(232, 80, 90)) } else { Stroke::new(1.0, c) };
                painter.rect_stroke(rect.shrink(0.5), 2.0, edge, egui::StrokeKind::Inside);
                if let Some(root) = r.root.filter(|k| (lo..=hi).contains(k)) {
                    let x = kx(root as f32 + 0.5);
                    if x > rect.min.x && x < rect.max.x {
                        painter.line_segment([pos2(x, rect.min.y + 2.0), pos2(x, rect.max.y - 2.0)], Stroke::new(1.0, Color32::from_white_alpha(140)));
                    }
                }
                if hover.is_some_and(|p| rect.contains(p)) {
                    hovered = Some(i);
                }
            }
            painter.rect_stroke(plot_r, 0.0, Stroke::new(1.0, pal.weak.gamma_multiply(0.35)), egui::StrokeKind::Inside);
            painter.text(pos2(area.min.x + 2.0, plot_r.min.y - 6.0), Align2::LEFT_BOTTOM, "Velocity", small.clone(), pal.weak);
            // The keyboard.
            let kb = Rect::from_min_max(pos2(plot_r.min.x, plot_r.max.y + 4.0), pos2(plot_r.max.x, plot_r.max.y + 4.0 + kb_h));
            let black = |k: u8| matches!(k % 12, 1 | 3 | 6 | 8 | 10);
            for k in lo..=hi {
                if !black(k) {
                    let r = Rect::from_min_max(pos2(kx(k as f32 - if k % 12 == 0 { 0.0 } else { 0.5 }), kb.min.y), pos2(kx(k as f32 + 1.0 + if matches!(k % 12, 4 | 11) { 0.0 } else { 0.5 }), kb.max.y));
                    let used = regions.iter().any(|g| (g.keys.0..=g.keys.1).contains(&k));
                    painter.rect_filled(r.shrink2(vec2(0.5, 0.0)), 1.0, if used { Color32::from_gray(235) } else { Color32::from_gray(150) });
                }
            }
            for k in lo..=hi {
                if black(k) {
                    let r = Rect::from_min_max(pos2(kx(k as f32 + 0.1), kb.min.y), pos2(kx(k as f32 + 0.9), kb.min.y + kb_h * 0.6));
                    painter.rect_filled(r, 1.0, Color32::from_gray(25));
                }
                if k % 12 == 0 {
                    painter.text(pos2(kx(k as f32) + 2.0, kb.max.y + 2.0), Align2::LEFT_TOP, crate::music::note_name(k), small.clone(), pal.weak);
                }
            }
            if let Some(i) = hovered {
                let r = &regions[i];
                let keys = if r.keys.0 == r.keys.1 { crate::music::note_name(r.keys.0) } else { format!("{} to {}", crate::music::note_name(r.keys.0), crate::music::note_name(r.keys.1)) };
                let mut tip = format!("{}\nKeys {keys}, velocity {} to {}", if r.sample.is_empty() { "(no sample)" } else { &r.sample }, r.vels.0, r.vels.1);
                if let Some(root) = r.root {
                    tip.push_str(&format!("\nRoot {}", crate::music::note_name(root)));
                }
                if r.missing {
                    tip.push_str("\nThe sample file isn't there");
                }
                resp.clone().on_hover_text_at_pointer(tip);
            }
        }
        Plot::Heat { w, h, v, min, max, rows, cols, x_name, y_name, .. } => {
            let tex_id = egui::Id::new(("plot-heat", path));
            let key = (*w, *h, min.to_bits(), max.to_bits());
            let cached: Option<((usize, usize, u32, u32), egui::TextureHandle)> = ui.data(|d| d.get_temp(tex_id));
            let tex = match cached {
                Some((k, t)) if k == key => t,
                _ => {
                    let mut px = Vec::with_capacity(w * h * 4);
                    for &val in v {
                        let c = if val.is_finite() { viridis(if max > min { (val - min) / (max - min) } else { 0.5 }) } else { [40, 40, 40] };
                        px.extend([c[0], c[1], c[2], 255]);
                    }
                    let img = egui::ColorImage::from_rgba_unmultiplied([*w, *h], &px);
                    let t = ui.ctx().load_texture(format!("heat-{}", path.display()), img, egui::TextureOptions::NEAREST);
                    ui.data_mut(|d| d.insert_temp(tex_id, (key, t.clone())));
                    t
                }
            };
            let bar_w = 84.0;
            let room = Rect::from_min_max(pos2(area.min.x + 40.0, area.min.y + 6.0), pos2(area.max.x - bar_w, area.max.y - 30.0));
            if room.width() < 20.0 || room.height() < 20.0 {
                return;
            }
            // Cells kept square where the grid allows, otherwise stretched to fill.
            let aspect = *cols as f32 / *rows as f32;
            let (iw, ih) = if room.width() / room.height() > aspect { (room.height() * aspect, room.height()) } else { (room.width(), room.width() / aspect) };
            // A very long, thin grid is stretched, or it would be a line.
            let (iw, ih) = if !(0.125..=8.0).contains(&aspect) { (room.width(), room.height()) } else { (iw, ih) };
            let img_r = Rect::from_min_size(room.min, vec2(iw, ih));
            painter.image(tex.id(), img_r, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
            painter.rect_stroke(img_r, 0.0, Stroke::new(1.0, pal.weak.gamma_multiply(0.35)), egui::StrokeKind::Outside);
            painter.text(pos2(img_r.min.x - 4.0, img_r.min.y), Align2::RIGHT_TOP, "0", small.clone(), pal.weak);
            painter.text(pos2(img_r.min.x - 4.0, img_r.max.y), Align2::RIGHT_BOTTOM, num((rows - 1) as f64), small.clone(), pal.weak);
            painter.text(pos2(img_r.min.x, img_r.max.y + 3.0), Align2::LEFT_TOP, "0", small.clone(), pal.weak);
            painter.text(pos2(img_r.max.x, img_r.max.y + 3.0), Align2::RIGHT_TOP, num((cols - 1) as f64), small.clone(), pal.weak);
            painter.text(pos2(img_r.center().x, img_r.max.y + 3.0), Align2::CENTER_TOP, x_name, small.clone(), pal.weak);
            if !y_name.is_empty() {
                painter.text(pos2(img_r.min.x - 4.0, img_r.center().y), Align2::RIGHT_CENTER, y_name, small.clone(), pal.weak);
            }
            // The colour scale.
            let bar = Rect::from_min_size(pos2(img_r.max.x + 14.0, img_r.min.y), vec2(12.0, ih.max(60.0).min(room.height())));
            let steps = 48;
            for s in 0..steps {
                let t = 1.0 - s as f32 / (steps - 1) as f32;
                let [r, g, b] = viridis(t);
                let y0 = bar.min.y + bar.height() * s as f32 / steps as f32;
                painter.rect_filled(Rect::from_min_max(pos2(bar.min.x, y0), pos2(bar.max.x, y0 + bar.height() / steps as f32 + 0.5)), 0.0, Color32::from_rgb(r, g, b));
            }
            painter.text(pos2(bar.max.x + 4.0, bar.min.y), Align2::LEFT_TOP, short(*max as f64), small.clone(), pal.weak);
            painter.text(pos2(bar.max.x + 4.0, bar.max.y), Align2::LEFT_BOTTOM, short(*min as f64), small.clone(), pal.weak);
            if let Some(p) = resp.hover_pos().filter(|p| img_r.contains(*p)) {
                let fx = ((p.x - img_r.min.x) / iw).clamp(0.0, 0.9999);
                let fy = ((p.y - img_r.min.y) / ih).clamp(0.0, 0.9999);
                let (r, c) = ((fy * *rows as f32) as usize, (fx * *cols as f32) as usize);
                let val = v[(fy * *h as f32) as usize * w + (fx * *w as f32) as usize];
                let averaged = *w < *cols || *h < *rows;
                let what = if val.is_finite() { format!("{}{}", if averaged { "about " } else { "" }, num(val as f64)) } else { "missing".into() };
                let (yn, xn) = (if y_name.is_empty() { "Row" } else { y_name }, if x_name.is_empty() { "Column" } else { x_name });
                resp.clone().on_hover_text_at_pointer(format!("{yn} {r}, {xn} {c}: {what}"));
            }
        }
    }
}
