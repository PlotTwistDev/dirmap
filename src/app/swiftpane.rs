//! The preview of a Swift module: a summary of what it was built for, then its API as an
//! outline to open and search, or its interface as Swift text (see `crate::swiftmod`).

use super::*;
use crate::swiftmod::{DeclKind, Module, Node, Outline};
use eframe::egui::Vec2;
use std::path::Path;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Outline,
    Interface,
}

/// What each row of the outline is: a letter in a coloured square, like Xcode's.
fn badge(n: &Node) -> (&'static str, Color32) {
    let types = Color32::from_rgb(0x8e, 0x6c, 0xd8);
    let funcs = Color32::from_rgb(0x3f, 0xa3, 0x7a);
    let member = n.depth > 1;
    match n.kind {
        DeclKind::Class => ("C", types),
        DeclKind::Struct => ("S", types),
        DeclKind::Enum => ("E", types),
        DeclKind::Actor => ("A", types),
        DeclKind::Protocol => ("P", Color32::from_rgb(0x5b, 0x7f, 0xe0)),
        DeclKind::Extension => ("X", Color32::from_rgb(0xd9, 0x82, 0x2b)),
        DeclKind::Func if member => ("M", funcs),
        DeclKind::Func => ("f", funcs),
        DeclKind::Init | DeclKind::Deinit => ("I", funcs),
        DeclKind::Subscript => ("[ ]", funcs),
        DeclKind::Macro => ("#", funcs),
        DeclKind::Operator | DeclKind::Precedence => ("O", funcs),
        DeclKind::Var => ("V", Color32::from_rgb(0x3d, 0x9f, 0xd6)),
        DeclKind::Case => ("c", Color32::from_rgb(0xc9, 0x9a, 0x2e)),
        DeclKind::Typealias | DeclKind::AssociatedType => ("T", Color32::from_rgb(0xc0, 0x60, 0x7f)),
    }
}

/// For each node: 0 hidden by the search, 1 matches it, 2 something under it does (shown, and
/// open so the match shows).
fn filter(o: &Outline, query: &str) -> Vec<u8> {
    let q = query.to_lowercase();
    let mut keep = vec![0u8; o.nodes.len()];
    for (i, n) in o.nodes.iter().enumerate().skip(1) {
        if n.name.to_lowercase().contains(&q) || n.shown.to_lowercase().contains(&q) {
            keep[i] = 1;
            let mut p = n.parent;
            while p != 0 && keep[p] != 2 {
                keep[p] = keep[p].max(2);
                p = o.nodes[p].parent;
            }
        }
    }
    keep
}

pub(super) fn swift_view(ui: &mut egui::Ui, path: &Path, m: &Module, size: Vec2) {
    let pal = style::pal(ui);
    egui::Frame::new().fill(pal.well).corner_radius(style::RADIUS).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
        ui.set_min_size(size - vec2(16.0, 16.0));
        ui.set_max_size(size - vec2(16.0, 16.0));
        summary(ui, m);
        let Some(o) = &m.outline else {
            ui.add_space(6.0);
            let note = match (&m.problem, m.interfaces.is_empty()) {
                (Some(p), _) => p.clone(),
                (None, true) => "There's no interface in it, only the compiled module, so its API can't be listed. Modules built for distribution (and Apple's SDKs) carry a .swiftinterface beside the compiled module.".into(),
                _ => String::new(),
            };
            ui.label(egui::RichText::new(note).size(11.5).color(pal.weak));
            // What it was built with, from the compiled module.
            if let Some(h) = &m.header
                && !h.depends.is_empty()
            {
                ui.add_space(8.0);
                ui.label(egui::RichText::new(format!("Depends on {} modules", h.depends.len())).size(11.5).strong().color(pal.text));
                egui::ScrollArea::vertical().id_salt(("swift-deps", path)).auto_shrink(false).show(ui, |ui| {
                    ui.label(egui::RichText::new(h.depends.join(", ")).monospace().size(11.5).color(pal.text));
                    if let Some(c) = &h.compiler {
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new(c).size(11.0).color(pal.weak));
                    }
                });
            }
            return;
        };
        ui.add_space(4.0);
        let mode_id = egui::Id::new(("swift-mode", path));
        let search_id = egui::Id::new(("swift-search", path));
        let mut mode = ui.data(|d| d.get_temp::<Mode>(mode_id)).unwrap_or(Mode::Outline);
        let mut query = ui.data(|d| d.get_temp::<String>(search_id)).unwrap_or_default();
        ui.horizontal(|ui| {
            crate::kit::segmented(ui, &mut mode, &[(Mode::Outline, "Outline"), (Mode::Interface, "Interface")], false).on_hover_text("The API as a tree, or the interface file as written");
            if mode == Mode::Outline {
                ui.scope(|ui| {
                    ui.push_id(("swift-search-box", path), |ui| crate::kit::search_field(ui, &mut query, "Search the API"));
                });
            }
        });
        ui.data_mut(|d| {
            d.insert_temp(mode_id, mode);
            d.insert_temp(search_id, query.clone());
        });
        ui.add_space(4.0);
        let rest = vec2(ui.available_width(), ui.available_height().max(60.0));
        match mode {
            Mode::Interface => {
                if let Some((text, truncated)) = &m.raw {
                    super::preview::text_view(ui, path, text, *truncated, rest, m.colours.as_deref());
                }
            }
            Mode::Outline => tree(ui, path, o, &query, rest),
        }
    });
}

/// The module's name, what it's for, and each architecture's files and size.
fn summary(ui: &mut egui::Ui, m: &Module) {
    let pal = style::pal(ui);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(&m.name).size(15.0).strong().color(pal.strong));
        ui.label(egui::RichText::new("Swift module").size(11.5).color(pal.weak));
    });
    let target = m.platform();
    let mut line = Vec::new();
    let plats: Vec<String> = m.slices.iter().filter_map(|s| crate::swiftmod::Target::parse(&s.triple)).map(|t| t.platform()).fold(Vec::new(), |mut v, p| {
        if !v.contains(&p) {
            v.push(p);
        }
        v
    });
    if plats.len() > 1 {
        line.push(plats.join(", "));
    } else if let Some(t) = &target {
        line.push(match &t.version {
            Some(v) => format!("{} {v}", t.platform()),
            None => t.platform(),
        });
    }
    if let Some(c) = m.flags.as_ref().and_then(|f| f.compiler.clone()).or_else(|| m.header.as_ref().and_then(|h| h.compiler.clone())) {
        let mut s = crate::swiftmod::short_compiler(&c);
        if let Some(l) = m.flags.as_ref().and_then(|f| f.language_mode.clone()) {
            s.push_str(&format!(" (language mode {l})"));
        }
        line.push(s);
    }
    if m.flags.as_ref().is_some_and(|f| f.library_evolution) {
        line.push("library evolution".into());
    }
    if let Some(o) = &m.outline {
        line.push(o.counts());
    }
    let tip = "The deployment target it was compiled for. Each API in the outline says when it arrived.";
    ui.label(egui::RichText::new(line.join(" · ")).size(11.5).color(pal.text)).on_hover_text(tip);
    // Each architecture.
    if !m.slices.is_empty() {
        ui.add_space(3.0);
        let font = FontId::proportional(11.5);
        let row_h = 17.0;
        let platforms: std::collections::HashSet<String> = m.slices.iter().filter_map(|s| crate::swiftmod::Target::parse(&s.triple)).map(|t| t.platform()).collect();
        for s in m.slices.iter().take(12) {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::hover());
            let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
            let t = crate::swiftmod::Target::parse(&s.triple);
            let arch = t.as_ref().map_or(s.triple.clone(), |t| t.arch.clone());
            p.text(pos2(r.left(), r.center().y), Align2::LEFT_CENTER, &arch, FontId::monospace(11.5), pal.strong);
            let size_g = p.layout_no_wrap(crate::scan::human(s.bytes), font.clone(), pal.text);
            let size_w = size_g.size().x;
            p.galley(pos2(r.right() - size_w, r.center().y - size_g.size().y / 2.0), size_g, pal.text);
            // The platform when there's more than one in the folder (Mac Catalyst beside macOS).
            let mut what = s.files.join(", ");
            if platforms.len() > 1
                && let Some(t) = &t
            {
                let built = s.target.as_deref().and_then(crate::swiftmod::Target::parse).and_then(|b| b.version);
                what = match built {
                    Some(v) => format!("{} {v} · {what}", t.platform()),
                    None => format!("{} · {what}", t.platform()),
                };
            }
            let x = r.left() + 64.0;
            let clip = Rect::from_min_max(pos2(x, r.top()), pos2(r.right() - size_w - 8.0, r.bottom()));
            p.with_clip_rect(clip.intersect(p.clip_rect())).text(pos2(x, r.center().y), Align2::LEFT_CENTER, what, font.clone(), pal.weak);
            resp.on_hover_text(match &s.target {
                Some(t) => format!("{} (built for {t})", s.triple),
                None => s.triple.clone(),
            });
        }
        if m.slices.len() > 12 {
            ui.label(egui::RichText::new(format!("and {} more", m.slices.len() - 12)).size(11.0).color(pal.weak));
        }
    }
    if let Some(i) = m.interfaces.first()
        && i.from_sdk
    {
        ui.add_space(2.0);
        ui.label(egui::RichText::new("Outline from the SDK interface it was built from").size(11.0).color(pal.weak)).on_hover_text(i.path.display().to_string());
    }
    if let Some(o) = &m.outline
        && o.unavailable > 0
        && let Some(t) = &target
    {
        ui.label(egui::RichText::new(format!("{} {} unavailable on {} left out", o.unavailable, if o.unavailable == 1 { "declaration" } else { "declarations" }, t.platform())).size(11.0).color(pal.weak));
    }
}

/// The outline: containers open and close with a click; a search shows what matches and the
/// types it's in.
fn tree(ui: &mut egui::Ui, path: &Path, o: &Outline, query: &str, size: Vec2) {
    use std::collections::HashSet;
    let pal = style::pal(ui);
    let open_id = egui::Id::new(("swift-open", path));
    let filter_id = egui::Id::new(("swift-filter", path));
    let mut open: HashSet<usize> = ui.data(|d| d.get_temp(open_id)).unwrap_or_default();
    let searching = !query.trim().is_empty();
    let keep: Option<Arc<(String, Vec<u8>)>> = if searching {
        let cached: Option<Arc<(String, Vec<u8>)>> = ui.data(|d| d.get_temp(filter_id));
        Some(match cached {
            Some(c) if c.0 == query => c,
            _ => {
                let k = Arc::new((query.to_string(), filter(o, query.trim())));
                ui.data_mut(|d| d.insert_temp(filter_id, k.clone()));
                k
            }
        })
    } else {
        None
    };
    let mut rows = Vec::new();
    let mut stack: Vec<usize> = o.nodes[0].children.iter().rev().copied().collect();
    while let Some(i) = stack.pop() {
        let k = keep.as_ref().map_or(1, |k| k.1[i]);
        if k == 0 {
            continue;
        }
        rows.push(i);
        if k == 2 || (k == 1 && open.contains(&i)) {
            stack.extend(o.nodes[i].children.iter().rev().copied());
        }
    }
    let mut toggle = None;
    let row_h = 20.0;
    let font = FontId::monospace(11.5);
    if rows.is_empty() {
        ui.label(egui::RichText::new(if searching { "Nothing in the API matches" } else { "No public declarations" }).size(11.5).color(pal.weak));
        return;
    }
    ui.allocate_ui(size, |ui| {
        egui::ScrollArea::vertical().id_salt(("swift-tree", path)).auto_shrink(false).show_rows(ui, row_h, rows.len(), |ui, range| {
            for &i in &rows[range] {
                let n = &o.nodes[i];
                let has_kids = !n.children.is_empty();
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::click());
                let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
                if resp.hovered() {
                    p.rect_filled(r, 3.0, pal.hover);
                }
                let indent = r.left() + 2.0 + (n.depth.saturating_sub(1) as f32) * 14.0;
                let shown_open = keep.as_ref().is_some_and(|k| k.1[i] == 2) || open.contains(&i);
                if has_kids {
                    let c = pos2(indent + 5.0, r.center().y);
                    let pts = if shown_open { vec![c + vec2(-4.0, -2.0), c + vec2(4.0, -2.0), c + vec2(0.0, 3.0)] } else { vec![c + vec2(-2.0, -4.0), c + vec2(3.0, 0.0), c + vec2(-2.0, 4.0)] };
                    p.add(egui::Shape::convex_polygon(pts, pal.weak, Stroke::NONE));
                }
                let (letter, colour) = badge(n);
                let b = Rect::from_min_size(pos2(indent + 13.0, r.center().y - 7.5), vec2(15.0, 15.0));
                p.rect_filled(b, 3.0, colour);
                p.text(b.center(), Align2::CENTER_CENTER, letter, FontId::proportional(if letter.len() > 1 { 7.5 } else { 10.0 }), Color32::WHITE);
                // On the right: when it arrived, or that it's deprecated.
                let mut right = r.right() - 4.0;
                let tag = if n.deprecated { Some(("deprecated".to_string(), Color32::from_rgb(0xd9, 0x82, 0x2b))) } else { n.since.as_ref().map(|v| (format!("{v}+"), pal.weak)) };
                if let Some((t, c)) = tag
                    && r.width() > 220.0
                {
                    let g = p.layout_no_wrap(t, FontId::proportional(10.5), c);
                    let w = g.size().x;
                    p.galley(pos2(right - w, r.center().y - g.size().y / 2.0), g, c);
                    right -= w + 8.0;
                }
                // The name, then the rest of the declaration quieter.
                let mut job = egui::text::LayoutJob::default();
                let name_colour = if keep.as_ref().is_some_and(|k| k.1[i] == 1) { pal.accent } else if n.deprecated { pal.weak } else { pal.strong };
                let mut fmt = egui::TextFormat::simple(font.clone(), name_colour);
                if n.deprecated {
                    fmt.strikethrough = Stroke::new(1.0, pal.weak);
                }
                let (name, tail) = match n.shown.strip_prefix(n.name.as_str()) {
                    Some(t) if !n.name.is_empty() => (n.name.as_str(), t),
                    _ => ("", n.shown.as_str()),
                };
                if n.kind == DeclKind::Extension {
                    job.append("extension ", 0.0, egui::TextFormat::simple(font.clone(), pal.weak));
                }
                job.append(name, 0.0, fmt);
                job.append(tail, 0.0, egui::TextFormat::simple(font.clone(), pal.weak));
                job.wrap.max_rows = 1;
                job.wrap.max_width = (right - (b.right() + 6.0)).max(20.0);
                job.wrap.break_anywhere = true;
                let g = ui.painter().layout_job(job);
                p.galley(pos2(b.right() + 6.0, r.center().y - g.size().y / 2.0), g, pal.text);
                let resp = resp.on_hover_ui(|ui| {
                    ui.set_max_width(520.0);
                    ui.label(egui::RichText::new(&n.full).monospace().size(11.5));
                    if let Some(v) = &n.since {
                        ui.label(format!("Available from version {v}"));
                    }
                    if n.deprecated {
                        ui.label("Deprecated");
                    }
                    if !n.also.is_empty() {
                        ui.label(format!("Also conforms to {}", n.also.join(", ")));
                    }
                    if let Some(d) = &n.doc {
                        ui.separator();
                        ui.label(d);
                    }
                    if has_kids {
                        ui.weak(format!("{} {} inside", n.children.len(), if n.children.len() == 1 { "declaration" } else { "declarations" }));
                    }
                });
                if has_kids && resp.clicked() && !keep.as_ref().is_some_and(|k| k.1[i] == 2) {
                    toggle = Some(i);
                }
                resp.context_menu(|ui| {
                    if ui.button("Copy declaration").clicked() {
                        ui.ctx().copy_text(n.full.clone());
                        ui.close();
                    }
                    if !n.name.is_empty() && ui.button("Copy name").clicked() {
                        ui.ctx().copy_text(n.name.clone());
                        ui.close();
                    }
                });
            }
        });
    });
    if let Some(i) = toggle
        && !open.remove(&i)
    {
        open.insert(i);
    }
    ui.data_mut(|d| d.insert_temp(open_id, open));
}
