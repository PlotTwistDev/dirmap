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
use super::{group, sizes_text, ColorMode};
use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};
use eframe::App as _;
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
        out.textures_delta.clear(); // no painter: textures are not uploaded anywhere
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
        sel_n == sel0_n && zoom_n == zoom0_n && sel_n.as_deref() == Some("sub/deep/d.mp4") && d.app.job.is_none(),
        format!("{sel_n:?}/{zoom_n:?} (indices {:?}/{:?}) vs {sel0_n:?}/{zoom0_n:?} (indices {sel0:?}/{zoom0:?})", d.app.selected, d.app.zoom),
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
        self.note("middle drag", &format!("{steps}x{by:?}@{:.0},{:.0}", from.x, from.y));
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
            && (scaled.1 .0 - b2.width() as f64).abs() < 0.5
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
