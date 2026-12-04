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
