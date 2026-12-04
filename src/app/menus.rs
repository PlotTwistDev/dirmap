//! Right-click menus for the directory tree and the extension list, their keyboard shortcuts,
//! and the windows and background jobs behind them (confirmations, hashing, properties).

use crate::fsys::PathShow;
use super::*;
use crate::actions::{self, Terminal};
use std::path::Path;
use crate::transfer::{self, Choice, Clash, Step};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64};

/// Something to do with an item of the tree.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum TreeAction {
    Toggle,
    Open,
    CopyPath,
    Reveal,
    /// Storage Analysis: show the item in the Files workspace.
    RevealInFiles,
    Terminal(Terminal),
    Refresh,
    Properties,
    Hash,
    Exclude,
    Delete,
    Recycle,
    RemoveEmpty,
    Empty,
    MoveTo,
    // File manager only:
    Rename,
    CopyItems,
    CutItems,
    Paste,
    NewFolder,
    NewTab,
    /// Cloud files: remove the local copy, or keep them on this computer (`cloudops`).
    FreeUp,
    KeepHere,
    /// The "What Is This?" window for a system file or folder.
    Explain,
    /// Ask AI about the item, with what the scan knows about it.
    AskAi,
    /// An archive or compressed file: extract it beside itself, or somewhere picked.
    ExtractHere,
    ExtractTo,
}

/// Something to do with a row of the extension list.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum ExtAction {
    Find,
    Highlight,
    Exclude,
    Copy,
}

/// Which menu items make sense for an item, and which are off right now.
pub(super) struct ItemInfo {
    pub is_dir: bool,
    pub open: bool,
    /// The scanned folder itself: it can't be deleted or moved from here.
    pub is_root: bool,
    /// A whole drive: never emptied from here.
    pub is_drive: bool,
    /// Another file operation is still running.
    pub busy: bool,
    /// Right-clicked in the file manager: folders open there rather than expanding in the list,
    /// and the file manager's own commands are offered.
    pub in_browser: bool,
    /// How many items the menu acts on (several selected in the file manager).
    pub count: usize,
    /// Something has been copied or cut, ready to paste.
    pub can_paste: bool,
    /// Cloud files the system can free up or keep are in it (see `cloudops`).
    pub cloud: bool,
    /// A system file or folder Filescape can explain, or one inside such a folder.
    pub known: bool,
    /// An archive or compressed file that Extract Here and Extract To… apply to.
    pub extract: bool,
}

/// A file operation running in the background.
pub(super) struct OpJob {
    pub label: String,
    rx: mpsc::Receiver<OpDone>,
    /// Pause, stop and progress, for copies and moves.
    pub ctl: Option<Arc<transfer::Ctl>>,
}

/// A copy or move asked for while another was running.
pub(super) struct Queued {
    pub sources: Vec<PathBuf>,
    pub dest: PathBuf,
    pub copy: bool,
}

struct OpDone {
    error: Option<String>,
    note: Option<String>,
    /// Fresh state of each affected path, and what in it couldn't be read.
    updates: Updates,
    /// Items to select afterwards (copies whose names were only known once made).
    select: Vec<PathBuf>,
}

/// A destructive action waiting for "are you sure?".
pub(super) struct Confirm {
    pub action: TreeAction,
    /// What it applies to (several when more than one item was selected).
    pub paths: Vec<PathBuf>,
    pub is_dir: bool,
    pub size: u64,
    pub files: u64,
    /// The size is known (folders from the Files list have no size until they're analysed).
    pub sized: bool,
    /// Why this is being asked again: moving them to the bin failed.
    pub why: Option<String>,
}

/// The Rename box.
pub(super) struct RenameBox {
    pub path: PathBuf,
    pub text: String,
    /// Put the cursor in the box (and select the name) on the first frame.
    pub fresh: bool,
    pub error: Option<String>,
}

pub(super) struct HashJob {
    path: PathBuf,
    size: u64,
    read: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    rx: mpsc::Receiver<Result<String, String>>,
    result: Option<Result<String, String>>,
}

/// Every file of one type, largest first.
pub(super) struct TypeFiles {
    ext: String,
    total: u64,
    files: Vec<(Vec<u32>, u64)>,
}

#[derive(Default)]
pub(super) struct Ops {
    pub job: Option<OpJob>,
    pub confirm: Option<Confirm>,
    pub rename: Option<RenameBox>,
    /// Select this once the running operation has finished (a renamed item, a new folder…).
    pub then_select: Option<PathBuf>,
    /// …and open the Rename box on it (a new folder).
    pub then_rename: bool,
    hash: Option<HashJob>,
    /// Item shown in dirmap's own Properties window (where the system has none).
    pub props: Option<PathBuf>,
    type_files: Option<TypeFiles>,
    /// Last result, shown in the status bar: (text, is an error).
    pub notice: Option<(String, bool)>,
    /// The batch rename window, while it's open.
    pub batch: Option<super::batchren::BatchRename>,
    /// What can be undone, the latest last.
    pub undo: Vec<UndoEntry>,
    /// What was undone and can be redone, the latest last. Any new change clears it.
    pub redo: Vec<UndoEntry>,
    /// The running operation is an Undo or Redo: (what it records goes to `redo`, the label).
    pub undoing: Option<(bool, String)>,
    /// The steps of the running operation, as it records them.
    pub recording: Option<Arc<Mutex<Vec<Step>>>>,
    /// The latest change has just finished: the status bar offers Undo beside its note.
    pub undo_fresh: bool,
    /// A copy or move asking what to do about a name that's taken.
    pub clash: Option<ClashAsk>,
    /// Copies and moves waiting for the running one.
    pub queued: std::collections::VecDeque<Queued>,
    /// What a running move to the bin hasn't managed to move, for offering to delete it for
    /// good instead when it fails.
    pub trash_left: Option<Arc<Mutex<Vec<PathBuf>>>>,
}

/// Something that can be undone: what to call it, and the steps to play back.
pub(super) struct UndoEntry {
    pub label: String,
    pub steps: Vec<Step>,
    /// When the change finished: what it made and was changed after this stays on Undo.
    pub at: std::time::SystemTime,
}

/// The reply to a clash: the choice, and whether it goes for the rest of this kind too.
pub(super) type ClashReply = mpsc::Sender<(Choice, bool)>;

/// A running copy or move's questions about clashes.
pub(super) struct ClashAsk {
    pub rx: mpsc::Receiver<(Clash, ClashReply)>,
    pub current: Option<(Clash, ClashReply)>,
    pub all: bool,
    pub copy: bool,
}

/// How many changes Undo remembers.
pub(super) const UNDO_MAX: usize = 30;

impl Ops {
    /// A window of ours is up and owns the keyboard.
    pub(super) fn modal(&self) -> bool {
        self.confirm.is_some() || self.rename.is_some() || self.batch.is_some() || self.clash.as_ref().is_some_and(|c| c.current.is_some())
    }

    /// Start recording the steps of the operation about to run, for Undo.
    pub(super) fn record(&mut self) -> Arc<Mutex<Vec<Step>>> {
        let r = Arc::new(Mutex::new(Vec::new()));
        self.recording = Some(r.clone());
        r
    }

    /// The name of what Ctrl+Y would redo.
    pub(super) fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|u| u.label.as_str())
    }

    /// The name of what Ctrl+Z would undo.
    pub(super) fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|u| u.label.as_str())
    }
}

fn shortcut(ctx: &egui::Context, mods: egui::Modifiers, key: egui::Key) -> String {
    ctx.format_shortcut(&egui::KeyboardShortcut::new(mods, key))
}

/// A menu item with its shortcut on the right; true when clicked.
fn item(ui: &mut egui::Ui, enabled: bool, text: impl Into<egui::WidgetText>, keys: &str) -> bool {
    ui.add_enabled(enabled, egui::Button::new(super::style::mi(text)).shortcut_text(keys)).clicked()
}

impl App {
    /// The tree's right-click menu. Returns what was picked.
    pub(super) fn tree_menu(ui: &mut egui::Ui, info: &ItemInfo) -> Option<TreeAction> {
        use egui::{Key, Modifiers as M};
        let ctx = ui.ctx().clone();
        let k = |m, key| shortcut(&ctx, m, key);
        let mut pick = None;
        let mut set = |cond: bool, a| {
            if cond {
                pick = Some(a);
            }
        };
        ui.set_min_width(250.0);
        let can_change = !info.busy;
        if info.is_dir {
            let label = if info.in_browser { "Open Folder" } else if info.open { "Collapse" } else { "Expand" };
            let label = egui::RichText::new(label).strong();
            let keys = if info.in_browser { k(M::NONE, Key::Enter) } else { String::new() };
            set(item(ui, true, label, &keys), TreeAction::Toggle);
            ui.separator();
        }
        let open = if info.is_dir { egui::RichText::new("Open…") } else { egui::RichText::new("Open…").strong() };
        let open_keys = if info.in_browser && info.is_dir { String::new() } else { k(M::NONE, Key::Enter) };
        set(item(ui, true, open, &open_keys), TreeAction::Open);
        if info.in_browser {
            let many = if info.count > 1 { format!(" {} Items", info.count) } else { String::new() };
            set(item(ui, true, format!("Copy{many}"), &k(M::COMMAND, Key::C)), TreeAction::CopyItems);
            set(item(ui, can_change && !info.is_root, format!("Cut{many}"), &k(M::COMMAND, Key::X)), TreeAction::CutItems);
            if info.is_dir {
                set(item(ui, can_change && info.can_paste, "Paste Into Folder", ""), TreeAction::Paste);
                set(item(ui, true, "Open in New Tab", &k(M::COMMAND, Key::T)), TreeAction::NewTab);
            }
            set(item(ui, can_change && !info.is_root && info.count == 1, "Rename…", "F2"), TreeAction::Rename);
            set(item(ui, can_change, "New Folder", &k(M::COMMAND | M::SHIFT, Key::N)), TreeAction::NewFolder);
            ui.separator();
        }
        set(item(ui, true, "Copy Path", &k(M::COMMAND | M::SHIFT, Key::C)), TreeAction::CopyPath);
        let reveal = if cfg!(windows) { format!("Select in {}…", actions::FILE_MANAGER) } else { format!("Show in {}…", actions::FILE_MANAGER) };
        set(item(ui, true, reveal, &k(M::COMMAND, Key::E)), TreeAction::Reveal);
        if !info.in_browser {
            set(item(ui, true, "Reveal in Files", ""), TreeAction::RevealInFiles);
        }
        for (i, (label, t)) in actions::terminals().iter().enumerate() {
            let key = if i == 0 { Key::P } else { Key::S };
            set(item(ui, true, *label, &k(M::COMMAND, key)), TreeAction::Terminal(*t));
        }
        set(item(ui, can_change, "Refresh Selected", &k(M::NONE, Key::F5)), TreeAction::Refresh);
        set(item(ui, true, "Properties", &k(M::ALT, Key::Enter)), TreeAction::Properties);
        if info.extract && info.count <= 1 {
            ui.separator();
            set(item(ui, can_change, "Extract Here", ""), TreeAction::ExtractHere);
            set(item(ui, can_change, "Extract To…", ""), TreeAction::ExtractTo);
            ui.separator();
        }
        if info.known && info.count <= 1 {
            set(item(ui, true, "What Is This?", ""), TreeAction::Explain);
        }
        if info.count <= 1 {
            set(item(ui, true, "Ask AI About This…", ""), TreeAction::AskAi);
        }
        set(item(ui, !info.is_dir, "Compute Hash (SHA-256)", &k(M::COMMAND, Key::H)), TreeAction::Hash);
        set(item(ui, !info.is_root, "Add to Exclusion Filter", ""), TreeAction::Exclude);
        ui.separator();
        let deletable = can_change && !info.is_root;
        set(item(ui, deletable, "Delete Permanently…", &k(M::SHIFT, Key::Delete)), TreeAction::Delete);
        set(item(ui, deletable, format!("Delete (to {})…", actions::BIN), &k(M::NONE, Key::Delete)), TreeAction::Recycle);
        if info.is_dir {
            set(item(ui, can_change, "Remove Empty Folders", ""), TreeAction::RemoveEmpty);
            set(item(ui, can_change && !info.is_drive, "Empty Folder…", ""), TreeAction::Empty);
        }
        set(item(ui, deletable, "Move to…", &k(M::COMMAND, Key::M)), TreeAction::MoveTo);
        if info.cloud {
            ui.separator();
            set(item(ui, can_change, crate::cloudops::Action::FreeUp.label(), ""), TreeAction::FreeUp);
            set(item(ui, can_change, crate::cloudops::Action::Keep.label(), ""), TreeAction::KeepHere);
        }
        pick
    }

    /// The extension list's right-click menu.
    pub(super) fn ext_menu(ui: &mut egui::Ui, ext: &str, highlighted: bool) -> Option<ExtAction> {
        let mut pick = None;
        ui.set_min_width(220.0);
        let name = if ext.is_empty() { "files without an extension".to_string() } else { format!(".{ext} files") };
        if ui.add(egui::Button::new(crate::app::style::mi(egui::RichText::new(format!("Find All {name}")).strong()))).clicked() {
            pick = Some(ExtAction::Find);
        }
        if ui.add(egui::Button::new(crate::app::style::mi(if highlighted { "Clear Highlight" } else { "Highlight in Map" }))).clicked() {
            pick = Some(ExtAction::Highlight);
        }
        ui.separator();
        if ui.add_enabled(!ext.is_empty(), egui::Button::new(crate::app::style::mi("Copy Extension"))).clicked() {
            pick = Some(ExtAction::Copy);
        }
        let ex = ui
            .add_enabled(!ext.is_empty(), egui::Button::new(crate::app::style::mi("Add to Exclusion Filter")))
            .on_hover_text(format!("Skip *.{ext} files from the next scan on"));
        if ex.clicked() {
            pick = Some(ExtAction::Exclude);
        }
        pick
    }

    pub(super) fn item_info(&self, path: &[u32]) -> Option<ItemInfo> {
        // Paths from the tree panel and the maps are in the tree on screen (matches only, or all).
        let tree = self.shown_tree()?;
        let n = tree.at(path)?;
        Some(ItemInfo {
            is_dir: n.is_dir,
            open: self.expanded.contains(path),
            is_root: path.is_empty(),
            is_drive: path.is_empty() && self.scanned_path.parent().is_none(),
            busy: self.ops.job.is_some(),
            in_browser: false,
            count: 1,
            can_paste: false,
            cloud: super::cloud::manageable(n),
            known: crate::known::about(&self.full_path(path)).is_some(),
            extract: !n.is_dir && crate::fsys::archive::can_extract(&n.name),
        })
    }

    /// Tree shortcuts act on the selection, from anywhere except a text box.
    pub(super) fn tree_shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers as M};
        if self.tree.is_none() || self.job.is_some() || self.blocked() || ctx.text_edit_focused() {
            return;
        }
        let Some(sel) = self.selected.clone() else { return };
        let Some(info) = self.item_info(&sel) else { return };
        // In the file manager, Enter opens a folder there, like Explorer.
        if self.browser_has_keys() && info.is_dir && ctx.input_mut(|i| i.consume_key(M::NONE, Key::Enter)) {
            self.browse_into(sel);
            return;
        }
        let action = ctx.input_mut(|i| {
            // Ctrl+C, Ctrl+X and Ctrl+V reach egui as Copy, Cut and Paste events rather than key
            // presses (and Paste only when the clipboard holds text). With Shift, Ctrl+C copies
            // the path; on Windows Shift+Delete arrives as Cut.
            let copy = i.events.iter().any(|e| matches!(e, egui::Event::Copy)) || i.consume_key(M::CTRL, Key::Insert);
            let cut = i.events.iter().any(|e| matches!(e, egui::Event::Cut));
            if cut {
                return Some(if i.modifiers.shift && !i.modifiers.command { TreeAction::Delete } else { TreeAction::CutItems });
            }
            if copy && i.modifiers.shift {
                return Some(TreeAction::CopyPath);
            }
            let terms = actions::terminals();
            let mut keys = vec![
                (M::SHIFT, Key::Delete, TreeAction::Delete),
                (M::NONE, Key::Delete, TreeAction::Recycle),
                (M::ALT, Key::Enter, TreeAction::Properties),
                (M::NONE, Key::Enter, TreeAction::Open),
                (M::COMMAND, Key::E, TreeAction::Reveal),
                (M::NONE, Key::F5, TreeAction::Refresh),
                (M::COMMAND, Key::H, TreeAction::Hash),
                (M::COMMAND, Key::M, TreeAction::MoveTo),
                (M::COMMAND, Key::P, TreeAction::Terminal(terms[0].1)),
            ];
            if let Some(t) = terms.get(1) {
                keys.push((M::COMMAND, Key::S, TreeAction::Terminal(t.1)));
            }
            if copy {
                return Some(TreeAction::CopyItems);
            }
            if i.consume_key(M::NONE, Key::F2) {
                return Some(TreeAction::Rename);
            }
            keys.into_iter().find(|&(m, k, _)| i.consume_key(m, k)).map(|(_, _, a)| a)
        });
        let Some(a) = action else { return };
        // The same rules as the menu, which greys these out.
        let allowed = match a {
            TreeAction::Delete | TreeAction::Recycle | TreeAction::MoveTo | TreeAction::CutItems | TreeAction::Rename => !info.busy && !info.is_root,
            TreeAction::Refresh => !info.busy,
            TreeAction::Hash => !info.is_dir,
            _ => true,
        };
        if allowed {
            self.browser_action(a, sel);
        }
    }

    pub(super) fn tree_action(&mut self, a: TreeAction, path: Vec<u32>) {
        let Some(tree) = self.shown_tree() else { return };
        let Some(n) = tree.at(&path) else { return };
        let disk = self.full_path(&path);
        self.selected = Some(path.clone());
        let result = match a {
            TreeAction::Toggle => {
                if !self.expanded.remove(&path[..]) {
                    self.expanded.insert(path.into());
                }
                self.rows = None;
                Ok(())
            }
            TreeAction::Open => actions::open(&disk),
            TreeAction::CopyPath => {
                self.ctx_copy = Some(disk.shown());
                self.ops.notice = Some((format!("Copied {}", disk.display()), false));
                Ok(())
            }
            TreeAction::Reveal => actions::reveal(&disk),
            TreeAction::RevealInFiles => {
                self.reveal_in_files(&path);
                Ok(())
            }
            TreeAction::Terminal(t) => actions::terminal(&disk, t),
            TreeAction::Explain => {
                self.explain_path(disk.clone());
                Ok(())
            }
            TreeAction::AskAi => {
                self.ask_about_node(tree.clone(), path.clone(), disk.clone());
                Ok(())
            }
            TreeAction::ExtractHere => {
                self.extract_archives(vec![disk.clone()], None);
                Ok(())
            }
            TreeAction::ExtractTo => {
                self.files_action(super::files::FAction::ExtractTo, vec![disk.clone()]);
                Ok(())
            }
            TreeAction::Properties => {
                if !actions::shell_properties(&disk) {
                    self.ops.props = Some(disk);
                }
                Ok(())
            }
            TreeAction::Hash => {
                self.start_hash(disk, n.size);
                Ok(())
            }
            TreeAction::FreeUp | TreeAction::KeepHere => {
                self.cloud_manage(cloud_action(a), vec![(disk, n)]);
                Ok(())
            }
            TreeAction::Exclude => {
                let (list, entry) = if n.is_dir {
                    (&mut self.settings.exclude_folders, disk.shown())
                } else {
                    (&mut self.settings.exclude_files, n.name.to_string())
                };
                add_line(list, &entry);
                self.ops.notice = Some((format!("Added {entry} to the exclusion filter. Rescan to apply it."), false));
                Ok(())
            }
            TreeAction::Delete | TreeAction::Recycle | TreeAction::Empty => {
                self.ops.confirm = Some(Confirm { action: a, paths: vec![disk], is_dir: n.is_dir, size: n.size, files: n.files, sized: true, why: None });
                Ok(())
            }
            TreeAction::Refresh if path.is_empty() => {
                self.path_input = self.scanned_path.shown();
                self.start_scan();
                Ok(())
            }
            TreeAction::Refresh => {
                self.run_op(format!("Refreshing {}", n.name), move || (Ok(None), vec![disk]));
                Ok(())
            }
            TreeAction::RemoveEmpty => {
                self.run_op(format!("Removing empty folders in {}", n.name), move || {
                    let r = actions::remove_empty_folders(&disk).map(|c| match c {
                        0 => Some("No empty folders found.".to_string()),
                        1 => Some("Removed 1 empty folder.".to_string()),
                        c => Some(format!("Removed {} empty folders.", group(c))),
                    });
                    (r.map_err(|e| format!("Couldn't remove every empty folder: {e}")), vec![disk])
                });
                Ok(())
            }
            TreeAction::Rename | TreeAction::CopyItems | TreeAction::CutItems | TreeAction::Paste | TreeAction::NewFolder | TreeAction::NewTab => {
                self.items_action(a, vec![path]);
                Ok(())
            }
            TreeAction::MoveTo => {
                let start = disk.parent().map(Path::to_path_buf).unwrap_or_default();
                let d = super::dialogs::Dialog::new().set_title("Move to folder").set_directory(start);
                self.ask_path(d, super::dialogs::Pick::Folder, move |app, dest| app.transfer(vec![disk], dest, false));
                Ok(())
            }
        };
        if let Err(e) = result {
            self.ops.notice = Some((e, true));
        }
    }

    pub(super) fn ext_action(&mut self, a: ExtAction, ext: String) {
        match a {
            ExtAction::Highlight => {
                if !self.highlight_ext.is_picked(&ext) && !self.premium(crate::licence::Feature::Filters) {
                    return;
                }
                self.highlight_ext.only(&ext);
            }
            ExtAction::Copy => {
                self.ctx_copy = Some(format!(".{ext}"));
            }
            ExtAction::Exclude => {
                let glob = format!("*.{ext}");
                add_line(&mut self.settings.exclude_files, &glob);
                self.ops.notice = Some((format!("Added {glob} to the exclusion filter. Rescan to apply it."), false));
            }
            ExtAction::Find => {
                let Some(tree) = self.tree.clone() else { return };
                let mut files = Vec::new();
                fn walk(n: &Node, ext: &str, path: &mut Vec<u32>, out: &mut Vec<(Vec<u32>, u64)>) {
                    for (i, c) in n.children.iter().enumerate() {
                        path.push(i as u32);
                        if c.is_dir {
                            walk(c, ext, path, out);
                        } else if c.ext().eq_ignore_ascii_case(ext) {
                            out.push((path.clone(), c.size));
                        }
                        path.pop();
                    }
                }
                walk(&tree, &ext, &mut Vec::new(), &mut files);
                files.sort_by_key(|f| std::cmp::Reverse(f.1));
                let total = files.iter().map(|f| f.1).sum();
                self.ops.type_files = Some(TypeFiles { ext, total, files });
            }
        }
    }

    /// Move items to the bin now (asked about already, or dropped on the Trash), noting where
    /// each went so Undo can put it back. `name` is how the progress line calls them.
    pub(super) fn trash_paths(&mut self, name: String, paths: Vec<PathBuf>) {
        if self.ops.job.is_some() {
            return;
        }
        // A disk image that's open as a drive: the confirm window says to eject it first.
        if !self.images_in(&paths).is_empty() {
            let is_dir = paths.iter().any(|p| p.is_dir());
            self.ops.confirm = Some(Confirm { action: TreeAction::Recycle, paths, is_dir, size: 0, files: 0, sized: false, why: None });
            return;
        }
        let rec = self.ops.record();
        let left = Arc::new(Mutex::new(Vec::new()));
        self.ops.trash_left = Some(left.clone());
        self.run_op(format!("Moving {name} to the {}", actions::BIN), move || {
            let mut steps = Vec::new();
            let mut r = Ok(None);
            for (i, p) in paths.iter().enumerate() {
                match actions::trash_keep(p) {
                    Ok(receipt) => steps.push(Step::Trashed { original: p.clone(), receipt }),
                    Err(e) => {
                        r = Err(e);
                        *left.lock().unwrap() = paths[i..].iter().filter(|p| p.symlink_metadata().is_ok()).cloned().collect();
                        break;
                    }
                }
            }
            *rec.lock().unwrap() = steps;
            (r, paths)
        })
    }

    /// Mounted disk images whose file is one of `paths` or inside one of them. Deleting the
    /// file of an image that's open as a drive would pull the drive out from under it.
    pub(super) fn images_in(&self, paths: &[PathBuf]) -> Vec<&crate::drives::Drive> {
        self.drives.iter().filter(|d| d.info.image.as_ref().is_some_and(|img| paths.iter().any(|p| img.starts_with(p)))).collect()
    }

    /// Run a file operation on a background thread. `work` returns its outcome (an optional
    /// note on success) and the paths it touched, which are then re-read from disk.
    pub(super) fn run_op(&mut self, label: String, work: impl FnOnce() -> (Result<Option<String>, String>, Vec<PathBuf>) + Send + 'static) {
        self.run_op_select(label, move || {
            let (r, affected) = work();
            (r, affected, Vec::new())
        });
    }

    /// `run_op` for work that also names an item to select when it's done.
    pub(super) fn run_op_select(
        &mut self,
        label: String,
        work: impl FnOnce() -> (Result<Option<String>, String>, Vec<PathBuf>, Vec<PathBuf>) + Send + 'static,
    ) {
        if self.ops.job.is_some() {
            return;
        }
        let opts = self.options_for(self.scanned_with.as_ref().unwrap_or(&self.settings));
        // Only what's inside the analysis is read again for the tree; the Files lists re-read
        // their folders themselves.
        let root = self.tree.is_some().then(|| self.scanned_path.clone());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (r, affected, select) = work();
            let inside = |p: &PathBuf| root.as_ref().is_some_and(|r| p.starts_with(r));
            let mut updates = Updates::default();
            for p in affected.into_iter().filter(inside) {
                let r = reread(&p, &opts);
                updates.add(p, r);
            }
            let (error, note) = match r {
                Ok(note) => (None, note),
                Err(e) => (Some(e), None),
            };
            let _ = tx.send(OpDone { error, note, updates, select });
        });
        self.ops.notice = None;
        self.ops.undo_fresh = false;
        self.ops.job = Some(OpJob { label, rx, ctl: None });
    }

    fn start_hash(&mut self, path: PathBuf, size: u64) {
        if let Some(h) = &self.ops.hash {
            h.cancel.store(true, Ordering::Relaxed);
        }
        let (read, cancel) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
        let (tx, rx) = mpsc::channel();
        let (p, r, c) = (path.clone(), read.clone(), cancel.clone());
        std::thread::spawn(move || {
            let _ = tx.send(actions::sha256(&p, &r, &c).map_err(|e| e.to_string()));
        });
        self.ops.hash = Some(HashJob { path, size, read, cancel, rx, result: None });
    }

    /// Poll background work and show the menus' windows. Call once per frame.
    pub(super) fn ops_ui(&mut self, ctx: &egui::Context) {
        if let Some(text) = self.ctx_copy.take() {
            ctx.copy_text(text);
        }
        if let Some(job) = &self.ops.job {
            match job.rx.try_recv() {
                Ok(done) => {
                    self.ops.job = None;
                    self.ops.clash = None;
                    if let Some(rec) = self.ops.recording.take() {
                        let steps = std::mem::take(&mut *rec.lock().unwrap());
                        self.marks_follow(&steps);
                        let undoing = self.ops.undoing.take();
                        if let Some((to_redo, label)) = undoing {
                            // An Undo's steps can be redone, and a Redo's undone again.
                            if !steps.is_empty() {
                                let stack = if to_redo { &mut self.ops.redo } else { &mut self.ops.undo };
                                stack.push(UndoEntry { label, steps, at: std::time::SystemTime::now() });
                            }
                        } else if !steps.is_empty() {
                            self.ops.redo.clear();
                            self.ops.undo.push(UndoEntry { label: transfer::describe(&steps), steps, at: std::time::SystemTime::now() });
                            if self.ops.undo.len() > UNDO_MAX {
                                self.ops.undo.remove(0);
                            }
                            self.ops.undo_fresh = true;
                        }
                    }
                    self.apply_updates(done.updates);
                    // Deletes and copies change free space: show it in the drive list.
                    self.refresh_space();
                    // Moving to the bin failed: offer to delete what's left for good instead
                    // (not when the user cancelled, and never for something on a server).
                    let left = self.ops.trash_left.take().map(|l| std::mem::take(&mut *l.lock().unwrap())).unwrap_or_default();
                    if let Some(e) = &done.error
                        && !left.is_empty()
                        && !e.contains("cancelled")
                        && !left.iter().any(|p| crate::fsys::remote::is_remote(p))
                    {
                        let is_dir = left.iter().any(|p| p.is_dir());
                        self.ops.confirm = Some(Confirm { action: TreeAction::Delete, paths: left, is_dir, size: 0, files: 0, sized: false, why: Some(e.clone()) });
                    }
                    self.ops.notice = done.error.map(|e| (e, true)).or(done.note.map(|n| (n, false)));
                    // A renamed item, a new folder or pasted items get selected.
                    let mut then = done.select;
                    then.extend(self.ops.then_select.take());
                    let rename = std::mem::take(&mut self.ops.then_rename);
                    let in_files = self.files.prefs.workspace != files::Workspace::Analysis;
                    if let Some(p) = then.last().cloned()
                        && let Some(tp) = self.tree_path_of(&p)
                    {
                        self.select(tp);
                        if rename && !in_files {
                            self.start_rename(p);
                        }
                    }
                    self.files_after_op(&then, rename && in_files);
                    self.browser_pick_later(then);
                }
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.ops.job = None;
                    self.ops.clash = None;
                    self.ops.recording = None;
                }
            }
        }
        // The next copy or move in the queue.
        if self.ops.job.is_none()
            && let Some(q) = self.ops.queued.pop_front()
        {
            let notice = self.ops.notice.clone();
            self.transfer(q.sources, q.dest, q.copy);
            // Keep the last one's result on show until this one finishes.
            if self.ops.notice.is_none() {
                self.ops.notice = notice;
            }
        }
        self.clash_window(ctx);
        self.confirm_window(ctx);
        self.rename_window(ctx);
        self.batch_rename_window(ctx);
        self.hash_window(ctx);
        self.props_window(ctx);
        self.type_files_window(ctx);
    }

    /// The running copy or move in the status bar: how far it's got, Pause or Resume, Stop, and
    /// what's waiting. Laid out right to left.
    pub(super) fn transfer_strip(&mut self, ui: &mut egui::Ui) {
        let Some(job) = &self.ops.job else { return };
        let Some(ctl) = job.ctl.clone() else { return };
        let label = job.label.clone();
        let paused = ctl.paused.load(Ordering::Relaxed);
        let stopping = ctl.stop.load(Ordering::Relaxed);
        if !self.ops.queued.is_empty() {
            let n = self.ops.queued.len();
            ui.menu_button(format!("+{n} waiting"), |ui| {
                for (k, q) in self.ops.queued.iter().enumerate() {
                    let what = if q.sources.len() == 1 { q.sources[0].file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default() } else { format!("{} items", q.sources.len()) };
                    ui.label(format!("{}. {} {what} to {}", k + 1, if q.copy { "Copy" } else { "Move" }, q.dest.display()));
                }
                ui.separator();
                if ui.button("Cancel the Waiting Ones").clicked() {
                    self.ops.queued.clear();
                    ui.close();
                }
            })
            .response
            .on_hover_text("Copies and moves run one at a time, in the order you asked for them");
        }
        let stop_tip = if label.starts_with("Deleting") { "Stop deleting; what's already deleted can't be put back" } else { "Stop after the file being copied; what's done so far stays (Undo removes it)" };
        if ui.add_enabled(!stopping, egui::Button::new("Stop").small()).on_hover_text(stop_tip).clicked() {
            ctl.stop.store(true, Ordering::Relaxed);
            ctl.paused.store(false, Ordering::Relaxed);
        }
        if ui.add_enabled(!stopping, egui::Button::new(if paused { "Resume" } else { "Pause" }).small()).clicked() {
            ctl.paused.store(!paused, Ordering::Relaxed);
        }
        let (bt, bd) = (ctl.bytes_total.load(Ordering::Relaxed), ctl.bytes_done.load(Ordering::Relaxed));
        let (it, id) = (ctl.items_total.load(Ordering::Relaxed), ctl.items_done.load(Ordering::Relaxed));
        let frac = if bt > 0 { bd as f32 / bt as f32 } else if it > 0 { id as f32 / it as f32 } else { 0.0 };
        let text = if ctl.counting.load(Ordering::Relaxed) {
            "Counting…".to_string()
        } else if bt > 0 {
            format!("{} of {}", scan::human(bd.min(bt)), scan::human(bt))
        } else {
            format!("{} of {}", id.min(it), it)
        };
        let text = if stopping { "Stopping…".to_string() } else if paused { format!("Paused · {text}") } else { text };
        ui.add(egui::ProgressBar::new(frac.clamp(0.0, 1.0)).desired_width(170.0).text(egui::RichText::new(text).size(11.0)));
        let current = ctl.current.lock().map(|c| c.clone()).unwrap_or_default();
        let tip = if current.is_empty() { label.clone() } else { format!("{label}\nNow: {current}") };
        ui.label(egui::RichText::new(&label).size(12.0)).on_hover_text(tip);
        ui.ctx().request_repaint_after(Duration::from_millis(200));
    }

    /// Undo the last change (Ctrl+Z), in the background.
    pub(super) fn undo_last(&mut self) {
        self.undo_or_redo(false);
    }

    pub(super) fn redo_last(&mut self) {
        self.undo_or_redo(true);
    }

    fn undo_or_redo(&mut self, redo: bool) {
        if self.ops.job.is_some() {
            self.ops.notice = Some(("Another file operation is still running.".into(), true));
            return;
        }
        let stack = if redo { &mut self.ops.redo } else { &mut self.ops.undo };
        let Some(e) = stack.pop() else {
            self.ops.notice = Some((if redo { "There's nothing to redo." } else { "There's nothing to undo." }.into(), false));
            return;
        };
        let label = e.label;
        let steps = e.steps;
        let at = e.at;
        let keep = label.clone();
        let rec = self.ops.record();
        let verb = if redo { "Redo" } else { "Undo" };
        self.run_op(format!("{verb}ing {label}"), move || {
            let (errors, touched, inverse) = transfer::undo_since(&steps, Some(at));
            *rec.lock().unwrap() = inverse;
            let done = if redo { "Redid" } else { "Undid" };
            let r = if errors.is_empty() { Ok(Some(format!("{done} {label}."))) } else { Err(format!("{verb} {label}: {}", errors.join(" "))) };
            (r, touched)
        });
        self.ops.undoing = Some((!redo, keep));
    }

    /// Asks what to do when a copy or move finds a name taken. The copy waits meanwhile.
    pub(super) fn clash_window(&mut self, ctx: &egui::Context) {
        let Some(c) = &mut self.ops.clash else { return };
        if c.current.is_none() {
            match c.rx.try_recv() {
                Ok(x) => c.current = Some(x),
                Err(_) => return,
            }
        }
        let Some((clash, _)) = &c.current else { return };
        let name = clash.dest.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let folder = clash.dest.parent().map(|p| p.shown()).unwrap_or_default();
        let both_dirs = clash.src_dir && clash.dest_dir;
        let what = |d: bool| if d { "folder" } else { "file" };
        let mut pick = None;
        egui::Modal::new(egui::Id::new("clash")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.heading(if both_dirs { "This folder is already there" } else { "Replace or skip?" });
            ui.add_space(6.0);
            ui.label(format!("{folder} already has a {} called {name}.", what(clash.dest_dir)));
            if let Some(from) = clash.src.parent() {
                ui.weak(format!("{} from {}", if c.copy { "Copying" } else { "Moving" }, from.display()));
            }
            ui.add_space(6.0);
            let when = |t: Option<std::time::SystemTime>| {
                t.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| fmt_time(d.as_secs() as i64)).unwrap_or_default()
            };
            egui::Grid::new("clash-grid").num_columns(3).spacing([14.0, 4.0]).show(ui, |ui| {
                let newer = |a: Option<std::time::SystemTime>, b: Option<std::time::SystemTime>| matches!((a, b), (Some(a), Some(b)) if a > b);
                ui.weak(if c.copy { "Copying" } else { "Moving" });
                ui.label(if clash.src_dir { "Folder".to_string() } else { scan::human(clash.src_size) });
                ui.label(format!("{}{}", when(clash.src_modified), if newer(clash.src_modified, clash.dest_modified) { "  (newer)" } else { "" }));
                ui.end_row();
                ui.weak("Already there");
                ui.label(if clash.dest_dir { "Folder".to_string() } else { scan::human(clash.dest_size) });
                ui.label(format!("{}{}", when(clash.dest_modified), if newer(clash.dest_modified, clash.src_modified) { "  (newer)" } else { "" }));
                ui.end_row();
            });
            ui.add_space(8.0);
            let bin = actions::BIN;
            ui.horizontal_wrapped(|ui| {
                if both_dirs && ui.button("Merge").on_hover_text("Put the contents together, asking about any files with the same name").clicked() {
                    pick = Some(Choice::Merge);
                }
                if ui.button("Replace").on_hover_text(format!("The {} that's there goes to the {bin}, and this one takes its place", what(clash.dest_dir))).clicked() {
                    pick = Some(Choice::Replace);
                }
                if ui.button("Keep Both").on_hover_text("This one gets a new name, like \"photo 2.jpg\"").clicked() {
                    pick = Some(Choice::KeepBoth);
                }
                if ui.button("Skip").on_hover_text("Leave this one where it is").clicked() {
                    pick = Some(Choice::Skip);
                }
                if ui.button("Stop").on_hover_text(format!("{} nothing more; what's done so far stays (Undo puts it back)", if c.copy { "Copy" } else { "Move" })).clicked()
                    || ui.input(|i| i.key_pressed(egui::Key::Escape))
                {
                    pick = Some(Choice::Stop);
                }
            });
            ui.add_space(4.0);
            ui.checkbox(&mut c.all, format!("Do the same for other {}s that clash", if both_dirs { "folder" } else { "file" }));
        });
        if let Some(choice) = pick {
            ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
            });
            let (_, reply) = c.current.take().unwrap();
            let _ = reply.send((choice, c.all && choice != Choice::Stop));
            c.all = false;
        }
    }

    fn confirm_window(&mut self, ctx: &egui::Context) {
        const TRASH_VERB: &str = if cfg!(windows) { "Move to Recycle Bin" } else { "Move to Trash" };
        let Some(c) = &self.ops.confirm else { return };
        let many = c.paths.len() > 1;
        let what = if many { format!("{} items", c.paths.len()) } else if c.is_dir { "folder".to_string() } else { "file".to_string() };
        let (title, verb, warn) = match c.action {
            TreeAction::Delete => ("Delete permanently", "Delete", format!("This {what} will be deleted for good. It won't go to the {}, and Undo can't bring it back.", actions::BIN)),
            TreeAction::Recycle => (TRASH_VERB, TRASH_VERB, format!("This {what} will be moved to the {}. Undo puts it back.", actions::BIN)),
            _ => ("Empty folder", "Empty Folder", format!("Everything inside this folder will be deleted for good. It won't go to the {}.", actions::BIN)),
        };
        let warn = if many { warn.replacen("This ", "These ", 1) } else { warn };
        // Open as a drive: say so, and offer Eject in place of Delete.
        let open: Vec<(PathBuf, String)> = self.images_in(&c.paths).into_iter().map(|d| (d.root.clone(), crate::eject::name_of(d))).collect();
        let why = c.why.clone();
        let amount = if !c.sized {
            String::new()
        } else if c.is_dir || many {
            format!("{} in {}", scan::human(c.size), files_text(c.files))
        } else {
            scan::human(c.size)
        };
        let mut go = false;
        let mut cancel = false;
        let mut eject = None;
        // "Don't ask again" turned off: straight to the bin, unless there's something to say
        // (moving failed, or a disk image is open as a drive).
        let trash = c.action == TreeAction::Recycle && why.is_none() && open.is_empty();
        if trash && !self.settings.confirm_trash {
            go = true;
        }
        let dont_ask_id = egui::Id::new("confirm-delete-dont-ask");
        let mut dont_ask = ctx.data(|d| d.get_temp::<bool>(dont_ask_id)).unwrap_or(false);
        if !go {
        egui::Modal::new(egui::Id::new("confirm-delete")).show(ctx, |ui| {
            ui.set_max_width(460.0);
            ui.heading(title);
            ui.add_space(6.0);
            for p in c.paths.iter().take(8) {
                ui.label(egui::RichText::new(p.shown()).strong());
            }
            if c.paths.len() > 8 {
                ui.label(format!("and {} more", c.paths.len() - 8));
            }
            if !amount.is_empty() {
                ui.label(&amount);
            }
            ui.add_space(6.0);
            if let Some(why) = &why {
                ui.colored_label(ui.visuals().error_fg_color, why);
                ui.add_space(4.0);
                ui.label(format!("You can delete it permanently instead. It won't go to the {}, so it can't be put back.", actions::BIN));
                ui.add_space(6.0);
            }
            if !open.is_empty() {
                let names: Vec<&str> = open.iter().map(|o| o.1.as_str()).collect();
                let (it, is) = if open.len() == 1 { ("it", "is") } else { ("them", "are") };
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    format!("This disk image {is} open as {}. Eject {it} before deleting, or the drive will be cut off while in use.", names.join(", ")),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    for (root, name) in &open {
                        if ui.button(format!("⏏ Eject {name}")).clicked() {
                            eject = Some(root.clone());
                        }
                    }
                    cancel = ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape));
                });
                return;
            }
            ui.colored_label(if c.action == TreeAction::Recycle { ui.visuals().text_color() } else { ui.visuals().warn_fg_color }, warn);
            ui.add_space(10.0);
            if trash {
                ui.checkbox(&mut dont_ask, "Don't ask again")
                    .on_hover_text(format!("Move items to the {} straight away from now on. Turn asking back on in Settings › Files › Deleting.", actions::BIN));
                ui.add_space(6.0);
            }
            ui.horizontal(|ui| {
                go = ui.button(if why.is_some() { "Delete Permanently" } else { verb }).clicked();
                cancel = ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape));
            });
        });
        }
        if go && trash && dont_ask {
            self.settings.confirm_trash = false;
        }
        if go || cancel {
            dont_ask = false;
        }
        ctx.data_mut(|d| d.insert_temp(dont_ask_id, dont_ask));
        if let Some(root) = eject {
            self.ops.confirm = None;
            self.ask_eject(&root);
            return;
        }
        if cancel || go {
            ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
            });
        }
        if cancel {
            self.ops.confirm = None;
        } else if go {
            let c = self.ops.confirm.take().unwrap();
            let name = match &c.paths[..] {
                [one] => one.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                many => format!("{} items", many.len()),
            };
            let paths = c.paths;
            match c.action {
                TreeAction::Delete => {
                    // Counted first, then a progress bar with Stop: thousands of files on a
                    // slow drive (exFAT, USB, a network share) can take minutes.
                    let ctl = Arc::new(transfer::Ctl::default());
                    let c = ctl.clone();
                    ctl.counting.store(true, Ordering::Relaxed);
                    self.run_op(format!("Deleting {name}"), move || {
                        let total = paths.iter().map(|p| actions::count_items(p, &c)).sum();
                        c.items_total.store(total, Ordering::Relaxed);
                        c.counting.store(false, Ordering::Relaxed);
                        let r = paths.iter().try_for_each(|p| actions::delete_with(p, Some(&c))).map(|_| None).map_err(|e| {
                            if e.kind() == std::io::ErrorKind::Interrupted {
                                let n = c.items_done.load(Ordering::Relaxed);
                                format!("Stopped after deleting {n} item{}. The rest is still there.", if n == 1 { "" } else { "s" })
                            } else {
                                format!("Couldn't delete everything: {e}")
                            }
                        });
                        (r, paths)
                    });
                    if let Some(j) = &mut self.ops.job {
                        j.ctl = Some(ctl);
                    }
                }
                TreeAction::Recycle => self.trash_paths(name, paths),
                _ => self.run_op(format!("Emptying {name}"), move || {
                    let r = paths.iter().try_for_each(|p| actions::empty_folder(p)).map(|_| None).map_err(|e| format!("Couldn't delete everything: {e}"));
                    (r, paths)
                }),
            }
        }
    }

    /// The Rename box: Enter renames, Escape cancels.
    fn rename_window(&mut self, ctx: &egui::Context) {
        let Some(r) = &mut self.ops.rename else { return };
        let mut go = false;
        let mut cancel = false;
        egui::Modal::new(egui::Id::new("rename")).show(ctx, |ui| {
            ui.set_min_width(380.0);
            ui.heading("Rename");
            ui.add_space(6.0);
            ui.weak(r.path.parent().map(|p| p.shown()).unwrap_or_default());
            let resp = ui.add(egui::TextEdit::singleline(&mut r.text).desired_width(360.0).id(egui::Id::new("rename-box")));
            if r.fresh {
                r.fresh = false;
                resp.request_focus();
                // Select the name without its extension, as Finder and Explorer do.
                let is_dir = r.path.is_dir();
                let stem = match r.text.rfind('.') {
                    Some(i) if i > 0 && !is_dir => i,
                    _ => r.text.len(),
                };
                let chars = r.text[..stem].chars().count();
                if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), resp.id) {
                    state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(chars))));
                    state.store(ui.ctx(), resp.id);
                }
            }
            go = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if let Some(e) = &r.error {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                go |= ui.button("Rename").clicked();
                cancel = ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape));
            });
        });
        // The Enter or Escape that closed the box mustn't also reach the list behind it.
        if cancel || go {
            ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
            });
        }
        if cancel {
            self.ops.rename = None;
        } else if go {
            let r = self.ops.rename.as_ref().unwrap();
            let (path, text) = (r.path.clone(), r.text.trim().to_string());
            if path.file_name().is_some_and(|n| n.to_string_lossy() == text) {
                self.ops.rename = None;
                return;
            }
            // Check what we can before going to disk, so mistakes are shown in the box.
            if text.is_empty() || text.contains('/') || (cfg!(windows) && text.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])) {
                self.ops.rename.as_mut().unwrap().error = Some(if cfg!(windows) { "A name can't be empty or contain \\ / : * ? \" < > |".into() } else { "A name can't be empty or contain /.".into() });
                return;
            }
            self.ops.rename = None;
            let dest = path.with_file_name(&text);
            self.ops.then_select = Some(dest.clone());
            let rec = self.ops.record();
            self.run_op(format!("Renaming {}", path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()), move || {
                match actions::rename(&path, &text) {
                    Ok(new) => {
                        rec.lock().unwrap().push(Step::Moved { from: path.clone(), to: new.clone() });
                        (Ok(None), vec![path, new])
                    }
                    Err(e) => (Err(e), vec![]),
                }
            });
        }
    }

    fn hash_window(&mut self, ctx: &egui::Context) {
        let Some(h) = &mut self.ops.hash else { return };
        if h.result.is_none() {
            if let Ok(r) = h.rx.try_recv() {
                h.result = Some(r);
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        let mut open = true;
        let mut copy = None;
        egui::Window::new("SHA-256").open(&mut open).pivot(Align2::CENTER_CENTER).default_pos(ctx.content_rect().center()).collapsible(false).resizable(false).show(ctx, |ui| {
            ui.label(h.path.shown());
            ui.add_space(4.0);
            match &h.result {
                None => {
                    let done = h.read.load(Ordering::Relaxed) as f32 / h.size.max(1) as f32;
                    ui.add(egui::ProgressBar::new(done).desired_width(420.0).show_percentage());
                }
                Some(Ok(hex)) => {
                    ui.horizontal(|ui| {
                        ui.monospace(hex);
                        if ui.button("Copy").clicked() {
                            copy = Some(hex.clone());
                        }
                    });
                }
                Some(Err(e)) => {
                    ui.colored_label(ui.visuals().error_fg_color, format!("Couldn't read the file: {e}"));
                }
            }
        });
        if let Some(t) = copy {
            self.ctx_copy = Some(t);
        }
        if !open && let Some(h) = self.ops.hash.take() {
            h.cancel.store(true, Ordering::Relaxed);
        }
    }

    fn props_window(&mut self, ctx: &egui::Context) {
        let Some(path) = self.ops.props.clone() else { return };
        let node = self.tree_path_of(&path).and_then(|p| self.shown_tree()?.at(&p).map(|n| (n.size, n.files, n.modified, n.is_dir)));
        let md = std::fs::symlink_metadata(&path).ok();
        let mut open = true;
        egui::Window::new("Properties").open(&mut open).pivot(Align2::CENTER_CENTER).default_pos(ctx.content_rect().center()).collapsible(false).resizable(false).show(ctx, |ui| {
            egui::Grid::new("props").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
                let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.shown());
                ui.label("Name");
                ui.strong(name);
                ui.end_row();
                ui.label("Location");
                ui.label(path.parent().map(|p| p.shown()).unwrap_or_default());
                ui.end_row();
                if let Some((size, files, modified, is_dir)) = node {
                    ui.label("Type");
                    ui.label(if is_dir { "Folder".to_string() } else { categories::of(&path.to_string_lossy()).label().to_string() });
                    ui.end_row();
                    ui.label("Size");
                    ui.label(format!("{} ({} bytes)", scan::human(size), group(size)));
                    ui.end_row();
                    if is_dir {
                        ui.label("Contains");
                        ui.label(files_text(files));
                        ui.end_row();
                    }
                    if modified > 0 {
                        ui.label(if is_dir { "Newest change" } else { "Modified" });
                        ui.label(fmt_time(modified));
                        ui.end_row();
                    }
                }
                if let Some(md) = &md {
                    let secs = |t: std::io::Result<std::time::SystemTime>| {
                        t.ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64)
                    };
                    if let Some(c) = secs(md.created()) {
                        ui.label("Created");
                        ui.label(fmt_time(c));
                        ui.end_row();
                    }
                    if let Some(a) = secs(md.accessed()) {
                        ui.label("Accessed");
                        ui.label(fmt_time(a));
                        ui.end_row();
                    }
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        ui.label("Permissions");
                        ui.monospace(format!("{:o}", md.permissions().mode() & 0o7777));
                        ui.end_row();
                    }
                    ui.label("Read-only");
                    ui.label(if md.permissions().readonly() { "Yes" } else { "No" });
                    ui.end_row();
                } else {
                    ui.label("On disk");
                    ui.colored_label(ui.visuals().warn_fg_color, "No longer there");
                    ui.end_row();
                }
            });
        });
        if !open {
            self.ops.props = None;
        }
    }

    fn type_files_window(&mut self, ctx: &egui::Context) {
        let Some(tf) = &self.ops.type_files else { return };
        let mut open = true;
        let mut pick = None;
        let title = if tf.ext.is_empty() { "Files without an extension".to_string() } else { format!(".{} files", tf.ext) };
        let root = self.scanned_path.clone();
        let tree = self.tree.clone();
        egui::Window::new(title).id(egui::Id::new("type-files")).open(&mut open).pivot(Align2::CENTER_CENTER).default_pos(ctx.content_rect().center()).default_size([520.0, 420.0]).show(ctx, |ui| {
            ui.label(format!("{} · {}. Click one to select it.", files_text(tf.files.len() as u64), scan::human(tf.total)));
            ui.separator();
            let Some(tree) = tree else { return };
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, ROW_H, tf.files.len(), |ui, range| {
                for (path, size) in &tf.files[range] {
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                    let vis = ui.visuals().clone();
                    // These paths are in the whole scan; the selection is in the tree on screen.
                    let selected = self.selected.as_deref().is_some_and(|s| self.full_of(s) == path[..]);
                    if selected {
                        ui.painter().rect_filled(rect, 2.0, vis.selection.bg_fill);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, 2.0, vis.widgets.hovered.weak_bg_fill);
                    }
                    let tc = if selected { vis.selection.stroke.color } else { vis.text_color() };
                    let mut rel = PathBuf::new();
                    let mut n: &Node = &tree;
                    for &i in path {
                        let Some(c) = n.children.get(i as usize) else { break };
                        n = c;
                        rel.push(&*n.name);
                    }
                    let font = FontId::proportional(13.0);
                    let cy = rect.center().y;
                    let clip = Rect::from_min_max(rect.min, pos2(rect.right() - 90.0, rect.bottom()));
                    ui.painter()
                        .with_clip_rect(clip.intersect(ui.clip_rect()))
                        .text(pos2(rect.left() + 4.0, cy), Align2::LEFT_CENTER, rel.shown(), font.clone(), tc);
                    ui.painter().text(pos2(rect.right() - 4.0, cy), Align2::RIGHT_CENTER, scan::human(*size), font, tc);
                    if resp.on_hover_text(root.join(&rel).shown()).clicked() {
                        pick = Some(path.clone());
                    }
                }
            });
        });
        if let Some(p) = pick {
            self.select_full(p);
        }
        if !open {
            self.ops.type_files = None;
        }
    }

    /// Where a path on disk is in the tree, if it's there.
    pub(super) fn tree_path_of(&self, disk: &Path) -> Option<Vec<u32>> {
        let rel = disk.strip_prefix(&self.scanned_path).ok()?;
        let tree = self.shown_tree()?;
        let mut n: &Node = &tree;
        let mut out = Vec::new();
        for c in rel.components() {
            let name = c.as_os_str().to_string_lossy();
            let i = n.children.iter().position(|k| *k.name == *name)?;
            out.push(i as u32);
            n = &n.children[i];
        }
        Some(out)
    }

    /// Put fresh copies of changed items into the tree (or take them out), keeping the
    /// selection, the zoomed folder and the open folders where they were.
    pub(super) fn apply_updates(&mut self, updates: Updates) {
        if self.tree.is_none() {
            return;
        }
        let root = self.scanned_path.clone();
        // What couldn't be read goes first: a folder that became unreadable (or readable again)
        // can look just as it did in the tree, and is left out below (F-060).
        if count_unreadable(&mut self.unreadable, &root, updates.unreadable) {
            self.unreadable_changed();
        }
        // Changes noticed on disk often leave an item as it was (a file touched, or written and
        // put back): leave those out, and the tree and map alone when nothing is left.
        let Some(tree) = &self.tree else { return };
        let updates: Vec<_> = updates.items.into_iter().filter(|(disk, new)| !unchanged(tree, &root, disk, new.as_ref())).collect();
        if updates.is_empty() {
            return;
        }
        let metric = self.metric;
        // The rules the tree was scanned with, as the watch reads changes with.
        let opts = self.options_for(self.scanned_with.as_ref().unwrap_or(&self.settings));
        self.rework_tree(false, |tree| put_updates(tree, &root, updates, metric, &opts));
    }

    /// Change the tree with `f`, keeping the user's place: zoom, selection and open folders are
    /// remembered by their paths on disk across it. With `same_items` (only sizes and order
    /// changed, as when switching the size shown), duplicate results are kept too.
    pub(super) fn rework_tree(&mut self, same_items: bool, f: impl FnOnce(&mut Node)) {
        if self.tree.is_none() {
            return;
        }
        // The map keeps its place and its tiles across the change (fresh tiles replace them
        // once built), instead of going blank and back to the whole folder each time. With
        // "Show matches only" up its positions are in that view, so it starts over instead.
        let held = match (&self.shown, &self.tree) {
            (None, Some(tree)) => {
                let (tree, base) = (tree.clone(), self.scanned_path.clone());
                Some(self.map.remember(|p| disk_path(&base, &tree, p)))
            }
            _ => None,
        };
        // Work in whole-scan positions; "Show matches only" is rebuilt from the new tree.
        self.drop_filtered_view();
        // Tree positions change when sizes do, so remember things by their paths on disk.
        let selected = self.selected.as_ref().map(|p| self.full_path(p));
        let lock = self.focus_lock.as_ref().map(|p| self.full_path(p));
        let zoom = self.full_path(&self.zoom);
        let expanded: Vec<PathBuf> = self.expanded.iter().map(|p| self.full_path(p)).collect();

        let old = self.tree.take().unwrap();
        let mut tree = Arc::try_unwrap(old).unwrap_or_else(|shared| (*shared).clone());
        f(&mut tree);
        let tree = Arc::new(tree);
        match held {
            Some(held) => self.map.refresh(&tree, held, finder(&self.scanned_path, &tree)),
            None => self.map.clear(),
        }
        self.tree = Some(tree);

        // Back to tree positions; anything gone falls back to its nearest surviving folder.
        let nearest = |app: &Self, p: &Path| p.ancestors().find_map(|a| app.tree_path_of(a)).unwrap_or_default();
        self.selected = selected.map(|p| nearest(self, &p));
        self.focus_lock = lock.map(|p| nearest(self, &p)).filter(|p| !p.is_empty());
        self.zoom = nearest(self, &zoom);
        self.expanded = expanded.iter().filter_map(|p| self.tree_path_of(p)).map(Into::into).collect();
        self.expanded.insert(Box::new([]));
        if let Some(sel) = self.selected.clone() {
            for k in 0..sel.len() {
                self.expanded.insert(sel[..k].into());
            }
        }

        let tree = self.tree.clone().unwrap();
        self.exts = scan::ext_stats(&tree);
        let style = self.colors_style;
        for (i, e) in self.exts.iter().enumerate() {
            self.colors.entry(e.ext.clone()).or_insert_with(|| ext_color(&e.ext, i, style));
        }
        self.rows = None;
        self.filter_stats = None;
        self.hits = None;
        self.hist = None;
        self.sun = None;
        if same_items && self.dup_job.is_none() {
            // Same files, new positions: follow each duplicate to where it is now.
            let mut groups = std::mem::take(&mut self.dup_groups);
            for g in &mut groups {
                for c in &mut g.files {
                    if let Some(p) = self.tree_path_of(&c.path) {
                        c.tree_path = p;
                    }
                }
            }
            self.dup_set = Arc::new(groups.iter().flat_map(|g| g.files.iter().map(|f| f.tree_path.clone())).collect());
            self.dup_groups = groups;
        } else {
            // Duplicate results point at old tree positions.
            if let Some(j) = self.dup_job.take() {
                j.progress.cancel.store(true, Ordering::Relaxed);
            }
            self.dup_groups.clear();
            self.dup_rows.clear();
            self.dup_set = Arc::new(HashSet::new());
            self.dupes_only = false;
            self.dup_done = false;
        }
        self.compare();
        self.paint_gen += 1;
    }
}

/// Where tree position `path` is on disk, in `tree` scanned from `root` (as `App::full_path`).
fn disk_path(root: &Path, tree: &Node, path: &[u32]) -> PathBuf {
    let mut p = root.to_path_buf();
    let mut n = tree;
    for &i in path {
        let Some(c) = n.children.get(i as usize) else { break };
        n = c;
        p.push(&*n.name);
    }
    p
}

/// Finds paths on disk in `tree` (scanned from `root`) as tree positions, many at a time: each
/// folder's names are indexed the first time it's looked in, so finding every name on the map
/// stays quick in folders with many thousands of entries.
fn finder<'a>(root: &'a Path, tree: &'a Node) -> impl FnMut(&PathBuf) -> Option<Vec<u32>> + 'a {
    let mut index: std::collections::HashMap<Vec<u32>, std::collections::HashMap<&'a str, u32>> = Default::default();
    move |disk| {
        let rel = disk.strip_prefix(root).ok()?;
        let mut n = tree;
        let mut out = Vec::new();
        for c in rel.components() {
            let names = index.entry(out.clone()).or_insert_with(|| n.children.iter().enumerate().map(|(i, k)| (&*k.name, i as u32)).collect());
            let i = *names.get(&*c.as_os_str().to_string_lossy())?;
            out.push(i);
            n = &n.children[i as usize];
        }
        Some(out)
    }
}

fn files_text(n: u64) -> String {
    if n == 1 { "1 file".into() } else { format!("{} files", group(n)) }
}

/// Add a line to a one-per-line settings list, unless it's already there.
fn add_line(list: &mut String, line: &str) {
    if list.lines().any(|l| l.trim() == line) {
        return;
    }
    if !list.is_empty() && !list.ends_with('\n') {
        list.push('\n');
    }
    list.push_str(line);
}

/// What reading an item again found.
#[derive(Debug)]
pub(super) enum Reread {
    /// It isn't there (or is something the scan skips, such as a link).
    Gone,
    /// It may be there, but it couldn't be looked at (no permission to its folder, say). Its
    /// copy in the tree is left as it is, and it counts as unreadable.
    Unreadable,
    /// Its fresh copy, and the items in it that couldn't be read.
    Found(Node, Vec<PathBuf>),
}

impl Reread {
    pub(super) fn node(self) -> Option<Node> {
        match self {
            Reread::Found(n, _) => Some(n),
            _ => None,
        }
    }
}

/// Changes to put into the analysis: fresh items (`None`: gone), and for each path read again,
/// everything at or under it that couldn't be read.
#[derive(Default, Debug)]
pub(super) struct Updates {
    pub items: Vec<(PathBuf, Option<Node>)>,
    pub unreadable: Vec<(PathBuf, Vec<PathBuf>)>,
}

impl Updates {
    pub(super) fn add(&mut self, p: PathBuf, r: Reread) {
        match r {
            Reread::Gone => self.gone(p),
            Reread::Unreadable => self.unreadable.push((p.clone(), vec![p])),
            Reread::Found(n, bad) => {
                self.unreadable.push((p.clone(), bad));
                self.items.push((p, Some(n)));
            }
        }
    }

    /// `p` is gone, or the scan's rules leave it out: nothing in it is counted any more.
    pub(super) fn gone(&mut self, p: PathBuf) {
        self.unreadable.push((p.clone(), Vec::new()));
        self.items.push((p, None));
    }

    pub(super) fn is_empty(&self) -> bool {
        self.items.is_empty() && self.unreadable.is_empty()
    }
}

/// `at` was read again and `found` is what couldn't be read in it now: replace what `unreadable`
/// had at or under `at` with that. Paths compare by their components, so each is kept once.
/// Says whether anything changed.
pub(super) fn account(unreadable: &mut BTreeSet<PathBuf>, at: &Path, found: Vec<PathBuf>) -> bool {
    // Paths sort component by component, so everything under `at` follows it in one run.
    let old: Vec<PathBuf> = unreadable.range::<Path, _>((std::ops::Bound::Included(at), std::ops::Bound::Unbounded)).take_while(|p| p.starts_with(at)).cloned().collect();
    let new: BTreeSet<PathBuf> = found.into_iter().filter(|p| p.starts_with(at)).collect();
    if old.len() == new.len() && old.iter().all(|p| new.contains(p)) {
        return false;
    }
    for p in &old {
        unreadable.remove(p);
    }
    unreadable.extend(new);
    true
}

/// Put what refreshes found unreadable into `unreadable`, the list for the analysis of `root`.
/// Folders go before what's in them. Says whether anything changed.
pub(super) fn count_unreadable(unreadable: &mut BTreeSet<PathBuf>, root: &Path, mut found: Vec<(PathBuf, Vec<PathBuf>)>) -> bool {
    found.sort_by_key(|(at, _)| at.components().count());
    let mut changed = false;
    for (at, bad) in found.into_iter().filter(|(at, _)| at.starts_with(root)) {
        changed |= account(unreadable, &at, bad);
    }
    changed
}

/// Read one item from disk again, as the scan would see it.
pub(super) fn reread(path: &Path, opts: &Options) -> Reread {
    let gone = |e: &std::io::Error| if e.kind() == std::io::ErrorKind::NotFound { Reread::Gone } else { Reread::Unreadable };
    if crate::fsys::remote::is_remote(path) {
        let m = match crate::fsys::remote::meta(path) {
            Ok(m) => m,
            Err(e) => return gone(&e),
        };
        return if m.is_dir && !m.is_link {
            let p = Progress::default();
            let n = scan::scan_remote(path, &p);
            Reread::Found(n, p.take_unreadable())
        } else {
            Reread::Found(Node::plain(scan::root_name(path), m.len, m.modified), Vec::new())
        };
    }
    let md = match std::fs::symlink_metadata(path) {
        Ok(md) => md,
        Err(e) => return gone(&e),
    };
    if md.is_dir() {
        let p = Progress::default();
        let n = scan::scan(path, opts, &p, &scan::new_live(path));
        Reread::Found(n, p.take_unreadable())
    } else if md.is_file() {
        let modified = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
        let (alloc, mut flags) = scan::on_disk(&md, || path.to_path_buf(), scan::cluster_of(path));
        flags |= crate::cloud::root_of(&crate::cloud::known(), path).map_or(0, |r| r.bits());
        Reread::Found(Node { linked: scan::has_links(&md), ..Node::file(scan::root_name(path), md.len(), alloc, flags, modified, opts.metric) }, Vec::new())
    } else {
        Reread::Gone
    }
}

/// Put fresh copies of changed items into `tree` (scanned from `root` with the rules `opts`,
/// sizes shown by `m`), or take them out. Hard-linked files among them are counted once across
/// the tree again, and their other names leave it if the rules now leave the file out.
pub(super) fn put_updates(tree: &mut Node, root: &Path, updates: Vec<(PathBuf, Option<Node>)>, m: scan::Metric, opts: &Options) {
    // Sizes of names read with other names: an older name of the same file may not be marked.
    let mut also = Vec::new();
    let mut links = false;
    for (disk, new) in updates {
        let Ok(rel) = disk.strip_prefix(root) else { continue };
        let names: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        links |= node_at(tree, &names).is_some_and(any_linked);
        if let Some(n) = &new {
            linked_sizes(n, &mut also);
            links |= any_linked(n);
        }
        match new {
            _ if !names.is_empty() => {
                replace_at(tree, &names, new);
            }
            Some(mut n) => {
                n.name = tree.name.clone();
                *tree = n;
            }
            None => {
                tree.children.clear();
                resum(tree);
            }
        }
    }
    if links {
        also.sort_unstable();
        also.dedup();
        scan::relink(tree, root, &also, m, opts);
    }
}

fn node_at<'a>(mut n: &'a Node, names: &[String]) -> Option<&'a Node> {
    for name in names {
        n = n.children.iter().find(|c| *c.name == **name)?;
    }
    Some(n)
}

fn any_linked(n: &Node) -> bool {
    n.linked || (n.is_dir && n.children.iter().any(any_linked))
}

fn linked_sizes(n: &Node, out: &mut Vec<u64>) {
    if n.linked && n.logical > 0 {
        out.push(n.logical);
    }
    n.children.iter().for_each(|c| linked_sizes(c, out));
}

/// Replace, add or remove (`new` = None) the item at `names` below `n`, then fix up the totals
/// and order of every folder on the way.
fn replace_at(n: &mut Node, names: &[String], new: Option<Node>) {
    let Some((first, rest)) = names.split_first() else { return };
    let i = n.children.iter().position(|c| *c.name == **first);
    if rest.is_empty() {
        match (i, new) {
            (Some(i), Some(mut c)) => {
                c.name = n.children[i].name.clone();
                n.children[i] = c;
            }
            (Some(i), None) => {
                n.children.remove(i);
            }
            (None, Some(c)) => n.children.push(c),
            (None, None) => return,
        }
    } else {
        match i {
            Some(i) if n.children[i].is_dir => replace_at(&mut n.children[i], rest, new),
            _ => return,
        }
    }
    resum(n);
}

/// Is the item at `disk` in `tree` (scanned from `root`) already as `new` has it? Compared by
/// its totals, date, flags and whether it has other names (a name replaced by a different file
/// of the same size); a folder's date moves when anything in it is added, removed or renamed.
pub(super) fn unchanged(tree: &Node, root: &Path, disk: &Path, new: Option<&Node>) -> bool {
    let Ok(rel) = disk.strip_prefix(root) else { return true };
    let mut n = tree;
    for c in rel.components() {
        let name = c.as_os_str().to_string_lossy();
        match n.children.iter().find(|k| *k.name == *name) {
            Some(k) => n = k,
            None => return new.is_none(),
        }
    }
    let Some(new) = new else { return false };
    (n.size, n.logical, n.alloc, n.files, n.modified, n.is_dir, n.flags, n.linked, n.children.len())
        == (new.size, new.logical, new.alloc, new.files, new.modified, new.is_dir, new.flags, new.linked, new.children.len())
}

/// Recompute a folder's totals from its children and sort them as the scan does.
fn resum(n: &mut Node) {
    scan::sort_children(&mut n.children);
    n.resum();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, size: u64) -> Node {
        Node { name: name.into(), size, logical: size, alloc: size, flags: 0, files: 1, modified: size as i64, is_dir: false, linked: false, children: Vec::new() }
    }

    fn dir(name: &str, mut children: Vec<Node>) -> Node {
        let mut n = Node { name: name.into(), size: 0, logical: 0, alloc: 0, flags: 0, files: 0, modified: 0, is_dir: true, linked: false, children: Vec::new() };
        n.children.append(&mut children);
        resum(&mut n);
        n
    }

    #[test]
    fn replace_keeps_totals_and_order() {
        let mut root = dir("root", vec![dir("a", vec![file("x", 10), file("y", 5)]), file("b", 12)]);
        assert_eq!((root.size, root.files), (27, 3));
        assert_eq!(&*root.children[0].name, "a");

        // Removing a file shrinks its folder below its sibling, which moves ahead.
        replace_at(&mut root, &["a".into(), "x".into()], None);
        assert_eq!((root.size, root.files), (17, 2));
        assert_eq!(&*root.children[0].name, "b");
        assert_eq!(root.children[1].size, 5);

        // Adding and replacing.
        replace_at(&mut root, &["a".into(), "z".into()], Some(file("z", 100)));
        assert_eq!(&*root.children[0].name, "a");
        assert_eq!(root.size, 117);
        replace_at(&mut root, &["b".into()], Some(file("b", 1)));
        assert_eq!((root.size, root.modified), (106, 100));

        // A path that isn't there changes nothing.
        replace_at(&mut root, &["nope".into(), "q".into()], None);
        assert_eq!(root.size, 106);
    }

    /// Places on the map are found again by name after sizes reorder a folder, and changes
    /// that leave an item as it was are noticed as such.
    #[test]
    fn paths_found_again_and_unchanged_items_left_out() {
        let root = Path::new("/r");
        let mut tree = dir("root", vec![dir("a", vec![file("x", 10), file("y", 5)]), file("b", 12)]);
        let before = disk_path(root, &tree, &[0, 1]);
        assert_eq!(before, Path::new("/r/a/y"));
        assert!(unchanged(&tree, root, &before, Some(&file("y", 5))));
        assert!(!unchanged(&tree, root, &before, Some(&file("y", 6))));
        assert!(unchanged(&tree, root, Path::new("/r/gone"), None));
        assert!(!unchanged(&tree, root, Path::new("/r/b"), None));

        replace_at(&mut tree, &["a".into(), "x".into()], None);
        assert_eq!(&*tree.children[0].name, "b");
        let mut find = finder(root, &tree);
        assert_eq!(find(&before), Some(vec![1, 0]));
        assert_eq!(find(&PathBuf::from("/r/a/x")), None);
        assert_eq!(find(&PathBuf::from("/r")), Some(vec![]));
    }

    #[test]
    fn add_line_once() {
        let mut s = String::from("C:\\Windows");
        add_line(&mut s, "D:\\x");
        add_line(&mut s, "D:\\x");
        assert_eq!(s, "C:\\Windows\nD:\\x");
    }
}

/// The cloud command a menu action stands for.
pub(super) fn cloud_action(a: TreeAction) -> crate::cloudops::Action {
    if a == TreeAction::FreeUp { crate::cloudops::Action::FreeUp } else { crate::cloudops::Action::Keep }
}

/// F-060: what couldn't be read is counted by path, so refreshing part of an analysis replaces
/// only that part's count. Real folders locked with chmod 000.
#[cfg(all(test, unix))]
pub(super) mod unreadable_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// `root` with `ok/f.bin`, `empty/`, and `lock_a/`, `lock_b/` (one file each) locked.
    /// Unlocks everything and removes it when dropped.
    pub(in crate::app) struct Fixture {
        pub root: PathBuf,
    }

    impl Fixture {
        pub(in crate::app) fn new(tag: &str) -> Option<Fixture> {
            let root = std::env::temp_dir().join(format!("filescape-unreadable-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            for d in ["ok", "empty", "lock_a", "lock_b"] {
                std::fs::create_dir_all(root.join(d)).unwrap();
            }
            for d in ["ok", "lock_a", "lock_b"] {
                std::fs::write(root.join(d).join("f.bin"), vec![1u8; 1024]).unwrap();
            }
            let f = Fixture { root: root.canonicalize().unwrap() };
            f.lock("lock_a");
            f.lock("lock_b");
            // Running as root: permissions don't stop anything, so there's nothing to test.
            if std::fs::read_dir(f.root.join("lock_a")).is_ok() {
                eprintln!("skipped: locked folders are still readable (running as root?)");
                return None;
            }
            Some(f)
        }

        pub(in crate::app) fn p(&self, rel: &str) -> PathBuf {
            self.root.join(rel)
        }

        pub(in crate::app) fn lock(&self, rel: &str) {
            std::fs::set_permissions(self.p(rel), std::fs::Permissions::from_mode(0o000)).unwrap();
        }

        pub(in crate::app) fn unlock(&self, rel: &str) {
            std::fs::set_permissions(self.p(rel), std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        /// A full scan: the tree and what it couldn't read.
        pub(in crate::app) fn scan(&self, opts: &Options) -> (Node, BTreeSet<PathBuf>) {
            let p = Progress::default();
            let n = scan::scan(&self.root, opts, &p, &scan::new_live(&self.root));
            let bad: BTreeSet<PathBuf> = p.take_unreadable().into_iter().collect();
            assert_eq!(p.errors.load(Ordering::Relaxed), bad.len() as u64, "every error is named");
            (n, bad)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            for d in ["empty", "lock_a", "lock_b", "ok"] {
                let _ = std::fs::set_permissions(self.p(d), std::fs::Permissions::from_mode(0o755));
            }
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// Refresh Analysis of `folder`, as `merge_scan` puts it in.
    fn merge(tree: &mut Node, bad: &mut BTreeSet<PathBuf>, root: &Path, folder: &Path, opts: &Options) -> bool {
        let p = Progress::default();
        let fresh = scan::scan(folder, opts, &p, &scan::new_live(folder));
        let u = Updates { items: vec![(folder.to_path_buf(), Some(fresh))], unreadable: vec![(folder.to_path_buf(), p.take_unreadable())] };
        apply(tree, bad, root, u, opts)
    }

    /// F5 or a file operation's re-read of `paths`, as `run_op_select` builds its `OpDone`.
    fn op(tree: &mut Node, bad: &mut BTreeSet<PathBuf>, root: &Path, paths: &[PathBuf], opts: &Options) -> bool {
        let mut u = Updates::default();
        for p in paths {
            u.add(p.clone(), reread(p, opts));
        }
        apply(tree, bad, root, u, opts)
    }

    /// `App::apply_updates` without the App: the count first, then only changed items into
    /// the tree. Says whether the tree changed.
    pub(in crate::app) fn apply(tree: &mut Node, bad: &mut BTreeSet<PathBuf>, root: &Path, u: Updates, opts: &Options) -> bool {
        count_unreadable(bad, root, u.unreadable);
        let items: Vec<_> = u.items.into_iter().filter(|(d, n)| !unchanged(tree, root, d, n.as_ref())).collect();
        let any = !items.is_empty();
        if any {
            put_updates(tree, root, items, opts.metric, opts);
        }
        any
    }

    fn set(paths: &[PathBuf]) -> BTreeSet<PathBuf> {
        paths.iter().cloned().collect()
    }

    #[test]
    fn refreshing_part_of_an_analysis_replaces_only_that_parts_count() {
        let Some(f) = Fixture::new("parts") else { return };
        let opts = Options::default();
        let (mut tree, mut bad) = f.scan(&opts);
        assert_eq!(bad, set(&[f.p("lock_a"), f.p("lock_b")]));

        // An unrelated folder, by Refresh Analysis and by F5: still both.
        merge(&mut tree, &mut bad, &f.root, &f.p("ok"), &opts);
        op(&mut tree, &mut bad, &f.root, &[f.p("ok"), f.p("ok/f.bin")], &opts);
        assert_eq!(bad.len(), 2);

        // Unlocked and refreshed: one left, and its file is in the tree now.
        f.unlock("lock_a");
        merge(&mut tree, &mut bad, &f.root, &f.p("lock_a"), &opts);
        assert_eq!(bad, set(&[f.p("lock_b")]));
        assert_eq!(tree.files, 2);
        // The same with F5.
        f.unlock("lock_b");
        op(&mut tree, &mut bad, &f.root, &[f.p("lock_b")], &opts);
        assert!(bad.is_empty());
        assert_eq!(tree.files, 3);

        // Locked again and refreshed: counted again (the files stay out, as a fresh scan has it).
        f.lock("lock_a");
        merge(&mut tree, &mut bad, &f.root, &f.p("lock_a"), &opts);
        f.lock("lock_b");
        op(&mut tree, &mut bad, &f.root, &[f.p("lock_b")], &opts);
        assert_eq!(bad, set(&[f.p("lock_a"), f.p("lock_b")]));
        let (fresh, fresh_bad) = f.scan(&opts);
        assert_eq!((tree.files, &bad), (fresh.files, &fresh_bad), "the same as a fresh scan");

        // Refreshing the whole analysis replaces the whole list.
        f.unlock("lock_a");
        merge(&mut tree, &mut bad, &f.root, &f.root.clone(), &opts);
        assert_eq!(bad, set(&[f.p("lock_b")]));
    }

    /// Codex's V-168/A-014 case: an empty folder that becomes unreadable looks just as it did,
    /// so the tree is left alone, but the count still has to change, both ways.
    #[test]
    fn a_folder_that_looks_the_same_still_changes_the_count() {
        let Some(f) = Fixture::new("same") else { return };
        let opts = Options::default();
        let (mut tree, mut bad) = f.scan(&opts);
        f.lock("empty");
        let fresh = scan::scan(&f.p("empty"), &opts, &Progress::default(), &scan::new_live(&f.p("empty")));
        assert!(unchanged(&tree, &f.root, &f.p("empty"), Some(&fresh)), "the folder looks the same");
        assert!(!merge(&mut tree, &mut bad, &f.root, &f.p("empty"), &opts), "the tree is left alone");
        assert!(bad.contains(&f.p("empty")) && bad.len() == 3);
        f.unlock("empty");
        assert!(!op(&mut tree, &mut bad, &f.root, &[f.p("empty")], &opts));
        assert_eq!(bad.len(), 2);
    }

    /// An item that can't be looked at isn't gone: it stays in the tree and is counted. One
    /// that really is gone takes what was counted in it along.
    #[test]
    fn unreadable_is_not_gone() {
        let Some(f) = Fixture::new("gone") else { return };
        let opts = Options::default();
        f.unlock("lock_a");
        let (mut tree, mut bad) = f.scan(&opts);
        assert_eq!(tree.files, 2);
        f.lock("lock_a");
        let inside = f.p("lock_a/f.bin");
        assert!(matches!(reread(&inside, &opts), Reread::Unreadable), "permission denied isn't a deletion");
        assert!(!op(&mut tree, &mut bad, &f.root, std::slice::from_ref(&inside), &opts), "the tree is left alone");
        assert_eq!(tree.files, 2);
        assert!(bad.contains(&inside));

        f.unlock("lock_b");
        std::fs::remove_dir_all(f.p("lock_b")).unwrap();
        assert!(matches!(reread(&f.p("lock_b"), &opts), Reread::Gone));
        op(&mut tree, &mut bad, &f.root, &[f.p("lock_b")], &opts);
        assert_eq!(bad, set(&[inside]));
    }

    #[test]
    fn paths_are_kept_once_and_folders_go_first() {
        let root = PathBuf::from("/r");
        let mut bad = BTreeSet::new();
        assert!(account(&mut bad, Path::new("/r/a"), vec![PathBuf::from("/r/a/x/"), PathBuf::from("/r/a/x"), PathBuf::from("/r/a/y")]));
        assert_eq!(bad.len(), 2);
        assert!(!account(&mut bad, Path::new("/r/a"), vec![PathBuf::from("/r/a/y"), PathBuf::from("/r/a/x")]), "nothing changed");
        // A sibling whose name starts the same isn't inside: /r/ab is not under /r/a.
        bad.insert(PathBuf::from("/r/ab"));
        account(&mut bad, Path::new("/r/a"), vec![]);
        assert_eq!(bad, set(&[PathBuf::from("/r/ab")]));
        // The folder's own result goes first whatever the order given, then the item in it.
        let mut bad = BTreeSet::new();
        count_unreadable(&mut bad, &root, vec![(PathBuf::from("/r/a/x"), vec![PathBuf::from("/r/a/x")]), (PathBuf::from("/r/a"), vec![])]);
        assert_eq!(bad, set(&[PathBuf::from("/r/a/x")]));
        // Outside the analysis: ignored.
        assert!(!count_unreadable(&mut bad, &root, vec![(PathBuf::from("/elsewhere"), vec![PathBuf::from("/elsewhere")])]));
    }
}

#[cfg(test)]
impl App {
    /// Test-only (agent review driver): the "Find All .ext files" window's contents, if open.
    pub(super) fn review_type_files(&self) -> Option<(String, u64, Vec<(Vec<u32>, u64)>)> {
        self.ops.type_files.as_ref().map(|t| (t.ext.clone(), t.total, t.files.clone()))
    }

    /// Test-only: close that window.
    pub(super) fn review_close_type_files(&mut self) {
        self.ops.type_files = None;
    }
}
