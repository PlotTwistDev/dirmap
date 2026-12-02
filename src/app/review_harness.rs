//! Test-only, in-process GUI driver for the agent review programme (agent-collab T-0002).
//!
//! Compiled only under `cfg(test)`; nothing here is in the app. It builds the real `App`,
//! runs its real `ui()` each frame on an `egui::Context` with AccessKit turned on, finds
//! widgets by their accessible label, and sends pointer and key events to them. No window,
//! no OS input events, so no Accessibility or post-event permission is needed.
//!
//! The test is `#[ignore]`d and does nothing unless `DIRMAP_REVIEW_HARNESS` names a scratch
//! folder. Run the compiled test binary only inside the review sandbox, with a scratch HOME.

use super::App;
use super::files::Workspace;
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
        }
    }

    fn step(&mut self) {
        // Wall-clock time, so waits measured in real time are also real to egui (double-click
        // and triple-click windows, animations).
        self.t = self.start.elapsed().as_secs_f64();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SCREEN)),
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

fn listing(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// The T-0002 input gate: dismiss the first-run notice, switch workspaces, open a subfolder
/// and come back, make a folder and rename it; check the screen (AccessKit tree) and the disk.
#[test]
#[ignore = "drives the real app; needs DIRMAP_REVIEW_HARNESS=<scratch folder> and the review sandbox"]
fn review_input_gate() {
    let Ok(root) = std::env::var("DIRMAP_REVIEW_HARNESS") else {
        return;
    };
    let root = PathBuf::from(root);
    assert!(
        root.to_string_lossy()
            .contains("/collab-scratch/filescape/"),
        "refusing to run outside the scratch sandbox"
    );
    let ops = root.join("operations");
    let out = root.join("harness-out");
    std::fs::create_dir_all(&out).unwrap();
    assert!(
        ops.join("sub").is_dir() && ops.join("source.txt").is_file(),
        "fixture missing"
    );
    let before = listing(&ops);

    let mut d = Driver::new(ops.clone());
    d.wait_for("backup notice", Duration::from_secs(20), |d| {
        d.has_label("OK") && d.has_label("Keep backups of your files")
    });
    d.settle(Duration::from_millis(500)); // the first frame of a modal is a non-interactive sizing pass
    d.dump(&out, "01-launch");
    d.click(Some("Button"), "OK");
    d.wait_for("notice gone", Duration::from_secs(5), |d| {
        !d.has_label("Keep backups of your files")
    });
    d.settle(Duration::from_millis(500));
    d.dump(&out, "02-after-ok");

    d.click(Some("Button"), "🗀 Files");
    d.wait_for("Files workspace", Duration::from_secs(10), |d| {
        d.app.files.prefs.workspace == Workspace::Files
            && d.here() == ops
            && d.row_names().len() == 3
    });
    d.settle(Duration::from_millis(300));
    d.dump(&out, "03-files");

    // Select the subfolder with a real click on its row, then open it with a double-click.
    d.click_row("sub");
    d.wait_for("sub selected", Duration::from_secs(5), |d| {
        d.selected() == ["sub"]
    });
    d.settle(Duration::from_millis(600)); // past egui's 0.3 s window, or this would be a triple click
    d.double_click_row("sub");
    d.wait_for("inside sub", Duration::from_secs(10), |d| {
        d.here() == ops.join("sub")
            && d.has_text(&ops.join("sub").to_string_lossy())
            && d.row_names() == ["inner.txt"]
    });
    d.dump(&out, "04-in-sub");

    // Back up with the keyboard (Backspace = up one level); the folder we left is selected.
    d.key(Key::Backspace, Modifiers::NONE);
    d.wait_for("back in operations", Duration::from_secs(10), |d| {
        d.here() == ops && d.has_text(&ops.to_string_lossy()) && d.row_names().len() == 3
    });
    d.dump(&out, "05-back-up");

    // New Folder (Cmd+Shift+N) makes "untitled folder" and opens the Rename box on it.
    let cmd_shift = Modifiers {
        shift: true,
        mac_cmd: true,
        command: true,
        ..Modifiers::NONE
    };
    d.key(Key::N, cmd_shift);
    d.wait_for("rename box", Duration::from_secs(10), |d| {
        d.has_text("Rename") && d.has_text("Cancel") && ops.join("untitled folder").is_dir()
    });
    d.settle(Duration::from_millis(300));
    d.dump(&out, "06-new-folder-rename-box");
    let mid = listing(&ops);
    d.type_text("harness made");
    d.click(Some("Button"), "Rename");
    d.wait_for("renamed on disk", Duration::from_secs(10), |d| {
        !d.has_text("Cancel")
            && ops.join("harness made").is_dir()
            && !ops.join("untitled folder").exists()
    });
    d.wait_for("renamed in list", Duration::from_secs(10), |d| {
        d.row_names().contains(&"harness made".to_string())
    });
    d.dump(&out, "07-renamed");

    // And back to Storage Analysis.
    d.click(Some("Button"), "⊞ Storage Analysis");
    d.wait_for("Storage Analysis", Duration::from_secs(10), |d| {
        d.app.files.prefs.workspace == Workspace::Analysis
    });
    d.settle(Duration::from_millis(500));
    d.dump(&out, "08-analysis");
    let after = listing(&ops);
    assert_eq!(after, ["destination", "harness made", "source.txt", "sub"]);
    assert_eq!(
        std::fs::read(ops.join("source.txt")).unwrap(),
        b"filescape T-0002 harness source\n"
    );
    assert_eq!(listing(&ops.join("sub")), ["inner.txt"]);

    let result = serde_json::json!({"log": d.log, "before": before, "after_new_folder": mid, "after": after});
    std::fs::write(
        out.join("result.json"),
        serde_json::to_string_pretty(&result).unwrap(),
    )
    .unwrap();
}
