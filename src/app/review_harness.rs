#![allow(dead_code)]
//! Test-only, in-process GUI driver for the agent review programme (agent-collab T-0002,
//! reused for T-0003's Storage Analysis coverage).
//!
//! Compiled only under `cfg(test)`; nothing here is in the app. It builds the real `App`,
//! runs its real `ui()` each frame on an `egui::Context` with AccessKit turned on, finds
//! widgets by their accessible label, and sends pointer and key events to them. No window,
//! no OS input events, so no Accessibility or post-event permission is needed.
//!
//! The test is `#[ignore]`d and does nothing unless `DIRMAP_REVIEW_HARNESS` names a scratch
//! folder. Run the compiled test binary only inside the review sandbox, with a scratch HOME.

use super::App;
use super::{ColorMode, group, sizes_text};
use eframe::App as _;
use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
struct Node {
    role: String,
    label: String,
    value: String,
    rect: Option<Rect>,
    disabled: bool,
}

impl Node {
    /// What a person reads on it: egui puts a button's text in `label`, a label's in `value`.
    fn text(&self) -> &str {
        if self.label.is_empty() {
            &self.value
        } else {
            &self.label
        }
    }
}

struct Driver {
    ctx: egui::Context,
    app: App,
    frame: eframe::Frame,
    t: f64,
    start: Instant,
    nodes: Vec<Node>,
    pending: Vec<Event>,
    log: Vec<serde_json::Value>,
    screen: Vec2,
    /// Text painted last frame (what the painter was asked to draw, visible part only).
    painted: Vec<Paint>,
    /// Filled rectangles painted last frame.
    fills: Vec<(Rect, egui::Color32)>,
    /// Text the app put on the clipboard (egui's CopyText output command).
    copied: Vec<String>,
    /// Every text shape submitted last frame, before any clipping (so text laid out off screen
    /// counts too): its words and unclipped rectangle.
    submitted: Vec<(String, Rect)>,
    /// Rectangle outlines painted last frame: rect, clip, stroke colour, stroke width.
    strokes: Vec<(Rect, Rect, egui::Color32, f32)>,
    /// Images painted last frame: rect, clip, texture.
    images: Vec<(Rect, Rect, egui::TextureId)>,
    /// The last whole image uploaded for each texture (the CPU tile fallback's renders among them).
    textures: std::collections::HashMap<egui::TextureId, std::sync::Arc<egui::ColorImage>>,
    /// The mouse cursor the app asked for last frame.
    cursor: egui::CursorIcon,
    /// Filled circles painted last frame: centre, radius, fill.
    circles: Vec<(Pos2, f32, egui::Color32)>,
    /// Stroked paths painted last frame: bounding box, point count, solid stroke colour.
    paths: Vec<(Rect, usize, egui::Color32)>,
    /// Untextured meshes painted last frame: bounds, triangle count.
    meshes: Vec<(Rect, usize)>,
}

/// What `collect_shapes` gathers from one frame's shapes.
#[derive(Default)]
struct Shapes {
    texts: Vec<Paint>,
    fills: Vec<(Rect, egui::Color32)>,
    submitted: Vec<(String, Rect)>,
    strokes: Vec<(Rect, Rect, egui::Color32, f32)>,
    images: Vec<(Rect, Rect, egui::TextureId)>,
    circles: Vec<(Pos2, f32, egui::Color32)>,
    paths: Vec<(Rect, usize, egui::Color32)>,
    meshes: Vec<(Rect, usize)>,
}

/// One piece of painted text: its words, on-screen rectangle (clipped) and colour.
#[derive(Clone, Debug)]
struct Paint {
    text: String,
    rect: Rect,
    color: egui::Color32,
}

fn collect_shapes(shape: &egui::epaint::Shape, clip: Rect, out: &mut Shapes) {
    use egui::epaint::Shape;
    match shape {
        Shape::Vec(v) => v.iter().for_each(|s| collect_shapes(s, clip, out)),
        Shape::Text(t) => {
            let r = t.galley.rect.translate(t.pos.to_vec2());
            if !t.galley.text().is_empty() {
                out.submitted.push((t.galley.text().to_owned(), r));
            }
            let vis = r.intersect(clip);
            if vis.width() > 0.5 && vis.height() > 0.5 && !t.galley.text().is_empty() {
                let color = t
                    .override_text_color
                    .or_else(|| t.galley.job.sections.first().map(|s| s.format.color))
                    .unwrap_or(t.fallback_color);
                out.texts.push(Paint {
                    text: t.galley.text().to_owned(),
                    rect: vis,
                    color,
                });
            }
        }
        Shape::Mesh(m) if m.texture_id != egui::TextureId::default() => {
            let r = m.calc_bounds();
            if r.intersect(clip).area() > 0.0 {
                out.images.push((r, clip, m.texture_id));
            }
        }
        Shape::Mesh(m) if !m.indices.is_empty() => {
            let r = m.calc_bounds();
            if r.intersect(clip).area() > 0.0 {
                out.meshes.push((r, m.indices.len() / 3));
            }
        }
        Shape::Circle(c) if c.fill.a() > 0 && clip.contains(c.center) => {
            out.circles.push((c.center, c.radius, c.fill));
        }
        Shape::Path(p) if p.points.len() >= 2 => {
            if let egui::epaint::ColorMode::Solid(color) = p.stroke.color {
                let r = Rect::from_points(&p.points);
                if r.expand(0.5).intersects(clip) {
                    out.paths.push((r, p.points.len(), color));
                }
            }
        }
        Shape::Rect(r) => {
            let vis = r.rect.intersect(clip);
            if vis.width() > 0.0 && vis.height() > 0.0 {
                if let Some(b) = &r.brush {
                    out.images.push((r.rect, clip, b.fill_texture_id));
                } else if r.fill.a() > 0 {
                    out.fills.push((r.rect, r.fill));
                }
                if r.stroke.width > 0.0 && r.stroke.color.a() > 0 {
                    out.strokes
                        .push((r.rect, clip, r.stroke.color, r.stroke.width));
                }
            }
        }
        _ => {}
    }
}

const SCREEN: Vec2 = Vec2::new(1280.0, 820.0);

impl Driver {
    fn new(path: PathBuf) -> Self {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let app = App::new(&cc, Some(path), true, None);
        Self {
            ctx,
            app,
            frame: eframe::Frame::_new_kittest(),
            t: 0.0,
            start: Instant::now(),
            nodes: Vec::new(),
            pending: Vec::new(),
            log: Vec::new(),
            screen: SCREEN,
            painted: Vec::new(),
            fills: Vec::new(),
            copied: Vec::new(),
            submitted: Vec::new(),
            strokes: Vec::new(),
            images: Vec::new(),
            textures: Default::default(),
            cursor: egui::CursorIcon::Default,
            circles: Vec::new(),
            paths: Vec::new(),
            meshes: Vec::new(),
        }
    }

    fn step(&mut self) {
        // Wall-clock time, so waits measured in real time are also real to egui (double-click
        // and triple-click windows, animations).
        self.t = self.start.elapsed().as_secs_f64();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.screen)),
            time: Some(self.t),
            // egui's default is 2048; the app's CPU tile fallback allows up to 8192 (the GPU path
            // is not used here), so report the 8192 a Mac GPU supports rather than trip the
            // debug assertion in load_texture on a wide map.
            max_texture_side: Some(8192),
            focused: true,
            events: std::mem::take(&mut self.pending),
            ..Default::default()
        };
        let (app, frame) = (&mut self.app, &mut self.frame);
        let mut out = self.ctx.run_ui(input, |ui| app.ui(ui, frame));
        // No painter: textures are not uploaded anywhere, but whole images are kept so tests can
        // read what the CPU tile fallback rendered.
        for (id, deltas) in std::mem::take(&mut out.textures_delta.set) {
            for delta in deltas {
                if delta.pos.is_none() {
                    let egui::ImageData::Color(img) = delta.image;
                    self.textures.insert(id, img);
                }
            }
        }
        for id in std::mem::take(&mut out.textures_delta.free) {
            self.textures.remove(&id);
        }
        let mut shapes = Shapes::default();
        for c in &out.shapes {
            collect_shapes(&c.shape, c.clip_rect, &mut shapes);
        }
        self.painted = shapes.texts;
        self.fills = shapes.fills;
        self.submitted = shapes.submitted;
        self.strokes = shapes.strokes;
        self.images = shapes.images;
        self.circles = shapes.circles;
        self.paths = shapes.paths;
        self.meshes = shapes.meshes;
        self.cursor = out.platform_output.cursor_icon;
        for cmd in &out.platform_output.commands {
            if let egui::OutputCommand::CopyText(t) = cmd {
                self.copied.push(t.clone());
            }
        }
        if let Some(update) = out.platform_output.accesskit_update {
            self.nodes = update
                .nodes
                .iter()
                .map(|(_, n)| Node {
                    role: format!("{:?}", n.role()),
                    label: n.label().unwrap_or_default().to_owned(),
                    value: n.value().unwrap_or_default().to_owned(),
                    rect: n.bounds().map(|b| {
                        Rect::from_min_max(
                            Pos2::new(b.x0 as f32, b.y0 as f32),
                            Pos2::new(b.x1 as f32, b.y1 as f32),
                        )
                    }),
                    disabled: n.is_disabled(),
                })
                .collect();
        }
    }

    /// Runs frames for `d` (wall clock, so background scans and file jobs can finish).
    fn settle(&mut self, d: Duration) {
        let end = Instant::now() + d;
        while Instant::now() < end {
            self.step();
            std::thread::sleep(Duration::from_millis(16));
        }
    }

    /// Runs frames until `f` holds, or panics after `limit`.
    fn wait_for(&mut self, what: &str, limit: Duration, f: impl Fn(&Self) -> bool) {
        let end = Instant::now() + limit;
        loop {
            self.step();
            if f(self) {
                self.note("waited", what);
                return;
            }
            if Instant::now() >= end {
                let seen: Vec<String> = self
                    .nodes
                    .iter()
                    .filter(|n| !n.label.is_empty() || !n.value.is_empty())
                    .map(|n| format!("{}:{:?}:{:?}", n.role, n.label, n.value))
                    .collect();
                panic!(
                    "timed out waiting for: {what}; here {:?}, rows {:?}, selected {:?}; {} nodes, labelled: {seen:#?}",
                    self.app.files.here(),
                    self.row_names(),
                    self.selected(),
                    self.nodes.len()
                );
            }
            std::thread::sleep(Duration::from_millis(16));
        }
    }

    fn here(&self) -> PathBuf {
        match self.app.files.here() {
            crate::fsys::history::Location::Dir(p) => p.clone(),
            other => panic!("not in a folder: {other:?}"),
        }
    }

    fn selected(&self) -> Vec<String> {
        self.app
            .files
            .cur()
            .selected
            .iter()
            .map(|s| s.to_string())
            .collect()
    }

    /// Names in the list, in the order the app shows them (from the app's own display order).
    fn row_names(&self) -> Vec<String> {
        let t = self.app.files.cur();
        let Some(l) = t.listing.as_ref() else {
            return Vec::new();
        };
        t.order
            .iter()
            .map(|&i| l.entries[i as usize].name.to_string())
            .collect()
    }

    /// The on-screen rectangle of a list row: the list's rows are unlabelled AccessKit nodes as
    /// wide as the list, stacked from the top; pair them with the display order.
    fn row_rect(&self, name: &str) -> Rect {
        let names = self.row_names();
        let i = names
            .iter()
            .position(|n| n == name)
            .unwrap_or_else(|| panic!("{name:?} not listed: {names:?}"));
        let mut rows: Vec<Rect> = self
            .nodes
            .iter()
            .filter(|n| n.role == "Unknown" && n.text().is_empty())
            .filter_map(|n| n.rect)
            .filter(|r| {
                r.right() >= SCREEN.x - 1.0 && r.width() > 600.0 && (r.height() - 26.0).abs() < 8.0
            })
            .collect();
        rows.sort_by(|a, b| a.top().total_cmp(&b.top()));
        rows.dedup_by(|a, b| (a.top() - b.top()).abs() < 1.0);
        // Every strip is a row (the column header is split into cells). A wrong pairing shows up
        // as a wrong selection, which the caller checks against the app's own state.
        assert!(
            rows.len() == names.len(),
            "{} row strips for {} names: {rows:?}",
            rows.len(),
            names.len()
        );
        rows[i]
    }

    fn click_row(&mut self, name: &str) {
        let r = self.row_rect(name);
        self.note("click_row", name);
        self.click_at(r.left_center() + Vec2::new(60.0, 0.0), Modifiers::NONE);
    }

    fn double_click_row(&mut self, name: &str) {
        let pos = self.row_rect(name).left_center() + Vec2::new(60.0, 0.0);
        self.note("double_click_row", name);
        self.double_click_at(pos);
    }

    fn has_text(&self, text: &str) -> bool {
        self.has_label(text)
    }

    fn has_label(&self, label: &str) -> bool {
        self.nodes.iter().any(|n| n.text() == label)
    }

    fn find(&self, role: Option<&str>, label: &str) -> Node {
        let hits: Vec<&Node> = self
            .nodes
            .iter()
            .filter(|n| n.text() == label && role.is_none_or(|r| n.role == r) && n.rect.is_some())
            .collect();
        assert!(
            !hits.is_empty(),
            "no widget labelled {label:?} (role {role:?})"
        );
        assert!(
            hits.len() == 1,
            "{} widgets labelled {label:?} (role {role:?}): {hits:?}",
            hits.len()
        );
        hits[0].clone()
    }

    fn note(&mut self, action: &str, target: &str) {
        self.log
            .push(serde_json::json!({"t": self.t, "action": action, "target": target}));
    }

    fn click_at(&mut self, pos: Pos2, modifiers: Modifiers) {
        self.pending.push(Event::PointerMoved(pos));
        self.step();
        self.pending.push(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers,
        });
        self.step();
        self.pending.push(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers,
        });
        self.step();
        self.step();
    }

    fn click(&mut self, role: Option<&str>, label: &str) {
        let n = self.find(role, label);
        self.note(
            if n.disabled {
                "click (AccessKit says disabled)"
            } else {
                "click"
            },
            label,
        );
        self.click_at(n.rect.unwrap().center(), Modifiers::NONE);
    }

    fn double_click_at(&mut self, pos: Pos2) {
        self.pending.push(Event::PointerMoved(pos));
        self.step();
        for _ in 0..2 {
            self.pending.push(Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            });
            self.step();
            self.pending.push(Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            });
            self.step();
        }
        self.step();
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        self.note("key", &format!("{modifiers:?}+{key:?}"));
        // egui's `i.modifiers` (what the app reads) only changes with ModifiersChanged.
        self.pending.push(Event::ModifiersChanged(modifiers));
        self.step();
        self.pending.push(Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        });
        self.step();
        self.pending.push(Event::Key {
            key,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers,
        });
        self.step();
        self.pending.push(Event::ModifiersChanged(Modifiers::NONE));
        self.step();
    }

    fn type_text(&mut self, text: &str) {
        self.note("type", text);
        self.pending.push(Event::Text(text.to_owned()));
        self.step();
        self.step();
    }

    fn dump(&self, dir: &Path, name: &str) {
        let nodes: Vec<_> = self
            .nodes
            .iter()
            .filter(|n| n.rect.is_some())
            .map(|n| {
                serde_json::json!({"role": n.role, "label": n.label, "value": n.value, "disabled": n.disabled,
                    "rect": n.rect.map(|r| [r.min.x, r.min.y, r.max.x, r.max.y])})
            })
            .collect();
        let v = serde_json::json!({"frame_time": self.t, "nodes": nodes});
        std::fs::write(
            dir.join(format!("{name}.json")),
            serde_json::to_string_pretty(&v).unwrap(),
        )
        .unwrap();
    }
}

impl Driver {
    /// Labels on screen that start with `prefix` (cards are labelled "<LABEL> <value>").
    fn starting(&self, prefix: &str) -> Vec<String> {
        let mut v: Vec<String> = self
            .nodes
            .iter()
            .filter(|n| n.rect.is_some() && n.text().starts_with(prefix))
            .map(|n| n.text().to_owned())
            .collect();
        v.sort();
        v.dedup();
        v
    }

    fn any_containing(&self, part: &str) -> bool {
        self.nodes
            .iter()
            .any(|n| n.label.contains(part) || n.value.contains(part))
    }

    fn hover(&mut self, label: &str) {
        let n = self.find(None, label);
        self.note("hover", label);
        self.pending
            .push(Event::PointerMoved(n.rect.unwrap().center()));
        self.step();
    }

    fn analysis_done(&self) -> bool {
        self.app.tree.is_some() && self.app.job.is_none()
    }
}

fn want_u64(v: &serde_json::Value, k: &str) -> u64 {
    v[k].as_u64()
        .unwrap_or_else(|| panic!("expected.json has no {k}"))
}

/// T-0003 coverage: the totals strip, legend, details row, size switch, Applications total and
/// narrow-window dropping, on the real `App::ui`, against numbers worked out independently from
/// `du`/`lstat` by the runner (`DIRMAP_REVIEW_EXPECT`, a JSON file).
#[test]
#[ignore = "drives the real app; needs DIRMAP_REVIEW_HARNESS=<scratch folder> and the review sandbox"]
fn review_t3_summary() {
    let Ok(root) = std::env::var("DIRMAP_REVIEW_HARNESS") else {
        return;
    };
    let root = PathBuf::from(root);
    assert!(
        root.to_string_lossy()
            .contains("/collab-scratch/filescape/"),
        "refusing to run outside the scratch sandbox"
    );
    let want: serde_json::Value = serde_json::from_slice(
        &std::fs::read(std::env::var("DIRMAP_REVIEW_EXPECT").unwrap()).unwrap(),
    )
    .unwrap();
    let tree_dir = root.join("t3");
    let out = root.join("harness-out");
    std::fs::create_dir_all(&out).unwrap();
    let human = crate::scan::human;
    let mut checks: Vec<serde_json::Value> = Vec::new();
    let mut check = |id: &str, what: &str, ok: bool, seen: String| {
        checks.push(serde_json::json!({"row": id, "check": what, "ok": ok, "seen": seen}));
        ok
    };

    let mut d = Driver::new(tree_dir.clone());
    d.wait_for("backup notice", Duration::from_secs(20), |d| {
        d.has_label("OK")
    });
    d.settle(Duration::from_millis(500));
    d.click(Some("Button"), "OK");
    d.wait_for("analysis finished", Duration::from_secs(60), |d| {
        d.analysis_done() && d.app.summary().is_some()
    });
    d.settle(Duration::from_millis(800));
    d.dump(&out, "01-analysis");

    let alloc = want_u64(&want, "alloc");
    let logical = want_u64(&want, "logical");
    let files = want_u64(&want, "files");
    let folders = want_u64(&want, "folders");
    let app_alloc = want_u64(&want, "app_alloc");
    let app_logical = want_u64(&want, "app_logical");
    let app_files = want_u64(&want, "app_files");
    let tree = d.app.tree.clone().unwrap();
    let mut ok = true;
    ok &= check(
        "MV-013",
        "tree alloc = du -sk x1024",
        tree.alloc == alloc,
        format!("{} vs {alloc}", tree.alloc),
    );
    ok &= check(
        "MV-014",
        "tree logical = lstat sum",
        tree.logical == logical,
        format!("{} vs {logical}", tree.logical),
    );
    ok &= check(
        "MV-017",
        "tree files = regular-file names",
        tree.files == files,
        format!("{} vs {files}", tree.files),
    );
    let disk = format!("ON DISK {}", human(alloc));
    let logi = format!("LOGICAL SIZE {}", human(logical));
    let filec = format!("FILES {}", group(files));
    let foldc = format!("FOLDERS {}", group(folders));
    let appc = format!("APPLICATIONS 1 · {}", human(app_alloc));
    for (id, s) in [
        ("MV-013", &disk),
        ("MV-014", &logi),
        ("MV-017", &filec),
        ("MV-017", &foldc),
        ("MV-018", &appc),
    ] {
        ok &= check(
            id,
            &format!("card {s:?} on screen"),
            d.has_label(s),
            format!("{:?}", d.starting(s.split(' ').next().unwrap())),
        );
    }
    for gone in ["CLOUD ONLY", "RECLAIMABLE", "MATCHING"] {
        ok &= check(
            if gone == "MATCHING" {
                "MV-019"
            } else if gone == "CLOUD ONLY" {
                "MV-015"
            } else {
                "MV-016"
            },
            &format!("no {gone} card without cloud files / filter"),
            d.starting(gone).is_empty(),
            format!("{:?}", d.starting(gone)),
        );
    }

    // Legend (Type colours): biggest types first, each "<name> <size>" with the on-disk size.
    let exts: Vec<(String, u64)> = want["ext_alloc"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e[0].as_str().unwrap().to_owned(), e[1].as_u64().unwrap()))
        .collect();
    let sum = d.app.summary().unwrap();
    let legend: Vec<(String, u64)> = sum
        .types
        .iter()
        .map(|i| (i.ext.to_string(), i.bytes))
        .collect();
    ok &= check(
        "MV-023",
        "legend types and on-disk bytes = per-extension du (biggest first)",
        legend == exts,
        format!("{legend:?} vs {exts:?}"),
    );
    let shown: Vec<String> = d
        .nodes
        .iter()
        .filter(|n| n.role == "Button")
        .map(|n| n.text().to_owned())
        .filter(|t| {
            exts.iter().any(|(e, b)| {
                t.ends_with(&human(*b)) && t.to_lowercase().contains(&e.to_lowercase())
            })
        })
        .collect();
    ok &= check(
        "MV-023",
        "legend entries on screen",
        !shown.is_empty(),
        format!("{shown:?}"),
    );

    // Hover a total: its tooltip says what it counts (MV-021).
    d.hover(&logi);
    d.settle(Duration::from_millis(1200));
    d.dump(&out, "02-hover-logical");
    ok &= check(
        "MV-021",
        "LOGICAL SIZE tooltip",
        d.any_containing("Each file's full size")
            && d.any_containing("Click to size the map by this."),
        String::new(),
    );
    d.pending.push(Event::PointerMoved(Pos2::new(5.0, 5.0)));
    d.settle(Duration::from_millis(300));

    // Select something two levels down and zoom into its folder, then switch the measure.
    let mut deep = Vec::new();
    let mut n = &*tree;
    for name in want["select"].as_str().unwrap().split('/') {
        let i = n
            .children
            .iter()
            .position(|c| &*c.name == name)
            .expect("selection path in tree");
        deep.push(i as u32);
        n = &n.children[i];
    }
    d.app.select(deep.clone());
    d.app.zoom = deep[..1].to_vec();
    d.settle(Duration::from_millis(500));
    let (sel0, zoom0) = (d.app.selected.clone(), d.app.zoom.clone());
    ok &= check(
        "DU-004",
        "default measure is On disk",
        d.app.metric == crate::scan::Metric::Disk,
        format!("{:?}", d.app.metric.label()),
    );
    d.click(Some("Button"), &logi);
    d.settle(Duration::from_millis(800));
    d.dump(&out, "03-logical");
    let t2 = d.app.tree.clone().unwrap();
    ok &= check(
        "MV-020",
        "click LOGICAL SIZE sizes the map by logical",
        d.app.metric == crate::scan::Metric::Logical && t2.size == logical,
        format!("{:?} size {}", d.app.metric.label(), t2.size),
    );
    // Children are re-sorted by the new measure, so compare the items by name, not index.
    let names = |t: &crate::scan::Node, p: &[u32]| {
        let mut n = t;
        p.iter()
            .map(|&i| {
                n = &n.children[i as usize];
                n.name.to_string()
            })
            .collect::<Vec<_>>()
            .join("/")
    };
    let sel_n = d.app.selected.as_deref().map(|p| names(&t2, p));
    let zoom_n = names(&t2, &d.app.zoom);
    let (sel0_n, zoom0_n) = (
        sel0.as_deref().map(|p| names(&tree, p)),
        names(&tree, &zoom0),
    );
    ok &= check(
        "DU-003",
        "switch keeps the selected item and zoomed folder (by name), no rescan",
        sel_n == sel0_n
            && zoom_n == zoom0_n
            && sel_n.as_deref() == Some("sub/deep/d.mp4")
            && d.app.job.is_none(),
        format!(
            "{sel_n:?}/{zoom_n:?} (indices {:?}/{:?}) vs {sel0_n:?}/{zoom0_n:?} (indices {sel0:?}/{zoom0:?})",
            d.app.selected, d.app.zoom
        ),
    );
    ok &= check(
        "DU-004",
        "choice saved in settings",
        d.app.settings.size_metric == crate::scan::Metric::Logical,
        String::new(),
    );
    let leg_l: Vec<(String, u64)> = d
        .app
        .summary()
        .unwrap()
        .types
        .iter()
        .map(|i| (i.ext.to_string(), i.bytes))
        .collect();
    let exts_l: Vec<(String, u64)> = want["ext_logical"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e[0].as_str().unwrap().to_owned(), e[1].as_u64().unwrap()))
        .collect();
    ok &= check(
        "DU-002",
        "legend follows the measure (per-extension logical bytes)",
        leg_l == exts_l,
        format!("{leg_l:?} vs {exts_l:?}"),
    );
    let appl = format!("APPLICATIONS 1 · {}", human(app_logical));
    ok &= check(
        "DU-002",
        "Applications total follows the measure",
        d.has_label(&appl),
        format!("{:?}", d.starting("APPLICATIONS")),
    );
    d.click(Some("Button"), &disk);
    d.settle(Duration::from_millis(500));
    ok &= check(
        "MV-020",
        "click ON DISK switches back",
        d.app.metric == crate::scan::Metric::Disk,
        String::new(),
    );

    // Details row (MV-029).
    d.click(Some("Button"), "Details");
    d.settle(Duration::from_millis(500));
    d.dump(&out, "04-details");
    let path_s = tree_dir.to_string_lossy().to_string();
    let sizes = format!("· {}", sizes_text(&tree, crate::scan::Metric::Disk));
    ok &= check(
        "MV-029",
        "details row: folder, both sizes, scan time",
        d.has_label(&path_s) && d.has_label(&sizes) && d.any_containing("· scanned in "),
        format!("sizes {sizes:?}"),
    );
    ok &= check(
        "MV-029",
        "details row: unreadable count",
        d.has_label("· 1 item couldn't be read"),
        format!("errors {}", d.app.scan_errors()),
    );

    // Applications total filters to applications, and again shows everything (MV-018), with a
    // Matching total (MV-019) and the legend following the filter (MV-024).
    d.click(Some("Button"), &appc);
    d.wait_for("apps filter counted", Duration::from_secs(20), |d| {
        d.app.summary().is_some_and(|s| !s.pending)
            && !d.starting("MATCHING").is_empty()
            && !d.any_containing("Counting")
    });
    d.settle(Duration::from_millis(500));
    d.dump(&out, "05-apps-filter");
    let apps_bit = crate::categories::Category::Applications.bit();
    let matching = format!("MATCHING {} · {}", human(app_alloc), group(app_files));
    ok &= check(
        "MV-018",
        "click Applications filters to applications",
        d.app.filter.kinds == apps_bit,
        format!("{}", d.app.filter.kinds),
    );
    ok &= check(
        "MV-019",
        "Matching total = the app's du and file count",
        d.has_label(&matching),
        format!("{:?} want {matching:?}", d.starting("MATCHING")),
    );
    let leg_f: Vec<(String, u64)> = d
        .app
        .summary()
        .unwrap()
        .types
        .iter()
        .map(|i| (i.ext.to_string(), i.bytes))
        .collect();
    let exts_f: Vec<(String, u64)> = want["app_ext_alloc"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e[0].as_str().unwrap().to_owned(), e[1].as_u64().unwrap()))
        .collect();
    ok &= check(
        "MV-024",
        "legend follows the filter",
        leg_f == exts_f,
        format!("{leg_f:?} vs {exts_f:?}"),
    );
    ok &= check(
        "MV-029",
        "details row lists the filter",
        d.any_containing("· Filters: "),
        String::new(),
    );
    ok &= check(
        "MV-013",
        "totals stay whole-scan with a filter",
        d.has_label(&disk) && d.has_label(&filec),
        String::new(),
    );
    d.click(Some("Button"), &appc);
    d.settle(Duration::from_millis(800));
    ok &= check(
        "MV-018",
        "click again shows everything",
        d.app.filter.kinds == 0 && d.starting("MATCHING").is_empty(),
        format!("{}", d.app.filter.kinds),
    );

    // Age colours: no type legend (MV-028).
    d.app.color_mode = ColorMode::Age;
    d.settle(Duration::from_millis(500));
    let legend_buttons = |d: &Driver| {
        d.nodes
            .iter()
            .filter(|n| {
                n.role == "Button"
                    && exts.iter().any(|(e, b)| {
                        n.text().ends_with(&human(*b))
                            && n.text().to_lowercase().contains(&e.to_lowercase())
                    })
            })
            .count()
    };
    ok &= check(
        "MV-028",
        "legend hidden in Age colours",
        legend_buttons(&d) == 0,
        format!("{}", legend_buttons(&d)),
    );
    d.app.color_mode = ColorMode::Type;
    d.settle(Duration::from_millis(500));
    ok &= check(
        "MV-028",
        "legend back in Type colours",
        legend_buttons(&d) > 0,
        format!("{}", legend_buttons(&d)),
    );

    // Narrow window: the least important totals go first (MV-022): Applications (2), Folders (3),
    // Logical (7), Files (8), On disk (9).
    let mut seen_by_width = Vec::new();
    for w in [1280.0, 760.0, 620.0, 520.0, 420.0, 330.0] {
        d.screen = Vec2::new(w, 820.0);
        d.settle(Duration::from_millis(400));
        let present: Vec<&str> = [
            "ON DISK",
            "LOGICAL SIZE",
            "FILES",
            "FOLDERS",
            "APPLICATIONS",
        ]
        .into_iter()
        .filter(|l| !d.starting(&format!("{l} ")).is_empty())
        .collect();
        seen_by_width.push(serde_json::json!({"width": w, "cards": present}));
    }
    let rank = |l: &str| match l {
        "APPLICATIONS" => 2,
        "FOLDERS" => 3,
        "LOGICAL SIZE" => 7,
        "FILES" => 8,
        _ => 9,
    };
    let mut drop_ok = true;
    let mut prev: Vec<String> = Vec::new();
    for s in &seen_by_width {
        let now: Vec<String> = s["cards"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_owned())
            .collect();
        if !prev.is_empty() {
            let dropped: Vec<&String> = prev.iter().filter(|p| !now.contains(p)).collect();
            // Everything dropped ranks below everything kept.
            drop_ok &= dropped
                .iter()
                .all(|x| now.iter().all(|k| rank(x) < rank(k)));
            drop_ok &= now.iter().all(|k| prev.contains(k));
        }
        prev = now;
    }
    let first = seen_by_width[0]["cards"].as_array().unwrap().len();
    let last = seen_by_width.last().unwrap()["cards"]
        .as_array()
        .unwrap()
        .len();
    ok &= check(
        "MV-022",
        "narrowing drops lowest-rank totals first, keeps at least one",
        drop_ok && first == 5 && (1..first).contains(&last),
        serde_json::to_string(&seen_by_width).unwrap(),
    );
    d.screen = SCREEN;
    d.settle(Duration::from_millis(300));

    let result = serde_json::json!({"ok": ok, "checks": checks, "log": d.log});
    std::fs::write(
        out.join("result.json"),
        serde_json::to_string_pretty(&result).unwrap(),
    )
    .unwrap();
    assert!(
        ok,
        "{}",
        serde_json::to_string_pretty(&result["checks"]).unwrap()
    );
}

// ---------------------------------------------------------------------------------------------
// T-0003 treemap navigation (MV-094..107), on the real `App::ui`.

/// Where the map is: the folder on it and the camera's view of that folder's layout.
#[derive(Clone, Debug)]
struct Place {
    zoom: Vec<u32>,
    world: crate::treemap::DRect,
    view: crate::treemap::DRect,
}

impl Place {
    fn same(&self, o: &Place, tol: f64) -> bool {
        let (a, b) = (&self.view, &o.view);
        let t = tol * self.world.w().max(1.0);
        self.zoom == o.zoom
            && (a.x0 - b.x0).abs() < t
            && (a.y0 - b.y0).abs() < t
            && (a.x1 - b.x1).abs() < t
            && (a.y1 - b.y1).abs() < t
    }
}

impl Driver {
    /// The map's on-screen rectangle: the unlabelled interactive node exactly the size of the
    /// map camera's viewport (the painter's response).
    fn map_bounds(&self) -> Rect {
        let (w, h) = self.app.map.camera.viewport();
        let hits: Vec<Rect> = self
            .nodes
            .iter()
            .filter(|n| n.text().is_empty())
            .filter_map(|n| n.rect)
            .filter(|r| (r.width() as f64 - w).abs() < 1.0 && (r.height() as f64 - h).abs() < 1.0)
            .collect();
        assert!(hits.len() == 1, "map node for viewport {w}x{h}: {hits:?}");
        hits[0]
    }

    fn tree(&self) -> std::sync::Arc<crate::scan::Node> {
        self.app.tree.clone().unwrap()
    }

    /// Index path of a "/"-separated name path in the current tree.
    fn abs(&self, names: &str) -> Vec<u32> {
        let tree = self.tree();
        let mut n: &crate::scan::Node = &tree;
        let mut p = Vec::new();
        if names.is_empty() {
            return p;
        }
        for name in names.split('/') {
            let i = n
                .children
                .iter()
                .position(|c| &*c.name == name)
                .unwrap_or_else(|| panic!("{names}: no {name}"));
            p.push(i as u32);
            n = &n.children[i];
        }
        p
    }

    fn names(&self, p: &[u32]) -> String {
        let tree = self.tree();
        let mut n: &crate::scan::Node = &tree;
        let mut v = Vec::new();
        for &i in p {
            match n.children.get(i as usize) {
                Some(c) => {
                    n = c;
                    v.push(n.name.to_string());
                }
                None => v.push(format!("#{i}?")),
            }
        }
        v.join("/")
    }

    /// The tile of `names` on screen now (None if it isn't in the folder on the map).
    fn tile(&self, names: &str) -> Option<Rect> {
        let tree = self.tree();
        let b = self.map_bounds();
        self.app.map.screen_rect_of(&tree, b, &self.abs(names))
    }

    fn place(&self) -> Place {
        Place {
            zoom: self.app.zoom.clone(),
            world: self.app.map.camera.world(),
            view: self.app.map.camera.view(),
        }
    }

    /// Until nothing on the map moves, then a moment more (history records a place once the
    /// view has been still for 0.45 s).
    fn idle(&mut self) {
        self.wait_for("map idle", Duration::from_secs(15), |d| {
            !d.app.map.in_transition() && !d.app.map.camera.is_moving()
        });
        self.settle(Duration::from_millis(650));
    }

    fn press(&mut self, button: PointerButton, pos: Pos2) {
        self.note("press", &format!("{button:?}@{:.0},{:.0}", pos.x, pos.y));
        self.pending.push(Event::PointerMoved(pos));
        self.step();
        for pressed in [true, false] {
            self.pending.push(Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            });
            self.step();
        }
        self.step();
    }

    /// A middle-button drag (pans without starting drag and drop) of `steps` moves by `by`, about
    /// 16 ms apart. Returns how many of the moves happened while a folder animation was running.
    fn middle_drag(&mut self, from: Pos2, by: Vec2, steps: usize) -> usize {
        self.note(
            "middle drag",
            &format!("{steps}x{by:?}@{:.0},{:.0}", from.x, from.y),
        );
        self.pending.push(Event::PointerMoved(from));
        self.step();
        self.pending.push(Event::PointerButton {
            pos: from,
            button: PointerButton::Middle,
            pressed: true,
            modifiers: Modifiers::NONE,
        });
        self.step();
        let mut during = 0;
        for k in 1..=steps {
            if self.app.map.in_transition() {
                during += 1;
            }
            self.pending.push(Event::PointerMoved(from + by * k as f32));
            self.step();
            std::thread::sleep(Duration::from_millis(16));
        }
        // Hold still before letting go, so the release has no fling.
        std::thread::sleep(Duration::from_millis(150));
        self.step();
        self.pending.push(Event::PointerButton {
            pos: from + by * steps as f32,
            button: PointerButton::Middle,
            pressed: false,
            modifiers: Modifiers::NONE,
        });
        self.step();
        during
    }

    fn wheel(&mut self, pos: Pos2, lines: f32) {
        self.note("wheel", &format!("{lines}@{:.0},{:.0}", pos.x, pos.y));
        self.pending.push(Event::PointerMoved(pos));
        self.step();
        self.pending.push(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: Vec2::new(0.0, lines),
            phase: egui::TouchPhase::Move,
            modifiers: Modifiers::NONE,
        });
        self.step();
        self.step();
    }

    fn find_containing(&self, role: &str, part: &str) -> Node {
        let hits: Vec<&Node> = self
            .nodes
            .iter()
            .filter(|n| n.role == role && n.text().contains(part) && n.rect.is_some())
            .collect();
        assert!(
            hits.len() == 1,
            "{} {role} widgets containing {part:?}: {hits:?}",
            hits.len()
        );
        hits[0].clone()
    }

    /// Storage Analysis breadcrumb part (the toolbar row right of Zoom to selection; the file
    /// manager has its own breadcrumb lower down). The last part reads "<name>  ⏷".
    fn crumb(&self, name: &str) -> Option<Rect> {
        let z = self.find(Some("Button"), ZOOM_SEL).rect.unwrap();
        let last = format!("{name}  ⏷");
        let hits: Vec<Rect> = self
            .nodes
            .iter()
            .filter(|n| n.role == "Button" && (n.text() == name || n.text() == last))
            .filter_map(|n| n.rect)
            .filter(|r| r.left() > z.right() + 20.0 && (r.center().y - z.center().y).abs() < 8.0)
            .collect();
        assert!(hits.len() <= 1, "{} crumbs {name:?}", hits.len());
        hits.first().copied()
    }

    /// The ⏷ beside Zoom to selection.
    fn focus_menu(&mut self) {
        let z = self.find(Some("Button"), ZOOM_SEL).rect.unwrap();
        let m = self
            .nodes
            .iter()
            .filter(|n| n.role == "Button" && n.text() == "⏷")
            .filter_map(|n| n.rect)
            .find(|r| {
                (r.left() - z.right()).abs() < 4.0 && (r.center().y - z.center().y).abs() < 6.0
            })
            .expect("⏷ beside Zoom to selection");
        self.note("click", "focus menu ⏷");
        self.click_at(m.center(), Modifiers::NONE);
        self.settle(Duration::from_millis(200));
    }

    fn focus_action(&mut self, item: &str) {
        self.focus_menu();
        let n = self.find_containing("Button", item);
        self.note("click", item);
        self.click_at(n.rect.unwrap().center(), Modifiers::NONE);
    }

    /// Item rectangle as fractions of the map: centre x, centre y, width, height.
    fn frac(&self, r: Rect) -> [f32; 4] {
        let b = self.map_bounds();
        [
            (r.center().x - b.left()) / b.width(),
            (r.center().y - b.top()) / b.height(),
            r.width() / b.width(),
            r.height() / b.height(),
        ]
    }
}

const ZOOM_SEL: &str = "Zoom to the selection: bring the selected file or folder into view";
const BACK: &str = "Back (Alt+Left, or the mouse's back button)";
const FORWARD: &str = "Forward (Alt+Right)";
const UP: &str = "Up one level (right-click on the map)";
const WHOLE: &str = "Whole map: back to the whole scan (Home)";

fn inside(b: Rect, r: Rect) -> bool {
    b.expand(0.5).contains_rect(r)
}

/// T-0003 coverage: treemap navigation (breadcrumbs, opening folders, zoom to selection, up, whole
/// map, Back/Forward and its 200-place limit, resizing, Lock Focus and the focus actions, clicks
/// during an animation), driven through real pointer and key events on the real `App::ui`.
#[test]
#[ignore = "drives the real app; needs DIRMAP_REVIEW_HARNESS=<scratch folder> and the review sandbox"]
fn review_t3_nav() {
    let Ok(root) = std::env::var("DIRMAP_REVIEW_HARNESS") else {
        return;
    };
    let root = PathBuf::from(root);
    assert!(
        root.to_string_lossy()
            .contains("/collab-scratch/filescape/"),
        "refusing to run outside the scratch sandbox"
    );
    let tree_dir = root.join("t3");
    let out = root.join("harness-out");
    std::fs::create_dir_all(&out).unwrap();
    let mut checks: Vec<serde_json::Value> = Vec::new();
    let mut ok = true;
    macro_rules! check {
        ($id:expr, $what:expr, $cond:expr, $seen:expr) => {{
            let c: bool = $cond;
            eprintln!("CHECK {} {} {}: {}", if c { "ok  " } else { "FAIL" }, $id, $what, $seen);
            checks.push(serde_json::json!({"row": $id, "check": $what, "ok": c, "seen": $seen}));
            ok &= c;
            c
        }};
    }

    let mut d = Driver::new(tree_dir.clone());
    d.wait_for("backup notice", Duration::from_secs(20), |d| {
        d.has_label("OK")
    });
    d.settle(Duration::from_millis(500));
    d.click(Some("Button"), "OK");
    d.wait_for("analysis finished", Duration::from_secs(60), |d| {
        d.analysis_done()
    });
    d.idle();
    d.dump(&out, "n01-analysis");
    let b = d.map_bounds();
    let smooth = d.app.feel().smooth;
    check!(
        "setup",
        "map found, whole scan on it, smooth zoom on",
        d.app.zoom.is_empty() && d.app.map.camera.is_full() && smooth,
        format!("bounds {b:?} zoom {:?} smooth {smooth}", d.app.zoom)
    );
    let start = d.place();

    // ---- MV-107 / opening a folder: click selects, double-click opens the folder holding it ----
    let mp4 = "sub/deep/d.mp4";
    // A small file (4000 B of a ~1.4 MB tree), so framing it means zooming well in.
    let tgt = "sub/deep/s3.txt";
    let r = d.tile(mp4).expect("d.mp4 tile at the top level");
    d.click_at(r.center(), Modifiers::NONE);
    d.settle(Duration::from_millis(400));
    check!(
        "MV-094",
        "click a tile selects it",
        d.app.selected.as_deref() == Some(&d.abs(mp4)[..]),
        format!("{:?}", d.app.selected.as_deref().map(|p| d.names(p)))
    );
    // Where the click during the animation goes: the map's right edge, which in sub/deep's layout
    // is the strip of small s*.txt files (d.mp4 fills most of the rest), so a click that wasn't
    // ignored would select something other than d.mp4.
    let jpg_at = d.map_bounds().right_center() - Vec2::new(8.0, 0.0);
    // egui counts a click within 0.6 s of the one before last as a triple click.
    d.settle(Duration::from_millis(700));
    d.double_click_at(r.center());
    let opening = d.app.map.in_transition();
    // A click during the folder animation is ignored...
    d.click_at(jpg_at, Modifiers::NONE);
    let still = d.app.map.in_transition();
    check!(
        "MV-107",
        "click during the opening animation is ignored",
        opening && still && d.app.selected.as_deref() == Some(&d.abs(mp4)[..]),
        format!(
            "in transition before/after {opening}/{still}; selected {:?}",
            d.app.selected.as_deref().map(|p| d.names(p))
        )
    );
    d.idle();
    check!(
        "MV-094",
        "double-click opens the folder holding the file",
        d.names(&d.app.zoom) == "sub/deep",
        d.names(&d.app.zoom)
    );
    let crumbs = (
        d.has_label("t3"),
        d.has_label("sub"),
        d.has_label("deep  ⏷"),
    );
    check!(
        "MV-094",
        "breadcrumbs show t3 / sub / deep",
        crumbs == (true, true, true),
        format!("{crumbs:?}")
    );
    d.dump(&out, "n02-deep");
    let deep_place = d.place();

    // ---- breadcrumbs ----
    let at = d.crumb("sub").expect("sub crumb").center();
    d.note("click crumb", "sub");
    d.click_at(at, Modifiers::NONE);
    let wheel_at = d.map_bounds().center();
    // ...while the wheel still works during an animation (going up to sub).
    let closing = d.app.map.in_transition();
    let z0 = d.app.map.camera.zoom();
    d.wheel(wheel_at, 3.0);
    d.settle(Duration::from_millis(500));
    let z1 = d.app.map.camera.zoom();
    check!(
        "MV-107",
        "wheel during the animation still zooms",
        closing && z1 > z0 * 1.05,
        format!("in transition {closing}; zoom {z0:.3} -> {z1:.3}")
    );
    d.idle();
    check!(
        "MV-094",
        "breadcrumb 'sub' jumps to sub",
        d.names(&d.app.zoom) == "sub",
        d.names(&d.app.zoom)
    );
    let at = d.crumb("t3").expect("t3 crumb").center();
    d.note("click crumb", "t3");
    d.click_at(at, Modifiers::NONE);
    d.idle();
    check!(
        "MV-094",
        "breadcrumb 't3' jumps to the whole scan",
        d.app.zoom.is_empty(),
        d.names(&d.app.zoom)
    );

    // ---- MV-097 Home key and Whole map button ----
    d.app.zoom = d.abs("sub/deep");
    d.idle();
    d.pending.push(Event::PointerMoved(d.map_bounds().center()));
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    check!(
        "MV-097",
        "Home returns to the whole scan",
        d.app.zoom.is_empty() && d.app.map.camera.is_full(),
        format!(
            "{} full {}",
            d.names(&d.app.zoom),
            d.app.map.camera.is_full()
        )
    );
    d.app.zoom = d.abs("sub");
    d.idle();
    d.wheel(d.map_bounds().center(), 4.0);
    d.idle();
    d.click(Some("Button"), WHOLE);
    d.idle();
    check!(
        "MV-097",
        "Whole map button returns to the whole scan",
        d.app.zoom.is_empty() && d.app.map.camera.is_full(),
        format!(
            "{} full {}",
            d.names(&d.app.zoom),
            d.app.map.camera.is_full()
        )
    );

    // ---- MV-096 right-click / Up ----
    d.app.zoom = d.abs("sub/deep");
    d.idle();
    let c = d.map_bounds().center();
    d.wheel(c, 4.0);
    d.idle();
    let zin = d.app.map.camera.zoom();
    d.press(PointerButton::Secondary, c);
    d.idle();
    check!(
        "MV-096",
        "right-click when zoomed in zooms out within the folder",
        zin > 1.05 && d.names(&d.app.zoom) == "sub/deep" && d.app.map.camera.zoom() < zin / 1.05,
        format!(
            "zoom {zin:.3} -> {:.3} in {}",
            d.app.map.camera.zoom(),
            d.names(&d.app.zoom)
        )
    );
    if !d.app.map.camera.is_full() {
        d.press(PointerButton::Secondary, c);
        d.idle();
    }
    // Select the small file by clicking its tile (0.7 s after the right-click, so it is a single click).
    d.settle(Duration::from_millis(700));
    let st = d.tile(tgt).expect("s3.txt tile in sub/deep");
    d.click_at(st.center(), Modifiers::NONE);
    d.settle(Duration::from_millis(700));
    check!(
        "MV-095",
        "s3.txt selected by clicking its tile",
        d.app.selected.as_deref() == Some(&d.abs(tgt)[..]),
        format!(
            "{:?} tile {st:?}",
            d.app.selected.as_deref().map(|p| d.names(p))
        )
    );
    d.press(PointerButton::Secondary, c);
    d.idle();
    check!(
        "MV-096",
        "right-click with the whole folder in view goes to the parent",
        d.names(&d.app.zoom) == "sub",
        d.names(&d.app.zoom)
    );
    d.click(Some("Button"), UP);
    d.idle();
    check!(
        "MV-096",
        "toolbar Up goes to the parent",
        d.app.zoom.is_empty(),
        d.names(&d.app.zoom)
    );

    // ---- MV-095 Zoom to selection from another folder ----
    d.app.zoom = d.abs("Tool.app");
    d.idle();
    let sel_ok = d.app.selected.as_deref() == Some(&d.abs(tgt)[..]);
    d.click(Some("Button"), ZOOM_SEL);
    d.idle();
    let t = d.tile(tgt);
    let f = t.map(|r| d.frac(r));
    check!(
        "MV-095",
        "Zoom to selection moves out of Tool.app and frames s3.txt",
        sel_ok
            && d.abs(tgt).starts_with(&d.app.zoom)
            && t.is_some_and(|r| inside(d.map_bounds(), r))
            && f.is_some_and(|f| f[2].max(f[3]) > 0.75
                && (f[0] - 0.5).abs() < 0.05
                && (f[1] - 0.5).abs() < 0.05),
        format!("zoom {:?}; frac {f:?}", d.names(&d.app.zoom))
    );
    // F-062 / T3-ZOOM-DOC: Help says it moves to a folder holding both Tool.app and s3.txt
    // (here the scan root t3), not to s3.txt's own folder sub/deep. Pin that, so a change of
    // behaviour shows up as a Help mismatch.
    check!(
        "MV-095",
        "Zoom to selection from Tool.app opens the common folder t3, as Help says",
        d.app.zoom.is_empty(),
        d.names(&d.app.zoom)
    );
    d.dump(&out, "n03-zoom-sel");

    // ---- MV-105 focus actions ----
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    d.focus_action("Fit Item to View");
    d.idle();
    let f = d.tile(tgt).map(|r| d.frac(r));
    check!(
        "MV-105",
        "Fit Item to View: s3.txt fills the map",
        d.tile(tgt).is_some_and(|r| inside(d.map_bounds(), r))
            && f.is_some_and(|f| f[2].max(f[3]) > 0.95),
        format!("{f:?}")
    );
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    d.focus_action("Focus on Item");
    d.idle();
    let f_focus = d.tile(tgt).map(|r| d.frac(r));
    check!(
        "MV-105",
        "Focus on Item: s3.txt framed with room around it (like Zoom to selection)",
        f_focus.is_some_and(|f| f[2].max(f[3]) > 0.75
            && f[2].max(f[3]) < 0.95
            && (f[0] - 0.5).abs() < 0.05),
        format!("{f_focus:?}")
    );
    // Move it off centre with a drag, then Centre on Item. The drag starts in the map's corner,
    // off the selected tile: a drag that starts on a selected tile carries it (drag and drop).
    let c = d.map_bounds().left_top() + Vec2::new(12.0, 12.0);
    assert!(
        !d.tile(tgt).unwrap().contains(c),
        "drag would start on the selected tile"
    );
    d.pending.push(Event::PointerMoved(c));
    d.step();
    d.pending.push(Event::PointerButton {
        pos: c,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    d.step();
    for k in 1..=10 {
        d.pending.push(Event::PointerMoved(
            c + Vec2::new(12.0 * k as f32, 6.0 * k as f32),
        ));
        d.step();
        std::thread::sleep(Duration::from_millis(16));
    }
    let panning = d.app.map.dragging
        && !egui::DragAndDrop::has_payload_of_type::<super::browser::DragItems>(&d.ctx);
    std::thread::sleep(Duration::from_millis(120));
    d.step();
    d.pending.push(Event::PointerButton {
        pos: c + Vec2::new(120.0, 60.0),
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    d.step();
    d.idle();
    let zoom_before = d.app.map.camera.zoom();
    let off = d.tile(tgt).map(|r| d.frac(r));
    d.focus_action("Centre on Item");
    d.idle();
    let f = d.tile(tgt).map(|r| d.frac(r));
    check!(
        "MV-105",
        "Centre on Item: back in the middle at the same zoom",
        panning
            && off.is_some_and(|o| (o[0] - 0.5).abs() > 0.03)
            && f.is_some_and(|f| (f[0] - 0.5).abs() < 0.01 && (f[1] - 0.5).abs() < 0.01)
            && (d.app.map.camera.zoom() / zoom_before - 1.0).abs() < 0.01,
        format!(
            "dragged {off:?} -> {f:?}; zoom {zoom_before:.3} -> {:.3}",
            d.app.map.camera.zoom()
        )
    );
    let centred = d.place();
    d.focus_action("Return to Previous View");
    d.idle();
    let back_place = d.place();
    check!(
        "MV-105",
        "Return to Previous View goes back to the dragged view",
        !back_place.same(&centred, 0.005)
            && d.tile(tgt)
                .map(|r| d.frac(r))
                .is_some_and(|f| off.is_some_and(|o| (f[0] - o[0]).abs() < 0.01)),
        format!("{:?}", d.tile(tgt).map(|r| d.frac(r)))
    );

    // ---- MV-099 / MV-098 Back and Forward retrace places exactly ----
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    let p0 = d.place();
    let r = d.tile("sub").unwrap();
    d.double_click_at(r.center());
    d.idle();
    let p1 = d.place();
    d.wheel(d.map_bounds().center() + Vec2::new(-80.0, -40.0), 3.0);
    d.idle();
    let p2 = d.place();
    let m = d.map_bounds().center();
    d.press(PointerButton::Extra1, m);
    d.idle();
    let a = d.place();
    d.key(Key::ArrowLeft, Modifiers::ALT);
    d.idle();
    let bp = d.place();
    d.click(Some("Button"), FORWARD);
    d.idle();
    let c1 = d.place();
    d.press(PointerButton::Extra2, m);
    d.idle();
    let c2 = d.place();
    d.click(Some("Button"), BACK);
    d.idle();
    let c3 = d.place();
    d.key(Key::ArrowRight, Modifiers::ALT);
    d.idle();
    let c4 = d.place();
    let tol = 0.002;
    check!(
        "MV-099",
        "mouse back, Alt+Left, toolbar Forward, mouse forward, toolbar Back, Alt+Right",
        a.same(&p1, tol)
            && bp.same(&p0, tol)
            && c1.same(&p1, tol)
            && c2.same(&p2, tol)
            && c3.same(&p1, tol)
            && c4.same(&p2, tol),
        format!(
            "{:?}",
            [&p0, &p1, &p2, &a, &bp, &c1, &c2, &c3, &c4].map(|p| (
                d.names(&p.zoom),
                [p.view.x0, p.view.y0, p.view.x1, p.view.y1]
            ))
        )
    );
    check!(
        "MV-098",
        "opening a folder and zooming each make a place",
        !p1.same(&p0, tol) && !p2.same(&p1, tol),
        String::new()
    );

    // ---- MV-107 dragging during a folder animation (T3-DRAG-DOC) ----
    // From the whole scan, Back returns to p2 (sub, zoomed in) through a folder animation. A
    // middle-button drag made and released during that animation does not pan, so the map settles
    // exactly at p2; Help said dragging always responds. Two things drop it: MapView::pan returns
    // while a transition runs, and the end of the transition applies the place's view anyway
    // (mutant D1, without the first, still settles at p2). The same drag once the map is still
    // pans (the control).
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    d.key(Key::ArrowLeft, Modifiers::ALT);
    let animating = d.app.map.in_transition();
    let corner = d.map_bounds().left_top() + Vec2::new(12.0, 12.0);
    let during = d.middle_drag(corner, Vec2::new(8.0, 4.0), 6);
    let still_animating = d.app.map.in_transition();
    d.idle();
    let q = d.place();
    let during_after = d.middle_drag(corner, Vec2::new(8.0, 4.0), 6);
    d.idle();
    let q2 = d.place();
    check!(
        "MV-107",
        "a drag during the folder animation is ignored; the same drag after it pans",
        animating && during == 6 && still_animating && q.same(&p2, 1e-9) && !q2.same(&q, tol),
        format!(
            "animating at press {animating}, {during}/6 moves during it, still at release {still_animating}; \
             during-drag moved view {} ({:?} vs p2 {:?}); control drag ({during_after} moves animating) moved view {}",
            !q.same(&p2, tol),
            [q.view.x0, q.view.y0],
            [p2.view.x0, p2.view.y0],
            !q2.same(&q, tol)
        )
    );
    // A drag that starts during the animation and carries on after it moves the map (Help:
    // "hold the button and keep dragging"). Back from the whole scan returns to q2 by animation.
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    d.key(Key::ArrowLeft, Modifiers::ALT);
    let animating = d.app.map.in_transition();
    let during = d.middle_drag(corner, Vec2::new(2.0, 1.0), 60);
    d.idle();
    let q3 = d.place();
    check!(
        "MV-107",
        "a drag started during the folder animation pans once it has finished",
        animating && during > 0 && during < 60 && q3.zoom == q2.zoom && !q3.same(&q2, tol),
        format!(
            "animating at press {animating}, {during}/60 moves during it; moved view {} ({:?} vs {:?})",
            !q3.same(&q2, tol),
            [q3.view.x0, q3.view.y0],
            [q2.view.x0, q2.view.y0]
        )
    );

    // ---- MV-100 / MV-101 resize keeps the selected item ----
    // The Back/Forward clicks above selected other tiles; select s3.txt again (app state).
    d.note("state", "select s3.txt");
    d.app.select(d.abs(tgt));
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    d.click(Some("Button"), ZOOM_SEL);
    d.idle();
    // Off centre, so "the same place" means something.
    d.wheel(d.map_bounds().center() + Vec2::new(150.0, 80.0), -1.0);
    d.idle();
    let before = d.place();
    let f0 = d.frac(d.tile(tgt).unwrap());
    let w0 = d.app.map.camera.world();
    d.screen = Vec2::new(980.0, 700.0);
    d.step();
    d.step();
    let scaled = (d.app.map.camera.world(), d.app.map.camera.viewport());
    // While the old layout is scaled (before it is laid out again), s3.txt is already kept.
    let ts = d.tile(tgt);
    let fs = ts.map(|r| d.frac(r));
    check!(
        "MV-100",
        "while still scaled (old layout), selected s3.txt already on screen near where it was",
        scaled.0 == w0
            && ts.is_some_and(|r| inside(d.map_bounds(), r))
            && fs.is_some_and(|f| (f[0] - f0[0]).abs() < 0.12 && (f[1] - f0[1]).abs() < 0.12),
        format!("{f0:?} -> {fs:?} (world {:?})", scaled.0)
    );
    d.settle(Duration::from_millis(600));
    d.idle();
    let relaid = (d.app.map.camera.world(), d.app.map.camera.viewport());
    let b2 = d.map_bounds();
    let t2 = d.tile(tgt);
    let f2 = t2.map(|r| d.frac(r));
    check!(
        "MV-101",
        "while resizing the old layout is scaled; once settled it is laid out for the new size",
        scaled.0 == w0
            && (scaled.1.0 - b2.width() as f64).abs() < 0.5
            && (relaid.0.w() - b2.width() as f64).abs() < 0.5
            && (relaid.0.h() - b2.height() as f64).abs() < 0.5,
        format!(
            "world right after {:?} (was {:?}), after settling {:?}; viewport {:?}",
            scaled.0, w0, relaid.0, relaid.1
        )
    );
    check!(
        "MV-100",
        "selected s3.txt still on screen, about the same place and size",
        t2.is_some_and(|r| inside(b2, r))
            && f2.is_some_and(|f| (f[0] - f0[0]).abs() < 0.12 && (f[1] - f0[1]).abs() < 0.12),
        format!("{f0:?} -> {f2:?}")
    );
    d.dump(&out, "n04-resized");
    d.screen = SCREEN;
    d.settle(Duration::from_millis(600));
    d.idle();
    let after = d.place();
    check!(
        "MV-100",
        "smaller then bigger again brings back exactly what you had",
        after.same(&before, 1e-6),
        format!("{:?} vs {:?}", after.view, before.view)
    );
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    d.screen = Vec2::new(900.0, 640.0);
    d.settle(Duration::from_millis(600));
    d.idle();
    let full_small = d.app.map.camera.is_full();
    d.screen = SCREEN;
    d.settle(Duration::from_millis(600));
    d.idle();
    check!(
        "MV-100",
        "fully zoomed out stays fully zoomed out across a resize",
        full_small && d.app.map.camera.is_full(),
        String::new()
    );

    // ---- MV-106 Back after the map changed shape finds the item again ----
    d.click(Some("Button"), ZOOM_SEL);
    d.idle();
    d.click_at(
        d.tile("sub/c.png")
            .map(|r| r.center())
            .unwrap_or(d.map_bounds().center()),
        Modifiers::NONE,
    );
    d.settle(Duration::from_millis(300));
    d.app.selected = None; // not kept by the selection: only by history
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    d.screen = Vec2::new(900.0, 760.0);
    d.settle(Duration::from_millis(600));
    d.idle();
    d.key(Key::ArrowLeft, Modifiers::ALT);
    d.idle();
    let t = d.tile(tgt);
    let f = t.map(|r| d.frac(r));
    check!(
        "MV-106",
        "Back after a resize shows s3.txt framed again",
        t.is_some_and(|r| inside(d.map_bounds(), r)) && f.is_some_and(|f| f[2].max(f[3]) > 0.6),
        format!("zoom {} frac {f:?}", d.names(&d.app.zoom))
    );
    d.screen = SCREEN;
    d.settle(Duration::from_millis(600));
    d.idle();
    // Forward after a resize likewise: frame s3.txt (a place noting it), Back to the whole scan,
    // change the map's shape, then Forward. s3.txt stays selected throughout: clearing the
    // selection closes the preview pane, which changes the map's shape and records another place.
    // The map is fully zoomed out when Forward is pressed, so the selection can't be what frames it.
    d.note("state", "select s3.txt");
    d.app.select(d.abs(tgt));
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    let hp = d.place();
    d.click(Some("Button"), ZOOM_SEL);
    d.idle();
    d.key(Key::ArrowLeft, Modifiers::ALT);
    d.idle();
    let home_back = d.place().same(&hp, 0.002) && d.app.map.camera.is_full();
    d.screen = Vec2::new(940.0, 600.0);
    d.settle(Duration::from_millis(600));
    d.idle();
    let full_resized = d.app.map.camera.is_full();
    d.key(Key::ArrowRight, Modifiers::ALT);
    d.idle();
    let t = d.tile(tgt);
    let f = t.map(|r| d.frac(r));
    check!(
        "MV-106",
        "Forward after a resize shows s3.txt framed again",
        home_back
            && full_resized
            && t.is_some_and(|r| inside(d.map_bounds(), r))
            && f.is_some_and(|f| f[2].max(f[3]) > 0.6),
        format!(
            "Back to the whole map {home_back}, still whole after resize {full_resized}; zoom {} frac {f:?}",
            d.names(&d.app.zoom)
        )
    );
    d.screen = SCREEN;
    d.settle(Duration::from_millis(600));
    d.idle();

    // ---- MV-102 / MV-103 Lock Focus from the dropdown, the chip unlocks ----
    d.app.select(d.abs(tgt));
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    d.focus_action("Lock Focus");
    d.settle(Duration::from_millis(300));
    check!(
        "MV-102",
        "Lock Focus from ⏷ locks the selection",
        d.app.focus_lock.as_deref() == Some(&d.abs(tgt)[..]),
        format!("{:?}", d.app.focus_lock.as_deref().map(|p| d.names(p)))
    );
    // The lock keeps s3.txt in view even with something else selected.
    d.click(Some("Button"), ZOOM_SEL);
    d.idle();
    d.app.select(d.abs("b.jpg"));
    d.settle(Duration::from_millis(300));
    let fl0 = d.frac(d.tile(tgt).unwrap());
    d.screen = Vec2::new(1000.0, 700.0);
    d.settle(Duration::from_millis(600));
    d.idle();
    let tl = d.tile(tgt);
    let fl = tl.map(|r| d.frac(r));
    check!(
        "MV-102",
        "locked s3.txt (not the selected b.jpg) kept in view across a resize",
        tl.is_some_and(|r| inside(d.map_bounds(), r))
            && fl.is_some_and(|f| (f[0] - fl0[0]).abs() < 0.12 && (f[1] - fl0[1]).abs() < 0.12),
        format!("{fl0:?} -> {fl:?}")
    );
    d.screen = SCREEN;
    d.settle(Duration::from_millis(600));
    d.idle();
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    let bb = d.map_bounds();
    let chip = Pos2::new(bb.left() + 40.0, bb.bottom() - 18.0);
    d.pending.push(Event::PointerMoved(chip));
    d.settle(Duration::from_millis(1200));
    let tip = d.any_containing("Click to unlock focus");
    d.dump(&out, "n05-lock-chip");
    d.click_at(chip, Modifiers::NONE);
    d.settle(Duration::from_millis(300));
    check!(
        "MV-103",
        "Focus locked chip: tooltip, and a click unlocks",
        tip && d.app.focus_lock.is_none(),
        format!("tooltip {tip}, lock {:?}", d.app.focus_lock)
    );

    // ---- MV-104 the lock falls back to the nearest folder when its item goes ----
    d.app.select(d.abs(tgt));
    d.settle(Duration::from_millis(200));
    d.focus_action("Lock Focus");
    d.settle(Duration::from_millis(300));
    let locked = d.app.focus_lock.as_deref() == Some(&d.abs(tgt)[..]);
    let gone = tree_dir.join(tgt);
    std::fs::remove_file(&gone).unwrap();
    d.note("removed", &gone.to_string_lossy());
    let noticed = {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            d.step();
            let has = d.app.tree.as_ref().is_some_and(|t| {
                let deep = d.abs("sub/deep");
                t.at(&deep)
                    .is_some_and(|n| n.children.iter().all(|c| &*c.name != "s3.txt"))
            });
            if has || Instant::now() > end {
                break has;
            }
            std::thread::sleep(Duration::from_millis(16));
        }
    };
    d.settle(Duration::from_millis(500));
    check!(
        "MV-104",
        "deleted locked item: the lock moves to sub/deep",
        locked
            && noticed
            && d.app.focus_lock.as_deref().map(|p| d.names(p)).as_deref() == Some("sub/deep"),
        format!(
            "locked {locked}, change noticed {noticed}, lock now {:?}",
            d.app.focus_lock.as_deref().map(|p| d.names(p))
        )
    );
    d.app.focus_lock = None;

    // ---- MV-098 history keeps 200 places (about 4 minutes; mutation runs of other rows skip it) ----
    if std::env::var_os("DIRMAP_REVIEW_SKIP_CAP").is_some() {
        d.note("skipped", "MV-098 200-place limit");
        let result = serde_json::json!({"ok": ok, "skipped": ["MV-098 limit"], "checks": checks, "log": d.log});
        std::fs::write(
            out.join("result.json"),
            serde_json::to_string_pretty(&result).unwrap(),
        )
        .unwrap();
        assert!(
            ok,
            "{}",
            serde_json::to_string_pretty(&result["checks"]).unwrap()
        );
        return;
    }
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    let c = d.map_bounds().center();
    d.pending.push(Event::PointerMoved(c));
    for k in 0..205 {
        d.key(
            if k % 2 == 0 { Key::Plus } else { Key::Minus },
            Modifiers::NONE,
        );
        d.idle();
    }
    for _ in 0..260 {
        d.key(Key::ArrowLeft, Modifiers::ALT);
    }
    d.idle();
    let mut fwd = 0;
    while d.app.map.can_go_forward() && fwd < 400 {
        d.key(Key::ArrowRight, Modifiers::ALT);
        fwd += 1;
    }
    check!(
        "MV-098",
        "after 206 places, Back reaches 200 of them",
        fwd == 199,
        format!("forward steps from the oldest {fwd}")
    );
    let _ = (start, deep_place, back_place);

    let result = serde_json::json!({"ok": ok, "checks": checks, "log": d.log});
    std::fs::write(
        out.join("result.json"),
        serde_json::to_string_pretty(&result).unwrap(),
    )
    .unwrap();
    assert!(
        ok,
        "{}",
        serde_json::to_string_pretty(&result["checks"]).unwrap()
    );
}

// ---------------------------------------------------------------------------------------------
// T-0003 H-013 scenarios types-filters and tree-list, on the real `App::ui`, against numbers the
// runner worked out independently from lstat/du (`DIRMAP_REVIEW_EXPECT`). Painted text and
// filled rectangles are read from egui's shape output (what the app asked to be drawn), not pixels.

impl Driver {
    fn global_bg(&self) -> egui::Color32 {
        self.ctx.global_style().visuals.extreme_bg_color
    }

    /// Painted text exactly `text` inside `area`.
    fn painted_in(&self, area: Rect, text: &str) -> Vec<Paint> {
        self.painted
            .iter()
            .filter(|p| p.text == text && area.intersects(p.rect))
            .cloned()
            .collect()
    }

    /// Painted texts in `area` on the same line as `y` (centre within 4 px), left to right.
    fn line_at(&self, area: Rect, y: f32) -> Vec<Paint> {
        let mut v: Vec<Paint> = self
            .painted
            .iter()
            .filter(|p| area.intersects(p.rect) && (p.rect.center().y - y).abs() < 4.0)
            .cloned()
            .collect();
        v.sort_by(|a, b| a.rect.left().total_cmp(&b.rect.left()));
        v
    }

    /// The first widget with this text (and role), if any.
    fn find_opt(&self, role: Option<&str>, label: &str) -> Option<Node> {
        self.nodes
            .iter()
            .find(|n| n.text() == label && role.is_none_or(|r| n.role == r) && n.rect.is_some())
            .cloned()
    }

    fn right_click_at(&mut self, pos: Pos2) {
        self.pending.push(Event::PointerMoved(pos));
        self.step();
        for pressed in [true, false] {
            self.pending.push(Event::PointerButton {
                pos,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            });
            self.step();
        }
        self.step();
        self.step();
    }

    fn cmd_click_at(&mut self, pos: Pos2) {
        let m = Modifiers::COMMAND;
        self.pending.push(Event::ModifiersChanged(m));
        self.step();
        self.click_at(pos, m);
        self.pending.push(Event::ModifiersChanged(Modifiers::NONE));
        self.step();
    }

    /// The tree path of a "/"-separated name path in the scanned tree.
    fn path_of(&self, names: &str) -> Vec<u32> {
        let tree = self.app.tree.clone().unwrap();
        let mut n: &crate::scan::Node = &tree;
        let mut p = Vec::new();
        for name in names.split('/').filter(|s| !s.is_empty()) {
            let i = n
                .children
                .iter()
                .position(|c| &*c.name == name)
                .unwrap_or_else(|| panic!("{names}: no {name}"));
            p.push(i as u32);
            n = &n.children[i];
        }
        p
    }

    fn names_of(&self, p: &[u32]) -> String {
        let tree = self.app.shown_tree().unwrap();
        let mut n: &crate::scan::Node = &tree;
        let mut v = Vec::new();
        for &i in p {
            n = &n.children[i as usize];
            v.push(n.name.to_string());
        }
        v.join("/")
    }

    fn picked(&self) -> Vec<String> {
        ["mp4", "jpg", "txt", "png", "dat", "iso", ""]
            .into_iter()
            .chain(self.app.exts.iter().map(|e| e.ext.as_str()))
            .filter(|e| self.app.highlight_ext.is_picked(e))
            .map(str::to_owned)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect()
    }
}

fn pct1(part: u64, whole: u64) -> String {
    format!("{:.1}", part as f64 * 100.0 / whole.max(1) as f64)
}

#[test]
#[ignore = "drives the real app; needs DIRMAP_REVIEW_HARNESS=<scratch folder> and the review sandbox"]
fn review_t3_types_tree() {
    let Ok(root) = std::env::var("DIRMAP_REVIEW_HARNESS") else {
        return;
    };
    let root = PathBuf::from(root);
    assert!(
        root.to_string_lossy()
            .contains("/collab-scratch/filescape/"),
        "refusing to run outside the scratch sandbox"
    );
    let want: serde_json::Value = serde_json::from_slice(
        &std::fs::read(std::env::var("DIRMAP_REVIEW_EXPECT").unwrap()).unwrap(),
    )
    .unwrap();
    let tree_dir = root.join("t3");
    let out = root.join("harness-out");
    std::fs::create_dir_all(&out).unwrap();
    let human = crate::scan::human;
    let checks = std::cell::RefCell::new(Vec::<serde_json::Value>::new());
    let check = |id: &str, what: &str, ok: bool, seen: String| {
        checks
            .borrow_mut()
            .push(serde_json::json!({"row": id, "check": what, "ok": ok, "seen": seen}));
        ok
    };

    let mut d = Driver::new(tree_dir.clone());
    d.wait_for("backup notice", Duration::from_secs(20), |d| {
        d.has_label("OK")
    });
    d.settle(Duration::from_millis(500));
    d.click(Some("Button"), "OK");
    d.wait_for("analysis finished", Duration::from_secs(90), |d| {
        d.analysis_done() && d.app.summary().is_some()
    });
    d.settle(Duration::from_millis(800));
    d.dump(&out, "01-analysis");
    let standing = format!(
        "{:?}",
        d.app.licence.allows(crate::licence::Feature::Filters)
    );
    check(
        "-",
        "licence allows Filters (fresh scratch HOME)",
        true,
        standing,
    );

    let total = want["alloc"].as_u64().unwrap();
    let exts: Vec<(String, u64, u64)> = want["exts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e[0].as_str().unwrap().to_owned(),
                e[1].as_u64().unwrap(),
                e[2].as_u64().unwrap(),
            )
        })
        .collect();
    let tree = d.app.tree.clone().unwrap();
    check(
        "DU-071",
        "scan alloc = du",
        tree.alloc == total,
        format!("{} vs {total}", tree.alloc),
    );

    // ---- File types list (side panel, default tab) ----
    let side = Rect::from_min_max(Pos2::new(918.0, 100.0), Pos2::new(1240.0, 800.0));
    let hdr: Vec<String> = ["Type", "Size", "%", "Files"]
        .iter()
        .filter(|h| !d.painted_in(side, h).is_empty())
        .map(|s| s.to_string())
        .collect();
    check(
        "DU-071",
        "headers Type, Size, %, Files painted",
        hdr.len() == 4,
        format!("{hdr:?}"),
    );
    let app_exts: Vec<(String, u64, u64)> = d
        .app
        .exts
        .iter()
        .map(|e| (e.ext.clone(), e.bytes, e.files))
        .collect();
    check(
        "DU-071",
        "list = per-extension du bytes and file counts, largest first",
        app_exts == exts,
        format!("{app_exts:?} vs {exts:?}"),
    );
    // Each visible row: ".ext" (or "(none)"), size, % of whole scan, files, on one line, in order.
    let mut rows_ok = true;
    let mut rows_seen = Vec::new();
    let mut last_y = 0.0;
    let mut visible = 0;
    for (ext, bytes, files) in &exts {
        let name = if ext.is_empty() {
            "(none)".to_string()
        } else {
            format!(".{ext}")
        };
        let Some(p) = d.painted_in(side, &name).into_iter().next() else {
            break;
        };
        visible += 1;
        let line: Vec<String> = d
            .line_at(side, p.rect.center().y)
            .into_iter()
            .map(|p| p.text)
            .collect();
        let wanted = vec![
            name.clone(),
            human(*bytes),
            pct1(*bytes, total),
            group(*files),
        ];
        rows_ok &= line == wanted && p.rect.center().y > last_y;
        last_y = p.rect.center().y;
        rows_seen.push(serde_json::json!({"want": wanted, "line": line}));
    }
    check(
        "DU-071",
        "painted rows: name, size, %, files, largest first",
        rows_ok && visible >= 10,
        serde_json::to_string(&rows_seen).unwrap(),
    );
    check(
        "DU-019",
        "File types % = bytes / whole-scan du (1 dp)",
        rows_ok && visible >= 10,
        format!("{visible} rows checked, denominator {total}"),
    );
    // Swatch colour = the type's map colour.
    let jpg_row = d.painted_in(side, ".jpg")[0].rect;
    let sw = d.fills.iter().find(|(r, _)| {
        r.width() < 6.0
            && r.height() > 10.0
            && (r.center().y - jpg_row.center().y).abs() < 4.0
            && r.left() < jpg_row.left()
    });
    check(
        "DU-071",
        "swatch colour = map colour of .jpg",
        sw.map(|s| s.1) == Some(d.app.colors["jpg"]),
        format!("{sw:?} vs {:?}", d.app.colors["jpg"]),
    );

    // DU-072: click a row highlights; Cmd-click adds; Clear highlight.
    let row_pos = |d: &Driver, name: &str| d.painted_in(side, name)[0].rect.center();
    let p = row_pos(&d, ".jpg");
    d.click_at(p, Modifiers::NONE);
    d.settle(Duration::from_millis(300));
    check(
        "DU-072",
        "click .jpg row highlights jpg",
        d.picked() == ["jpg"],
        format!("{:?}", d.picked()),
    );
    let p = row_pos(&d, ".png");
    d.cmd_click_at(p);
    d.settle(Duration::from_millis(300));
    check(
        "DU-072",
        "Cmd-click .png adds it",
        d.picked() == ["jpg", "png"],
        format!("{:?}", d.picked()),
    );
    d.dump(&out, "02-types-highlight");
    let has_clear = d.find_opt(Some("Button"), "Clear highlight").is_some();
    check(
        "DU-072",
        "Clear highlight button shown while something is highlighted",
        has_clear,
        String::new(),
    );
    if has_clear {
        d.click(Some("Button"), "Clear highlight");
        d.settle(Duration::from_millis(300));
    }
    check(
        "DU-072",
        "Clear highlight clears",
        d.picked().is_empty() && d.find_opt(Some("Button"), "Clear highlight").is_none(),
        format!("{:?}", d.picked()),
    );

    // DU-073..076: right-click menu on .png.
    let p = row_pos(&d, ".png");
    d.right_click_at(p);
    d.settle(Duration::from_millis(300));
    d.dump(&out, "03-ext-menu");
    let items = [
        "Find All .png files",
        "Highlight in Map",
        "Copy Extension",
        "Add to Exclusion Filter",
    ];
    let found: Vec<&str> = items
        .iter()
        .copied()
        .filter(|i| d.any_containing(i))
        .collect();
    check(
        "DU-073",
        "menu has Find All .png files, Highlight in Map, Copy Extension, Add to Exclusion Filter",
        found.len() == 4,
        format!("{found:?}"),
    );
    if let Some(n) = d
        .nodes
        .iter()
        .find(|n| n.text().contains("Find All .png files") && n.rect.is_some())
        .cloned()
    {
        d.click_at(n.rect.unwrap().center(), Modifiers::NONE);
        d.settle(Duration::from_millis(500));
    }
    d.dump(&out, "04-find-png");
    let find_png: Vec<(String, u64)> = want["find_png"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e[0].as_str().unwrap().to_owned(), e[1].as_u64().unwrap()))
        .collect();
    let win = d.app.review_type_files().map(|(e, t, f)| {
        (
            e,
            t,
            f.iter()
                .map(|(p, s)| (d.names_of(p), *s))
                .collect::<Vec<_>>(),
        )
    });
    let png_total: u64 = find_png.iter().map(|f| f.1).sum();
    check(
        "DU-073",
        "Find window: every .png (any case) with du size, largest first, and total",
        win.as_ref()
            .is_some_and(|(e, t, f)| e == "png" && *t == png_total && *f == find_png),
        format!("{win:?} vs {find_png:?}"),
    );
    let head = format!(
        "{} files · {}. Click one to select it.",
        find_png.len(),
        human(png_total)
    );
    check(
        "DU-073",
        "Find window titled .png files with count and total",
        d.any_containing(".png files") && d.has_label(&head),
        head.clone(),
    );
    // Clicking a file in the window selects it (and the tree reveals it later: MV-127 below).
    let first = find_png[0].0.rsplit('/').next().unwrap().to_owned();
    let wrow = d
        .painted
        .iter()
        .find(|p| p.text == find_png[0].0)
        .map(|p| p.rect.center());
    if let Some(pos) = wrow {
        d.click_at(pos, Modifiers::NONE);
        d.settle(Duration::from_millis(300));
    }
    let sel = d.app.selected.clone().map(|p| d.names_of(&p));
    check(
        "DU-073",
        "click a file in the Find window selects it",
        sel.as_deref() == Some(find_png[0].0.as_str()),
        format!("{sel:?} ({first})"),
    );
    d.app.review_close_type_files();
    // Back to a closed tree with nothing selected for the Tree checks below.
    d.app.expanded.retain(|p| p.is_empty());
    d.app.rows = None;
    d.app.selected = None;
    d.settle(Duration::from_millis(200));

    // Highlight in Map / Clear Highlight from the menu (DU-074).
    let p = row_pos(&d, ".png");
    d.right_click_at(p);
    d.settle(Duration::from_millis(200));
    if let Some(n) = d
        .nodes
        .iter()
        .find(|n| n.text().contains("Highlight in Map") && n.rect.is_some())
        .cloned()
    {
        d.click_at(n.rect.unwrap().center(), Modifiers::NONE);
        d.settle(Duration::from_millis(300));
    }
    check(
        "DU-074",
        "menu Highlight in Map highlights png",
        d.picked() == ["png"],
        format!("{:?}", d.picked()),
    );
    let p = row_pos(&d, ".png");
    d.right_click_at(p);
    d.settle(Duration::from_millis(200));
    let clear_item = d
        .nodes
        .iter()
        .find(|n| n.text().contains("Clear Highlight") && n.rect.is_some())
        .cloned();
    check(
        "DU-074",
        "menu says Clear Highlight on a highlighted type",
        clear_item.is_some(),
        String::new(),
    );
    if let Some(n) = clear_item {
        d.click_at(n.rect.unwrap().center(), Modifiers::NONE);
        d.settle(Duration::from_millis(300));
    }
    check(
        "DU-074",
        "menu Clear Highlight clears",
        d.picked().is_empty(),
        format!("{:?}", d.picked()),
    );

    // Copy Extension (DU-075).
    d.copied.clear();
    let p = row_pos(&d, ".png");
    d.right_click_at(p);
    d.settle(Duration::from_millis(200));
    if let Some(n) = d
        .nodes
        .iter()
        .find(|n| n.text().contains("Copy Extension") && n.rect.is_some())
        .cloned()
    {
        d.click_at(n.rect.unwrap().center(), Modifiers::NONE);
        d.settle(Duration::from_millis(300));
    }
    check(
        "DU-075",
        "Copy Extension puts .png on the clipboard",
        d.copied == [".png"],
        format!("{:?}", d.copied),
    );

    // Add to Exclusion Filter (DU-076).
    let before = d.app.settings.exclude_files.clone();
    let p = row_pos(&d, ".png");
    d.right_click_at(p);
    d.settle(Duration::from_millis(200));
    if let Some(n) = d
        .nodes
        .iter()
        .find(|n| n.text().contains("Add to Exclusion Filter") && n.rect.is_some())
        .cloned()
    {
        d.click_at(n.rect.unwrap().center(), Modifiers::NONE);
        d.settle(Duration::from_millis(300));
    }
    let after = d.app.settings.exclude_files.clone();
    check(
        "DU-076",
        "Add to Exclusion Filter adds *.png to the file exclusions, with a notice, no rescan",
        after.lines().any(|l| l.trim() == "*.png")
            && !before.lines().any(|l| l.trim() == "*.png")
            && d.any_containing("Added *.png to the exclusion filter")
            && d.app.job.is_none(),
        format!("{before:?} -> {after:?}"),
    );
    d.app.settings.exclude_files = before; // keep the later rescan identical
    // No-extension row: Copy and Exclude are disabled.
    if let Some(p) = d
        .painted_in(side, "(none)")
        .first()
        .map(|p| p.rect.center())
    {
        d.right_click_at(p);
        d.settle(Duration::from_millis(200));
        let dis = |l: &str| d.nodes.iter().any(|n| n.text().contains(l) && n.disabled);
        check(
            "DU-075",
            "(none) row: Copy Extension and Add to Exclusion Filter disabled",
            dis("Copy Extension")
                && dis("Add to Exclusion Filter")
                && d.any_containing("Find All files without an extension"),
            String::new(),
        );
        d.key(Key::Escape, Modifiers::NONE);
        d.settle(Duration::from_millis(200));
    }

    // ---- Legend under the map (MV-025/026/027) ----
    let leg = |d: &Driver, ext: &str| -> Option<Node> {
        let b = exts.iter().find(|e| e.0 == ext).unwrap().1;
        d.find_opt(Some("Button"), &format!("{ext} {}", human(b)))
    };
    let top = exts[0].0.clone();
    let second = exts[1].0.clone();
    if let Some(n) = leg(&d, &second) {
        d.pending
            .push(Event::PointerMoved(n.rect.unwrap().center()));
        d.step();
        d.step();
        let hov = d.app.highlight_ext.shows(&second)
            && !d.app.highlight_ext.shows(&top)
            && d.app.highlight_ext.active()
            && !d.app.highlight_ext.any_picked();
        d.dump(&out, "05-legend-hover");
        check(
            "MV-025",
            "pointing at a legend type makes it the one shown (others dimmed), nothing picked",
            hov,
            format!("hover {second}"),
        );
        d.pending.push(Event::PointerMoved(Pos2::new(600.0, 10.0)));
        d.settle(Duration::from_millis(200));
        check(
            "MV-025",
            "moving away ends it",
            !d.app.highlight_ext.active(),
            String::new(),
        );
    } else {
        check("MV-025", "legend entry found", false, format!("{second}"));
    }
    if let (Some(a), Some(b)) = (leg(&d, &top), leg(&d, &second)) {
        d.click_at(a.rect.unwrap().center(), Modifiers::NONE);
        d.settle(Duration::from_millis(200));
        let one = d.picked() == [top.clone()];
        d.cmd_click_at(b.rect.unwrap().center());
        d.settle(Duration::from_millis(200));
        let mut both = vec![top.clone(), second.clone()];
        both.sort();
        let two = d.picked() == both;
        check(
            "MV-026",
            "click highlights one type; Cmd-click adds another",
            one && two,
            format!("{:?}", d.picked()),
        );
        let clear = d.find_opt(Some("Button"), "Clear");
        check(
            "MV-026",
            "Clear shown while picked",
            clear.is_some(),
            String::new(),
        );
        if let Some(c) = clear {
            d.click_at(c.rect.unwrap().center(), Modifiers::NONE);
            d.settle(Duration::from_millis(200));
        }
        check(
            "MV-026",
            "Clear unpicks",
            d.picked().is_empty(),
            format!("{:?}", d.picked()),
        );
        // Plain click on the only picked type unpicks it.
        let a = leg(&d, &top).unwrap();
        d.click_at(a.rect.unwrap().center(), Modifiers::NONE);
        d.settle(Duration::from_millis(200));
        let a = leg(&d, &top).unwrap();
        d.click_at(a.rect.unwrap().center(), Modifiers::NONE);
        d.settle(Duration::from_millis(200));
        check(
            "MV-026",
            "clicking the only picked type again unpicks it",
            d.picked().is_empty(),
            format!("{:?}", d.picked()),
        );
    }
    // "All N types" grid, sorts, Fewer (MV-027).
    let all = format!("All {} types", exts.len());
    let opened = d.find_opt(Some("Button"), &all);
    check(
        "MV-027",
        &format!("{all:?} pill shown"),
        opened.is_some(),
        format!("{:?}", d.starting("All ")),
    );
    if let Some(n) = opened {
        d.click_at(n.rect.unwrap().center(), Modifiers::NONE);
        d.settle(Duration::from_millis(400));
        d.dump(&out, "06-legend-all");
        let label = format!("{} types · sort by", exts.len());
        check(
            "MV-027",
            "grid open: Fewer and sort switch",
            d.find_opt(Some("Button"), "Fewer").is_some() && d.has_label(&label),
            String::new(),
        );
        // The grid's entries, in reading order (row by row, left to right), by name.
        let grid_order = |d: &Driver| -> Vec<String> {
            let mut v: Vec<(f32, f32, String)> = d
                .nodes
                .iter()
                .filter(|n| n.role == "Button" && n.rect.is_some())
                .filter_map(|n| {
                    exts.iter()
                        .find(|(e, b, _)| {
                            n.text()
                                == format!(
                                    "{} {}",
                                    if e.is_empty() { "(none)" } else { e },
                                    human(*b)
                                )
                        })
                        .map(|(e, _, _)| (n.rect.unwrap().top(), n.rect.unwrap().left(), e.clone()))
                })
                .collect();
            v.sort_by(|a, b| (a.0.round(), a.1).partial_cmp(&(b.0.round(), b.1)).unwrap());
            v.into_iter().map(|x| x.2).collect()
        };
        let by_size: Vec<String> = exts.iter().map(|e| e.0.clone()).collect();
        let g = grid_order(&d);
        // The grid scrolls (140 px): what's visible must be a prefix of the expected order.
        check(
            "MV-027",
            "grid by Size = largest first",
            !g.is_empty() && by_size.starts_with(&g),
            format!("{g:?}"),
        );
        let mut by_name: Vec<String> = by_size.clone();
        by_name.sort_by(|a, b| (a.is_empty(), a).cmp(&(b.is_empty(), b)));
        let mut by_count: Vec<(String, u64, u64)> = exts.clone();
        by_count.sort_by(|a, b| b.2.cmp(&a.2).then(b.1.cmp(&a.1)));
        let by_count: Vec<String> = by_count.into_iter().map(|e| e.0).collect();
        for (seg, wanted, what) in [
            ("Name", &by_name, "A-Z, no-extension last"),
            ("Count", &by_count, "most files first"),
        ] {
            let s = d.find_opt(None, seg);
            if let Some(s) = s {
                d.click_at(s.rect.unwrap().center(), Modifiers::NONE);
                d.settle(Duration::from_millis(300));
            }
            let g = grid_order(&d);
            check(
                "MV-027",
                &format!("grid by {seg}: {what}"),
                !g.is_empty() && wanted.starts_with(&g),
                format!("{g:?} want {wanted:?}"),
            );
        }
        if let Some(s) = d.find_opt(None, "Size") {
            let _ = s;
        }
        if let Some(f) = d.find_opt(Some("Button"), "Fewer") {
            d.click_at(f.rect.unwrap().center(), Modifiers::NONE);
            d.settle(Duration::from_millis(300));
        }
        check(
            "MV-027",
            "Fewer closes the grid",
            d.find_opt(Some("Button"), &all).is_some()
                && d.find_opt(Some("Button"), "Fewer").is_none(),
            String::new(),
        );
    }

    // ---- Tree layout (GS-088, MV-120..128, DU-018) ----
    d.click(Some("Button"), "🌲 Tree");
    d.settle(Duration::from_millis(500));
    d.dump(&out, "07-tree");
    let treemap_top = d.find(Some("RadioButton"), "Treemap").rect.unwrap().top();
    let tree_btn = d.find(Some("Button"), "🌲 Tree").rect.unwrap();
    let area = Rect::from_min_max(
        Pos2::new(0.0, tree_btn.bottom() + 2.0),
        Pos2::new(916.0, treemap_top - 4.0),
    );
    check(
        "GS-088",
        "Tree layout chosen",
        d.app.browser.layout() == super::browser::Layout::Tree,
        String::new(),
    );
    let heads: Vec<String> = d
        .painted
        .iter()
        .filter(|p| {
            area.intersects(p.rect)
                && ["Name", "On disk ⏷", "% of parent", "Files", "Last change"]
                    .contains(&p.text.as_str())
        })
        .map(|p| p.text.clone())
        .collect();
    check(
        "MV-121",
        "columns Name, On disk (sorted ⏷), % of parent, Files, Last change",
        heads.len() == 5,
        format!("{heads:?}"),
    );
    check(
        "DU-010",
        "Size heading reads On disk under the On disk measure",
        heads.iter().any(|h| h.starts_with("On disk")),
        format!("{heads:?}"),
    );
    // Rows by y: names of the root's children as painted.
    let kids: Vec<serde_json::Value> = want["root_children"].as_array().unwrap().clone();
    let painted_order = |d: &Driver, names: &[String]| -> Vec<String> {
        let mut v: Vec<(f32, String)> = d
            .painted
            .iter()
            .filter(|p| area.intersects(p.rect) && names.contains(&p.text))
            .map(|p| (p.rect.center().y, p.text.clone()))
            .collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        v.dedup_by(|a, b| a.1 == b.1);
        v.into_iter().map(|x| x.1).collect()
    };
    let kid_names: Vec<String> = kids
        .iter()
        .map(|k| k["name"].as_str().unwrap().to_owned())
        .collect();
    let by_size_names = {
        let mut k = kids.clone();
        k.sort_by(|a, b| b["alloc"].as_u64().cmp(&a["alloc"].as_u64()));
        k.iter()
            .map(|k| k["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let po = painted_order(&d, &kid_names);
    check(
        "GS-088",
        "whole scan as a tree: root open, children largest first",
        po == by_size_names,
        format!("{po:?} vs {by_size_names:?}"),
    );
    // Root row 100.0%, each child's % of parent, files and last change on its line (DU-018/MV-121/DU-023).
    let root_name = tree_dir.file_name().unwrap().to_string_lossy().to_string();
    let rline: Vec<String> = d
        .painted_in(area, &root_name)
        .first()
        .map(|p| {
            d.line_at(area, p.rect.center().y)
                .into_iter()
                .map(|p| p.text)
                .collect()
        })
        .unwrap_or_default();
    check(
        "DU-018",
        "root row is 100.0% of parent",
        rline.contains(&"100.0%".to_string()) && rline.contains(&human(total)),
        format!("{rline:?}"),
    );
    let mut lines_ok = true;
    let mut lines = Vec::new();
    for k in &kids {
        let name = k["name"].as_str().unwrap();
        let alloc = k["alloc"].as_u64().unwrap();
        let Some(p) = d.painted_in(area, name).into_iter().next() else {
            continue;
        };
        let line: Vec<String> = d
            .line_at(area, p.rect.center().y)
            .into_iter()
            .map(|p| p.text)
            .collect();
        let mut wanted = vec![
            name.to_owned(),
            human(alloc),
            format!("{}%", pct1(alloc, total)),
        ];
        if k["is_dir"].as_bool().unwrap() {
            wanted.push(group(k["files"].as_u64().unwrap()));
        }
        wanted.push(k["mtime"].as_str().unwrap().to_owned());
        lines_ok &= line == wanted;
        lines.push(serde_json::json!({"want": wanted, "line": line}));
    }
    check(
        "DU-018",
        "children: size, % of the root (1 dp), folder file counts, newest change",
        lines_ok && lines.len() >= 6,
        serde_json::to_string(&lines).unwrap(),
    );
    check(
        "MV-121",
        "every column filled per row",
        lines_ok && lines.len() >= 6,
        format!("{} rows", lines.len()),
    );
    // MV-123: bar fill: folders blue, files their type colour, width = share of the 56 px bar.
    // The bar's grey background is 56 x 10 in the % column; the fill starts at its left edge.
    let bar_of = |d: &Driver, name: &str| -> Option<(Rect, egui::Color32)> {
        let y = d.painted_in(area, name).first()?.rect.center().y;
        let bg = d.global_bg();
        let back = d
            .fills
            .iter()
            .find(|(r, c)| {
                area.contains(r.center())
                    && (r.center().y - y).abs() < 4.0
                    && (r.width() - 56.0).abs() < 0.1
                    && (r.height() - 10.0).abs() < 0.1
                    && *c == bg
            })?
            .0;
        d.fills
            .iter()
            .filter(|(r, c)| {
                (r.left() - back.left()).abs() < 0.1
                    && (r.center().y - back.center().y).abs() < 0.1
                    && *c != bg
            })
            .cloned()
            .next()
    };
    let mut bars = Vec::new();
    let mut bars_ok = true;
    for k in &kids {
        let name = k["name"].as_str().unwrap();
        let alloc = k["alloc"].as_u64().unwrap();
        let want_c = if k["is_dir"].as_bool().unwrap() {
            egui::Color32::from_rgb(90, 140, 220)
        } else {
            d.app.colors[&crate::scan::ext_of(name).to_lowercase()]
        };
        let want_w = 56.0 * alloc as f32 / total as f32;
        let b = bar_of(&d, name);
        let ok = if want_w < 0.5 {
            true
        } else {
            b.is_some_and(|(r, c)| c == want_c && (r.width() - want_w).abs() < 0.6)
        };
        bars_ok &= ok;
        bars.push(format!("{name}: {b:?} want {want_c:?} w {want_w:.2}"));
    }
    check(
        "MV-123",
        "% bar: folders blue, files their type colour, width proportional",
        bars_ok,
        format!("{bars:#?}"),
    );

    // MV-125: sort by heading.
    let click_head = |d: &mut Driver, starts: &str| {
        let p = d
            .painted
            .iter()
            .find(|p| area.intersects(p.rect) && p.text.starts_with(starts))
            .map(|p| p.rect.center());
        if let Some(p) = p {
            d.click_at(p, Modifiers::NONE);
            d.settle(Duration::from_millis(300));
        }
        p.is_some()
    };
    let head_text = |d: &Driver, starts: &str| {
        d.painted
            .iter()
            .find(|p| area.intersects(p.rect) && p.text.starts_with(starts))
            .map(|p| p.text.clone())
            .unwrap_or_default()
    };
    let mut az = kid_names.clone();
    az.sort_by_key(|s| s.to_lowercase());
    click_head(&mut d, "Name");
    let o1 = painted_order(&d, &kid_names);
    let h1 = head_text(&d, "Name");
    click_head(&mut d, "Name");
    let o2 = painted_order(&d, &kid_names);
    let h2 = head_text(&d, "Name");
    let mut za = az.clone();
    za.reverse();
    check(
        "MV-125",
        "Name sorts A-Z (⏶), again Z-A (⏷)",
        o1 == az && h1 == "Name ⏶" && o2 == za && h2 == "Name ⏷",
        format!("{o1:?} {h1:?} / {o2:?} {h2:?}"),
    );
    click_head(&mut d, "Files");
    let o3 = painted_order(&d, &kid_names);
    let files_of = |n: &str| {
        kids.iter().find(|k| k["name"] == n).unwrap()["files"]
            .as_u64()
            .unwrap()
    };
    let desc = o3.windows(2).all(|w| files_of(&w[0]) >= files_of(&w[1]));
    check(
        "MV-125",
        "Files sorts most first (⏷)",
        desc && o3.len() == kid_names.len() && head_text(&d, "Files") == "Files ⏷",
        format!("{o3:?} {:?}", head_text(&d, "Files")),
    );
    click_head(&mut d, "% of parent");
    let o4 = painted_order(&d, &kid_names);
    check(
        "MV-125",
        "% of parent sorts by size, biggest first; arrow on the size column only",
        o4 == by_size_names
            && head_text(&d, "% of parent") == "% of parent"
            && head_text(&d, "On disk") == "On disk ⏷",
        format!(
            "{o4:?} {:?} {:?}",
            head_text(&d, "% of parent"),
            head_text(&d, "On disk")
        ),
    );

    // MV-125 (turn 28, D-022): every heading, each reversed, including Last change.
    let mut size_asc = by_size_names.clone();
    size_asc.reverse();
    click_head(&mut d, "On disk");
    let o5 = painted_order(&d, &kid_names);
    let h5 = head_text(&d, "On disk");
    check(
        "MV-125",
        "On disk again (already the sort, via % of parent): smallest first (⏶)",
        o5 == size_asc && h5 == "On disk ⏶",
        format!("{o5:?} {h5:?}"),
    );
    click_head(&mut d, "Files");
    click_head(&mut d, "Files");
    let o6 = painted_order(&d, &kid_names);
    let h6 = head_text(&d, "Files");
    let asc = o6.windows(2).all(|w| files_of(&w[0]) <= files_of(&w[1]));
    check(
        "MV-125",
        "Files twice: fewest first (⏶)",
        asc && o6.len() == kid_names.len() && h6 == "Files ⏶" && o6 != o3,
        format!("{o6:?} {h6:?}"),
    );
    let mtime_of = |n: &str| {
        kids.iter().find(|k| k["name"] == n).unwrap()["mtime"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let mut newest = kid_names.clone();
    newest.sort_by_key(|n| std::cmp::Reverse(mtime_of(n)));
    let mut oldest = newest.clone();
    oldest.reverse();
    click_head(&mut d, "Last change");
    let o7 = painted_order(&d, &kid_names);
    let h7 = head_text(&d, "Last change");
    click_head(&mut d, "Last change");
    let o8 = painted_order(&d, &kid_names);
    let h8 = head_text(&d, "Last change");
    check(
        "MV-125",
        "Last change: newest first (⏷), again oldest first (⏶); folder = newest file inside",
        o7 == newest && h7 == "Last change ⏷" && o8 == oldest && h8 == "Last change ⏶",
        format!("{o7:?} {h7:?} / {o8:?} {h8:?} want {newest:?}"),
    );
    // Back to the default order for the checks below.
    click_head(&mut d, "On disk");
    let o9 = painted_order(&d, &kid_names);
    check(
        "MV-125",
        "On disk from another sort: largest first (⏷)",
        o9 == by_size_names && head_text(&d, "On disk") == "On disk ⏷",
        format!("{o9:?} {:?}", head_text(&d, "On disk")),
    );

    // MV-126: click selects, arrow toggles, double-click toggles, right-click menu.
    let name_pos = |d: &Driver, n: &str| d.painted_in(area, n).first().map(|p| p.rect);
    let sub = d.path_of("sub");
    if let Some(r) = name_pos(&d, "sub") {
        d.click_at(r.center(), Modifiers::NONE);
        d.settle(Duration::from_millis(300));
        check(
            "MV-126",
            "click a row selects it (not opened)",
            d.app.selected.as_deref() == Some(&sub[..]) && !d.app.expanded.contains(&sub[..]),
            format!("{:?}", d.app.selected),
        );
        // Arrow: 35 px left of the name's start, +6 (paint_line).
        let arrow = Pos2::new(r.left() - 35.0 + 6.0, r.center().y);
        d.click_at(arrow, Modifiers::NONE);
        d.settle(Duration::from_millis(300));
        let opened = d.app.expanded.contains(&sub[..]);
        let sub_kids: Vec<String> = want["sub_children"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap().to_owned())
            .collect();
        let shown_kids = painted_order(&d, &sub_kids);
        check(
            "MV-126",
            "clicking the arrow opens the folder, its items listed",
            opened && shown_kids.len() == sub_kids.len(),
            format!("{shown_kids:?}"),
        );
        // Past egui's double-click window since the arrow click, so the two don't pair up.
        d.settle(Duration::from_millis(800));
        if let Some(r2) = name_pos(&d, "sub") {
            d.double_click_at(r2.center());
            d.settle(Duration::from_millis(300));
        }
        let closed = !d.app.expanded.contains(&sub[..]) && painted_order(&d, &sub_kids).is_empty();
        if let Some(r2) = name_pos(&d, "sub") {
            d.settle(Duration::from_millis(800));
            d.double_click_at(r2.center());
            d.settle(Duration::from_millis(300));
        }
        let reopened = d.app.expanded.contains(&sub[..])
            && painted_order(&d, &sub_kids).len() == sub_kids.len();
        check(
            "MV-126",
            "double-click closes it, double-click again opens it",
            closed && reopened,
            format!("closed {closed} reopened {reopened}"),
        );
    }
    if let Some(r) = name_pos(&d, "a.txt") {
        d.right_click_at(r.center());
        d.settle(Duration::from_millis(300));
        d.dump(&out, "08-tree-menu");
        let a = d.path_of("a.txt");
        check(
            "MV-126",
            "right-click selects and opens the item menu",
            d.app.selected.as_deref() == Some(&a[..]) && d.any_containing("Open…"),
            String::new(),
        );
        d.key(Key::Escape, Modifiers::NONE);
        d.settle(Duration::from_millis(200));
    }

    // MV-127: a selection made elsewhere (the Find window) opens the tree to it and scrolls there.
    let target = want["reveal"].as_str().unwrap().to_owned();
    let tp = d.path_of(&target);
    let leaf = target.rsplit('/').next().unwrap().to_owned();
    check(
        "MV-127",
        "target row not painted before",
        d.painted_in(area, &leaf).is_empty(),
        String::new(),
    );
    d.app.ext_action(super::menus::ExtAction::Find, "zz".into());
    d.settle(Duration::from_millis(400));
    let wr = d
        .painted
        .iter()
        .find(|p| p.text == target)
        .map(|p| p.rect.center());
    if let Some(pos) = wr {
        d.click_at(pos, Modifiers::NONE);
        d.settle(Duration::from_millis(500));
    }
    d.app.review_close_type_files();
    d.settle(Duration::from_millis(400));
    d.dump(&out, "09-reveal");
    let open_anc = (0..tp.len()).all(|k| d.app.expanded.contains(&tp[..k]));
    let vis = d.painted_in(area, &leaf);
    check(
        "MV-127",
        "selection from the Find window: tree opens every folder above it and scrolls it into view",
        d.app.selected.as_deref() == Some(&tp[..]) && open_anc && !vis.is_empty(),
        format!(
            "found in window {}; sel {:?}; painted {:?}",
            wr.is_some(),
            d.app.selected.as_ref().map(|p| d.names_of(p)),
            vis.iter().map(|p| p.rect).collect::<Vec<_>>()
        ),
    );
    // MV-128: only the rows on screen are drawn.
    let many = d.path_of("many");
    let n_many = want["many_files"].as_u64().unwrap() as usize;
    let rows_total = d.app.rows.as_ref().map(|r| r.len()).unwrap_or(0);
    let drawn = d
        .painted
        .iter()
        .filter(|p| area.intersects(p.rect) && p.text.starts_with('f') && p.text.ends_with(".dat"))
        .count();
    // Text shapes the tree submitted for .dat rows, before any clipping: an all-rows layout
    // would submit one per file even where the scroll area's clip hides it.
    let submitted = d
        .submitted
        .iter()
        .filter(|(t, r)| {
            t.starts_with('f')
                && t.ends_with(".dat")
                && r.left() >= area.left() - 1.0
                && r.left() <= area.right()
        })
        .count();
    let rows_on_screen = (area.height() / 20.0).ceil() as usize + 2; // ROW_H is 20
    check(
        "MV-128",
        "pre-clip: text shapes submitted for .dat rows <= a screenful (not one per file)",
        submitted > 0 && submitted <= rows_on_screen && submitted * 5 < n_many,
        format!("submitted {submitted}, screenful {rows_on_screen}, files {n_many}"),
    );
    check(
        "MV-128",
        "an open folder of N files: rows hold all, only a screenful painted",
        d.app.expanded.contains(&many[..])
            && rows_total > n_many
            && drawn > 0
            && drawn * 5 < n_many,
        format!("rows {rows_total}, painted {drawn}, files {n_many}"),
    );

    // MV-124: Settings > Folder list hides columns (the draft previews live).
    d.app.dialog.open(&d.app.settings.clone());
    d.app.dialog.draft.col_percent = false;
    d.app.dialog.draft.col_files = false;
    d.app.dialog.draft.col_modified = false;
    d.settle(Duration::from_millis(300));
    // Only the tree's header line (the dialog draws its own "Files" etc. elsewhere).
    let hy = d
        .painted
        .iter()
        .find(|p| area.intersects(p.rect) && p.text.starts_with("Name"))
        .map(|p| p.rect.center().y)
        .unwrap_or(-100.0);
    let heads2: Vec<String> = d.line_at(area, hy).into_iter().map(|p| p.text).collect();
    let heads2: Vec<String> = heads2
        .into_iter()
        .filter(|t| {
            ["% of parent", "Files", "Last change"]
                .iter()
                .any(|h| t == h || t.starts_with(&format!("{h} ")))
        })
        .collect();
    check(
        "MV-124",
        "with % of parent, Files and Last change off, the tree shows Name and size only (settings state set directly; toggles not clicked)",
        heads2.is_empty() && !head_text(&d, "Name").is_empty(),
        format!("{heads2:?}"),
    );
    d.app.dialog.open = false;
    d.settle(Duration::from_millis(300));

    // ---- Filters: Highlight dims, Only matches lists matches (MV-129, DU-077, DU-020) ----
    d.app.review_close_type_files();
    d.app.expanded.retain(|p| p.is_empty());
    d.app.rows = None;
    d.app.selected = None;
    d.app.zoom = Vec::new();
    d.click(Some("Button"), "Filters");
    d.settle(Duration::from_millis(400));
    d.dump(&out, "10-filters");
    let img = d
        .find_opt(Some("CheckBox"), "Images")
        .or_else(|| d.find_opt(None, "Images"));
    check(
        "DU-080",
        "Images category offered",
        img.is_some(),
        String::new(),
    );
    if let Some(n) = img {
        d.click_at(n.rect.unwrap().center(), Modifiers::NONE);
    }
    d.wait_for("Images counted", Duration::from_secs(20), |d| {
        d.any_containing(" files · ") && !d.any_containing("Counting")
    });
    d.settle(Duration::from_millis(500));
    d.dump(&out, "11-images-highlight");
    let img_bytes = want["image_alloc"].as_u64().unwrap();
    let img_files = want["image_files"].as_u64().unwrap();
    let cnt = format!(
        "{} files · {} ({}%)",
        group(img_files),
        human(img_bytes),
        pct1(img_bytes, total)
    );
    check(
        "DU-020",
        "filter count: matching files and their share of the scan",
        d.has_label(&cnt),
        format!(
            "want {cnt:?}; seen {:?}",
            d.nodes
                .iter()
                .filter(|n| n.text().contains(" files · "))
                .map(|n| n.text().to_owned())
                .collect::<Vec<_>>()
        ),
    );
    // Highlight: a.txt painted dim, b.jpg not.
    let col = |d: &Driver, n: &str| d.painted_in(area, n).first().map(|p| p.color);
    let normal = d.ctx.global_style().visuals.text_color();
    let (ca, cb) = (col(&d, "a.txt"), col(&d, "b.jpg"));
    check(
        "MV-129",
        "Highlight mode: non-matching rows dimmed, matching not",
        ca.is_some() && cb == Some(normal) && ca != cb,
        format!("a.txt {ca:?} b.jpg {cb:?} normal {normal:?}"),
    );
    if let Some(n) = d.find_opt(None, "Only matches") {
        d.click_at(n.rect.unwrap().center(), Modifiers::NONE);
    }
    d.wait_for("only matches built", Duration::from_secs(30), |d| {
        d.app.shown.is_some() && !d.app.filtering_busy()
    });
    d.settle(Duration::from_millis(600));
    d.dump(&out, "12-only-matches");
    let po = painted_order(&d, &kid_names);
    let want_kids: Vec<String> = want["image_root_children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_owned())
        .collect();
    check(
        "MV-129",
        "Only matches: tree lists only matching items (and folders holding them)",
        po == want_kids,
        format!("{po:?} vs {want_kids:?}"),
    );
    let img_exts: Vec<(String, u64, u64)> = want["image_exts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e[0].as_str().unwrap().to_owned(),
                e[1].as_u64().unwrap(),
                e[2].as_u64().unwrap(),
            )
        })
        .collect();
    let shown_exts: Vec<(String, u64, u64)> = d
        .app
        .shown
        .as_ref()
        .map(|s| {
            s.exts
                .iter()
                .map(|e| (e.ext.clone(), e.bytes, e.files))
                .collect()
        })
        .unwrap_or_default();
    let says =
        !d.painted_in(side, "Matching files only").is_empty() || d.has_label("Matching files only");
    let mut prow = true;
    let mut pseen = Vec::new();
    for (e, b, f) in &img_exts {
        let Some(p) = d.painted_in(side, &format!(".{e}")).into_iter().next() else {
            prow = false;
            continue;
        };
        let line: Vec<String> = d
            .line_at(side, p.rect.center().y)
            .into_iter()
            .map(|p| p.text)
            .collect();
        let w = vec![format!(".{e}"), human(*b), pct1(*b, img_bytes), group(*f)];
        prow &= line == w;
        pseen.push(serde_json::json!({"want": w, "line": line}));
    }
    check(
        "DU-077",
        "File types list covers the matches and says so",
        says && shown_exts == img_exts && prow && d.painted_in(side, ".txt").is_empty(),
        format!("{shown_exts:?}; {}", serde_json::to_string(&pseen).unwrap()),
    );
    check(
        "DU-019",
        "with Only matches, % is the share of the matches",
        prow,
        String::new(),
    );
    // Back to everything.
    if let Some(n) = d.find_opt(Some("Button"), "Clear all") {
        d.click_at(n.rect.unwrap().center(), Modifiers::NONE);
    }
    d.settle(Duration::from_millis(800));
    check(
        "MV-129",
        "Clear all shows everything again",
        d.app.shown.is_none() && !d.app.filter.active(),
        String::new(),
    );

    // ---- DU-078: long-tail colours from the name, the same in another scan ----
    let style = d.app.view().tile_style;
    let tail: Vec<(String, egui::Color32)> = d
        .app
        .exts
        .iter()
        .enumerate()
        .skip(16)
        .map(|(i, e)| (e.ext.clone(), d.app.colors[&e.ext]).clone())
        .inspect(|_| ())
        .collect::<Vec<_>>()
        .into_iter()
        .take(6)
        .collect();
    let _ = style;
    // A new, bigger type moves every other type one place down; rescan.
    std::fs::write(tree_dir.join("pushdown.newbig"), vec![7u8; 900_000]).unwrap();
    let old = std::sync::Arc::as_ptr(d.app.tree.as_ref().unwrap()) as usize;
    d.click(Some("Button"), "Scan this folder again");
    d.wait_for("rescan finished", Duration::from_secs(90), move |d| {
        d.analysis_done()
            && d.app
                .tree
                .as_ref()
                .is_some_and(|t| std::sync::Arc::as_ptr(t) as usize != old)
            && !d.app.colors.is_empty()
    });
    d.settle(Duration::from_millis(500));
    let ranks_moved = tail.iter().all(|(e, _)| {
        let r = d.app.exts.iter().position(|x| &x.ext == e);
        r.is_some_and(|r| r >= 17)
    });
    let same: Vec<String> = tail
        .iter()
        .filter(|(e, c)| d.app.colors.get(e) != Some(c))
        .map(|(e, c)| format!("{e} {c:?} -> {:?}", d.app.colors.get(e)))
        .collect();
    check(
        "DU-078",
        "long-tail types keep their colour in another scan where their rank moved",
        tail.len() >= 4 && ranks_moved && same.is_empty(),
        format!("tail {tail:?}; changed {same:?}"),
    );
    let distinct: std::collections::BTreeSet<[u8; 4]> =
        tail.iter().map(|(_, c)| c.to_array()).collect();
    // Observation, not a documented claim: how many distinct colours the long-tail types got.
    check(
        "DU-078",
        "observation (always ok): distinct long-tail colours among those types",
        true,
        format!("{} distinct of {}: {tail:?}", distinct.len(), tail.len()),
    );

    let all_checks = checks.borrow().clone();
    let ok = all_checks.iter().all(|c| c["ok"].as_bool().unwrap());
    let result = serde_json::json!({"ok": ok, "checks": all_checks, "log": d.log});
    std::fs::write(
        out.join("result.json"),
        serde_json::to_string_pretty(&result).unwrap(),
    )
    .unwrap();
    assert!(
        ok,
        "{}",
        serde_json::to_string_pretty(&result["checks"]).unwrap()
    );
}

// ---------------------------------------------------------------------------------------------
// T-0003 map layout (H-013 scenario "map-layout"): layout, colours, applications, hover,
// selection, labels/detail, zoom chip and background tile building, on the real `App::ui`
// against expectations the runner worked out from lstat/du (`DIRMAP_REVIEW_EXPECT`).
// Tile colours are read from the image the CPU tile fallback rendered (the texture the app
// uploaded), not from the GPU path or the screen.

/// The Modern style's glow (`mapview::soft_shade`), restated here from its formula, so a sampled
/// pixel can be matched to a base colour: every shade a tile of `base` can take.
fn soft_shades(base: egui::Color32) -> Vec<[f32; 3]> {
    let b = [base.r(), base.g(), base.b()].map(|c| c as f32 / 255.0);
    (0..=200)
        .map(|k| {
            let t = k as f32 / 200.0;
            b.map(|c| {
                if t < 0.55 {
                    let lite = c + (1.0 - c) * 0.38;
                    lite + (c - lite) * (t / 0.55)
                } else {
                    c + (c * 0.42 - c) * ((t - 0.55) / 0.45)
                }
            })
        })
        .chain([b.map(|c| c * 0.75), b.map(|c| c * 0.5)])
        .collect()
}

/// Whether a sampled pixel is a shade of `base` (within 3/255 on every channel).
fn shade_of(px: egui::Color32, base: egui::Color32) -> bool {
    let p = [px.r(), px.g(), px.b()].map(|c| c as f32);
    soft_shades(base)
        .iter()
        .any(|s| (0..3).all(|i| (s[i] * 255.0 - p[i]).abs() <= 3.0 + 0.5))
}

impl Driver {
    /// The colour the CPU tile fallback rendered under `pos`: the topmost big image on the map
    /// containing it, sampled from the texture the app uploaded.
    fn tile_pixel(&self, pos: Pos2) -> Option<egui::Color32> {
        let b = self.map_bounds();
        let (r, _, id) = self.images.iter().rev().find(|(r, c, id)| {
            r.contains(pos)
                && c.contains(pos)
                && r.width() >= b.width() * 0.5
                && self.textures.contains_key(id)
        })?;
        let img = &self.textures[id];
        let [w, h] = img.size;
        let x = (((pos.x - r.left()) / r.width()) * w as f32).floor() as usize;
        let y = (((pos.y - r.top()) / r.height()) * h as f32).floor() as usize;
        Some(img.pixels[y.min(h - 1) * w + x.min(w - 1)])
    }

    /// Outlines on the map whose rectangle is within `tol` of `r`.
    fn strokes_at(&self, r: Rect, tol: f32) -> Vec<(Rect, egui::Color32, f32)> {
        self.strokes
            .iter()
            .filter(|(s, _, _, _)| {
                (s.left() - r.left()).abs() <= tol
                    && (s.top() - r.top()).abs() <= tol
                    && (s.right() - r.right()).abs() <= tol
                    && (s.bottom() - r.bottom()).abs() <= tol
            })
            .map(|(s, _, c, w)| (*s, *c, *w))
            .collect()
    }

    /// Until the map is still and its tiles are built (no build running, a base set held).
    fn tiles_ready(&mut self) {
        self.wait_for("tiles built", Duration::from_secs(30), |d| {
            let (sets, bj, dj) = d.app.map.review_sets();
            !d.app.map.in_transition()
                && !d.app.map.camera.is_moving()
                && !sets.is_empty()
                && !bj
                && !dj
        });
        self.settle(Duration::from_millis(400));
    }
}

#[test]
#[ignore = "drives the real app; needs DIRMAP_REVIEW_HARNESS=<scratch folder> and the review sandbox"]
fn review_t3_map() {
    let Ok(root) = std::env::var("DIRMAP_REVIEW_HARNESS") else {
        return;
    };
    let root = PathBuf::from(root);
    assert!(
        root.to_string_lossy()
            .contains("/collab-scratch/filescape/"),
        "refusing to run outside the scratch sandbox"
    );
    let want: serde_json::Value = serde_json::from_slice(
        &std::fs::read(std::env::var("DIRMAP_REVIEW_EXPECT").unwrap()).unwrap(),
    )
    .unwrap();
    let tree_dir = root.join("m3");
    let out = root.join("harness-out");
    std::fs::create_dir_all(&out).unwrap();
    let human = crate::scan::human;
    let mut checks: Vec<serde_json::Value> = Vec::new();
    let mut ok = true;
    macro_rules! check {
        ($id:expr, $what:expr, $cond:expr, $seen:expr) => {{
            let c: bool = $cond;
            let seen: String = $seen;
            eprintln!("CHECK {} {} {}: {}", if c { "ok  " } else { "FAIL" }, $id, $what, seen);
            checks.push(serde_json::json!({"row": $id, "check": $what, "ok": c, "seen": seen}));
            ok &= c;
            c
        }};
    }
    macro_rules! observe {
        ($id:expr, $what:expr, $seen:expr) => {{
            let seen: String = $seen;
            eprintln!("OBSERVE {} {}: {}", $id, $what, seen);
            checks.push(serde_json::json!({"row": $id, "check": $what, "ok": true, "observation": true, "seen": seen}));
        }};
    }

    let files: Vec<serde_json::Value> = want["files"].as_array().unwrap().clone();
    let total = want["alloc"].as_u64().unwrap();
    let alloc_of = |p: &str| -> u64 {
        files
            .iter()
            .find(|f| f["path"] == p)
            .map(|f| f["alloc"].as_u64().unwrap())
            .or_else(|| want["folders"][p].as_u64())
            .unwrap_or_else(|| panic!("no {p} in expected.json"))
    };
    let file_of = |p: &str| files.iter().find(|f| f["path"] == p).unwrap().clone();

    let mut d = Driver::new(tree_dir.clone());
    d.wait_for("backup notice", Duration::from_secs(20), |d| {
        d.has_label("OK")
    });
    d.settle(Duration::from_millis(500));
    d.click(Some("Button"), "OK");
    d.wait_for("analysis finished", Duration::from_secs(90), |d| {
        d.analysis_done()
    });
    d.idle();
    d.tiles_ready();
    d.dump(&out, "m01-analysis");
    let b = d.map_bounds();
    let tree = d.tree();
    observe!(
        "setup",
        "map, backend, style, colour mode",
        format!(
            "bounds {b:?}; backend {}; style {:?}; colour {:?}; licence Filters {:?}",
            d.app.map.backend.name(),
            d.app.view().tile_style,
            d.app.color_mode,
            d.app.licence.allows(crate::licence::Feature::Filters)
        )
    );
    check!(
        "setup",
        "scan alloc = du; CPU tile fallback (images to sample)",
        tree.alloc == total && !d.app.map.backend.is_gpu(),
        format!("{} vs {total}; {}", tree.alloc, d.app.map.backend.name())
    );

    // ---- MV-001: the map shows the folder named in the breadcrumbs ----
    let scan_name = tree_dir.file_name().unwrap().to_string_lossy().to_string();
    let kids_area: f32 = tree
        .children
        .iter()
        .filter_map(|c| d.tile(&c.name))
        .map(|r| r.intersect(b).area())
        .sum();
    check!(
        "MV-001",
        "whole scan: last breadcrumb is the scanned folder; its children's tiles fill the map",
        d.crumb(&scan_name).is_some()
            && d.app.map.root() == Some(&[][..])
            && (kids_area / b.area() - 1.0).abs() < 0.01,
        format!(
            "crumb {:?}; root {:?}; children cover {:.4} of the map",
            d.crumb(&scan_name),
            d.app.map.root(),
            kids_area / b.area()
        )
    );

    // ---- GS-089 / MV-003: area proportional to size, files grouped in their folder ----
    let mut worst = 0.0f32;
    let mut worst_at = String::new();
    let mut outside = Vec::new();
    let mut aspect_worst = 0.0f32;
    let mut measured = 0;
    for f in &files {
        let p = f["path"].as_str().unwrap();
        let a = f["alloc"].as_u64().unwrap();
        if a * 400 < total {
            continue; // under 0.25% of the scan: a few hundred square points, rounding dominates
        }
        let Some(r) = d.tile(p) else {
            outside.push(format!("{p}: no tile"));
            continue;
        };
        measured += 1;
        let share = a as f32 / total as f32;
        let err = (r.area() / b.area() - share).abs() / share;
        if err > worst {
            worst = err;
            worst_at = format!(
                "{p}: {:.5} of map vs {:.5} of bytes",
                r.area() / b.area(),
                share
            );
        }
        aspect_worst = aspect_worst.max(r.width().max(r.height()) / r.width().min(r.height()));
        // Inside every folder above it.
        let segs: Vec<&str> = p.split('/').collect();
        for k in 1..segs.len() {
            let folder = segs[..k].join("/");
            if let Some(fr) = d.tile(&folder) {
                if !inside(fr, r) {
                    outside.push(format!("{p} outside {folder}"));
                }
            }
        }
    }
    check!(
        "GS-089",
        "each file's tile area / map area = its share of the du total (within 1%)",
        measured >= 8 && worst < 0.01,
        format!("{measured} files measured; worst {worst:.4} at {worst_at}")
    );
    // Folders: each folder's region = its share; sibling folders don't overlap.
    let mut fworst = 0.0f32;
    let folders: Vec<(String, u64)> = want["folders"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v.as_u64().unwrap()))
        .filter(|(_, a)| a * 400 >= total)
        .collect();
    for (p, a) in &folders {
        if let Some(r) = d.tile(p) {
            let share = *a as f32 / total as f32;
            fworst = fworst.max((r.area() / b.area() - share).abs() / share);
        } else {
            outside.push(format!("{p}: no folder region"));
        }
    }
    let tops: Vec<Rect> = tree
        .children
        .iter()
        .filter_map(|c| d.tile(&c.name))
        .filter(|r| r.area() > 1.0)
        .collect();
    let mut overlap = 0.0;
    for i in 0..tops.len() {
        for j in i + 1..tops.len() {
            overlap += tops[i].intersect(tops[j]).area().max(0.0);
        }
    }
    check!(
        "MV-003",
        "every file's tile lies inside each folder above it; folder regions = folder share; top-level regions don't overlap",
        outside.is_empty() && fworst < 0.01 && overlap < 1.0,
        format!(
            "{outside:?}; worst folder error {fworst:.4} over {} folders; overlap {overlap:.2} pt²",
            folders.len()
        )
    );
    observe!(
        "GS-089",
        "squareness: worst aspect ratio among measured files",
        format!("{aspect_worst:.2}")
    );

    // ---- MV-005: empty files and folders take no space and are never hit ----
    let zero: Vec<String> = want["zero"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| z.as_str().unwrap().to_owned())
        .collect();
    let zero_paths: Vec<Vec<u32>> = zero.iter().map(|z| d.abs(z)).collect();
    let mut hits = std::collections::BTreeMap::<String, usize>::new();
    let mut y = b.top() + 1.0;
    while y < b.bottom() {
        let mut x = b.left() + 1.0;
        while x < b.right() {
            if let Some((rel, _)) = d.app.map.hit(&tree, b, Pos2::new(x, y)) {
                *hits.entry(d.names(&rel)).or_default() += 1;
            }
            x += 3.0;
        }
        y += 3.0;
    }
    let zero_hit: Vec<&String> = hits.keys().filter(|k| zero.contains(k)).collect();
    let zero_area: Vec<String> = zero
        .iter()
        .filter_map(|z| {
            d.tile(z)
                .filter(|r| r.area() >= 0.5)
                .map(|r| format!("{z} {r:?}"))
        })
        .collect();
    let zero_labelled = d
        .app
        .map
        .tiles_on_screen(b, Vec2::ZERO)
        .iter()
        .filter(|(_, p)| zero_paths.contains(p))
        .count();
    check!(
        "MV-005",
        "zero-size files and the empty folder: no area, never hit on a 3-pt grid, no labelled tile",
        zero.len() >= 3 && zero_hit.is_empty() && zero_area.is_empty() && zero_labelled == 0,
        format!(
            "{zero:?}; hit {zero_hit:?}; with area {zero_area:?}; labelled {zero_labelled}; {} distinct tiles hit",
            hits.len()
        )
    );

    // ---- MV-006: Type colours = the File types swatches; MV-008: the app in one colour ----
    let app_color = d.app.app_color();
    let colors: std::collections::HashMap<String, egui::Color32> =
        d.app.colors.clone().into_iter().collect();
    let mut type_ok = Vec::new();
    let mut type_bad = Vec::new();
    for p in [
        "data/big.bin",
        "media.iso",
        "arch/x.zip",
        "data/log/a.log",
        "NotApp.app/stuff.bin",
    ] {
        let f = file_of(p);
        let ext = f["ext"].as_str().unwrap();
        let base = colors.get(ext).copied().unwrap_or(egui::Color32::GRAY);
        let r = d.tile(p).unwrap();
        let px = d.tile_pixel(r.center());
        let good = px.is_some_and(|px| shade_of(px, base) && !shade_of(px, app_color));
        // Discriminating: not a shade of any other type's colour.
        let other = px.is_some_and(|px| {
            colors
                .iter()
                .any(|(e, c)| e != ext && *c != base && shade_of(px, *c))
        });
        if good && !other {
            type_ok.push(p);
        } else {
            type_bad.push(format!("{p} .{ext} base {base:?} px {px:?} other {other}"));
        }
    }
    check!(
        "MV-006",
        "Colour: Type is the default; each sampled tile pixel is a shade of its type's colour only",
        d.app.color_mode == ColorMode::Type && type_bad.is_empty(),
        format!("ok {type_ok:?}; bad {type_bad:?}")
    );
    // The File types list's swatch for each of those types is that same colour.
    // The File types list in the side panel (as in review_t3_types_tree).
    let side = Rect::from_min_max(Pos2::new(918.0, 100.0), Pos2::new(1240.0, 800.0));
    let mut sw = Vec::new();
    for ext in ["bin", "iso", "zip", "log"] {
        let name = format!(".{ext}");
        let swatch = d.painted_in(side, &name).first().and_then(|p| {
            d.fills
                .iter()
                .filter(|(r, _)| {
                    (r.center().y - p.rect.center().y).abs() < 4.0
                        && r.left() < p.rect.left()
                        && r.width() < 6.0
                        && r.height() > 10.0
                })
                .map(|(_, c)| *c)
                .last()
        });
        sw.push((ext, swatch, colors.get(ext).copied()));
    }
    check!(
        "MV-006",
        "File types swatches = the colours the map tiles were sampled against",
        sw.iter().all(|(_, s, c)| s.is_some() && s == c),
        format!("{sw:?}")
    );
    let app = want["app"].as_str().unwrap().to_owned();
    let mut app_px = Vec::new();
    for f in files
        .iter()
        .filter(|f| f["path"].as_str().unwrap().starts_with(&format!("{app}/")))
    {
        let p = f["path"].as_str().unwrap();
        if let Some(r) = d.tile(p).filter(|r| r.width() >= 4.0 && r.height() >= 4.0) {
            let px = d.tile_pixel(r.center());
            let ext = f["ext"].as_str().unwrap();
            let own = colors.get(ext).copied();
            app_px.push((
                p.to_owned(),
                px.is_some_and(|px| shade_of(px, app_color)),
                own.is_some_and(|c| px.is_some_and(|px| shade_of(px, c))),
            ));
        }
    }
    check!(
        "MV-008",
        "every visible file inside Foo.app is a shade of the app colour, none of its own type's",
        app_px.len() >= 4 && app_px.iter().all(|(_, a, o)| *a && !*o),
        format!("app colour {app_color:?}: {app_px:?}")
    );
    check!(
        "MV-012",
        "recognised by contents: NotApp.app (no Contents/Info.plist) is a plain folder in type colours",
        type_ok.contains(&"NotApp.app/stuff.bin")
            && !crate::apps::node_is_app(tree.at(&d.abs("NotApp.app")).unwrap())
            && crate::apps::node_is_app(tree.at(&d.abs(&app)).unwrap()),
        format!("{type_bad:?}")
    );

    // ---- MV-009: Modern tag with the app's icon and its name without .app ----
    // The fixture's Foo.app has a real Info.plist naming AppIcon.icns: an orange square with a
    // blue square in the middle. The icon loads on its own thread: wait until the app's icon has
    // been asked for and has arrived (bounded), rather than for a fixed time after the map.
    let foo_path = tree_dir.join(&app);
    d.wait_for("Foo.app icon loaded", Duration::from_secs(20), |d| {
        let (asked, pending, tex) = d.app.icons.review_app_icon(&foo_path);
        asked && !pending && tex.is_some()
    });
    d.settle(Duration::from_millis(300));
    let (_, _, foo_tex) = d.app.icons.review_app_icon(&foo_path);
    let foo_tex = foo_tex.unwrap();
    let app_r = d.tile(&app).unwrap();
    let tag: Vec<String> = d
        .painted
        .iter()
        .filter(|p| app_r.intersects(p.rect) && p.text.starts_with("Foo"))
        .map(|p| p.text.clone())
        .collect();
    let icon_meshes: Vec<Rect> = d
        .images
        .iter()
        .filter(|(r, _, id)| inside(app_r, *r) && *id == foo_tex)
        .map(|(r, _, _)| *r)
        .collect();
    // What the loaded texture holds: the fixture icon's two colours, blue in the middle. The
    // system masks it to its rounded square and colour-manages it (orange arrives as about
    // (238, 130, 49)), hence the tolerance.
    let near = |c: egui::Color32, rgb: (i32, i32, i32)| {
        (c.r() as i32 - rgb.0).abs() <= 60
            && (c.g() as i32 - rgb.1).abs() <= 60
            && (c.b() as i32 - rgb.2).abs() <= 60
            && c.a() > 200
    };
    let (orange, blue) = ((255, 122, 0), (0, 90, 255));
    let px = d.textures.get(&foo_tex).cloned();
    let (n_or, n_bl, n_all, mid_blue, size) = match &px {
        Some(img) => {
            let [w, h] = img.size;
            // Kept as evidence: the icon exactly as the app received it.
            let raw: Vec<u8> = img
                .pixels
                .iter()
                .flat_map(|c| c.to_srgba_unmultiplied())
                .collect();
            if let Some(i) = image::RgbaImage::from_raw(w as u32, h as u32, raw) {
                let _ = i.save(out.join("foo-icon.png"));
            }
            let n_or = img.pixels.iter().filter(|c| near(**c, orange)).count();
            let n_bl = img.pixels.iter().filter(|c| near(**c, blue)).count();
            (
                n_or,
                n_bl,
                w * h,
                near(img.pixels[(h / 2) * w + w / 2], blue),
                [w, h],
            )
        }
        None => (0, 0, 0, false, [0, 0]),
    };
    check!(
        "MV-009",
        "Modern (default) tag on the app reads \"Foo  <size>\" (no .app)",
        d.app.view().tile_style == crate::settings::TileStyle::Modern
            && tag
                .iter()
                .any(|t| *t == format!("Foo  {}", human(alloc_of(&app))))
            && !tag.iter().any(|t| t.contains("Foo.app")),
        format!("tags {tag:?}")
    );
    check!(
        "MV-009",
        "the app's own icon (the fixture's AppIcon.icns: orange, blue middle) is drawn in its region",
        icon_meshes.len() == 1
            && icon_meshes[0].width() >= 32.0
            && icon_meshes[0].width() <= 129.0
            && mid_blue
            && n_or * 20 >= n_all
            && n_bl * 20 >= n_all,
        format!(
            "meshes with the app's texture {icon_meshes:?}; texture {size:?}: orange {n_or}, blue {n_bl} of {n_all}, middle blue {mid_blue}"
        )
    );

    // ---- MV-031 / MV-032: hover ----
    let big = "data/big.bin";
    let big_r = d.tile(big).unwrap();
    let data_r = d.tile("data").unwrap();
    d.pending
        .push(Event::PointerMoved(Pos2::new(b.center().x, b.top() - 30.0)));
    d.settle(Duration::from_millis(400));
    let before_hover = d.strokes_at(data_r, 1.5);
    d.pending.push(Event::PointerMoved(big_r.center()));
    d.settle(Duration::from_millis(500));
    let full = tree_dir.join(big).display().to_string();
    let bf = file_of(big);
    let status: Vec<String> = d
        .painted
        .iter()
        .filter(|p| p.text.contains(&full))
        .map(|p| p.text.clone())
        .collect();
    check!(
        "MV-031",
        "hover: the status bar shows the full path, size and modification date",
        status.iter().any(|s| {
            s.contains(&human(bf["alloc"].as_u64().unwrap()))
                && s.contains(bf["when"].as_str().unwrap())
                && !b.intersects(d.painted.iter().find(|p| p.text == *s).unwrap().rect)
        }),
        format!(
            "{status:?} want {} {}",
            human(bf["alloc"].as_u64().unwrap()),
            bf["when"]
        )
    );
    let after_hover = d.strokes_at(data_r, 1.5);
    check!(
        "MV-032",
        "hover: an outline on the hovered tile's folder (data/), absent before the hover",
        before_hover.iter().all(|s| s.1.a() < 200)
            && after_hover
                .iter()
                .any(|s| s.1.r() == s.1.a() && s.1.a() >= 100),
        format!("before {before_hover:?} after {after_hover:?}")
    );
    // Off the map: the outline goes.
    d.pending
        .push(Event::PointerMoved(Pos2::new(b.center().x, b.top() - 30.0)));
    d.settle(Duration::from_millis(400));
    let gone = d.strokes_at(data_r, 1.5);
    check!(
        "MV-032",
        "pointer off the map: the hover outline goes",
        gone.iter().all(|s| s.1.a() < 200),
        format!("{gone:?}")
    );

    // ---- MV-033: click selects; ring in the selection colour; file manager shows it ----
    d.click_at(big_r.center(), Modifiers::NONE);
    d.settle(Duration::from_millis(600));
    let sel_color = d.app.view().selection_color;
    let big_was = big_r;
    let big_r = d.tile(big).unwrap();
    let ring = d.strokes_at(big_r.shrink(1.0), 1.0);
    // The file manager above the map (Storage Analysis' browser) shows the selected file.
    let shown_in_fm: Vec<Rect> = d
        .painted
        .iter()
        .filter(|p| p.text == "big.bin" && p.rect.bottom() <= b.top())
        .map(|p| p.rect)
        .collect();
    check!(
        "MV-033",
        "click selects the tile; a 2.5-pt ring in the selection colour; the file manager above the map shows big.bin",
        d.app.selected.as_deref() == Some(&d.abs(big)[..])
            && ring
                .iter()
                .any(|s| s.1 == sel_color && (s.2 - 2.5).abs() < 0.01)
            && !shown_in_fm.is_empty(),
        format!(
            "sel {:?}; ring {ring:?}; in file manager {shown_in_fm:?}; tile {big_r:?} (before the click {big_was:?}); zoom {:?}; 2.5-pt strokes {:?}; strokes near tile {:?}",
            d.app.selected.as_deref().map(|p| d.names(p)),
            d.names(&d.app.zoom),
            d.strokes
                .iter()
                .filter(|s| (s.3 - 2.5).abs() < 0.01)
                .collect::<Vec<_>>(),
            d.strokes_at(big_r, 4.0)
        )
    );
    check!(
        "MV-035",
        "selection border colour defaults to white",
        sel_color == egui::Color32::WHITE
            && crate::settings::Settings::default().selection_color == egui::Color32::WHITE,
        format!("{sel_color:?}")
    );
    d.dump(&out, "m02-selected");

    // ---- MV-035: a different selection colour is used for the ring ----
    d.app.dialog.open(&d.app.settings.clone());
    let red = egui::Color32::from_rgb(230, 30, 40);
    d.app.dialog.draft.selection_color = red;
    d.settle(Duration::from_millis(400));
    let ring2 = d.strokes_at(big_r.shrink(1.0), 1.0);
    check!(
        "MV-035",
        "Settings > Treemap selection colour (set in the dialog's draft) recolours the ring",
        ring2.iter().any(|s| s.1 == red && (s.2 - 2.5).abs() < 0.01),
        format!("{ring2:?}")
    );
    // ---- MV-037: File labels in Settings > Treemap is the same setting ----
    let on_tile = |d: &Driver| {
        d.painted
            .iter()
            .filter(|p| big_r.contains(p.rect.center()) && p.text == "big.bin")
            .count()
    };
    let names_on = on_tile(&d);
    d.app.dialog.draft.show_labels = false;
    d.settle(Duration::from_millis(400));
    let names_off = on_tile(&d);
    d.app.dialog.draft.show_labels = true;
    d.app.dialog.draft.selection_color = egui::Color32::WHITE;
    d.settle(Duration::from_millis(300));
    if let Some(c) = d.find_opt(Some("Button"), "Cancel") {
        d.click_at(c.rect.unwrap().center(), Modifiers::NONE);
    } else {
        d.app.dialog.open = false;
    }
    d.settle(Duration::from_millis(400));
    check!(
        "MV-037",
        "Settings > Treemap > File labels (draft) turns names on tiles off and on",
        names_on >= 1 && names_off == 0 && !d.app.dialog.open,
        format!("big.bin painted on map: on {names_on}, off {names_off}")
    );

    // Display menu: the same setting above the map, clicked.
    let display = d
        .nodes
        .iter()
        .find(|n| n.text().contains("Display") && n.rect.is_some_and(|r| r.bottom() <= b.top()))
        .cloned();
    let mut clicked_display = false;
    if let Some(n) = display {
        d.click_at(n.rect.unwrap().center(), Modifiers::NONE);
        d.settle(Duration::from_millis(300));
        if let Some(cb) = d.find_opt(Some("CheckBox"), "File names on tiles") {
            d.click_at(cb.rect.unwrap().center(), Modifiers::NONE);
            d.settle(Duration::from_millis(400));
            clicked_display = true;
        }
    }
    let off_from_menu = on_tile(&d);
    let setting_off = !d.app.settings.show_labels && !d.app.dialog.draft.show_labels;
    if clicked_display {
        if let Some(cb) = d.find_opt(Some("CheckBox"), "File names on tiles") {
            d.click_at(cb.rect.unwrap().center(), Modifiers::NONE);
            d.settle(Duration::from_millis(400));
        }
    }
    // Close the Display menu (a click elsewhere would only close it).
    d.key(Key::Escape, Modifiers::NONE);
    d.settle(Duration::from_millis(300));
    let back_on = on_tile(&d);
    check!(
        "MV-037",
        "Display > File names on tiles (clicked) turns names off and sets the same Settings value",
        clicked_display
            && names_on >= 1
            && off_from_menu == 0
            && setting_off
            && d.app.settings.show_labels
            && back_on >= 1,
        format!(
            "clicked {clicked_display}; painted {off_from_menu}; settings+draft off {setting_off}; back on {} painted {back_on}",
            d.app.settings.show_labels
        )
    );

    // ---- MV-038: Detail on the map, inside data/ (tiles big enough to show the difference) ----
    let dr = d.tile("data").unwrap();
    d.settle(Duration::from_millis(700));
    d.double_click_at(big_r.center());
    d.idle();
    d.tiles_ready();
    let data_path = d.abs("data");
    check!(
        "MV-001",
        "double-click into data/: breadcrumbs end in data, the map's folder is data/, its tiles fill the map",
        d.app.zoom == data_path
            && d.app.map.root() == Some(&data_path[..])
            && d.crumb("data").is_some(),
        format!(
            "zoom {:?} crumb {:?} (data/ was {dr:?})",
            d.names(&d.app.zoom),
            d.crumb("data")
        )
    );
    let data_alloc = alloc_of("data");
    let mut dens = Vec::new();
    for (label, mode) in [
        ("Minimal", super::viz::MapDensity::Minimal),
        ("Balanced", super::viz::MapDensity::Balanced),
        ("Detailed", super::viz::MapDensity::Detailed),
    ] {
        let seg = d
            .nodes
            .iter()
            .find(|n| n.text() == label && n.rect.is_some())
            .cloned();
        if let Some(n) = seg {
            d.click_at(n.rect.unwrap().center(), Modifiers::NONE);
        } else if let Some(n) = d
            .nodes
            .iter()
            .find(|n| n.text().contains("Display") && n.rect.is_some_and(|r| r.bottom() <= b.top()))
            .cloned()
        {
            d.click_at(n.rect.unwrap().center(), Modifiers::NONE);
            d.settle(Duration::from_millis(300));
            if let Some(p) = d
                .painted
                .iter()
                .find(|p| p.text == label)
                .map(|p| p.rect.center())
            {
                d.click_at(p, Modifiers::NONE);
            }
        }
        d.key(Key::Escape, Modifiers::NONE);
        d.settle(Duration::from_millis(700));
        let mapped = d.app.files.prefs.map_density == mode;
        let in_map: Vec<String> = d
            .painted
            .iter()
            .filter(|p| inside(b, p.rect))
            .map(|p| p.text.clone())
            .collect();
        let names: Vec<String> = ["big.bin", "mid.bin", "a.log", "b.log"]
            .iter()
            .filter(|n| in_map.iter().any(|t| t == **n))
            .map(|s| s.to_string())
            .collect();
        let sizes: Vec<String> = ["data/big.bin", "data/mid.bin"]
            .iter()
            .map(|p| human(alloc_of(p)))
            .filter(|s| in_map.iter().any(|t| t.starts_with(s.as_str())))
            .collect();
        let shares: Vec<String> = ["data/big.bin", "data/mid.bin"]
            .iter()
            .map(|p| {
                format!(
                    "{} · {}",
                    human(alloc_of(p)),
                    super::viz::share(alloc_of(p), data_alloc)
                )
            })
            .filter(|s| in_map.iter().any(|t| t == s))
            .collect();
        dens.push((label, mapped, names, sizes, shares));
    }
    let (mi, ba, de) = (&dens[0], &dens[1], &dens[2]);
    check!(
        "MV-038",
        "Minimal: names on big tiles, no sizes; Balanced: sizes under names; Detailed: more names, size · share of the view",
        mi.1 && ba.1
            && de.1
            && !mi.2.is_empty()
            && mi.3.is_empty()
            && mi.4.is_empty()
            && ba.3.len() >= 1
            && ba.4.is_empty()
            && de.4.len() >= 1
            && mi.2.len() <= ba.2.len()
            && ba.2.len() <= de.2.len()
            && mi.2.len() < de.2.len(),
        format!("{dens:?}")
    );

    // ---- MV-093: double-click a file in the folder on screen frames it ----
    let mid = "data/mid.bin";
    let mr = d.tile(mid).unwrap();
    let zoom_before = d.app.zoom.clone();
    d.settle(Duration::from_millis(700));
    d.double_click_at(mr.center());
    d.idle();
    d.tiles_ready();
    let mr2 = d.tile(mid).unwrap();
    let framed = mr2.width() > mr.width() * 1.3
        && b.expand(1.0).contains_rect(mr2)
        && mr2.width().max(mr2.height() / b.height() * b.width()) > b.width() * 0.6;
    check!(
        "MV-093",
        "double-click a file directly in the folder on screen: same folder, zoomed to frame the file",
        d.app.zoom == zoom_before && framed,
        format!(
            "zoom {:?}; tile before {mr:?} after {mr2:?}",
            d.names(&d.app.zoom)
        )
    );

    // ---- MV-040: zoom chip and Home ----
    let z = d.app.map.camera.zoom();
    let chip: Vec<Paint> = d
        .painted
        .iter()
        .filter(|p| p.text.starts_with('×') && p.text.ends_with("Home for the whole view"))
        .cloned()
        .collect();
    let want_chip = format!("×{z:.1}  ·  Home for the whole view");
    check!(
        "MV-040",
        "zoomed in: the bottom-left chip reads ×<zoom> · Home for the whole view",
        z > 1.05
            && chip.iter().any(|p| p.text == want_chip
                && p.rect.left() < b.left() + 30.0
                && p.rect.bottom() > b.bottom() - 40.0),
        format!(
            "camera zoom {z:.3}; chips {:?}",
            chip.iter().map(|p| (&p.text, p.rect)).collect::<Vec<_>>()
        )
    );

    // ---- MV-152 / MV-153 / TS-015: tile sets while zooming ----
    let (sets0, _, _) = d.app.map.review_sets();
    let detail0 = sets0.iter().find(|s| s.detail).cloned();
    // A small pan: nothing rebuilt.
    d.middle_drag(b.center(), Vec2::new(4.0, 0.0), 3);
    d.idle();
    let (sets1, b1, j1) = d.app.map.review_sets();
    let detail1 = sets1.iter().find(|s| s.detail).cloned();
    observe!(
        "MV-152",
        "at ×1.5 (after MV-093): the detail set and whether a small pan rebuilt it",
        format!("before {detail0:?}; after a 12-pt pan {detail1:?}; jobs {b1} {j1}")
    );
    // A big zoom: a new detail set is built while the frames go on, with the base set shown.
    let p = b.center() + Vec2::new(-40.0, -20.0);
    let mut pending_frames = 0;
    let mut base_drawn_while_pending = 0;
    let mut frames = 0;
    // Wheel in steps over the same point, one frame each, and look at every frame.
    let mut wheels = 0;
    d.pending.push(Event::PointerMoved(p));
    d.step();
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(10) {
        if wheels < 8 {
            d.pending.push(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: Vec2::new(0.0, 3.0),
                phase: egui::TouchPhase::Move,
                modifiers: Modifiers::NONE,
            });
            wheels += 1;
        }
        d.step();
        frames += 1;
        let (sets, _, dj) = d.app.map.review_sets();
        if dj {
            pending_frames += 1;
            if sets.iter().any(|s| !s.detail)
                && d.images
                    .iter()
                    .any(|(r, _, _)| r.intersects(b) && r.width() >= b.width() * 0.5)
            {
                base_drawn_while_pending += 1;
            }
        }
        if wheels >= 8 && !dj && !d.app.map.camera.is_moving() {
            break;
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    d.note(
        "wheel",
        &format!(
            "{wheels} x 3 lines, zoom now {:.1}",
            d.app.map.camera.zoom()
        ),
    );
    d.tiles_ready();
    let (sets2, _, _) = d.app.map.review_sets();
    let detail2 = sets2.iter().find(|s| s.detail).cloned();
    check!(
        "MV-153",
        "after a big zoom: frames keep coming while a detail build runs, the base underlay stays drawn, then a new finer set arrives",
        pending_frames >= 1
            && base_drawn_while_pending >= 1
            && detail2.as_ref().is_some_and(|s| detail1
                .as_ref()
                .is_none_or(|o| s.id != o.id && s.ppu > o.ppu)),
        format!(
            "{frames} frames, {pending_frames} with a build running, base drawn in {base_drawn_while_pending}; new {detail2:?}"
        )
    );
    check!(
        "TS-015",
        "big zoom: new detail is built in the background and appears when ready; the map stays responsive",
        pending_frames >= 1 && detail2.is_some() && frames > pending_frames.min(1),
        format!("{pending_frames} frames while building, then {detail2:?}")
    );

    // MV-152 at the deep zoom: the detail set covers the view plus a margin, a small part of the
    // folder; a small pan rebuilds nothing; panning far enough does.
    let world_w = detail2
        .as_ref()
        .map(|s| s.world.x1 - s.world.x0)
        .unwrap_or(1.0);
    let view = d.app.map.camera.view();
    let small_cover = detail2.as_ref().is_some_and(|s| {
        let cw = s.cover.x1 - s.cover.x0;
        cw < world_w * 0.5
            && s.cover.x0 <= view.x0.max(0.0) + 1e-9
            && s.cover.x1 >= view.x1.min(world_w) - 1e-9
    });
    d.middle_drag(b.center(), Vec2::new(3.0, 0.0), 3);
    d.idle();
    let (sets3, bj3, dj3) = d.app.map.review_sets();
    let detail3 = sets3.iter().find(|s| s.detail).cloned();
    let same_after_small =
        detail3.as_ref().map(|s| s.id) == detail2.as_ref().map(|s| s.id) && !bj3 && !dj3;
    // Far: several map-widths of pan at this zoom.
    for _ in 0..4 {
        d.middle_drag(b.center(), Vec2::new(-b.width() * 0.2, 0.0), 4);
    }
    d.idle();
    d.tiles_ready();
    let (sets4, _, _) = d.app.map.review_sets();
    let detail4 = sets4.iter().find(|s| s.detail).cloned();
    let view4 = d.app.map.camera.view();
    check!(
        "MV-152",
        "deep zoom: detail set covers the view (+margin), under half the folder; a small pan rebuilds nothing; a far pan builds a new set over the new view",
        small_cover
            && same_after_small
            && detail4.as_ref().is_some_and(|s| {
                Some(s.id) != detail2.as_ref().map(|o| o.id)
                    && s.cover.x0 <= view4.x0.max(0.0) + 1e-9
                    && s.cover.x1 >= view4.x1.min(world_w) - 1e-9
            }),
        format!(
            "view {view:?}; deep {detail2:?}; after 9-pt pan {detail3:?}; view after far pan {view4:?}; {detail4:?}"
        )
    );

    // ---- Home ----
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    let chip_after = d
        .painted
        .iter()
        .any(|p| p.text.ends_with("Home for the whole view"));
    check!(
        "MV-040",
        "Home: whole view again (camera full), the chip goes",
        d.app.map.camera.is_full() && !chip_after,
        format!("zoom {:.3}; chip {chip_after}", d.app.map.camera.zoom())
    );

    // ---- MV-034: selection too small to see: the nearest visible folder is outlined ----
    // Back to the whole scan, where t.dat (4 KB of ~300 MB) is far below 3 pt across.
    d.focus_action("Whole");
    d.idle();
    if !d.app.zoom.is_empty() {
        d.app.zoom.clear();
        d.settle(Duration::from_millis(300));
        d.idle();
    }
    d.tiles_ready();
    let tiny = want["tiny"].as_str().unwrap();
    let tiny_r = d.tile(tiny);
    let mut chain = Vec::new();
    let segs: Vec<&str> = tiny.split('/').collect();
    for k in (1..segs.len()).rev() {
        let f = segs[..k].join("/");
        chain.push((f.clone(), d.tile(&f)));
    }
    let expect = chain
        .iter()
        .find(|(_, r)| r.is_some_and(|r| r.width() >= 3.0 && r.height() >= 3.0))
        .cloned();
    // ---- MV-092: selecting elsewhere (the Tree list) selects on the map ----
    d.click(Some("Button"), "🌲 Tree");
    d.settle(Duration::from_millis(500));
    // Open data, log and tiny in the tree with their arrows, then click t.dat.
    let treemap_top = d.find(Some("RadioButton"), "Treemap").rect.unwrap().top();
    let tree_btn = d.find(Some("Button"), "🌲 Tree").rect.unwrap();
    let area = Rect::from_min_max(
        Pos2::new(0.0, tree_btn.bottom() + 2.0),
        Pos2::new(b.left().max(400.0), treemap_top - 4.0),
    );
    observe!(
        "MV-092",
        "tree area and map",
        format!("tree {area:?}; map {:?}", d.map_bounds())
    );
    for (name, path) in [
        ("data", "data"),
        ("log", "data/log"),
        ("tiny", "data/log/tiny"),
    ] {
        if d.app.expanded.contains(&d.abs(path).into_boxed_slice()) {
            continue;
        }
        if let Some(r) = d.painted_in(area, name).first().map(|p| p.rect) {
            d.click_at(
                Pos2::new(r.left() - 35.0 + 6.0, r.center().y),
                Modifiers::NONE,
            );
            d.settle(Duration::from_millis(300));
        }
    }
    if let Some(r) = d.painted_in(area, "t.dat").first().map(|p| p.rect) {
        d.click_at(r.center(), Modifiers::NONE);
        d.settle(Duration::from_millis(600));
    }
    d.dump(&out, "m03-tiny");
    let b2 = d.map_bounds();
    let tiny_path = d.abs(tiny);
    let tiny_now = d.tile(tiny);
    let chain_now: Vec<(String, Option<Rect>)> =
        chain.iter().map(|(f, _)| (f.clone(), d.tile(f))).collect();
    let expect_now = chain_now
        .iter()
        .find(|(_, r)| r.is_some_and(|r| r.width() >= 3.0 && r.height() >= 3.0))
        .cloned();
    let sel_now = d.app.view().selection_color;
    let ring_at = expect_now
        .as_ref()
        .map(|(_, r)| {
            d.strokes_at(r.unwrap(), 1.0)
                .into_iter()
                .filter(|s| s.1 == sel_now)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    check!(
        "MV-092",
        "clicking t.dat in the Tree list selects it on the map",
        d.app.selected.as_deref() == Some(&tiny_path[..]) && d.app.map.root() == Some(&[][..]),
        format!(
            "sel {:?}; map root {:?}; bounds {b2:?}",
            d.app.selected.as_deref().map(|p| d.names(p)),
            d.app.map.root()
        )
    );
    check!(
        "MV-034",
        "t.dat is under 3 pt; the smallest folder around it that is at least 3x3 pt is outlined in the selection colour",
        tiny_now.is_none_or(|r| r.width() < 3.0 || r.height() < 3.0)
            && expect_now.is_some()
            && !ring_at.is_empty(),
        format!(
            "t.dat {tiny_now:?} (whole view earlier {tiny_r:?}); chain {chain_now:?}; expected {expect:?}/{expect_now:?}; ring {ring_at:?}"
        )
    );

    // ---- MV-010 / MV-011: inside the app, per-type colours and the Inside panel ----
    let b3 = d.map_bounds();
    let icns = format!("{app}/Contents/Resources/icon.icns");
    let ar = d.tile(&app).unwrap();
    d.settle(Duration::from_millis(700));
    // Double-click Eng (Versions/A): opens the folder holding it, inside the app.
    let eng = format!("{app}/Contents/Frameworks/Eng.framework/Versions/A/Eng");
    let er = d.tile(&eng).unwrap();
    d.double_click_at(er.center());
    d.idle();
    d.tiles_ready();
    check!(
        "MV-010",
        "double-click inside the app opens the folder holding the file (inside the app)",
        d.app.zoom
            == d.abs(&format!(
                "{app}/Contents/Frameworks/Eng.framework/Versions/A"
            )),
        format!(
            "zoom {:?}; app was {ar:?}; map {b3:?}",
            d.names(&d.app.zoom)
        )
    );
    // Up to Contents (Back/Up would do; use the breadcrumb).
    let contents = d.abs(&format!("{app}/Contents"));
    for _ in 0..6 {
        if d.app.zoom == contents {
            break;
        }
        d.click(Some("Button"), UP);
        d.idle();
    }
    d.tiles_ready();
    let mut inner = Vec::new();
    for p in [
        icns.clone(),
        format!("{app}/Contents/MacOS/Foo"),
        format!("{app}/Contents/Resources/pic.png"),
        eng.clone(),
    ] {
        let f = file_of(&p);
        let ext = f["ext"].as_str().unwrap().to_owned();
        let own = colors.get(&ext).copied().unwrap_or(egui::Color32::GRAY);
        let px = d.tile(&p).and_then(|r| d.tile_pixel(r.center()));
        inner.push((
            p.clone(),
            ext,
            px,
            px.is_some_and(|px| shade_of(px, own) && !shade_of(px, app_color)),
        ));
    }
    check!(
        "MV-010",
        "inside the app (Up to Contents): its files take their own type colours, not the app colour",
        d.app.zoom == d.abs(&format!("{app}/Contents")) && inner.iter().all(|i| i.3),
        format!("zoom {:?}; {inner:?}", d.names(&d.app.zoom))
    );
    // Inside panel (File types tab of Insights).
    let parts: Vec<(String, u64)> = want["app_parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p[0].as_str().unwrap().to_owned(), p[1].as_u64().unwrap()))
        .collect();
    let app_alloc = want["app_alloc"].as_u64().unwrap();
    let head = d.painted.iter().any(|p| p.text == "Inside Foo");
    let mut part_lines = Vec::new();
    let mut parts_ok = true;
    for (part, bytes) in &parts {
        let want_text = format!(
            "{}  {:>3.0}%",
            human(*bytes),
            *bytes as f64 * 100.0 / app_alloc as f64
        );
        let row = d
            .painted
            .iter()
            .find(|p| p.text == *part)
            .map(|p| p.rect.center().y);
        let val = row.and_then(|y| {
            d.painted
                .iter()
                .find(|p| (p.rect.center().y - y).abs() < 4.0 && p.text == want_text)
        });
        parts_ok &= val.is_some();
        part_lines.push((part.clone(), want_text, row.is_some(), val.is_some()));
    }
    let order: Vec<String> = {
        let mut v: Vec<(f32, String)> = parts
            .iter()
            .filter_map(|(p, _)| {
                d.painted
                    .iter()
                    .find(|q| q.text == *p)
                    .map(|q| (q.rect.top(), p.clone()))
            })
            .collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        v.into_iter().map(|x| x.1).collect()
    };
    let note_want = format!(
        "{} of Foo is frameworks:",
        super::viz::share(parts[0].1, app_alloc)
    );
    let note = d
        .painted
        .iter()
        .find(|p| p.text.starts_with(&note_want))
        .map(|p| p.text.clone());
    check!(
        "MV-011",
        "Inside Foo: parts with du sizes and shares, biggest first, and the dominant Frameworks part pointed out",
        head && parts_ok
            && order == parts.iter().map(|p| p.0.clone()).collect::<Vec<_>>()
            && parts[0].0 == "Frameworks"
            && note.is_some(),
        format!(
            "head {head}; {part_lines:?}; order {order:?}; note {note:?} (want start {note_want:?})"
        )
    );
    d.dump(&out, "m04-inside-app");

    // ---- MV-007: filtered-out files drawn as empty dark areas (Applications total = filter) ----
    if let Some(c) = d.crumb(&scan_name) {
        d.click_at(c.center(), Modifiers::NONE);
        d.idle();
    }
    let apps_card = d
        .nodes
        .iter()
        .find(|n| n.text().starts_with("APPLICATIONS") && n.rect.is_some())
        .cloned();
    if let Some(n) = &apps_card {
        d.click_at(n.rect.unwrap().center(), Modifiers::NONE);
    }
    d.settle(Duration::from_millis(800));
    d.tiles_ready();
    let filtered: Vec<(String, Option<egui::Color32>)> =
        ["data/big.bin", "media.iso", "arch/x.zip"]
            .iter()
            .map(|p| {
                (
                    p.to_string(),
                    d.tile(p).and_then(|r| d.tile_pixel(r.center())),
                )
            })
            .collect();
    let kept = d.tile(&eng).and_then(|r| d.tile_pixel(r.center()));
    let dark = egui::Color32::from_gray(24);
    check!(
        "MV-007",
        "Applications filter (clicked): non-matching files are flat dark tiles; the app's files keep the app colour",
        apps_card.is_some()
            && d.app.filter.active()
            && filtered.iter().all(|(_, c)| *c == Some(dark))
            && kept.is_some_and(|c| shade_of(c, app_color)),
        format!(
            "card {:?}; filtered {filtered:?}; Eng {kept:?}",
            apps_card.map(|n| n.text().to_owned())
        )
    );
    if let Some(n) = d
        .nodes
        .iter()
        .find(|n| n.text().starts_with("APPLICATIONS") && n.rect.is_some())
        .cloned()
    {
        d.click_at(n.rect.unwrap().center(), Modifiers::NONE);
        d.settle(Duration::from_millis(500));
    }

    // ---- MV-012: Recognise application bundles off (Settings > Files, draft then OK) ----
    d.app.dialog.open(&d.app.settings.clone());
    d.app.dialog.draft.app_recognise = false;
    d.settle(Duration::from_millis(200));
    if let Some(okb) = d.find_opt(Some("Button"), "OK") {
        d.click_at(okb.rect.unwrap().center(), Modifiers::NONE);
    }
    d.settle(Duration::from_millis(800));
    d.tiles_ready();
    let off: Vec<(String, bool)> = [eng.clone(), icns.clone()]
        .iter()
        .map(|p| {
            let ext = file_of(p)["ext"].as_str().unwrap().to_owned();
            let own = colors.get(&ext).copied().unwrap_or(egui::Color32::GRAY);
            let px = d.tile(p).and_then(|r| d.tile_pixel(r.center()));
            (
                p.clone(),
                px.is_some_and(|px| shade_of(px, own) && !shade_of(px, app_color)),
            )
        })
        .collect();
    let off_tag = d
        .painted
        .iter()
        .filter(|p| p.text.starts_with("Foo"))
        .map(|p| p.text.clone())
        .collect::<Vec<_>>();
    check!(
        "MV-012",
        "Recognise application bundles off (OK clicked): Foo.app's files take type colours; its tag is a folder's",
        !d.app.dialog.open && !crate::apps::prefs().recognise && off.iter().all(|o| o.1),
        format!("{off:?}; tags {off_tag:?}")
    );
    // Back on, so nothing outlives the test (scratch HOME anyway).
    d.app.dialog.open(&d.app.settings.clone());
    d.app.dialog.draft.app_recognise = true;
    if let Some(okb) = d.find_opt(Some("Button"), "OK") {
        d.click_at(okb.rect.unwrap().center(), Modifiers::NONE);
    }
    d.settle(Duration::from_millis(400));
    d.dump(&out, "m05-end");

    let v = serde_json::json!({"checks": checks, "log": d.log});
    std::fs::write(
        out.join("result.json"),
        serde_json::to_string_pretty(&v).unwrap(),
    )
    .unwrap();
    let failed: Vec<&serde_json::Value> = checks.iter().filter(|c| c["ok"] == false).collect();
    eprintln!("{} checks, {} failed", checks.len(), failed.len());
    assert!(ok, "failed: {failed:#?}");
}

/// File types list virtualization (MV-128, the File types part): with hundreds of types, the
/// list lays out only the rows on screen, before and after scrolling.
#[test]
#[ignore = "drives the real app; needs DIRMAP_REVIEW_HARNESS=<scratch folder> and the review sandbox"]
fn review_t3_types_virt() {
    let Ok(root) = std::env::var("DIRMAP_REVIEW_HARNESS") else {
        return;
    };
    let root = PathBuf::from(root);
    assert!(
        root.to_string_lossy()
            .contains("/collab-scratch/filescape/"),
        "refusing to run outside the scratch sandbox"
    );
    let want: serde_json::Value = serde_json::from_slice(
        &std::fs::read(std::env::var("DIRMAP_REVIEW_EXPECT").unwrap()).unwrap(),
    )
    .unwrap();
    let tree_dir = root.join("v");
    let out = root.join("harness-out");
    std::fs::create_dir_all(&out).unwrap();
    let mut checks: Vec<serde_json::Value> = Vec::new();
    let mut ok = true;
    macro_rules! check {
        ($id:expr, $what:expr, $cond:expr, $seen:expr) => {{
            let c: bool = $cond;
            let seen: String = $seen;
            eprintln!("CHECK {} {} {}: {}", if c { "ok  " } else { "FAIL" }, $id, $what, seen);
            checks.push(serde_json::json!({"row": $id, "check": $what, "ok": c, "seen": seen}));
            ok &= c;
        }};
    }
    let exts: Vec<(String, u64, u64)> = want["exts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e[0].as_str().unwrap().to_owned(),
                e[1].as_u64().unwrap(),
                e[2].as_u64().unwrap(),
            )
        })
        .collect();
    let n = exts.len();
    let order: Vec<String> = exts.iter().map(|e| format!(".{}", e.0)).collect();

    let mut d = Driver::new(tree_dir.clone());
    d.wait_for("backup notice", Duration::from_secs(20), |d| {
        d.has_label("OK")
    });
    d.settle(Duration::from_millis(500));
    d.click(Some("Button"), "OK");
    d.wait_for("analysis finished", Duration::from_secs(90), |d| {
        d.analysis_done() && d.app.summary().is_some()
    });
    d.settle(Duration::from_millis(800));
    d.dump(&out, "v01-analysis");

    let app_exts: Vec<(String, u64, u64)> = d
        .app
        .exts
        .iter()
        .map(|e| (e.ext.clone(), e.bytes, e.files))
        .collect();
    check!(
        "MV-128",
        "the File types list holds every type (oracle: per-extension du bytes and files, largest first)",
        n >= 200 && app_exts == exts,
        format!("app {} types, oracle {n}", app_exts.len())
    );

    let side = Rect::from_min_max(Pos2::new(918.0, 100.0), Pos2::new(1240.0, 800.0));
    let is_type =
        |t: &str| t.len() == 5 && t.starts_with(".e") && t[2..].bytes().all(|b| b.is_ascii_digit());
    // Measure one frame: visible type names (in order, top to bottom), and the type-name text
    // shapes the list submitted before any clipping.
    let measure = |d: &Driver| {
        let mut vis: Vec<(f32, String)> = d
            .painted
            .iter()
            .filter(|p| side.intersects(p.rect) && is_type(&p.text))
            .map(|p| (p.rect.center().y, p.text.clone()))
            .collect();
        vis.sort_by(|a, b| a.0.total_cmp(&b.0));
        let sub = d
            .submitted
            .iter()
            .filter(|(t, r)| is_type(t) && r.left() >= side.left() - 1.0)
            .count();
        (vis.into_iter().map(|v| v.1).collect::<Vec<_>>(), sub)
    };
    // The list's own area is under the header and the app panel; a generous screenful bound.
    let screenful = (side.height() / 20.0).ceil() as usize + 2; // ROW_H is 20
    let consecutive = |vis: &[String]| -> Option<usize> {
        let i = order.iter().position(|o| *o == vis[0])?;
        (order.get(i..i + vis.len())? == vis).then_some(i)
    };

    let (vis0, sub0) = measure(&d);
    let start0 = if vis0.is_empty() {
        None
    } else {
        consecutive(&vis0)
    };
    check!(
        "MV-128",
        "File types at the top: visible rows are the largest types in order",
        vis0.len() >= 10 && start0 == Some(0),
        format!(
            "visible {} from {:?}: {:?}..",
            vis0.len(),
            start0,
            vis0.first()
        )
    );
    check!(
        "MV-128",
        "File types pre-clip: type-name text shapes submitted <= a screenful (not one per type)",
        sub0 >= vis0.len() && sub0 <= screenful && sub0 * 5 < n,
        format!(
            "submitted {sub0}, visible {}, screenful {screenful}, types {n}",
            vis0.len()
        )
    );

    // Scroll the list well down; the rows shown are later ones, still only a screenful laid out.
    let at = Pos2::new(1080.0, 500.0);
    for _ in 0..6 {
        d.wheel(at, -12.0);
    }
    d.settle(Duration::from_millis(600));
    d.dump(&out, "v02-scrolled");
    let (vis1, sub1) = measure(&d);
    let start1 = if vis1.is_empty() {
        None
    } else {
        consecutive(&vis1)
    };
    check!(
        "MV-128",
        "File types scrolled: visible rows are a later run of the list, in order",
        vis1.len() >= 10 && start1.is_some_and(|s| s >= 30),
        format!(
            "visible {} from {:?}: {:?}..",
            vis1.len(),
            start1,
            vis1.first()
        )
    );
    check!(
        "MV-128",
        "File types scrolled pre-clip: submitted <= a screenful",
        sub1 >= vis1.len() && sub1 <= screenful && sub1 * 5 < n,
        format!(
            "submitted {sub1}, visible {}, screenful {screenful}, types {n}",
            vis1.len()
        )
    );

    let v = serde_json::json!({"checks": checks, "log": d.log});
    std::fs::write(
        out.join("result.json"),
        serde_json::to_string_pretty(&v).unwrap(),
    )
    .unwrap();
    let failed: Vec<&serde_json::Value> = checks.iter().filter(|c| c["ok"] == false).collect();
    eprintln!("{} checks, {} failed", checks.len(), failed.len());
    assert!(ok, "failed: {failed:#?}");
}

// ---------------------------------------------------------------------------------------------
// T-0003 P-043 scenario camera-focus (MV-081..087, MV-100, MV-103, MV-104, TS-010), on the real
// `App::ui` with real egui wheel, pinch, key and pointer events. Camera numbers are read from the
// app's own camera; expected zooms are worked out here from the documented constants
// (camera::NOTCH per notch, egui's 40 points per line and 1/200 Cmd+scroll zoom speed).

impl Driver {
    /// The world point (camera coordinates) under the screen point `p` now.
    fn world_at(&self, p: Pos2) -> (f64, f64) {
        let b = self.map_bounds();
        let (vw, vh) = self.app.map.camera.viewport();
        self.app.map.camera.to_world(
            ((p.x - b.min.x) / b.width()) as f64 * vw,
            ((p.y - b.min.y) / b.height()) as f64 * vh,
        )
    }

    /// How far, in screen points, the world point `w` has moved away from under `p`.
    fn drift_pts(&self, p: Pos2, w: (f64, f64)) -> f64 {
        let now = self.world_at(p);
        let scale = self.app.map.camera.scale();
        ((now.0 - w.0).hypot(now.1 - w.1)) * scale
    }

    /// Run frames until the camera stops, tracking the largest drift of `w` from under `p`.
    fn track(&mut self, p: Pos2, w: (f64, f64)) -> (f64, usize) {
        let mut worst = self.drift_pts(p, w);
        let mut frames = 0;
        while self.app.map.camera.is_moving() && frames < 900 {
            self.step();
            worst = worst.max(self.drift_pts(p, w));
            frames += 1;
            std::thread::sleep(Duration::from_millis(16));
        }
        self.idle();
        (worst.max(self.drift_pts(p, w)), frames)
    }

    fn wheel_with(&mut self, pos: Pos2, lines: f32, m: Modifiers) {
        self.note("wheel", &format!("{m:?}+{lines}@{:.0},{:.0}", pos.x, pos.y));
        self.pending.push(Event::ModifiersChanged(m));
        self.pending.push(Event::PointerMoved(pos));
        self.step();
        self.pending.push(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: Vec2::new(0.0, lines),
            phase: egui::TouchPhase::Move,
            modifiers: m,
        });
        self.step();
    }

    fn pinch(&mut self, pos: Pos2, factor: f32) {
        self.note("pinch", &format!("{factor}@{:.0},{:.0}", pos.x, pos.y));
        self.pending.push(Event::PointerMoved(pos));
        self.step();
        self.pending.push(Event::Zoom(factor));
        self.step();
    }

    /// Where a pan by `(dx, dy)` screen points from `v0` should leave the view, in screen points
    /// moved: the camera keeps the view inside the map (`camera::clamp_view`).
    fn pan_expect(&self, v0: crate::treemap::DRect, dx: f64, dy: f64) -> (f64, f64) {
        let s = self.app.map.camera.viewport().0 / v0.w();
        let world = self.app.map.camera.world();
        let to = crate::camera::clamp_view(
            &world,
            crate::treemap::DRect::new(
                v0.x0 - dx / s,
                v0.y0 - dy / s,
                v0.x1 - dx / s,
                v0.y1 - dy / s,
            ),
        );
        ((to.x0 - v0.x0) * s, (to.y0 - v0.y0) * s)
    }

    fn zoom_now(&self) -> f64 {
        self.app.map.camera.zoom()
    }

    /// Change navigation settings in the Settings window's draft (state), then click its OK.
    fn set_nav(&mut self, smooth: bool, sensitivity: f32) -> bool {
        self.note(
            "settings",
            &format!("smooth {smooth} sensitivity {sensitivity}"),
        );
        self.app.dialog.open(&self.app.settings.clone());
        self.app.dialog.draft.smooth_zoom = smooth;
        self.app.dialog.draft.zoom_sensitivity = sensitivity;
        self.settle(Duration::from_millis(300));
        let found = if let Some(okb) = self.find_opt(Some("Button"), "OK") {
            self.click_at(okb.rect.unwrap().center(), Modifiers::NONE);
            true
        } else {
            false
        };
        self.settle(Duration::from_millis(400));
        found
            && !self.app.dialog.open
            && self.app.settings.smooth_zoom == smooth
            && self.app.settings.zoom_sensitivity == sensitivity
    }

    /// A drag with `button` of `steps` moves by `by`, about 16 ms apart; `hold` waits before the
    /// release so there is no fling. Returns, per move, (map dragging, cursor, carrying files).
    fn drag_with(
        &mut self,
        button: PointerButton,
        from: Pos2,
        by: Vec2,
        steps: usize,
        hold: bool,
    ) -> Vec<(bool, egui::CursorIcon, bool)> {
        self.note(
            "drag",
            &format!(
                "{button:?} {steps}x{by:?}@{:.0},{:.0} hold {hold}",
                from.x, from.y
            ),
        );
        self.pending.push(Event::PointerMoved(from));
        self.step();
        self.pending.push(Event::PointerButton {
            pos: from,
            button,
            pressed: true,
            modifiers: Modifiers::NONE,
        });
        self.step();
        let mut seen = Vec::new();
        for k in 1..=steps {
            self.pending.push(Event::PointerMoved(from + by * k as f32));
            self.step();
            seen.push((
                self.app.map.dragging,
                self.cursor,
                egui::DragAndDrop::has_payload_of_type::<super::browser::DragItems>(&self.ctx),
            ));
            std::thread::sleep(Duration::from_millis(16));
        }
        if hold {
            std::thread::sleep(Duration::from_millis(150));
            self.step();
        }
        self.pending.push(Event::PointerButton {
            pos: from + by * steps as f32,
            button,
            pressed: false,
            modifiers: Modifiers::NONE,
        });
        self.step();
        seen
    }
}

#[test]
#[ignore = "drives the real app; needs DIRMAP_REVIEW_HARNESS=<scratch folder> and the review sandbox"]
fn review_t3_camera() {
    let Ok(root) = std::env::var("DIRMAP_REVIEW_HARNESS") else {
        return;
    };
    let root = PathBuf::from(root);
    assert!(
        root.to_string_lossy()
            .contains("/collab-scratch/filescape/"),
        "refusing to run outside the scratch sandbox"
    );
    let tree_dir = root.join("t3");
    let out = root.join("harness-out");
    std::fs::create_dir_all(&out).unwrap();
    let mut checks: Vec<serde_json::Value> = Vec::new();
    let mut ok = true;
    macro_rules! check {
        ($id:expr, $what:expr, $cond:expr, $seen:expr) => {{
            let c: bool = $cond;
            eprintln!("CHECK {} {} {}: {}", if c { "ok  " } else { "FAIL" }, $id, $what, $seen);
            checks.push(serde_json::json!({"row": $id, "check": $what, "ok": c, "seen": $seen}));
            ok &= c;
            c
        }};
    }
    let near = |a: f64, b: f64, rel: f64| (a / b - 1.0).abs() < rel;
    let n = crate::camera::NOTCH;
    // Drift allowed for "the point under the pointer stays put", in screen points.
    const STILL: f64 = 0.01;

    let mut d = Driver::new(tree_dir.clone());
    d.wait_for("backup notice", Duration::from_secs(20), |d| {
        d.has_label("OK")
    });
    d.settle(Duration::from_millis(500));
    d.click(Some("Button"), "OK");
    d.wait_for("analysis finished", Duration::from_secs(60), |d| {
        d.analysis_done()
    });
    d.idle();
    d.dump(&out, "c01-analysis");
    let feel = d.app.feel();
    check!(
        "setup",
        "whole scan on the map, defaults: smooth zoom on, sensitivity 1, nothing selected or locked",
        d.app.zoom.is_empty()
            && d.app.map.camera.is_full()
            && feel.smooth
            && feel.sensitivity == 1.0
            && d.app.selected.is_none()
            && d.app.focus_lock.is_none(),
        format!("{feel:?} selected {:?}", d.app.selected)
    );
    let b = d.map_bounds();
    let p = b.min + Vec2::new(b.width() * 0.27, b.height() * 0.63);
    let q = b.min + Vec2::new(b.width() * 0.71, b.height() * 0.31);

    // ---- TS-010: which part has the keys (Help: whichever was clicked last) ----
    // Nothing clicked yet: the file manager has the keys, so + over the map does nothing.
    d.pending.push(Event::PointerMoved(p));
    d.step();
    let fm_first = d.app.browser.focused;
    d.key(Key::Plus, Modifiers::NONE);
    d.idle();
    let z_launch = d.zoom_now();
    // A click on the map gives it the keys (it also selects a tile; cleared again, state).
    d.click_at(p, Modifiers::NONE);
    d.settle(Duration::from_millis(400));
    let map_has = !d.app.browser.focused;
    d.note("state", "clear the selection");
    d.app.selected = None;
    d.settle(Duration::from_millis(600));
    d.idle();
    check!(
        "TS-010",
        "before any click the file manager has the keys (+ over the map does nothing); a click on the map gives them to the map",
        fm_first
            && z_launch == 1.0
            && map_has
            && d.app.map.camera.is_full()
            && d.app.selected.is_none(),
        format!(
            "file manager focused at launch {fm_first}; zoom after + {z_launch}; map has keys after a map click {map_has}"
        )
    );
    let b = d.map_bounds();
    let p = b.min + Vec2::new(b.width() * 0.27, b.height() * 0.63);
    let q = b.min + Vec2::new(b.width() * 0.71, b.height() * 0.31);

    // ---- MV-081 wheel zoom anchored under the pointer, on every frame ----
    let w0 = d.world_at(p);
    d.wheel(p, 2.0);
    let (drift, frames) = d.track(p, w0);
    let z = d.zoom_now();
    check!(
        "MV-081",
        "2 wheel notches: zoom e^(2*NOTCH), the world point under the pointer fixed on every frame",
        near(z, (2.0 * n).exp(), 1e-3) && drift < STILL && frames > 3,
        format!(
            "zoom {z:.5} want {:.5}; worst drift {drift:.2e} pt over {frames} animated frames",
            (2.0 * n).exp()
        )
    );
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    // The pointer moves while the zoom is still going: the point under it *now* stays put.
    d.wheel(p, 3.0);
    let moving = d.app.map.camera.is_moving();
    d.pending.push(Event::PointerMoved(q));
    d.step();
    let wq = d.world_at(q);
    let (drift_q, frames_q) = d.track(q, wq);
    let z = d.zoom_now();
    check!(
        "MV-081",
        "pointer moved mid-zoom: zoom still e^(3*NOTCH), now anchored at the new pointer position",
        moving && near(z, (3.0 * n).exp(), 1e-3) && drift_q < STILL && frames_q > 3,
        format!(
            "moving at the move {moving}; zoom {z:.5}; drift at new pointer {drift_q:.2e} pt over {frames_q} frames"
        )
    );
    d.wheel(q, -3.0);
    d.idle();
    check!(
        "MV-085",
        "3 notches back out from e^(3*NOTCH): exactly the whole folder",
        d.app.map.camera.is_full() && d.app.map.camera.view() == d.app.map.camera.world(),
        format!("zoom {:.6}", d.zoom_now())
    );

    // ---- MV-084 fast wheel spins accumulate into one zoom ----
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    let before = d.place();
    d.pending.push(Event::PointerMoved(p));
    d.step();
    let w0 = d.world_at(p);
    let mut heading = Vec::new();
    let mut moving_all = true;
    for _ in 0..5 {
        d.pending.push(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: Vec2::new(0.0, 1.0),
            phase: egui::TouchPhase::Move,
            modifiers: Modifiers::NONE,
        });
        d.step();
        moving_all &= d.app.map.camera.is_moving();
        let c = &d.app.map.camera;
        heading.push(c.world().w() / c.heading().w());
        std::thread::sleep(Duration::from_millis(16));
    }
    let z_mid = d.zoom_now();
    let (drift, frames) = d.track(p, w0);
    let z = d.zoom_now();
    let want5 = (5.0 * n).exp();
    let targets_ok = heading
        .iter()
        .enumerate()
        .all(|(k, h)| *h > (k as f64 * n).exp() && *h <= ((k + 1) as f64 * n).exp() * 1.001);
    check!(
        "MV-084",
        "5 one-notch wheel events in 5 frames: one retargeted zoom to e^(5*NOTCH), anchored",
        moving_all
            && targets_ok
            && near(*heading.last().unwrap(), want5, 1e-3)
            && z_mid < want5 * 0.9
            && near(z, want5, 1e-3)
            && drift < STILL,
        format!(
            "target after each event {:?}; zoom after the 5th {z_mid:.3}, final {z:.5} want {want5:.5}; drift {drift:.2e} pt, {frames} frames",
            heading
                .iter()
                .map(|h| format!("{h:.3}"))
                .collect::<Vec<_>>()
        )
    );
    let spun = d.place();
    d.key(Key::ArrowLeft, Modifiers::ALT);
    d.idle();
    let back1 = d.place();
    d.key(Key::ArrowRight, Modifiers::ALT);
    d.idle();
    let fwd1 = d.place();
    check!(
        "MV-084",
        "the spin is one place in history: one Back returns to the whole map, Forward to the spin's end",
        back1.same(&before, 1e-9) && fwd1.same(&spun, 1e-6),
        format!(
            "back full {}, forward same {}",
            back1.same(&before, 1e-9),
            fwd1.same(&spun, 1e-6)
        )
    );

    // ---- MV-082 pinch, Cmd+scroll and Ctrl+scroll ----
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    let w0 = d.world_at(p);
    d.pinch(p, 1.5);
    let (drift, _) = d.track(p, w0);
    let z = d.zoom_now();
    check!(
        "MV-082",
        "pinch x1.5 (egui Zoom event) over the map: zoom x1.5, anchored at the pointer",
        near(z, 1.5, 1e-3) && drift < STILL,
        format!("zoom {z:.5}; drift {drift:.2e} pt")
    );
    // egui turns Cmd/Ctrl+scroll into zoom: 2 lines = 80 points, exp(80/200). Counting the same
    // wheel event as a plain wheel step too would add 2*NOTCH.
    let cmd_want = (2.0f64 * 40.0 / 200.0).exp();
    let mut mods_seen = Vec::new();
    for (name, m) in [
        ("Cmd", Modifiers::MAC_CMD | Modifiers::COMMAND),
        ("Ctrl", Modifiers::CTRL),
    ] {
        d.key(Key::Home, Modifiers::NONE);
        d.idle();
        let w0 = d.world_at(p);
        d.wheel_with(p, 2.0, m);
        d.settle(Duration::from_millis(600));
        let (drift, _) = d.track(p, w0);
        d.pending.push(Event::ModifiersChanged(Modifiers::NONE));
        d.step();
        let z = d.zoom_now();
        mods_seen.push((name, z, drift));
        check!(
            "MV-082",
            &format!(
                "{name}+scroll 2 lines: zoom exp(80/200) once, not also a plain wheel step; anchored"
            ),
            near(z, cmd_want, 1e-3) && drift < STILL,
            format!(
                "zoom {z:.5} want {cmd_want:.5} (double-counted would be {:.5}); drift {drift:.2e} pt",
                cmd_want * (2.0 * n).exp()
            )
        );
    }

    // ---- MV-083 / TS-010: + = − around the pointer or the map's centre, Home, Alt+←/→ ----
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    d.pending.push(Event::PointerMoved(p));
    d.step();
    let w0 = d.world_at(p);
    let mut keyz = Vec::new();
    let mut kdrift: f64 = 0.0;
    for k in [Key::Plus, Key::Equals, Key::Minus] {
        d.key(k, Modifiers::NONE);
        let (dr, _) = d.track(p, w0);
        kdrift = kdrift.max(dr);
        keyz.push(d.zoom_now());
    }
    let wantk = [(2.0 * n).exp(), (4.0 * n).exp(), (2.0 * n).exp()];
    check!(
        "MV-083",
        "+ then = then − with the pointer on the map: zoom e^(2N), e^(4N), e^(2N) around the pointer",
        keyz.iter().zip(wantk).all(|(z, w)| near(*z, w, 1e-3)) && kdrift < STILL,
        format!("zooms {keyz:?} want {wantk:?}; drift {kdrift:.2e} pt")
    );
    d.pending.push(Event::PointerGone);
    d.step();
    let c = d.map_bounds().center();
    let wc = d.world_at(c);
    d.key(Key::Plus, Modifiers::NONE);
    let (cdrift, _) = d.track(c, wc);
    let zc = d.zoom_now();
    let wp_after = d.drift_pts(p, w0);
    check!(
        "MV-083",
        "pointer off the map: + zooms around the map's centre (not the last pointer position)",
        near(zc, (4.0 * n).exp(), 1e-3) && cdrift < STILL && wp_after > 1.0,
        format!(
            "zoom {zc:.5}; centre drift {cdrift:.2e} pt; old pointer point moved {wp_after:.1} pt"
        )
    );
    let zoomed = d.place();
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    let home_full = d.app.map.camera.is_full() && d.app.zoom.is_empty();
    d.key(Key::Minus, Modifiers::NONE);
    d.idle();
    let minus_full = d.app.map.camera.is_full() && d.app.zoom.is_empty();
    d.key(Key::ArrowLeft, Modifiers::ALT);
    d.idle();
    let back_z = d.place().same(&zoomed, 1e-6);
    d.key(Key::ArrowRight, Modifiers::ALT);
    d.idle();
    let fwd_full = d.app.map.camera.is_full();
    check!(
        "TS-010",
        "treemap keys: + and − zoom (above), Home whole map, − at the whole map stays, Alt+← back to the zoomed place, Alt+→ forward",
        home_full && minus_full && back_z && fwd_full,
        format!(
            "Home full {home_full}; − at full stays {minus_full}; Alt+← {back_z}; Alt+→ full {fwd_full}"
        )
    );

    // ---- MV-085 zoom limit 1e7, zoom-out stops at the whole folder (inside sub) ----
    // Double-click a file directly in sub (c.png) to open sub; on sub's middle (d.mp4 in
    // sub/deep) it would open sub/deep.
    let r = d.tile("sub/c.png").expect("sub/c.png tile");
    d.double_click_at(r.center());
    d.idle();
    let in_sub = d.names(&d.app.zoom) == "sub";
    let bs = d.map_bounds();
    let ps = bs.min + Vec2::new(bs.width() * 0.4, bs.height() * 0.55);
    let w0 = d.world_at(ps);
    let mut worst: f64 = 0.0;
    for _ in 0..4 {
        d.wheel(ps, 20.0);
        let (dr, _) = d.track(ps, w0);
        worst = worst.max(dr);
    }
    let zmax = d.zoom_now();
    d.wheel(ps, 5.0);
    d.idle();
    d.key(Key::Plus, Modifiers::NONE);
    d.idle();
    let zmax2 = d.zoom_now();
    // Help (treemap-navigation.md:17): "about ten million times". Compared with the documented
    // number, not camera::MAX_ZOOM, so a changed constant shows up (mutant K10).
    let max = 1e7;
    check!(
        "MV-085",
        "80 notches in (more than ln(1e7)/NOTCH = 60): zoom stops at 1e7; more wheel and + stay there; anchored",
        in_sub && near(zmax, max, 1e-6) && near(zmax2, max, 1e-6) && worst < STILL,
        format!(
            "in sub {in_sub}; zoom {zmax:.6e}, after +5 notches and + {zmax2:.6e}; drift {worst:.2e} pt"
        )
    );
    d.wheel(ps, -100.0);
    d.idle();
    let out_full =
        d.app.map.camera.view() == d.app.map.camera.world() && d.app.map.camera.is_full();
    d.wheel(ps, -3.0);
    d.idle();
    d.key(Key::Minus, Modifiers::NONE);
    d.idle();
    check!(
        "MV-085",
        "100 notches out: exactly the whole of sub; more wheel-out and − stay on sub (no move to the parent)",
        out_full && d.app.map.camera.is_full() && d.names(&d.app.zoom) == "sub",
        format!("whole {out_full}; folder now {:?}", d.names(&d.app.zoom))
    );
    d.key(Key::Home, Modifiers::NONE);
    d.idle();

    // ---- MV-086 zoom sensitivity ----
    let set2 = d.set_nav(true, 2.0);
    let mut sens = Vec::new();
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    d.wheel(p, 1.0);
    d.idle();
    sens.push(("wheel x2", d.zoom_now(), (2.0 * n).exp()));
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    d.pinch(p, 1.5);
    d.idle();
    sens.push(("pinch x2", d.zoom_now(), 1.5f64.powf(2f64.sqrt())));
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    d.pending.push(Event::PointerMoved(p));
    d.step();
    d.key(Key::Plus, Modifiers::NONE);
    d.idle();
    sens.push(("+ x2", d.zoom_now(), (4.0 * n).exp()));
    let set_half = d.set_nav(true, 0.5);
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    d.wheel(p, 1.0);
    d.idle();
    sens.push(("wheel x0.5", d.zoom_now(), (0.5 * n).exp()));
    let reset = d.set_nav(true, 1.0);
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    d.wheel(p, 1.0);
    d.idle();
    sens.push(("wheel x1", d.zoom_now(), n.exp()));
    check!(
        "MV-086",
        "Zoom sensitivity 2 / 0.5 / 1 (Settings draft set, OK clicked): wheel and + scale by it, pinch by its square root",
        set2 && set_half && reset && sens.iter().all(|s| near(s.1, s.2, 1e-3)),
        format!("OK applied {set2}/{set_half}/{reset}; {sens:?}")
    );

    // ---- MV-086 the real Zoom sensitivity slider: pointer on its rail changes the draft, OK applies it ----
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    d.click(Some("Button"), "⚙ Settings");
    d.settle(Duration::from_millis(300));
    let opened = d.app.dialog.open;
    // The sidebar entry (the main window's view switch is a RadioButton with the same name).
    let side: Vec<Node> = d
        .nodes
        .iter()
        .filter(|n| n.text() == "Treemap" && n.role != "RadioButton" && n.rect.is_some())
        .cloned()
        .collect();
    let side_ok = side.len() == 1;
    if side_ok {
        d.click_at(side[0].rect.unwrap().center(), Modifiers::NONE);
    }
    d.settle(Duration::from_millis(300));
    // The slider is the first Slider below the "Zoom sensitivity" label; scroll the page until it
    // is clear above the dialog's footer (OK, Cancel), which the page scrolls under.
    let footer = d
        .find_opt(Some("Button"), "OK")
        .and_then(|b| b.rect)
        .map(|r| r.top())
        .unwrap_or(0.0);
    let slider_of = |d: &Driver| -> Option<(Node, Node)> {
        let lab = d
            .nodes
            .iter()
            .find(|n| n.text() == "Zoom sensitivity" && n.rect.is_some())?;
        let ly = lab.rect.unwrap().top();
        let s = d
            .nodes
            .iter()
            .filter(|n| n.role == "Slider" && n.rect.is_some_and(|r| r.top() > ly))
            .min_by(|a, b| a.rect.unwrap().top().total_cmp(&b.rect.unwrap().top()))?;
        Some((lab.clone(), s.clone()))
    };
    let mut scrolls = 0;
    while let Some((lab, sl)) = slider_of(&d) {
        let r = sl.rect.unwrap();
        if (r.bottom() < footer - 40.0 && r.top() > 120.0) || scrolls >= 30 {
            break;
        }
        let at = Pos2::new(lab.rect.unwrap().center().x, footer - 120.0);
        d.wheel(at, if r.top() > 120.0 { -1.0 } else { 1.0 });
        d.settle(Duration::from_millis(150));
        scrolls += 1;
    }
    let found = slider_of(&d);
    d.dump(&out, "c04a-slider-open");
    let mut steps: Vec<(String, f32)> = Vec::new();
    let mut applied = (false, 0.0f32, 0.0f64, 0.0f64);
    if let Some((_, sl)) = &found {
        let r = sl.rect.unwrap();
        let y = r.center().y;
        d.press(PointerButton::Primary, Pos2::new(r.right() - 1.0, y));
        d.settle(Duration::from_millis(150));
        steps.push(("right end".into(), d.app.dialog.draft.zoom_sensitivity));
        d.press(PointerButton::Primary, Pos2::new(r.left() + 1.0, y));
        d.settle(Duration::from_millis(150));
        steps.push(("left end".into(), d.app.dialog.draft.zoom_sensitivity));
        // Drag the handle from the left end to 60 % along the slider.
        let to = Pos2::new(r.left() + 0.6 * r.width(), y);
        d.drag_with(
            PointerButton::Primary,
            Pos2::new(r.left() + 1.0, y),
            (to - Pos2::new(r.left() + 1.0, y)) / 8.0,
            8,
            true,
        );
        d.settle(Duration::from_millis(150));
        steps.push(("drag to 60%".into(), d.app.dialog.draft.zoom_sensitivity));
        let v = d.app.dialog.draft.zoom_sensitivity;
        let okb = d.find_opt(Some("Button"), "OK");
        if let Some(okb) = okb {
            d.click_at(okb.rect.unwrap().center(), Modifiers::NONE);
        }
        d.settle(Duration::from_millis(400));
        d.key(Key::Home, Modifiers::NONE);
        d.idle();
        d.wheel(p, 1.0);
        d.idle();
        applied = (
            !d.app.dialog.open && d.app.settings.zoom_sensitivity == v,
            v,
            d.zoom_now(),
            (v as f64 * n).exp(),
        );
    }
    d.dump(&out, "c04-slider");
    let mid = steps.get(2).map(|s| s.1).unwrap_or(0.0);
    check!(
        "MV-086",
        "the Zoom sensitivity slider itself: a press at its right end sets the draft to 3.00, at its left end to 0.25, a drag to 60% sets an in-between value; OK applies it and one wheel notch zooms by exp(value x 0.27)",
        opened
            && side_ok
            && found
                .as_ref()
                .is_some_and(|f| f.1.rect.unwrap().bottom() < footer)
            && found.is_some()
            && steps.len() == 3
            && steps[0].1 == 3.0
            && steps[1].1 == 0.25
            && mid > 1.5
            && mid < 2.2
            && applied.0
            && near(applied.2, applied.3, 1e-3),
        format!(
            "Settings button opened it {opened}; sidebar entry {side_ok}; footer top {footer}; slider {:?}; scrolls {scrolls}; draft {steps:?}; applied {} value {} zoom {:.6} want {:.6}",
            found.as_ref().map(|f| f.1.rect),
            applied.0,
            applied.1,
            applied.2,
            applied.3
        )
    );
    let reset1 = d.set_nav(true, 1.0);
    d.note("settings", &format!("reset to 1.0: {reset1}"));

    // ---- MV-087 drag pans with a hand cursor and never selects ----
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    d.pending.push(Event::PointerMoved(p));
    d.step();
    d.step();
    let cur_full = d.cursor;
    d.wheel(d.map_bounds().center(), 3.0);
    d.idle();
    d.pending.push(Event::PointerMoved(p));
    d.step();
    d.step();
    let cur_hover = d.cursor;
    let sel0 = d.app.selected.clone();
    let on_tile = {
        let tree = d.tree();
        let bb = d.map_bounds();
        d.app.map.hit(&tree, bb, p).map(|(rel, _)| rel)
    };
    let v0 = d.app.map.camera.view();
    let scale0 = d.app.map.camera.scale();
    let want_l = d.pan_expect(v0, -120.0, -80.0);
    let seen = d.drag_with(PointerButton::Primary, p, Vec2::new(-12.0, -8.0), 10, true);
    let after_release = (d.app.map.dragging, d.app.map.camera.is_moving(), d.cursor);
    d.idle();
    let v1 = d.app.map.camera.view();
    let moved = ((v1.x0 - v0.x0) * scale0, (v1.y0 - v0.y0) * scale0);
    check!(
        "MV-087",
        "left drag over an unselected tile: hand cursors (Grab hovering when zoomed in, Grabbing while dragging), pans by the drag, selects nothing",
        cur_full != egui::CursorIcon::Grab
            && cur_hover == egui::CursorIcon::Grab
            && on_tile.is_some()
            && seen
                .iter()
                .all(|s| s.0 && s.1 == egui::CursorIcon::Grabbing && !s.2)
            && (moved.0 - want_l.0).abs() < 0.01
            && (moved.1 - want_l.1).abs() < 0.01
            && want_l.0.abs() + want_l.1.abs() > 50.0
            && !after_release.0
            && !after_release.1
            && d.app.selected == sel0,
        format!(
            "cursor whole map {cur_full:?}, hovering zoomed {cur_hover:?}; drag started on tile {on_tile:?}; per move (dragging, cursor, carrying) {:?}; view moved {:.2},{:.2} pt for a -120,-80 drag (want {want_l:.2?}, clamped to the map); after release dragging/moving {:?}; selected {:?} -> {:?}",
            seen.iter()
                .map(|s| (s.0, format!("{:?}", s.1), s.2))
                .collect::<Vec<_>>(),
            moved.0,
            moved.1,
            after_release,
            sel0,
            d.app.selected
        )
    );
    // The same tile does take a plain click (so the drag really started on something selectable).
    d.settle(Duration::from_millis(700));
    let tp = d.map_bounds().center();
    let under = {
        let tree = d.tree();
        let bb = d.map_bounds();
        d.app.map.hit(&tree, bb, tp).map(|(rel, _)| rel)
    };
    d.click_at(tp, Modifiers::NONE);
    d.settle(Duration::from_millis(700));
    let sel1 = d.app.selected.clone();
    d.idle();
    // Middle drag starting on the now selected tile still pans (only a left drag carries files).
    let v0 = d.app.map.camera.view();
    let scale0 = d.app.map.camera.scale();
    let want_m = d.pan_expect(v0, 80.0, 48.0);
    let seen_m = d.drag_with(PointerButton::Middle, tp, Vec2::new(10.0, 6.0), 8, true);
    d.idle();
    let v1 = d.app.map.camera.view();
    let moved = ((v1.x0 - v0.x0) * scale0, (v1.y0 - v0.y0) * scale0);
    check!(
        "MV-087",
        "middle drag starting on the selected tile: Grabbing, pans, carries nothing, selection unchanged",
        under.is_some()
            && sel1.is_some()
            && seen_m
                .iter()
                .all(|s| s.0 && s.1 == egui::CursorIcon::Grabbing && !s.2)
            && (moved.0 - want_m.0).abs() < 0.01
            && (moved.1 - want_m.1).abs() < 0.01
            && want_m.0.abs() + want_m.1.abs() > 30.0
            && d.app.selected == sel1,
        format!(
            "click selected {:?}; per move {:?}; view moved {:.2},{:.2} pt for a 80,48 drag (want {want_m:.2?}, clamped to the map); selected now {:?}",
            sel1.as_deref().map(|s| d.names(s)),
            seen_m
                .iter()
                .map(|s| (s.0, format!("{:?}", s.1), s.2))
                .collect::<Vec<_>>(),
            moved.0,
            moved.1,
            d.app.selected.as_deref().map(|s| d.names(s))
        )
    );
    // Let go while still moving: the map coasts (Smooth zoom on), then stops.
    let v0 = d.app.map.camera.view();
    let _ = d.drag_with(
        PointerButton::Middle,
        d.map_bounds().center(),
        Vec2::new(-14.0, 0.0),
        6,
        false,
    );
    let v_rel = d.app.map.camera.view();
    let coasting = d.app.map.camera.is_moving();
    d.idle();
    let v_end = d.app.map.camera.view();
    check!(
        "MV-087",
        "released while moving with Smooth zoom on: the map coasts on, then stops",
        coasting && (v_end.x0 - v_rel.x0).abs() > 1e-9 && v_rel.x0 > v0.x0,
        format!(
            "moving after release {coasting}; x0 {:.4} -> release {:.4} -> rest {:.4}",
            v0.x0, v_rel.x0, v_end.x0
        )
    );

    // ---- Smooth zoom off: steps apply at once (MV-081, MV-084, MV-087) ----
    let off = d.set_nav(false, 1.0);
    d.key(Key::Home, Modifiers::NONE);
    let home_now = d.app.map.camera.is_full() && !d.app.map.camera.is_moving();
    d.idle();
    d.pending.push(Event::PointerMoved(p));
    d.step();
    let w0 = d.world_at(p);
    let mut instant = Vec::new();
    for _ in 0..3 {
        d.pending.push(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: Vec2::new(0.0, 1.0),
            phase: egui::TouchPhase::Move,
            modifiers: Modifiers::NONE,
        });
        d.step();
        instant.push((d.zoom_now(), d.app.map.camera.is_moving()));
    }
    let drift = d.drift_pts(p, w0);
    let steps_ok = instant
        .iter()
        .enumerate()
        .all(|(k, (z, m))| near(*z, ((k + 1) as f64 * n).exp(), 1e-9) && !m);
    check!(
        "MV-084",
        "Smooth zoom off (OK clicked): each wheel step applies in its own frame, anchored, and steps still add up",
        off && home_now && steps_ok && drift < STILL,
        format!(
            "Home instant {home_now}; per frame (zoom, moving) {instant:?}; drift {drift:.2e} pt"
        )
    );
    d.idle();
    let _ = d.drag_with(
        PointerButton::Middle,
        d.map_bounds().center(),
        Vec2::new(-14.0, 0.0),
        6,
        false,
    );
    let glide_off = d.app.map.camera.is_moving();
    check!(
        "MV-087",
        "Smooth zoom off: released while moving, the map stops at once (no coast)",
        !glide_off,
        format!("moving after release {glide_off}")
    );

    // ---- MV-100 with Smooth zoom off: the selection kept across a resize ----
    d.note("state", "select s3.txt");
    d.app.select(d.abs("sub/deep/s3.txt"));
    d.settle(Duration::from_millis(300));
    d.click(Some("Button"), ZOOM_SEL);
    d.idle();
    let f0 = d.frac(d.tile("sub/deep/s3.txt").unwrap());
    d.screen = Vec2::new(980.0, 700.0);
    d.settle(Duration::from_millis(600));
    d.idle();
    let t = d.tile("sub/deep/s3.txt");
    let f1 = t.map(|r| d.frac(r));
    check!(
        "MV-100",
        "Smooth zoom off: the selected s3.txt stays on screen about where it was across a resize",
        t.is_some_and(|r| inside(d.map_bounds(), r))
            && f1.is_some_and(|f| (f[0] - f0[0]).abs() < 0.12 && (f[1] - f0[1]).abs() < 0.12),
        format!("{f0:?} -> {f1:?}")
    );
    d.screen = SCREEN;
    d.settle(Duration::from_millis(600));
    let on = d.set_nav(true, 1.0);
    d.idle();

    // ---- MV-100 the wheel target, then the centre, kept across a resize (nothing selected) ----
    d.note("state", "clear the selection");
    d.app.selected = None;
    d.key(Key::Home, Modifiers::NONE);
    d.settle(Duration::from_millis(600));
    d.idle();
    // The smallest file off the map's centre and clear of its edges, so that zoomed 2.25x about
    // its own centre it is still small and all on screen (an item partly off screen is brought
    // all on screen by design, `focus::place` with `whole`; a big one can't keep its place when
    // the new layout gives it another shape).
    let cands: Vec<String> = (0..30)
        .map(|i| format!("f{i:02}.dat"))
        .chain((0..10).map(|i| format!("sub/deep/s{i}.txt")))
        .collect();
    let pick = cands
        .iter()
        .filter_map(|nm| d.tile(nm).map(|r| (nm.clone(), d.frac(r))))
        .filter(|(_, f)| {
            (f[0] - 0.5).abs() + f[2] * 2.25 / 2.0 < 0.45
                && (f[1] - 0.5).abs() + f[3] * 2.25 / 2.0 < 0.45
                && (f[0] - 0.5).abs() + (f[1] - 0.5).abs() > 0.15
        })
        .min_by(|a, b| (a.1[2] * a.1[3]).total_cmp(&(b.1[2] * b.1[3])))
        .unwrap_or_else(|| {
            let all: Vec<_> = (0..30)
                .map(|i| format!("f{i:02}.dat"))
                .filter_map(|nm| d.tile(&nm).map(|r| (nm, d.frac(r))))
                .collect();
            panic!("no f*.dat tile clear of the edges: {all:?}")
        });
    let wt = d.tile(&pick.0).unwrap().center();
    d.wheel(wt, 3.0);
    d.idle();
    let fz0 = d.frac(d.tile(&pick.0).unwrap());
    let az0 = d.tile(&pick.0).unwrap().area();
    // What a centre fallback would keep instead: the file under the map's centre.
    let at_centre = {
        let tree = d.tree();
        let bb = d.map_bounds();
        d.app.map.hit(&tree, bb, bb.center()).map(|(rel, _)| rel)
    };
    let pick_rel = d.abs(&pick.0);
    d.screen = Vec2::new(960.0, 680.0);
    d.settle(Duration::from_millis(600));
    d.idle();
    let tz = d.tile(&pick.0);
    let fz1 = tz.map(|r| d.frac(r));
    check!(
        "MV-100",
        "wheel target (an off-centre file, nothing selected or locked) kept on screen about where it was across a resize",
        on && d.app.selected.is_none()
            && at_centre.as_ref().is_some_and(|c| *c != pick_rel)
            && (fz0[0] - 0.5).abs() + (fz0[1] - 0.5).abs() > 0.15
            && tz.is_some_and(|r| inside(d.map_bounds(), r))
            && fz1.is_some_and(|f| (f[0] - fz0[0]).abs() < 0.12 && (f[1] - fz0[1]).abs() < 0.12)
            && tz.is_some_and(|r| ((r.area() / az0).sqrt() - 1.0).abs() < 0.15),
        format!(
            "{} {fz0:?} -> {fz1:?}; on-screen side {:.1} -> {:?} pt; under the centre instead {:?}",
            pick.0,
            az0.sqrt(),
            tz.map(|r| r.area().sqrt()),
            at_centre.as_deref().map(|c| d.names(c))
        )
    );
    d.screen = SCREEN;
    d.settle(Duration::from_millis(600));
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    // Centre: zoom so far into b.jpg that it is bigger than the view (no longer a fair wheel
    // target), so what's kept is the item in the middle of the view.
    let bj = d.tile("b.jpg").expect("b.jpg tile").center();
    d.wheel(bj, 12.0);
    d.idle();
    let bb = d.map_bounds();
    let r0 = d.tile("b.jpg").unwrap();
    let bigger = r0.width() > bb.width() && r0.height() > bb.height();
    let side0 = (r0.width() * r0.height()).sqrt();
    d.screen = Vec2::new(1000.0, 640.0);
    d.settle(Duration::from_millis(600));
    d.idle();
    let bb1 = d.map_bounds();
    let r1 = d.tile("b.jpg");
    let side1 = r1.map(|r| (r.width() * r.height()).sqrt());
    check!(
        "MV-100",
        "centre fallback: b.jpg (bigger than the view) under the map's centre stays there at about the same size across a resize",
        bigger
            && r1.is_some_and(|r| r.contains(bb1.center()))
            && side1.is_some_and(|s| (s / side0 - 1.0).abs() < 0.15),
        format!(
            "bigger than view {bigger}; size {side0:.0} -> {side1:?}; contains centre {:?}",
            r1.map(|r| r.contains(bb1.center()))
        )
    );
    d.screen = SCREEN;
    d.settle(Duration::from_millis(600));
    d.key(Key::Home, Modifiers::NONE);
    d.idle();

    // ---- MV-103 the lock's painted marks: outline, lock badge, chip text ----
    let tgt = "sub/deep/s3.txt";
    d.app.select(d.abs(tgt));
    d.settle(Duration::from_millis(300));
    d.focus_action("Lock Focus");
    d.settle(Duration::from_millis(300));
    d.click(Some("Button"), ZOOM_SEL);
    d.idle();
    let tr = d.tile(tgt).unwrap();
    let vis = tr.intersect(d.map_bounds());
    let outline = d.strokes.iter().any(|s| {
        (s.0.min - tr.min).length() < 0.6
            && (s.0.max - tr.max).length() < 0.6
            && s.2 == egui::Color32::from_white_alpha(170)
    });
    let badge_at = Pos2::new(vis.right() - 13.0, vis.top() + 13.0);
    let badge = d.circles.iter().any(|c| {
        (c.0 - badge_at).length() < 0.6
            && (c.1 - 9.5).abs() < 0.01
            && c.2 == egui::Color32::from_black_alpha(150)
    });
    let chip_text = d
        .painted
        .iter()
        .find(|t| t.text == "Focus locked: s3.txt   ×")
        .cloned();
    let chip = chip_text.is_some();
    // The lock glyph (kit::icons Icon::Lock on a 16-unit grid): a rounded body outline from (3, 7)
    // to (13, 14.5), a shackle arc of radius 3 round (8, 7) over the top, and a keyhole dot of
    // radius 0.9 at (8, 10.8). `icon` is the rectangle it was asked to fill.
    let glyph = |d: &Driver, icon: Rect, color: egui::Color32| -> [bool; 3] {
        let u = icon.width().min(icon.height()) / 16.0;
        let g = |x: f32, y: f32| Pos2::new(icon.min.x + x * u, icon.min.y + y * u);
        let body = d.strokes.iter().any(|s| {
            (s.0.min - g(3.0, 7.0)).length() < 0.05
                && (s.0.max - g(13.0, 14.5)).length() < 0.05
                && s.2 == color
        });
        let shackle = d.paths.iter().any(|q| {
            q.1 == 19
                && (q.0.min - g(5.0, 4.0)).length() < 0.05
                && (q.0.max - g(11.0, 7.0)).length() < 0.05
                && q.2 == color
        });
        let dot = d.circles.iter().any(|c| {
            (c.0 - g(8.0, 10.8)).length() < 0.05 && (c.1 - 0.9 * u).abs() < 0.01 && c.2 == color
        });
        [body, shackle, dot]
    };
    let badge_icon = Rect::from_min_size(
        Pos2::new(vis.right() - 22.0, vis.top() + 4.0),
        Vec2::splat(18.0),
    )
    .shrink(3.5);
    let badge_glyph = glyph(&d, badge_icon, egui::Color32::from_white_alpha(235));
    // The chip's text starts 23 pt in and 3 pt down; its lock is at 6, 3, 13 pt square.
    let chip_glyph = chip_text
        .as_ref()
        .map(|t| {
            let min = t.rect.min - Vec2::new(23.0, 3.0);
            glyph(
                &d,
                Rect::from_min_size(min + Vec2::new(6.0, 3.0), Vec2::splat(13.0)),
                egui::Color32::from_white_alpha(225),
            )
        })
        .unwrap_or([false; 3]);
    d.dump(&out, "c02-locked");
    check!(
        "MV-103",
        "locked tile: white outline on its edge, dark round badge in its top-right corner with the lock glyph (body, shackle, keyhole) inside it; chip reads 'Focus locked: s3.txt   ×' after its own lock glyph",
        outline && badge && chip && badge_glyph.iter().all(|x| *x) && chip_glyph.iter().all(|x| *x),
        format!(
            "tile {tr:?}; outline {outline}; badge {badge} (circles {:?}); badge glyph body/shackle/dot {badge_glyph:?}; chip text {chip}; chip glyph {chip_glyph:?}; paths {:?}",
            d.circles.iter().take(6).collect::<Vec<_>>(),
            d.paths
                .iter()
                .filter(|q| q.1 == 19)
                .take(6)
                .collect::<Vec<_>>()
        )
    );

    // ---- MV-104 Only matches filters the locked item out: the lock moves to the nearest folder ----
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    d.click(Some("Button"), "Filters");
    d.settle(Duration::from_millis(400));
    let img = d
        .find_opt(Some("CheckBox"), "Images")
        .or_else(|| d.find_opt(None, "Images"));
    if let Some(nd) = &img {
        d.click_at(nd.rect.unwrap().center(), Modifiers::NONE);
    }
    d.settle(Duration::from_millis(500));
    let only = d.find_opt(None, "Only matches");
    if let Some(nd) = &only {
        d.click_at(nd.rect.unwrap().center(), Modifiers::NONE);
    }
    d.wait_for("only matches built", Duration::from_secs(30), |d| {
        d.app.shown.is_some() && !d.app.filtering_busy()
    });
    d.settle(Duration::from_millis(600));
    d.dump(&out, "c03-only-images");
    let lock_names = d.app.focus_lock.clone().map(|l| d.names_of(&l));
    let chip_sub = d.painted.iter().any(|t| t.text == "Focus locked: sub   ×");
    check!(
        "MV-104",
        "Only matches (Images): locked s3.txt and sub/deep are filtered out, the lock moves to sub (nearest folder still shown) and the chip says so",
        img.is_some() && only.is_some() && lock_names.as_deref() == Some("sub") && chip_sub,
        format!(
            "Images {} Only matches {}; lock now {lock_names:?}; chip 'sub' {chip_sub}",
            img.is_some(),
            only.is_some()
        )
    );
    d.app.focus_lock = None;

    // ---- TS-010 control: after a click in the file manager, + no longer zooms the map ----
    d.key(Key::Home, Modifiers::NONE);
    d.idle();
    let fm = d.app.browser.rect.expect("file manager on screen");
    // A press anywhere in the file manager panel moves the keys there (browser.rs file_manager).
    let at = fm.left_bottom() + Vec2::new(24.0, -24.0);
    let first = Some(format!("{at:?}"));
    d.click_at(at, Modifiers::NONE);
    d.settle(Duration::from_millis(400));
    let fm_has = d.app.browser.focused;
    d.pending.push(Event::PointerMoved(d.map_bounds().center()));
    d.step();
    d.key(Key::Plus, Modifiers::NONE);
    d.idle();
    let z_fm = d.zoom_now();
    check!(
        "TS-010",
        "after a click in the file manager it has the keys: + over the map leaves the map as it was",
        first.is_some() && fm_has && z_fm == 1.0,
        format!("clicked at {first:?} in panel {fm:?}; file manager focused {fm_has}; zoom {z_fm}")
    );

    let v = serde_json::json!({"ok": ok, "checks": checks, "log": d.log});
    std::fs::write(
        out.join("result.json"),
        serde_json::to_string_pretty(&v).unwrap(),
    )
    .unwrap();
    let failed: Vec<&serde_json::Value> = checks.iter().filter(|c| c["ok"] == false).collect();
    eprintln!("{} checks, {} failed", checks.len(), failed.len());
    assert!(ok, "failed: {failed:#?}");
}

// ---------------------------------------------------------------------------------------------
// T-0003 sunburst (GS-053, MV-108..110, MV-113..119), on the real `App::ui`.
//
// The fixture (agent-collab research/T-0003/claude-turn36/run.sh) is built under <root>/sb from
// these sizes. Every file is whole 4096-byte blocks of random data, so on disk = logical. The
// expected angles, rings, omissions, centre texts and navigation targets below come from these
// numbers and the documentation (docs/src/views/sunburst.md), not from the app's own layout.

const SB_HUGE: u64 = 10_240_000; // sb/huge.bin
const SB_DEEP: u64 = 409_600; // sb/d1/d2/d3/d4/d5/d6/d7/deep.bin
const SB_F2: u64 = 204_800; // sb/d1/d2/f2.bin
const SB_A: u64 = 204_800; // sb/<SB_LONG>/a.bin
const SB_B: u64 = 102_400; // sb/<SB_LONG>/b.bin
const SB_KEEP: u64 = 8_192; // sb/keep.bin: 0.26 degrees, kept
const SB_TINY: u64 = 4_096; // sb/tiny.bin: 0.13 degrees, left out
const SB_LONG: &str = "a-rather-long-folder-name-for-the-centre-circle";

/// 1024-based size text as the docs describe it ("10.7 MB"), written here independently.
fn sb_human(b: u64) -> String {
    let units = ["B", "KB", "MB", "GB"];
    let mut v = b as f64;
    let mut u = 0;
    while v >= 1024.0 && u < units.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 { format!("{b} B") } else { format!("{v:.1} {}", units[u]) }
}

fn sb_kind(k: super::MapKind) -> &'static str {
    if k == super::MapKind::Treemap { "Treemap" } else { "Sunburst" }
}

/// The chart's geometry on screen: centre, hole radius, outer radius, ring width.
#[derive(Clone, Copy, Debug)]
struct SunGeom {
    rect: Rect,
    c: Pos2,
    hole: f32,
    radius: f32,
    ring_w: f32,
    /// Radius of the painted middle circle (hole - 1 expected).
    disc: f32,
}

impl SunGeom {
    /// Middle of ring `ring` (1 = innermost) at angle `a`, clockwise from 12 o'clock.
    fn at(&self, ring: u16, a: f32) -> Pos2 {
        let r = self.hole + (ring as f32 - 0.5) * self.ring_w;
        self.c + Vec2::new(a.sin(), -a.cos()) * r
    }
}

impl Driver {
    /// The sunburst's painter rectangle is the backdrop fill (grey 30 in the dark theme) with the
    /// middle circle (grey 55, or 80 when hovered and not at the top) at its centre. Outer radius
    /// and hole follow the layout's stated rule (min side / 2 - 10, hole 0.17 of it); the hover
    /// checks then test that rule against where the app says each item is.
    fn sun_geom(&self, rings: u16) -> Option<SunGeom> {
        let mid = [egui::Color32::from_gray(55), egui::Color32::from_gray(80)];
        self.fills
            .iter()
            .filter(|(_, c)| *c == egui::Color32::from_gray(30))
            .filter_map(|(r, _)| {
                let c = r.center();
                let disc = self
                    .circles
                    .iter()
                    .find(|(p, _, f)| (*p - c).length() < 0.01 && mid.contains(f))?;
                let radius = (r.width().min(r.height()) / 2.0 - 10.0).max(30.0);
                let hole = radius * 0.17;
                Some(SunGeom { rect: *r, c, hole, radius, ring_w: (radius - hole) / rings as f32, disc: disc.1 })
            })
            .max_by(|a, b| a.rect.area().total_cmp(&b.rect.area()))
    }

    fn sun_hover(&mut self, pos: Pos2) -> Option<String> {
        self.pending.push(Event::PointerMoved(pos));
        self.step();
        self.step();
        self.app.hover_status.clone()
    }

    /// Names of the segments the app laid out, per ring, in order.
    fn sun_rings(&self) -> Vec<Vec<String>> {
        let Some(sun) = self.app.sun.as_ref() else { return Vec::new() };
        let tree = self.app.shown_tree().unwrap();
        let zroot = tree.at(&sun.zoom).unwrap();
        let max = sun.segs.iter().map(|s| s.ring).max().unwrap_or(0) as usize;
        let mut v = vec![Vec::new(); max];
        for s in &sun.segs {
            v[s.ring as usize - 1].push(zroot.at(&s.path).unwrap().name.to_string());
        }
        v
    }

    /// Text painted with its centre within 3 pt of `at`.
    fn painted_near(&self, at: Pos2) -> Vec<Paint> {
        self.painted.iter().filter(|p| (p.rect.center() - at).length() < 3.0).cloned().collect()
    }

    fn view_switch(&mut self, name: &str) {
        let n = self.find(Some("RadioButton"), name);
        self.note("click", &format!("view switch {name}"));
        self.click_at(n.rect.unwrap().center(), Modifiers::NONE);
        self.settle(Duration::from_millis(300));
    }
}

/// T-0003 coverage: the sunburst view, driven by real pointer events on the real `App::ui`.
#[test]
#[ignore = "drives the real app; needs DIRMAP_REVIEW_HARNESS=<scratch folder> and the review sandbox"]
fn review_t3_sunburst() {
    use std::f32::consts::TAU;
    let Ok(root) = std::env::var("DIRMAP_REVIEW_HARNESS") else {
        return;
    };
    let root = PathBuf::from(root);
    assert!(
        root.to_string_lossy().contains("/collab-scratch/filescape/"),
        "refusing to run outside the scratch sandbox"
    );
    let sb = root.join("sb");
    let out = root.join("harness-out");
    std::fs::create_dir_all(&out).unwrap();
    let mut checks: Vec<serde_json::Value> = Vec::new();
    let mut ok = true;
    macro_rules! check {
        ($id:expr, $what:expr, $cond:expr, $seen:expr) => {{
            let c: bool = $cond;
            eprintln!("CHECK {} {} {}: {}", if c { "ok  " } else { "FAIL" }, $id, $what, $seen);
            checks.push(serde_json::json!({"row": $id, "check": $what, "ok": c, "seen": $seen}));
            ok &= c;
            c
        }};
    }
    // Expected layout at the top, from the fixture sizes alone.
    let d1 = SB_DEEP + SB_F2;
    let long = SB_A + SB_B;
    let total = SB_HUGE + d1 + long + SB_KEEP + SB_TINY;
    let ang = |b: u64| b as f32 / total as f32 * TAU;
    let (h0, h1) = (0.0, ang(SB_HUGE));
    let (d0, d1e) = (h1, h1 + ang(d1));
    let (l0, l1) = (d1e, d1e + ang(long));
    let (k0, k1) = (l1, l1 + ang(SB_KEEP));
    let tiny_mid = (k1 + TAU) / 2.0;
    let d_mid = (d0 + d1e) / 2.0;
    // Inside d1 at ring 3: d3 (the deep chain) first, then f2.bin.
    let d3_end = d0 + ang(SB_DEEP);
    let f2_mid = (d3_end + d1e) / 2.0;
    let d3_mid = (d0 + d3_end) / 2.0;
    let a_mid = l0 + ang(SB_A) / 2.0;
    // With d1 or d1/d2 as the centre, d3 (and d4 beneath it) takes the first 409600/614400 of
    // the turn, f2.bin the rest: the middle of d3's span.
    let in_d3 = TAU * (SB_DEEP as f32 / d1 as f32) / 2.0;
    let full = |rel: &str| {
        let p = if rel.is_empty() { sb.clone() } else { sb.join(rel) };
        format!("{}  ·  ", p.display())
    };
    let chain = |k: usize| (1..=k).map(|i| format!("d{i}")).collect::<Vec<_>>().join("/");

    let mut d = Driver::new(sb.clone());
    // A tall window, so the rings are wide enough for horizontal names (MV-114).
    d.screen = Vec2::new(1280.0, 1500.0);
    d.wait_for("backup notice", Duration::from_secs(20), |d| d.has_label("OK"));
    d.settle(Duration::from_millis(500));
    d.click(Some("Button"), "OK");
    d.wait_for("analysis finished", Duration::from_secs(60), |d| d.analysis_done());
    d.idle();
    let tree = d.tree();
    check!(
        "setup",
        "scan total equals the fixture's sizes; 1024-based units; treemap shown at the top",
        tree.size == total
            && crate::scan::human(1024) == "1.0 KB"
            && d.app.map_kind == super::MapKind::Treemap
            && d.app.zoom.is_empty()
            && d.app.settings.show_labels,
        format!("scan {} want {total}; kind {}", tree.size, sb_kind(d.app.map_kind))
    );

    // ---- GS-053 / MV-108: the View switch's Sunburst button shows the ring chart ----
    let none_before = d.sun_geom(6).is_none();
    d.view_switch("Sunburst");
    let g = d.sun_geom(6);
    let rings_painted = g.map_or(0, |g| {
        d.meshes.iter().filter(|(r, _)| g.rect.expand(1.0).contains_rect(*r)).map(|m| m.1).sum::<usize>()
    });
    check!(
        "GS-053",
        "clicking View: Sunburst (RadioButton) switches the map to the ring chart",
        none_before && d.app.map_kind == super::MapKind::Sunburst && g.is_some() && rings_painted > 0,
        format!("chart before {}; kind {}; geometry {g:?}; ring triangles painted {rings_painted}", !none_before, sb_kind(d.app.map_kind))
    );
    let g = g.expect("sunburst geometry");
    d.dump(&out, "s01-sunburst");

    // ---- MV-109: centre circle with the folder's name and total size ----
    let name_at = d.painted_near(g.c - Vec2::new(0.0, 8.0));
    let size_at = d.painted_near(g.c + Vec2::new(0.0, 9.0));
    check!(
        "MV-109",
        "top: middle circle (radius hole-1) shows 'sb' and the fixture total in 1024-based units",
        (g.disc - (g.hole - 1.0)).abs() < 0.01
            && name_at.iter().any(|p| p.text == "sb")
            && size_at.iter().any(|p| p.text == sb_human(total)),
        format!(
            "disc r {:.2} hole {:.2}; name {:?}; size {:?} want {}",
            g.disc,
            g.hole,
            name_at.iter().map(|p| &p.text).collect::<Vec<_>>(),
            size_at.iter().map(|p| &p.text).collect::<Vec<_>>(),
            sb_human(total)
        )
    );

    // ---- MV-110: one ring per level, six at most ----
    let rings = d.sun_rings();
    let mut hov = Vec::new();
    for k in 1..=6u16 {
        hov.push(d.sun_hover(g.at(k, d_mid)));
    }
    let beyond = d.sun_hover(g.c + Vec2::new(d_mid.sin(), -d_mid.cos()) * (g.radius + 4.0));
    let hov_ok = (1..=6).all(|k| hov[k - 1].as_deref().is_some_and(|s| s.starts_with(&full(&chain(k)))));
    check!(
        "MV-110",
        "pointer on rings 1..6 at d1's angle names d1, d1/d2 ... d1/../d6; d7 and deep.bin (levels 7, 8) are not drawn",
        rings.len() == 6
            && hov_ok
            && beyond.is_none()
            && !rings.iter().flatten().any(|n| n == "d7" || n == "deep.bin"),
        format!("rings {}: {rings:?}; hover {hov:?}; just outside {beyond:?}", rings.len())
    );

    // ---- MV-113: segments under about 0.2 degrees are left out ----
    let keep = d.sun_hover(g.at(1, (k0 + k1) / 2.0));
    let gap = d.sun_hover(g.at(1, tiny_mid));
    let huge = d.sun_hover(g.at(1, (h0 + h1) / 2.0));
    let long_h = d.sun_hover(g.at(1, (l0 + l1) / 2.0));
    check!(
        "MV-113",
        "ring 1 is huge.bin, d1, the long folder, keep.bin (0.26 deg); tiny.bin (0.13 deg) is left out and its place is an empty gap",
        rings.first().is_some_and(|r| *r == ["huge.bin", "d1", SB_LONG, "keep.bin"])
            && keep.as_deref().is_some_and(|s| s.starts_with(&full("keep.bin")))
            && gap.is_none()
            && huge.as_deref().is_some_and(|s| s.starts_with(&full("huge.bin")))
            && long_h.as_deref().is_some_and(|s| s.starts_with(&full(SB_LONG))),
        format!(
            "ring 1 {:?}; keep {:.3} deg {keep:?}; tiny {:.3} deg gap {gap:?}; huge {huge:?}",
            rings.first(),
            (k1 - k0).to_degrees(),
            ang(SB_TINY).to_degrees()
        )
    );

    // ---- MV-115 hover: the status bar shows the item's path and size ----
    let status_d2 = hov[1].clone().unwrap_or_default();
    d.sun_hover(g.at(2, d_mid));
    let shown = d.has_label(&status_d2);
    check!(
        "MV-115",
        "hover: the status bar (AccessKit label) shows the hovered item's full path and size",
        status_d2.starts_with(&full("d1/d2")) && status_d2.contains(&sb_human(d1)) && shown,
        format!("status {status_d2:?}; on screen {shown}")
    );

    // ---- MV-114: names on segments with room ----
    let hmid = (h0 + h1) / 2.0;
    let label_at = g.at(1, hmid);
    let on_map = |d: &Driver, t: &str| d.painted.iter().filter(|p| p.text == t && g.rect.contains(p.rect.center())).cloned().collect::<Vec<_>>();
    let huge_lab = on_map(&d, "huge.bin");
    let keep_lab = on_map(&d, "keep.bin");
    let placed = huge_lab.iter().any(|p| (p.rect.center() - label_at).length() < 3.0);
    // Display > File names on tiles, clicked, turns them off; clicked again, on.
    let display = d
        .nodes
        .iter()
        .find(|n| n.text().contains("Display") && n.rect.is_some_and(|r| r.bottom() <= g.rect.top()))
        .cloned();
    let mut off = usize::MAX;
    let mut back_on = 0;
    if let Some(n) = display {
        d.click_at(n.rect.unwrap().center(), Modifiers::NONE);
        d.settle(Duration::from_millis(300));
        if let Some(cb) = d.find_opt(Some("CheckBox"), "File names on tiles") {
            d.click_at(cb.rect.unwrap().center(), Modifiers::NONE);
            d.settle(Duration::from_millis(300));
            off = on_map(&d, "huge.bin").len();
            let cb = d.find_opt(Some("CheckBox"), "File names on tiles").unwrap();
            d.click_at(cb.rect.unwrap().center(), Modifiers::NONE);
            d.settle(Duration::from_millis(300));
        }
        d.key(Key::Escape, Modifiers::NONE);
        d.settle(Duration::from_millis(300));
        back_on = on_map(&d, "huge.bin").len();
    }
    check!(
        "MV-114",
        "File names on: huge.bin's name is written in the middle of its segment, keep.bin (no room) has none; off via Display hides it, on again shows it",
        placed && keep_lab.is_empty() && off == 0 && back_on >= 1 && d.app.settings.show_labels,
        format!(
            "huge.bin at {:?} want {label_at:?}; keep.bin labels {}; after off {off}; back on {back_on}",
            huge_lab.iter().map(|p| p.rect.center()).collect::<Vec<_>>(),
            keep_lab.len()
        )
    );

    // ---- MV-115 click selects (file manager shows it), double-click centres ----
    let g = d.sun_geom(6).unwrap();
    d.click_at(g.at(2, a_mid), Modifiers::NONE);
    d.settle(Duration::from_millis(400));
    let sel = d.app.selected.clone();
    let want_a = d.path_of(&format!("{SB_LONG}/a.bin"));
    let fm_here = d.names_of(&d.app.browser.folder);
    // "The file manager opens to show it": its folder, and a.bin written inside its panel.
    let fm_rect = d.app.browser.rect.expect("file manager on screen");
    let fm_sel = d.painted.iter().filter(|p| p.text == "a.bin" && fm_rect.contains(p.rect.center())).count();
    let selc = d.app.view().selection_color;
    let g = d.sun_geom(6).unwrap();
    let outlined = d.paths.iter().filter(|(r, _, c)| *c == selc && g.rect.contains_rect(*r)).count();
    check!(
        "MV-115",
        "click on a.bin's segment selects it; the file manager shows its folder with a.bin selected; the segment is outlined",
        sel.as_ref() == Some(&want_a) && fm_here == SB_LONG && fm_sel >= 1 && outlined >= 1 && d.app.zoom.is_empty(),
        format!("selected {sel:?} want {want_a:?}; file manager {fm_here:?} {fm_sel:?}; outlines {outlined}; centre {:?}", d.app.zoom)
    );
    d.settle(Duration::from_millis(600));
    // Selecting opens the side pane, so the map is narrower now: measure the chart again.
    let g = d.sun_geom(6).unwrap();
    d.double_click_at(g.at(2, a_mid));
    d.settle(Duration::from_millis(300));
    let z_long = d.app.zoom.clone();
    let g1 = d.sun_geom(1).unwrap();
    let name_at = d.painted_near(g1.c - Vec2::new(0.0, 8.0));
    let size_at = d.painted_near(g1.c + Vec2::new(0.0, 9.0));
    let trunc = name_at.iter().find(|p| p.text.ends_with('…')).cloned();
    let trunc_ok = trunc.as_ref().is_some_and(|p| {
        let stem = p.text.trim_end_matches('…');
        !stem.is_empty() && SB_LONG.starts_with(stem) && stem.len() < SB_LONG.len() && p.rect.width() <= g1.hole * 1.7 + 0.5
    });
    check!(
        "MV-115",
        "double-click on a file's segment (a.bin) makes its folder the centre",
        z_long == d.path_of(SB_LONG) && d.sun_rings() == vec![vec!["a.bin".to_string(), "b.bin".to_string()]],
        format!("centre {:?}; rings {:?}", d.names_of(&z_long), d.sun_rings())
    );
    check!(
        "MV-109",
        "a long folder name is shortened with … to fit inside the middle circle; its total below",
        trunc_ok && size_at.iter().any(|p| p.text == sb_human(long)),
        format!(
            "name {trunc:?} (fits {:.1}); size {:?} want {}",
            g1.hole * 1.7,
            size_at.iter().map(|p| &p.text).collect::<Vec<_>>(),
            sb_human(long)
        )
    );

    // ---- MV-117: right-click goes up; click in the middle goes up ----
    d.right_click_at(g1.at(1, 1.0));
    d.settle(Duration::from_millis(300));
    let z_after_right = d.app.zoom.clone();
    let g = d.sun_geom(6).unwrap();
    d.right_click_at(g.at(1, hmid));
    d.settle(Duration::from_millis(300));
    let z_right_top = d.app.zoom.clone();
    // Double-click a folder segment: d2 on ring 2.
    let g = d.sun_geom(6).unwrap();
    // egui counts a click within 0.6 s of the one before last as a triple click, which is not a
    // double click: wait first (the right-clicks above were just now).
    d.settle(Duration::from_millis(700));
    d.double_click_at(g.at(2, d_mid));
    d.settle(Duration::from_millis(400));
    let z_d2 = d.app.zoom.clone();
    let fm_d2 = d.names_of(&d.app.browser.folder);
    check!(
        "MV-115",
        "double-click on a folder's segment (d2, ring 2) makes it the centre; the file manager follows",
        z_d2 == d.path_of("d1/d2") && fm_d2 == "d1/d2",
        format!("centre {:?}; file manager {fm_d2:?}", d.names_of(&z_d2))
    );
    let g = d.sun_geom(6).unwrap();
    let mid_status = d.sun_hover(g.c);
    let lit = d.circles.iter().any(|(p, _, f)| (*p - g.c).length() < 0.01 && *f == egui::Color32::from_gray(80));
    d.click_at(g.c, Modifiers::NONE);
    d.settle(Duration::from_millis(300));
    let z_mid1 = d.app.zoom.clone();
    d.settle(Duration::from_millis(600));
    d.click_at(g.c, Modifiers::NONE);
    d.settle(Duration::from_millis(300));
    let z_mid2 = d.app.zoom.clone();
    d.settle(Duration::from_millis(600));
    d.click_at(g.c, Modifiers::NONE);
    d.settle(Duration::from_millis(300));
    let z_mid3 = d.app.zoom.clone();
    let top_status = d.sun_hover(g.c);
    let top_lit = d.circles.iter().any(|(p, _, f)| (*p - g.c).length() < 0.01 && *f == egui::Color32::from_gray(80));
    check!(
        "MV-117",
        "right-click goes up a level (none at the top); clicking the middle goes up a level each time (none at the top), with its hint and highlight",
        z_after_right.is_empty()
            && z_right_top.is_empty()
            && mid_status.as_deref() == Some(&*format!("{}  ·  click to go up a level", sb.join("d1/d2").display()))
            && lit
            && z_mid1 == d.path_of("d1")
            && z_mid2.is_empty()
            && z_mid3.is_empty()
            && !top_lit
            && top_status.as_deref().is_some_and(|s| s.ends_with("click to go up a level")),
        format!(
            "right-click from the long folder -> {z_after_right:?}, at the top -> {z_right_top:?}; middle hint {mid_status:?} lit {lit}; middle clicks -> {:?}, {:?}, {:?}; top lit {top_lit}",
            d.names_of(&z_mid1), z_mid2, z_mid3
        )
    );

    // ---- MV-116: wheel forward into the top-level folder under the pointer, back up a level ----
    let g = d.sun_geom(6).unwrap();
    d.wheel(g.at(4, d_mid), 1.0);
    d.settle(Duration::from_millis(200));
    let w1 = d.app.zoom.clone();
    // Now d1 is the centre: d4 is on ring 3, under d2 (the top-level folder of this view).
    let g = d.sun_geom(6).unwrap();
    d.wheel(g.at(3, in_d3), 1.0);
    d.settle(Duration::from_millis(200));
    let w2 = d.app.zoom.clone();
    let g = d.sun_geom(6).unwrap();
    d.wheel(g.at(1, 1.0), -1.0);
    d.settle(Duration::from_millis(200));
    let w3 = d.app.zoom.clone();
    d.wheel(g.at(1, 1.0), -1.0);
    d.settle(Duration::from_millis(200));
    let w4 = d.app.zoom.clone();
    d.wheel(g.at(1, 1.0), -1.0);
    d.settle(Duration::from_millis(200));
    let w5 = d.app.zoom.clone();
    let g = d.sun_geom(6).unwrap();
    d.wheel(g.at(1, hmid), 1.0);
    d.settle(Duration::from_millis(200));
    let w6 = d.app.zoom.clone();
    check!(
        "MV-116",
        "wheel forward over d4 (ring 4) enters d1, the top-level folder under the pointer, not d4; again enters d2; wheel back goes up one level each notch, none at the top; forward over a file (huge.bin) does nothing",
        w1 == d.path_of("d1")
            && w2 == d.path_of("d1/d2")
            && w3 == d.path_of("d1")
            && w4.is_empty()
            && w5.is_empty()
            && w6.is_empty(),
        format!(
            "{:?} -> {:?} -> back {:?} -> {:?} -> {:?}; over huge.bin {:?}",
            d.names_of(&w1),
            d.names_of(&w2),
            d.names_of(&w3),
            w4,
            w5,
            w6
        )
    );

    // ---- MV-118: Zoom to selection / Up / Whole map in the sunburst; Back/Forward treemap only ----
    let g = d.sun_geom(6).unwrap();
    d.click_at(g.at(3, f2_mid), Modifiers::NONE);
    d.settle(Duration::from_millis(400));
    let sel_f2 = d.app.selected.clone();
    d.settle(Duration::from_millis(300));
    d.click(Some("Button"), ZOOM_SEL);
    d.settle(Duration::from_millis(300));
    let zs1 = d.app.zoom.clone();
    // Centre d1/d2: ring 1 is d3 then f2.bin, ring 2 d4.
    let g = d.sun_geom(6).unwrap();
    d.click_at(g.at(2, in_d3), Modifiers::NONE);
    d.settle(Duration::from_millis(400));
    let sel_d4 = d.app.selected.clone();
    d.settle(Duration::from_millis(300));
    d.click(Some("Button"), ZOOM_SEL);
    d.settle(Duration::from_millis(300));
    let zs2 = d.app.zoom.clone();
    d.click(Some("Button"), UP);
    d.settle(Duration::from_millis(300));
    let zu = d.app.zoom.clone();
    d.click(Some("Button"), WHOLE);
    d.settle(Duration::from_millis(300));
    let zw = d.app.zoom.clone();
    check!(
        "MV-118",
        "sunburst: Zoom to selection centres a selected file's folder (f2.bin -> d1/d2) and a selected folder (d4); Up goes up one level; Whole map returns to the top",
        sel_f2 == Some(d.path_of("d1/d2/f2.bin"))
            && zs1 == d.path_of("d1/d2")
            && sel_d4 == Some(d.path_of("d1/d2/d3/d4"))
            && zs2 == d.path_of("d1/d2/d3/d4")
            && zu == d.path_of("d1/d2/d3")
            && zw.is_empty(),
        format!(
            "selected {:?}; zoom to sel -> {:?}; selected {:?}; zoom to sel -> {:?}; Up -> {:?}; Whole map -> {zw:?}",
            sel_f2.as_deref().map(|p| d.names_of(p)),
            d.names_of(&zs1),
            sel_d4.as_deref().map(|p| d.names_of(p)),
            d.names_of(&zs2),
            d.names_of(&zu)
        )
    );

    // ---- MV-119 / GS-053: the treemap and the sunburst share the folder shown ----
    d.settle(Duration::from_millis(700));
    let g = d.sun_geom(6).unwrap();
    d.double_click_at(g.at(2, d_mid));
    d.settle(Duration::from_millis(400));
    let sun_at = d.app.zoom.clone();
    d.view_switch("Treemap");
    d.idle();
    let tm_kind = d.app.map_kind;
    let tm_place = d.place();
    let tm_full = d.app.map.camera.is_full();
    let tm_root = d.app.map.root().map(|r| r.to_vec());
    let no_chart = d.sun_geom(6).is_none();
    // Move on the treemap: its Up button.
    d.click(Some("Button"), UP);
    d.idle();
    let tm_up = d.app.zoom.clone();
    let back_tm = d.find(Some("Button"), BACK);
    let can_back = d.app.map.can_go_back();
    d.view_switch("Sunburst");
    let g = d.sun_geom(6).unwrap();
    let sun_name = d.painted_near(g.c - Vec2::new(0.0, 8.0));
    let back_sun = d.find(Some("Button"), BACK);
    let fwd_sun = d.find(Some("Button"), FORWARD);
    let still_back = d.app.map.can_go_back();
    let focus_menu = d
        .nodes
        .iter()
        .filter(|n| n.role == "Button" && n.text() == "⏷")
        .filter_map(|n| n.rect)
        .any(|r| {
            let z = d.find(Some("Button"), ZOOM_SEL).rect.unwrap();
            (r.left() - z.right()).abs() < 4.0 && (r.center().y - z.center().y).abs() < 6.0
        });
    d.click_at(back_sun.rect.unwrap().center(), Modifiers::NONE);
    d.settle(Duration::from_millis(400));
    let after_back = d.app.zoom.clone();
    let fm = d.names_of(&d.app.browser.folder);
    check!(
        "MV-119",
        "the folder centred in the sunburst (d1/d2) is the folder on the treemap after switching; the treemap's Up (to d1) is the sunburst's centre after switching back; the file manager follows",
        sun_at == d.path_of("d1/d2")
            && tm_kind == super::MapKind::Treemap
            && no_chart
            && tm_place.zoom == sun_at
            && tm_root.as_ref() == Some(&sun_at)
            && tm_full
            && tm_up == d.path_of("d1")
            && sun_name.iter().any(|p| p.text == "d1")
            && fm == "d1",
        format!(
            "sunburst {:?}; treemap kind {} folder {:?} root {tm_root:?} whole folder {tm_full}; chart gone {no_chart}; treemap Up -> {:?}; sunburst centre {:?}; file manager {fm:?}",
            d.names_of(&sun_at),
            sb_kind(tm_kind),
            d.names_of(&tm_place.zoom),
            d.names_of(&tm_up),
            sun_name.iter().map(|p| &p.text).collect::<Vec<_>>()
        )
    );
    check!(
        "MV-118",
        "Back/Forward work on the treemap only: Back enabled on the treemap after a move; in the sunburst Back and Forward are disabled (history kept) and the focus ⏷ menu is absent; clicking Back there changes nothing",
        !back_tm.disabled && can_back && back_sun.disabled && fwd_sun.disabled && still_back && !focus_menu && after_back == d.path_of("d1"),
        format!(
            "treemap Back disabled {} (history {can_back}); sunburst Back disabled {} Forward disabled {} (history {still_back}); focus menu {focus_menu}; after Back click {:?}",
            back_tm.disabled,
            back_sun.disabled,
            fwd_sun.disabled,
            d.names_of(&after_back)
        )
    );
    d.dump(&out, "s02-end");

    let v = serde_json::json!({"ok": ok, "checks": checks, "log": d.log});
    std::fs::write(out.join("result.json"), serde_json::to_string_pretty(&v).unwrap()).unwrap();
    let failed: Vec<&serde_json::Value> = checks.iter().filter(|c| c["ok"] == false).collect();
    eprintln!("{} checks, {} failed", checks.len(), failed.len());
    assert!(ok, "failed: {failed:#?}");
}

/// T-0003 turn 36 reproduction (a defect signature, not a fixed-behaviour expectation): a
/// double-click on the map when nothing is selected. Its first click selects, which opens the
/// unpinned Preview pane (rails.rs rails_update); the map narrows before the second click, so the
/// second click lands on another place. Control: the same with the pane pinned shut.
#[test]
#[ignore = "drives the real app; needs DIRMAP_REVIEW_HARNESS=<scratch folder> and the review sandbox"]
fn review_t3_dblclick_repro() {
    use std::f32::consts::TAU;
    let Ok(root) = std::env::var("DIRMAP_REVIEW_HARNESS") else { return };
    let root = PathBuf::from(root);
    assert!(root.to_string_lossy().contains("/collab-scratch/filescape/"));
    let sb = root.join("sb");
    let out = root.join("harness-out");
    std::fs::create_dir_all(&out).unwrap();
    let d1 = SB_DEEP + SB_F2;
    let total = SB_HUGE + d1 + SB_A + SB_B + SB_KEEP + SB_TINY;
    let ang = |b: u64| b as f32 / total as f32 * TAU;
    let d_mid = ang(SB_HUGE) + ang(d1) / 2.0;
    let mut d = Driver::new(sb.clone());
    d.screen = Vec2::new(1280.0, 1500.0);
    d.wait_for("backup notice", Duration::from_secs(20), |d| d.has_label("OK"));
    d.settle(Duration::from_millis(500));
    d.click(Some("Button"), "OK");
    d.wait_for("analysis finished", Duration::from_secs(60), |d| d.analysis_done());
    d.idle();
    let mut cases = Vec::new();
    for (kind, pinned) in [("Sunburst", false), ("Treemap", false), ("Sunburst", true), ("Treemap", true)] {
        d.view_switch(kind);
        d.note("state", &format!("nothing selected; Preview pane closed, pinned {pinned}"));
        d.app.selected = None;
        d.app.files.prefs.map_preview_pin = pinned;
        d.app.files.prefs.map_preview = false;
        d.settle(Duration::from_millis(800));
        d.idle();
        // Sunburst: d2's segment (ring 2), wanted centre d1/d2. Treemap: the tile 90% across,
        // wanted the folder holding it.
        let (map0, pos, want) = if kind == "Sunburst" {
            let g = d.sun_geom(6).unwrap();
            (g.rect, g.at(2, d_mid), "d1/d2".to_string())
        } else {
            // A point near the map's right edge, where the pane will open: whatever is there.
            let b = d.map_bounds();
            let pos = b.min + Vec2::new(b.width() * 0.9, b.height() * 0.5);
            let tree = d.tree();
            let hit = d.app.map.hit(&tree, b, pos).map(|(rel, _)| rel).expect("a tile at 90% across");
            let mut folder = hit.clone();
            if !tree.at(&hit).is_some_and(|n| n.is_dir) {
                folder.pop();
            }
            (b, pos, d.names_of(&folder))
        };
        let under0 = d.sun_hover(pos);
        d.double_click_at(pos);
        let under1 = d.app.hover_status.clone();
        let map1 = if kind == "Sunburst" { d.sun_geom(6).map(|g| g.rect) } else { Some(d.map_bounds()) };
        d.settle(Duration::from_millis(500));
        d.idle();
        let got = d.names_of(&d.app.zoom);
        // Treemap: a double-click on a file directly in the folder shown frames it (zooms in).
        let framed = kind == "Treemap" && !d.app.map.camera.is_full();
        let tail = |s: Option<String>| s.map(|s| s.split("  ·  ").next().unwrap_or("").rsplit("/sb/").next().unwrap_or("").to_string());
        let v = serde_json::json!({"view": kind, "preview_pinned_shut": pinned, "map_before": format!("{map0:?}"), "map_after": format!("{map1:?}"),
            "pointer": format!("{pos:?}"), "under_pointer_before": tail(under0), "under_pointer_after": tail(under1),
            "selected": d.app.selected.as_deref().map(|p| d.names_of(p)), "preview_open": d.app.files.prefs.map_preview, "centre_or_folder_after": got, "treemap_framed": framed, "wanted": want});
        eprintln!("CASE {v}");
        cases.push(v);
        d.click(Some("Button"), WHOLE);
        d.idle();
    }
    // Defect signature: unpinned, the map narrows and the second click misses (sunburst: no new
    // centre; treemap: the pointer is over the pane now). Pinned shut: the sunburst centres d1/d2
    // and the treemap pointer is still on the same tile.
    let sig = cases[0]["centre_or_folder_after"] == "" && cases[0]["map_before"] != cases[0]["map_after"]
        && cases[1]["map_before"] != cases[1]["map_after"] && cases[1]["under_pointer_after"].is_null()
        && cases[2]["centre_or_folder_after"] == cases[2]["wanted"] && cases[3]["under_pointer_after"] == cases[3]["under_pointer_before"];
    let v = serde_json::json!({"signature_reproduced": sig, "cases": cases, "log": d.log});
    std::fs::write(out.join("result.json"), serde_json::to_string_pretty(&v).unwrap()).unwrap();
    assert!(sig, "signature not reproduced: {cases:#?}");
}

