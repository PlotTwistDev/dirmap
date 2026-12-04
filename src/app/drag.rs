//! The drag card: one floating picture of what's being dragged, and one highlight on where it
//! would go, shared by every view that drags files (the Files lists, tabs, crumbs and sidebar,
//! Storage Analysis' file manager, favourites and the Remote workspace).
//!
//! Views don't draw any drag feedback themselves. A drop target calls [`App::folder_drop`] (or
//! [`Drag::offer`] for something that isn't a folder, like adding a favourite), which judges the
//! drop and records an offer for this frame; [`App::drag_frame`] then draws the highlight round
//! the target and the card by the pointer, so both look the same everywhere.
//!
//! The card shows up to three of the items, stacked: a thumbnail when one of the thumbnail caches
//! already has it (nothing is made for the drag), the type's icon otherwise. A badge counts the
//! items, and the total size is shown when it's already known. A strip says what a drop will do,
//! in that operation's colour: blue Move, green Copy, violet for transfers to or from a server, red
//! when it can't go there and amber when the folder can't be written to.
//!
//! Holding items over a folder opens it after [`SPRING`] seconds (a ring fills round the card's
//! sign meanwhile), so they can go deeper without being let go; tabs switch the same way. Near
//! the edge of a list, [`edge_scroll`] scrolls it.
//!
//! The card lifts in when items are picked up ([`LIFT`], [`FAN`]), settles into the target on a
//! drop and fades on a cancel; none of that when the system asks for less motion
//! (`crate::motion`).
//!
//! A drag with the right mouse button asks what to do when it's let go, as in Explorer: a small
//! menu at the pointer offers Move here, Copy here, a link here and Cancel. Let go over the folder
//! the items are already in (its empty part, or among its files), the menu offers Create a copy
//! here, which duplicates them ("Photos copy").
//!
//! Settings → General → Appearance → Drag and drop picks Enhanced (the card), Minimal (a small
//! label) or System (the system's pointer shapes and a plain tooltip).

use super::dnd::{self, DragItems, DropOp};
use super::*;
use crate::kit::{self, Icon};
use crate::settings::DragLook;
use std::path::Path;
use std::sync::Mutex;
use eframe::egui::{Pos2, Vec2};

/// What kind of drop target: it decides whether holding the items over it opens it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Target {
    /// A folder (a row, an icon, a crumb, a sidebar place): opens after a moment.
    Folder,
    /// The empty part of a list: its own folder. Dropping items back where they came from is
    /// just letting go there, so it isn't flagged.
    Background,
    /// A tab, which switches by itself (see `files_tabs_row`).
    Tab,
}

/// How long items are held over a folder before it opens, in seconds.
pub(super) const SPRING: f64 = 0.8;

/// What a drop here would do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Verdict {
    /// Fine: move or copy.
    Go(DropOp),
    /// A move into the folder the items are already in.
    Same,
    /// A folder into itself (or into a folder inside it).
    IntoSelf,
    /// Inside an archive, which can't be changed.
    Archive,
    /// A folder this user can't write to.
    Locked,
    /// A link to or on a server, or into an archive: there's nothing to point at.
    NoLink,
}

/// Judge a drop of `items` into `dest` as `op`. `writable` is what's known about the folder
/// (`None` while it's still being found out, or where it can't be).
pub(super) fn judge(items: &[PathBuf], dest: &Path, op: DropOp, writable: Option<bool>) -> Verdict {
    // Out of an archive is always a copy.
    let linking = op == DropOp::Link;
    let op = if !linking && items.iter().any(|p| crate::fsys::archive::inside(p)) { DropOp::Copy } else { op };
    if items.iter().any(|s| dest.starts_with(s)) {
        return Verdict::IntoSelf;
    }
    if op == DropOp::Move && !items.is_empty() && items.iter().all(|s| s.parent() == Some(dest)) {
        return Verdict::Same;
    }
    if linking && (crate::fsys::remote::is_remote(dest) || items.iter().any(|p| crate::fsys::remote::is_remote(p) || crate::fsys::archive::inside(p))) {
        return Verdict::NoLink;
    }
    if crate::fsys::archive::split(dest).is_some() {
        return Verdict::Archive;
    }
    if writable == Some(false) {
        return Verdict::Locked;
    }
    Verdict::Go(op)
}

/// How the card and highlight look: the operation, or why not.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Look {
    Move,
    Copy,
    /// A copy to a server.
    Upload,
    /// A copy from a server.
    Download,
    /// Making links (aliases, shortcuts).
    Link,
    /// Something that isn't a file operation, like adding a favourite.
    Other,
    /// Can't go there.
    No,
    /// The folder can't be written to.
    Locked,
}

impl Look {
    pub(super) fn colour(self, dark: bool) -> Color32 {
        let (d, l) = match self {
            Look::Move | Look::Other => (style::DARK.accent, style::LIGHT.accent),
            Look::Copy => (Color32::from_rgb(0x3f, 0xb9, 0x50), Color32::from_rgb(0x1a, 0x7f, 0x37)),
            Look::Upload | Look::Download => (Color32::from_rgb(0xa3, 0x7c, 0xf0), Color32::from_rgb(0x6e, 0x40, 0xc9)),
            Look::Link => (Color32::from_rgb(0x2f, 0xb8, 0xc4), Color32::from_rgb(0x0b, 0x76, 0x82)),
            Look::No => (Color32::from_rgb(0xf0, 0x5b, 0x55), Color32::from_rgb(0xc6, 0x28, 0x28)),
            Look::Locked => (Color32::from_rgb(0xe8, 0xa3, 0x2c), Color32::from_rgb(0xa8, 0x62, 0x00)),
        };
        if dark { d } else { l }
    }

    pub(super) fn accepts(self) -> bool {
        !matches!(self, Look::No | Look::Locked)
    }

    /// The pointer shape for this look, as the systems use them.
    fn cursor(self) -> egui::CursorIcon {
        match self {
            Look::Copy | Look::Upload | Look::Download => egui::CursorIcon::Copy,
            Look::No | Look::Locked => egui::CursorIcon::NoDrop,
            Look::Link => egui::CursorIcon::Alias,
            Look::Move | Look::Other => egui::CursorIcon::Grabbing,
        }
    }
}

/// "report.pdf", "3 folders", "8 files" or "5 items".
pub(super) fn noun(items: &[PathBuf], dirs: &[bool]) -> String {
    match items {
        [one] => one.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| dnd::folder_name(one)),
        many => {
            let n = many.len();
            let d = dirs.iter().filter(|d| **d).count();
            let what = if d == n { "folders" } else if d == 0 { "files" } else { "items" };
            format!("{} {what}", group(n as u64))
        }
    }
}

/// A server folder's name for labels: the folder, or the server's name at its top.
fn place_name(dest: &Path) -> String {
    if let Some((site, rest)) = crate::fsys::remote::split(dest)
        && rest.trim_matches('/').is_empty()
    {
        return site.host.clone();
    }
    dnd::folder_name(dest)
}

/// What the card says for a drop: its look, the headline and a hint underneath.
pub(super) fn wording(items: &[PathBuf], dirs: &[bool], dest: &Path, v: Verdict) -> (Look, String, String) {
    let what = noun(items, dirs);
    let to = place_name(dest);
    let remote_to = crate::fsys::remote::is_remote(dest);
    let remote_from = items.iter().any(|p| crate::fsys::remote::is_remote(p));
    match v {
        Verdict::Go(op) => {
            let hint = capital(dnd::keys_hint(op));
            let hint = if items.iter().any(|p| crate::fsys::archive::inside(p)) { "Taken out of the archive as a copy".to_string() } else { hint };
            match op {
                DropOp::Copy if remote_to && !remote_from => (Look::Upload, format!("Upload {what} to {to}"), hint),
                DropOp::Copy if remote_from && !remote_to => (Look::Download, format!("Download {what} to {to}"), hint),
                DropOp::Copy if in_place(items, dest) => (Look::Copy, format!("Create a copy of {what} here"), hint),
                DropOp::Copy => (Look::Copy, format!("Copy {what} to {to}"), hint),
                DropOp::Move => (Look::Move, format!("Move {what} to {to}"), hint),
                DropOp::Link => (Look::Link, link_title(items, dirs, &to), hint),
            }
        }
        Verdict::Same => (Look::No, "Already in this folder".into(), capital(dnd::keys_hint(DropOp::Move)) + " here"),
        Verdict::IntoSelf => {
            let folders = items.iter().zip(dirs).filter(|(p, d)| **d && dest.starts_with(p)).count().max(1);
            let head = if folders == 1 { "Cannot move a folder into itself" } else { "Cannot move folders into themselves" };
            (Look::No, head.into(), format!("{to} is inside what you're dragging"))
        }
        Verdict::Archive => (Look::No, "Destination is read-only".into(), "Archives can't be changed. Extract it first.".into()),
        Verdict::Locked => (Look::Locked, "Destination is read-only".into(), format!("You don't have permission to add files to {to}")),
        Verdict::NoLink => (Look::No, format!("Cannot make {} here", link_words().1), "Servers and archives don't take links".into()),
    }
}

/// What a link is called on this system: (one, many).
fn link_words() -> (&'static str, &'static str) {
    if cfg!(target_os = "macos") {
        ("alias", "aliases")
    } else if cfg!(windows) {
        ("shortcut", "shortcuts")
    } else {
        ("link", "links")
    }
}

/// "Make an alias of report.pdf in Documents", "Make 3 shortcuts in Desktop".
fn link_title(items: &[PathBuf], dirs: &[bool], to: &str) -> String {
    let (one, many) = link_words();
    match items {
        [_] => format!("Make {} {one} of {} in {to}", if one == "alias" { "an" } else { "a" }, noun(items, dirs)),
        _ => format!("Make {} {many} in {to}", group(items.len() as u64)),
    }
}

/// Every item is already in `dest`: a copy there is a duplicate.
fn in_place(items: &[PathBuf], dest: &Path) -> bool {
    !items.is_empty() && items.iter().all(|s| s.parent() == Some(dest))
}

/// What the menu after a right-button drop offers: each operation that can be done here, with
/// its wording, and which one a plain drop would have done (shown first and in bold). Empty when
/// nothing can go here (into itself, an archive, a folder that can't be written to).
pub(super) fn choices(items: &[PathBuf], dest: &Path, plain: DropOp, writable: Option<bool>) -> Vec<(DropOp, String)> {
    let can = |op| judge(items, dest, op, writable) == Verdict::Go(op);
    let here = in_place(items, dest);
    let remote_to = crate::fsys::remote::is_remote(dest);
    let remote_from = items.iter().any(|p| crate::fsys::remote::is_remote(p));
    let mut out = Vec::new();
    if can(DropOp::Move) {
        out.push((DropOp::Move, "Move here".to_string()));
    }
    // A duplicate on a server isn't offered: the transfer queue doesn't name copies.
    if can(DropOp::Copy) && !(here && (remote_to || remote_from)) {
        let words = if here {
            "Create a copy here"
        } else if remote_to && !remote_from {
            "Upload here"
        } else if remote_from && !remote_to {
            "Download here"
        } else {
            "Copy here"
        };
        out.push((DropOp::Copy, words.to_string()));
    }
    if can(DropOp::Link) {
        let (one, many) = link_words();
        out.push((DropOp::Link, format!("Make {} here", if items.len() == 1 { capital_a(one) } else { many.to_string() })));
    }
    if let Some(i) = out.iter().position(|(op, _)| *op == plain) {
        let first = out.remove(i);
        out.insert(0, first);
    }
    out
}

/// "an alias", "a shortcut".
fn capital_a(one: &str) -> String {
    format!("{} {one}", if one == "alias" { "an" } else { "a" })
}

/// The card for a right-button drag: the menu's first choice, and that letting go asks.
fn right_wording(items: &[PathBuf], dirs: &[bool], dest: &Path, choices: &[(DropOp, String)]) -> (Look, String, String) {
    let op = choices[0].0;
    let (look, title, _) = wording(items, dirs, dest, Verdict::Go(op));
    let hint = if choices.len() == 1 { "Let go to confirm".to_string() } else { "Let go to choose what to do".to_string() };
    (look, title, hint)
}

/// The drag is with the right (secondary) button: it's held, or was let go this frame.
pub(super) fn right_button(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.pointer.secondary_down() || i.pointer.secondary_released())
}

/// "Hold Ctrl to copy" from "hold Ctrl to copy".
fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// A thing shown on the card: a ready thumbnail, or a type icon.
pub(super) enum Face {
    Pic(egui::TextureHandle),
    Icon { is_dir: bool, ext: String },
}

/// The drag under way.
struct Session {
    /// The payload it's for (its address), so a new drag starts a new card.
    key: usize,
    count: usize,
    /// A single folder.
    folder: bool,
    /// "report.pdf", "3 folders"…
    what: String,
    size: Option<u64>,
    faces: Vec<Face>,
    /// When the items were picked up, for the lift.
    born: f64,
}

/// The card after the drag has ended, fading out: dropped (gliding into the target) or
/// cancelled (fading where it is).
struct Leaving {
    session: Session,
    offer: Option<Offer>,
    pointer: Pos2,
    since: f64,
    into: Option<Pos2>,
}

/// What a drop target offered this frame.
struct Offer {
    rect: Rect,
    clip: Rect,
    look: Look,
    title: String,
    hint: String,
    /// How far the target is to opening by itself (0 to 1), for the ring on it.
    ring: Option<f32>,
}

/// The shared drag state (see the module notes).
#[derive(Default)]
pub(super) struct Drag {
    session: Option<Session>,
    /// Offered while drawing this frame; drawn at the start of the next.
    offer: Option<Offer>,
    /// The highlight as drawn: where it is, where it was when the target last changed, and when.
    glide: Option<(Rect, Rect, f64)>,
    /// Whether folders can be written to, found out off the UI thread (`None` while asking).
    writable: Arc<Mutex<HashMap<PathBuf, Option<bool>>>>,
    /// The folder the items are held over, since when, and whether it has opened already.
    spring: Option<(PathBuf, f64, bool)>,
    /// A folder that opened by itself, for the view it's in to go to (see [`Drag::take_open`]).
    open: Option<PathBuf>,
    /// What was drawn last frame: the offer and where the pointer was, for the card's exit.
    last: Option<(Option<Offer>, Pos2)>,
    leaving: Option<Leaving>,
    /// Files dragged in from another app: the items, which are folders, and their card.
    outside: Option<(Vec<PathBuf>, Vec<bool>, Session)>,
    /// Items let go with the right button, waiting for a choice from the menu by the pointer.
    menu: Option<DropMenu>,
}

/// The menu after a right-button drop (see the module notes).
struct DropMenu {
    items: Vec<PathBuf>,
    dest: PathBuf,
    at: Pos2,
    choices: Vec<(DropOp, String)>,
    /// When it opened, so the release that opened it doesn't close it.
    since: f64,
}

/// How long the card takes to lift, fan its stack out, settle into a target and fade when a
/// drag is cancelled, in seconds. All 0 when the system asks for less motion.
const LIFT: f64 = 0.12;
const FAN: f64 = 0.2;
const SETTLE: f64 = 0.18;
const FADE: f64 = 0.12;

/// How long the highlight takes to move to a new target, in seconds.
const GLIDE: f64 = 0.09;

impl Drag {
    /// Whether this user can add files to `dir`, if known yet; asks in the background once.
    /// Servers and archives aren't asked (their own rules apply).
    pub(super) fn writable(&self, dir: &Path, ctx: &egui::Context) -> Option<bool> {
        if crate::fsys::remote::is_remote(dir) || crate::fsys::archive::inside(dir) || !cfg!(unix) {
            return None;
        }
        let mut map = self.writable.lock().ok()?;
        if let Some(w) = map.get(dir) {
            return *w;
        }
        map.insert(dir.to_path_buf(), None);
        let (map, dir, ctx) = (self.writable.clone(), dir.to_path_buf(), ctx.clone());
        let _ = std::thread::Builder::new().name("drag-writable".into()).spawn(move || {
            let w = can_write(&dir);
            if let Ok(mut m) = map.lock() {
                m.insert(dir, w);
            }
            ctx.request_repaint();
        });
        None
    }

    /// Record what a drop on `rect` would do, for the highlight and the card.
    pub(super) fn offer(&mut self, ui: &egui::Ui, rect: Rect, look: Look, title: String, hint: String) {
        self.offer = Some(Offer { rect, clip: ui.clip_rect(), look, title, hint, ring: None });
    }

    /// Show how far the offered target is to opening by itself (0 to 1).
    pub(super) fn set_ring(&mut self, t: f32) {
        if let Some(o) = &mut self.offer {
            o.ring = Some(t.clamp(0.0, 1.0));
        }
    }

    /// A folder that opened while items were held over it: the view that drew it goes there.
    pub(super) fn take_open(&mut self) -> Option<PathBuf> {
        self.open.take()
    }

    /// Items held over `dest`: after [`SPRING`] it opens (once). Returns how far along it is.
    fn hold(&mut self, dest: &Path, now: f64) -> f32 {
        match &mut self.spring {
            Some((d, since, fired)) if d == dest => {
                if *fired {
                    return 1.0;
                }
                let t = ((now - *since) / SPRING) as f32;
                if t >= 1.0 {
                    *fired = true;
                    self.open = Some(dest.to_path_buf());
                }
                t.min(1.0)
            }
            _ => {
                self.spring = Some((dest.to_path_buf(), now, false));
                0.0
            }
        }
    }

    /// The drag has ended: the card settles into the target it was let go over, or fades out.
    fn end(&mut self, now: f64, cancelled: bool) {
        if let (Some(session), Some((offer, pointer))) = (self.session.take(), self.last.take())
            && !crate::motion::reduced()
        {
            let into = offer.as_ref().filter(|o| !cancelled && o.look.accepts()).map(|o| if o.rect.is_positive() { o.rect.center() } else { pointer });
            self.leaving = Some(Leaving { session, offer, pointer, since: now, into });
        }
        self.forget();
    }

    /// Clear the offer without a target (the pointer is over something that takes no drop).
    fn forget(&mut self) {
        self.last = None;
        self.session = None;
        self.offer = None;
        self.glide = None;
        self.spring = None;
        self.open = None;
        if let Ok(mut m) = self.writable.lock() {
            m.clear();
        }
    }
}

#[cfg(unix)]
fn can_write(dir: &Path) -> Option<bool> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: a valid NUL-terminated path.
    Some(unsafe { libc::access(c.as_ptr(), libc::W_OK) } == 0)
}

#[cfg(not(unix))]
fn can_write(_dir: &Path) -> Option<bool> {
    None
}

impl App {
    /// A folder (row, tab, crumb, sidebar entry) that takes dropped items: offers the drop while
    /// something hovers it, and returns the drop when it's let go (unless it can't go there).
    pub(super) fn folder_drop(&mut self, ui: &egui::Ui, resp: &egui::Response, dest: &Path) -> Option<fileops::Drop> {
        self.folder_drop_as(ui, resp, dest, Target::Folder)
    }

    /// [`Self::folder_drop`] for another kind of target (see [`Target`]).
    pub(super) fn folder_drop_as(&mut self, ui: &egui::Ui, resp: &egui::Response, dest: &Path, kind: Target) -> Option<fileops::Drop> {
        let items = resp.dnd_hover_payload::<DragItems>()?;
        self.files.drop_claimed = true;
        let right = right_button(ui.ctx());
        let op = dnd::op_for(&items.0, dest, drop_keys(ui), &self.drives);
        let v = judge(&items.0, dest, op, self.drag.writable(dest, ui.ctx()));
        // Back where they came from with the left button: just letting go. With the right
        // button it offers a copy here.
        if kind == Target::Background && v == Verdict::Same && !right {
            self.drag.offer = None;
            return None;
        }
        let v = self.offer_drop(ui, resp.rect, &items, dest, op, v, right);
        // Held over a folder: it opens after a moment, so items can go deeper without letting go.
        if kind == Target::Folder && v != Verdict::IntoSelf {
            let t = self.drag.hold(dest, ui.input(|i| i.time));
            if t < 1.0 {
                self.drag.set_ring(t);
                ui.ctx().request_repaint();
            }
        }
        let dropped = resp.dnd_release_payload::<DragItems>()?;
        self.let_go(ui, &dropped, dest, op, v, right)
    }

    /// Offer a drop on `rect`: the plain wording, or for a right-button drag what letting go will
    /// ask. Returns the verdict (a right-button drop back into the items' own folder can go:
    /// it's a copy).
    fn offer_drop(&mut self, ui: &egui::Ui, rect: Rect, items: &DragItems, dest: &Path, op: DropOp, v: Verdict, right: bool) -> Verdict {
        let choices = if right { choices(&items.0, dest, op, self.drag.writable(dest, ui.ctx())) } else { Vec::new() };
        let (look, title, hint) = if choices.is_empty() { wording(&items.0, &items.1, dest, v) } else { right_wording(&items.0, &items.1, dest, &choices) };
        self.drag.offer(ui, rect, look, title, hint);
        if choices.is_empty() { v } else { Verdict::Go(choices[0].0) }
    }

    /// Items let go on `dest`: with the right button, the menu of what to do; otherwise as
    /// [`Self::dropped`].
    fn let_go(&mut self, ui: &egui::Ui, items: &DragItems, dest: &Path, op: DropOp, v: Verdict, right: bool) -> Option<fileops::Drop> {
        if right {
            let choices = choices(&items.0, dest, op, self.drag.writable(dest, ui.ctx()));
            let at = ui.ctx().pointer_latest_pos()?;
            if !choices.is_empty() {
                self.drag.menu = Some(DropMenu { items: items.0.clone(), dest: dest.to_path_buf(), at, choices, since: ui.input(|i| i.time) });
            }
            return None;
        }
        self.dropped(items.0.clone(), dest, v)
    }

    /// A drop target with its own idea of when it's let go (a favourite in the sidebar): offers
    /// the drop, and returns what to do once `released`.
    pub(super) fn custom_drop(&mut self, ui: &egui::Ui, rect: Rect, items: &DragItems, dest: &Path, released: bool) -> Option<fileops::Drop> {
        let right = right_button(ui.ctx());
        let op = dnd::op_for(&items.0, dest, drop_keys(ui), &self.drives);
        let v = judge(&items.0, dest, op, self.drag.writable(dest, ui.ctx()));
        let v = self.offer_drop(ui, rect, items, dest, op, v, right);
        if !released || !(right || matches!(v, Verdict::Go(_))) {
            return None;
        }
        egui::DragAndDrop::clear_payload(ui.ctx());
        self.let_go(ui, items, dest, op, v, right)
    }

    /// The menu after a right-button drop, by where the items were let go; does what's picked.
    fn drop_menu(&mut self, ctx: &egui::Context) {
        let Some(m) = &self.drag.menu else { return };
        let now = ctx.input(|i| i.time);
        let since = m.since;
        let mut picked = None;
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let area = egui::Area::new(egui::Id::new("drop-menu")).order(egui::Order::Foreground).fixed_pos(m.at + vec2(2.0, 2.0)).constrain(true);
        let r = area.show(ctx, |ui| {
            egui::Frame::menu(ui.style()).show(ui, |ui| {
                ui.set_width(180.0);
                // Buttons as in a menu: no frame until hovered.
                ui.style_mut().visuals.button_frame = false;
                for (i, (op, words)) in m.choices.iter().enumerate() {
                    let text = egui::RichText::new(words.as_str());
                    // What a plain drop would have done, in bold, as in Explorer.
                    let text = if i == 0 { text.strong() } else { text };
                    if ui.add(egui::Button::new(text).min_size(vec2(ui.available_width(), 0.0))).clicked() {
                        picked = Some(*op);
                    }
                }
                ui.separator();
                if ui.add(egui::Button::new("Cancel").min_size(vec2(ui.available_width(), 0.0))).clicked() {
                    close = true;
                }
            });
        });
        // A press anywhere else closes it (not the release that opened it).
        let pressed_away = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !r.response.rect.contains(p)));
        if pressed_away && now > since {
            close = true;
        }
        if let Some(op) = picked {
            let m = self.drag.menu.take().expect("menu shown");
            match op {
                DropOp::Link => self.make_links(m.items, m.dest),
                op => self.files_transfer(m.items, m.dest, op),
            }
        } else if close {
            self.drag.menu = None;
        }
    }

    /// A drop let go: links are made here; moves and copies go back to the view.
    fn dropped(&mut self, items: Vec<PathBuf>, dest: &Path, v: Verdict) -> Option<fileops::Drop> {
        match v {
            Verdict::Go(DropOp::Link) => {
                self.make_links(items, dest.to_path_buf());
                None
            }
            Verdict::Go(op) => Some((items, dest.to_path_buf(), op)),
            _ => None,
        }
    }

    /// Make a link to each item in `dest`, in the background; Undo removes them.
    pub(super) fn make_links(&mut self, items: Vec<PathBuf>, dest: PathBuf) {
        if self.busy_note() {
            return;
        }
        let (one, many) = link_words();
        let to = dnd::folder_name(&dest);
        let label = if items.len() == 1 { format!("Making {one} in {to}") } else { format!("Making {} {many} in {to}", items.len()) };
        let rec = self.ops.record();
        self.run_op_select(label, move || {
            let mut made = Vec::new();
            let mut errors = Vec::new();
            for p in &items {
                match crate::transfer::make_link(p, &dest) {
                    Ok(at) => {
                        rec.lock().unwrap().push(crate::transfer::Step::Created(at.clone()));
                        made.push(at);
                    }
                    Err(e) => errors.push(e),
                }
            }
            let note = match made.len() {
                0 => None,
                1 => Some(format!("Made {} {one} in {to}.", if one == "alias" { "an" } else { "a" })),
                n => Some(format!("Made {n} {many} in {to}.")),
            };
            let r = match (errors.is_empty(), note) {
                (true, note) => Ok(note),
                (false, Some(note)) => Err(format!("{note} {}", errors.join(" "))),
                (false, None) => Err(errors.join(" ")),
            };
            (r, made.clone(), Vec::new())
        });
    }

    /// A drop target that isn't a widget of its own: a treemap tile or a sunburst segment. `rect`
    /// is where to draw the highlight (`Rect::NOTHING` for none: the caller outlines it). Call
    /// only while the pointer is over it. Folders here don't open by themselves; the map zooms.
    pub(super) fn area_drop(&mut self, ui: &egui::Ui, rect: Rect, dest: &Path) -> Option<fileops::Drop> {
        let items = egui::DragAndDrop::payload::<DragItems>(ui.ctx())?;
        let right = right_button(ui.ctx());
        let op = dnd::op_for(&items.0, dest, drop_keys(ui), &self.drives);
        let v = judge(&items.0, dest, op, self.drag.writable(dest, ui.ctx()));
        let v = self.offer_drop(ui, rect, &items, dest, op, v, right);
        if !ui.input(|i| i.pointer.any_released()) {
            return None;
        }
        let items = egui::DragAndDrop::take_payload::<DragItems>(ui.ctx())?;
        self.let_go(ui, &items, dest, op, v, right)
    }

    /// The offer this frame, if any, and whether it takes the drop (for a target that draws its
    /// own highlight).
    pub(super) fn offered(&self) -> Option<Look> {
        self.drag.offer.as_ref().map(|o| o.look)
    }

    /// Once a frame: keep the card's session in step with the drag, cancel it on Escape, and draw
    /// the highlight and the card (from what was offered last frame).
    pub(super) fn drag_frame(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let dark = ctx.global_style().visuals.dark_mode;
        let look = self.view().drag_look;
        self.draw_leaving(ctx, now, dark, look);
        self.outside_drop(ctx, now, dark, look);
        self.drop_menu(ctx);
        let Some(items) = egui::DragAndDrop::payload::<DragItems>(ctx) else {
            if self.drag.session.is_some() {
                self.drag.end(now, false);
            }
            return;
        };
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            egui::DragAndDrop::clear_payload(ctx);
            self.drag.end(now, true);
            return;
        }
        let key = Arc::as_ptr(&items) as usize;
        if self.drag.session.as_ref().is_none_or(|s| s.key != key) {
            let faces = items.0.iter().zip(&items.1).take(3).map(|(p, &d)| self.face_of(p, d)).collect();
            self.drag.session = Some(Session { key, count: items.0.len(), folder: items.1 == [true], what: noun(&items.0, &items.1), size: items.2, faces, born: now });
            self.drag.glide = None;
            self.drag.leaving = None;
        }
        let offer = self.drag.offer.take();
        // Off the folder that was opening: start again next time.
        if offer.as_ref().is_none_or(|o| o.ring.is_none()) && self.drag.spring.as_ref().is_some_and(|s| !s.2) {
            self.drag.spring = None;
        }
        let reduced = crate::motion::reduced();
        let Some(pointer) = ctx.pointer_latest_pos() else { return };
        // Over a target that takes the drop: the highlight, gliding from the last one.
        match &offer {
            Some(o) if o.look.accepts() && o.rect.is_positive() && look != DragLook::System => {
                let target = o.rect.shrink(1.0);
                let (from, to, since) = match self.drag.glide {
                    Some((from, to, since)) if to == target => (from, to, since),
                    Some((from, to, since)) => {
                        // Where it had got to, so a quick change doesn't jump.
                        let t = (((now - since) / GLIDE).clamp(0.0, 1.0)) as f32;
                        let at = Rect::from_min_max(from.min.lerp(to.min, ease(t)), from.max.lerp(to.max, ease(t)));
                        (at, target, now)
                    }
                    None => (target, target, now - GLIDE),
                };
                let since = if reduced { now - GLIDE } else { since };
                self.drag.glide = Some((from, to, since));
                let t = (((now - since) / GLIDE).clamp(0.0, 1.0)) as f32;
                if t < 1.0 {
                    ctx.request_repaint();
                }
                let r = Rect::from_min_max(from.min.lerp(to.min, ease(t)), from.max.lerp(to.max, ease(t)));
                let c = o.look.colour(dark);
                let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("drag-target"))).with_clip_rect(o.clip);
                painter.rect_filled(r, style::RADIUS as f32, c.gamma_multiply(if dark { 0.16 } else { 0.12 }));
                painter.rect_stroke(r, style::RADIUS as f32, Stroke::new(1.5, c), egui::StrokeKind::Inside);
            }
            _ => self.drag.glide = None,
        }
        ctx.set_cursor_icon(offer.as_ref().map_or(egui::CursorIcon::Grabbing, |o| o.look.cursor()));
        let Some(s) = &self.drag.session else { return };
        // Picked up: the card rises into place and its stack fans out.
        let age = now - s.born;
        let (lift, fan) = if reduced { (1.0, 1.0) } else { (ease((age / LIFT).min(1.0) as f32), ease((age / FAN).min(1.0) as f32)) };
        let mut painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("drag-card")));
        painter.set_opacity(lift);
        draw_any(&painter, &mut self.icons, look, s, offer.as_ref(), pointer + vec2(0.0, 6.0 * (1.0 - lift)), fan, ctx.content_rect(), dark);
        self.drag.last = Some((offer, pointer));
        ctx.request_repaint();
    }

    /// Files dragged in from Finder, Explorer or another app. The system doesn't say where the
    /// pointer is until they're let go, so they go into the folder shown: the focused pane in Files
    /// and Remote, the file manager in Storage Analysis (AI Models' Ask AI takes them itself).
    /// They're copied, as the keys held can't be known either; a server folder gets an upload.
    fn outside_drop(&mut self, ctx: &egui::Context, now: f64, dark: bool, look: DragLook) {
        let (hover, dropped) = ctx.input(|i| {
            (
                i.raw.hovered_files.iter().filter_map(|f| f.path.clone()).filter(|p| p.is_absolute()).collect::<Vec<_>>(),
                i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| p.is_absolute()).collect::<Vec<_>>(),
            )
        });
        if hover.is_empty() && dropped.is_empty() {
            self.drag.outside = None;
            return;
        }
        let Some((dest, rect)) = self.outside_target() else {
            self.drag.outside = None;
            return;
        };
        let items = if dropped.is_empty() { hover } else { dropped.clone() };
        if self.drag.outside.as_ref().is_none_or(|o| o.0 != items) {
            // Looked at once per drag, not every frame.
            let dirs: Vec<bool> = items.iter().enumerate().map(|(i, p)| i < 200 && p.is_dir()).collect();
            let faces = items.iter().zip(&dirs).take(3).map(|(p, &d)| self.face_of(p, d)).collect();
            let session = Session { key: 0, count: items.len(), folder: dirs == [true], what: noun(&items, &dirs), size: None, faces, born: now };
            self.drag.outside = Some((items.clone(), dirs, session));
        }
        let Some((items, dirs, _)) = &self.drag.outside else { return };
        let v = judge(items, &dest, DropOp::Copy, self.drag.writable(&dest, ctx));
        let (l, title, hint) = wording(items, dirs, &dest, v);
        let hint = if l.accepts() { "Dropped here, they're copied into the folder shown".to_string() } else { hint };
        if !dropped.is_empty() {
            self.drag.outside = None;
            match v {
                Verdict::Go(_) => self.transfer(dropped, dest, true),
                _ => self.ops.notice = Some((format!("{title}. {hint}."), true)),
            }
            return;
        }
        if look != DragLook::System && l.accepts() {
            let c = l.colour(dark);
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("drag-target")));
            let r = rect.shrink(2.0);
            painter.rect_filled(r, style::RADIUS as f32, c.gamma_multiply(if dark { 0.12 } else { 0.08 }));
            painter.rect_stroke(r, style::RADIUS as f32, Stroke::new(2.0, c), egui::StrokeKind::Inside);
        }
        let offer = Offer { rect, clip: rect, look: l, title, hint, ring: None };
        let Some((_, _, s)) = &self.drag.outside else { return };
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("drag-card")));
        // In the middle of the folder, where it's seen whatever the pointer is doing.
        let at = rect.center() - vec2(120.0, 30.0);
        draw_any(&painter, &mut self.icons, look, s, Some(&offer), at, 1.0, ctx.content_rect(), dark);
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }

    /// Where files from another app go, and the area that stands for it.
    fn outside_target(&self) -> Option<(PathBuf, Rect)> {
        match self.files.prefs.workspace {
            files::Workspace::Files | files::Workspace::Remote => {
                let rect = *self.files.pane_shown.get(self.files.focus).or(self.files.pane_shown.first())?;
                Some((self.files.here().dir()?.to_path_buf(), rect))
            }
            files::Workspace::Analysis => {
                let rect = self.browser.rect?;
                self.shown_tree()?;
                Some((self.full_path(&self.browser.folder), rect))
            }
            _ => None,
        }
    }

    /// The card of a drag that has just ended: gliding into the folder it was dropped on and
    /// shrinking away, or fading where it was let go.
    fn draw_leaving(&mut self, ctx: &egui::Context, now: f64, dark: bool, look: DragLook) {
        let Some(l) = &self.drag.leaving else { return };
        let span = if l.into.is_some() { SETTLE } else { FADE };
        let t = ((now - l.since) / span) as f32;
        if t >= 1.0 {
            self.drag.leaving = None;
            return;
        }
        let e = ease(t);
        let at = match l.into {
            Some(c) => l.pointer.lerp(c, e * 0.85),
            None => l.pointer + vec2(0.0, 4.0 * e),
        };
        let mut painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("drag-card")));
        painter.set_opacity(1.0 - e);
        draw_any(&painter, &mut self.icons, look, &l.session, l.offer.as_ref(), at, 1.0 - 0.6 * e, ctx.content_rect(), dark);
        ctx.request_repaint();
    }

    /// What the card shows for an item: a thumbnail one of the caches already holds, or the
    /// type's icon. Never starts making a thumbnail.
    fn face_of(&self, path: &Path, is_dir: bool) -> Face {
        if !is_dir
            && let Some(t) = self.files.thumbs.any_tex(path).or_else(|| self.tile_prev.any_tex(path))
        {
            return Face::Pic(t);
        }
        let ext = if is_dir { String::new() } else { path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default() };
        Face::Icon { is_dir, ext }
    }
}

/// The keys held for a drop: as they were when the button was let go, if it was let go this
/// frame (keys let go straight after the button, in the same frame, don't change the drop).
pub(super) fn drop_keys(ui: &egui::Ui) -> egui::Modifiers {
    ui.input(|i| {
        i.events
            .iter()
            .rev()
            .find_map(|e| match e {
                egui::Event::PointerButton { pressed: false, modifiers, .. } => Some(*modifiers),
                _ => None,
            })
            .unwrap_or(i.modifiers)
    })
}

/// A ring filling clockwise from the top as a held folder gets ready to open.
fn draw_ring(painter: &egui::Painter, c: Pos2, rad: f32, t: f32, colour: Color32) {
    painter.circle_stroke(c, rad, Stroke::new(2.0, colour.gamma_multiply(0.25)));
    let n = (t * 32.0).ceil().max(2.0) as usize;
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| {
            let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * t * i as f32 / n as f32;
            c + vec2(a.cos(), a.sin()) * rad
        })
        .collect();
    painter.add(egui::Shape::line(pts, Stroke::new(2.0, colour)));
}

/// While items are dragged near an edge of the scroll area `ui` draws in, scroll it, faster the
/// closer they get. Call from inside the scroll area's contents.
pub(super) fn edge_scroll(ui: &egui::Ui) {
    if !egui::DragAndDrop::has_payload_of_type::<DragItems>(ui.ctx()) {
        return;
    }
    let Some(p) = ui.ctx().pointer_latest_pos() else { return };
    let r = ui.clip_rect();
    if !r.contains(p) {
        return;
    }
    const BAND: f32 = 28.0;
    let dt = ui.input(|i| i.stable_dt).min(0.05);
    let speed = |d: f32| ((BAND - d) / BAND).clamp(0.0, 1.0).powi(2) * 1100.0 * dt;
    let mut delta = Vec2::ZERO;
    let (top, bottom, left, right) = (p.y - r.top(), r.bottom() - p.y, p.x - r.left(), r.right() - p.x);
    if top < BAND {
        delta.y = speed(top);
    } else if bottom < BAND {
        delta.y = -speed(bottom);
    }
    if left < BAND {
        delta.x = speed(left);
    } else if right < BAND {
        delta.x = -speed(right);
    }
    if delta != Vec2::ZERO {
        ui.scroll_with_delta(delta);
        ui.ctx().request_repaint();
    }
}

fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t) * (1.0 - t)
}

/// Where a box of `size` goes by the pointer: below and right, flipped when it would leave the
/// window, so it never covers the target under the pointer.
fn place(pointer: Pos2, size: Vec2, screen: Rect) -> Rect {
    let mut min = pointer + vec2(18.0, 20.0);
    if min.x + size.x > screen.right() - 4.0 {
        min.x = pointer.x - 14.0 - size.x;
    }
    if min.y + size.y > screen.bottom() - 4.0 {
        min.y = pointer.y - 14.0 - size.y;
    }
    Rect::from_min_size(min, size)
}

fn card_fill(dark: bool) -> Color32 {
    let p = if dark { style::DARK } else { style::LIGHT };
    let c = if dark { p.chrome } else { p.paper };
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 240)
}

fn shadow(painter: &egui::Painter, r: Rect, radius: f32, dark: bool) {
    let s = egui::Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(if dark { 110 } else { 55 }) };
    painter.add(s.as_shape(r, egui::CornerRadius::same(radius as u8)));
}

/// One item's picture or icon in `r`.
fn draw_face(painter: &egui::Painter, icons: &mut crate::icons::Icons, face: &Face, r: Rect, dark: bool, tile: bool) {
    let pal = if dark { style::DARK } else { style::LIGHT };
    if tile {
        painter.rect_filled(r, 6.0, pal.paper);
        painter.rect_stroke(r, 6.0, Stroke::new(1.0, pal.hairline), egui::StrokeKind::Inside);
    }
    match face {
        Face::Pic(t) => {
            let size = t.size_vec2();
            let inner = if tile { r.shrink(3.0) } else { r };
            let scale = (inner.width() / size.x).min(inner.height() / size.y);
            let fit = Rect::from_center_size(inner.center(), size * scale);
            let shape = egui::epaint::RectShape::filled(fit, egui::CornerRadius::same(4), Color32::WHITE).with_texture(t.id(), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)));
            painter.add(shape);
        }
        Face::Icon { is_dir, ext } => {
            let inner = if tile { r.shrink(r.width() * 0.18) } else { r };
            icons.paint_on(painter, inner, *is_dir, ext, pal.weak);
        }
    }
}

/// The operation's sign in a small coloured disc.
fn draw_sign(painter: &egui::Painter, centre: Pos2, rad: f32, look: Look, dark: bool) {
    let c = look.colour(dark);
    painter.circle_filled(centre, rad, c);
    let w = Color32::WHITE;
    let r = Rect::from_center_size(centre, Vec2::splat(rad * 1.25));
    let st = Stroke::new((rad * 0.2).max(1.4), w);
    match look {
        Look::Move => kit::icons::paint(painter, r, Icon::ArrowRight, w),
        Look::Copy => kit::icons::paint(painter, r, Icon::Plus, w),
        Look::Upload => kit::icons::paint(painter, r, Icon::ArrowUp, w),
        Look::Download => {
            let (t, b) = (pos2(centre.x, r.top() + 1.0), pos2(centre.x, r.bottom() - 1.0));
            painter.line_segment([t, b], st);
            let a = rad * 0.42;
            painter.line_segment([b, b + vec2(-a, -a)], st);
            painter.line_segment([b, b + vec2(a, -a)], st);
        }
        Look::Other => kit::icons::paint(painter, r, Icon::Pin, w),
        Look::No => {
            let rr = rad * 0.55;
            painter.circle_stroke(centre, rr, st);
            let d = rr * std::f32::consts::FRAC_1_SQRT_2;
            painter.line_segment([centre + vec2(-d, d), centre + vec2(d, -d)], st);
        }
        Look::Locked => kit::icons::paint(painter, r, Icon::Lock, w),
        Look::Link => {
            // The alias arrow: up from the bottom left, then bending to the right.
            let a = rad * 0.5;
            let p = |x: f32, y: f32| centre + vec2(x * a, y * a);
            painter.add(egui::Shape::line(vec![p(-0.8, 0.9), p(-0.8, 0.1), p(-0.35, -0.5), p(0.85, -0.5)], st));
            painter.line_segment([p(0.85, -0.5), p(0.4, -0.95)], st);
            painter.line_segment([p(0.85, -0.5), p(0.4, -0.05)], st);
        }
    }
}

/// The card in the chosen look.
#[allow(clippy::too_many_arguments)]
fn draw_any(painter: &egui::Painter, icons: &mut crate::icons::Icons, look: DragLook, s: &Session, offer: Option<&Offer>, pointer: Pos2, fan: f32, screen: Rect, dark: bool) {
    match look {
        DragLook::Enhanced => draw_card(painter, icons, s, offer, pointer, fan, screen, dark),
        DragLook::Minimal => draw_pill(painter, icons, s, offer, pointer, screen, dark),
        DragLook::System => {
            if let Some(o) = offer {
                draw_plain(painter, &o.title, pointer, screen, dark);
            }
        }
    }
}

/// The Enhanced card: a stack of up to three items, a count badge, and what a drop will do.
#[allow(clippy::too_many_arguments)]
fn draw_card(painter: &egui::Painter, icons: &mut crate::icons::Icons, s: &Session, offer: Option<&Offer>, pointer: Pos2, fan_t: f32, screen: Rect, dark: bool) {
    let pal = if dark { style::DARK } else { style::LIGHT };
    let face = 42.0;
    let fan = 7.0;
    let spread = fan * fan_t;
    let layers = s.faces.len().max(1);
    let stack_w = face + fan * (layers - 1) as f32;
    let what = s.what.clone();
    let sub = match (s.size, s.count) {
        (Some(b), 1) => scan::human(b),
        (Some(b), _) => format!("{what}  ·  {}", scan::human(b)),
        (None, 1) if s.folder => "1 folder".into(),
        (None, 1) => "1 file".into(),
        (None, _) => what.clone(),
    };
    let (title, line2, hint, look) = match offer {
        Some(o) => (o.title.clone(), sub, o.hint.clone(), Some(o.look)),
        None => (what.clone(), s.size.map(|b| scan::human(b)).unwrap_or_default(), "Drop on a folder".to_string(), None),
    };
    let title_g = painter.layout_no_wrap(clip_text(&title, 46), FontId::proportional(13.0), pal.strong);
    let line2_g = painter.layout_no_wrap(line2, FontId::proportional(11.5), pal.text);
    let hint_g = painter.layout_no_wrap(clip_text(&hint, 56), FontId::proportional(11.0), pal.weak);
    let sign = if look.is_some() { 25.0 } else { 0.0 };
    let text_w = (title_g.size().x + sign).max(line2_g.size().x).max(hint_g.size().x);
    let pad = 9.0;
    let h = (face + fan * (layers - 1) as f32).max(title_g.size().y + line2_g.size().y + hint_g.size().y + 6.0) + pad * 2.0;
    let size = vec2(pad + stack_w + 11.0 + text_w + pad + 3.0, h);
    let r = place(pointer, size, screen);
    shadow(painter, r, 9.0, dark);
    painter.rect_filled(r, 9.0, card_fill(dark));
    painter.rect_stroke(r, 9.0, Stroke::new(1.0, pal.hairline), egui::StrokeKind::Inside);
    // The operation's colour down the left edge.
    if let Some(l) = look {
        let edge = Rect::from_min_max(r.min, pos2(r.left() + 3.0, r.bottom()));
        painter.rect_filled(edge, egui::CornerRadius { nw: 9, sw: 9, ne: 0, se: 0 }, l.colour(dark));
    }
    // The stack: the first item in front, the others fanned behind it, up and to the right.
    let base = pos2(r.left() + pad + 3.0, r.center().y - face / 2.0 + fan * (layers - 1) as f32 / 2.0);
    for (k, f) in s.faces.iter().enumerate().rev() {
        let fr = Rect::from_min_size(base + vec2(spread * k as f32, -spread * k as f32), Vec2::splat(face));
        if k > 0 {
            shadow(painter, fr, 6.0, dark);
        }
        draw_face(painter, icons, f, fr, dark, true);
    }
    if s.count > 1 {
        let n = group(s.count as u64);
        let g = painter.layout_no_wrap(n, FontId::proportional(10.5), Color32::WHITE);
        let w = (g.size().x + 10.0).max(18.0);
        let front = Rect::from_min_size(base, Vec2::splat(face));
        let br = Rect::from_center_size(pos2(front.right() + spread * (layers - 1) as f32 - 2.0, base.y - spread * (layers - 1) as f32 + 1.0), vec2(w, 18.0));
        painter.rect_filled(br, 9.0, look.unwrap_or(Look::Move).colour(dark));
        painter.rect_stroke(br, 9.0, Stroke::new(1.5, card_fill(dark)), egui::StrokeKind::Outside);
        painter.galley(br.center() - g.size() / 2.0, g, Color32::WHITE);
    }
    // The words.
    let x = r.left() + pad + 3.0 + stack_w + 11.0;
    let total = title_g.size().y + line2_g.size().y + hint_g.size().y + 4.0;
    let mut y = r.center().y - total / 2.0;
    if let Some(l) = look {
        let c = pos2(x + 10.0, y + title_g.size().y / 2.0);
        draw_sign(painter, c, 8.0, l, dark);
        // The folder under the pointer is about to open: a ring fills round the sign.
        if let Some(t) = offer.and_then(|o| o.ring).filter(|t| *t > 0.05) {
            draw_ring(painter, c, 10.5, t, l.colour(dark));
        }
    }
    let th = title_g.size().y;
    painter.galley(pos2(x + sign, y), title_g, if look.is_some_and(|l| !l.accepts()) { look.unwrap().colour(dark) } else { pal.strong });
    y += th + 2.0;
    let lh = line2_g.size().y;
    painter.galley(pos2(x, y), line2_g, pal.text);
    y += lh + 2.0;
    painter.galley(pos2(x, y), hint_g, pal.weak);
}

/// The Minimal look: a small icon and one line, in the operation's colour.
fn draw_pill(painter: &egui::Painter, icons: &mut crate::icons::Icons, s: &Session, offer: Option<&Offer>, pointer: Pos2, screen: Rect, dark: bool) {
    let pal = if dark { style::DARK } else { style::LIGHT };
    let (text, look) = match offer {
        Some(o) => (o.title.clone(), Some(o.look)),
        None => (s.what.clone(), None),
    };
    let g = painter.layout_no_wrap(clip_text(&text, 56), FontId::proportional(12.5), if look.is_some() { Color32::WHITE } else { pal.strong });
    let icon = 16.0;
    let size = vec2(6.0 + icon + 6.0 + g.size().x + 9.0, g.size().y.max(icon) + 8.0);
    let r = place(pointer, size, screen);
    let bg = look.map_or(card_fill(dark), |l| l.colour(dark).gamma_multiply(0.94));
    shadow(painter, r, 6.0, dark);
    painter.rect_filled(r, 6.0, bg);
    if look.is_none() {
        painter.rect_stroke(r, 6.0, Stroke::new(1.0, pal.hairline), egui::StrokeKind::Inside);
    }
    if let Some(f) = s.faces.first() {
        draw_face(painter, icons, f, Rect::from_min_size(pos2(r.left() + 6.0, r.center().y - icon / 2.0), Vec2::splat(icon)), dark, false);
    }
    if let Some(t) = offer.and_then(|o| o.ring).filter(|t| *t > 0.05) {
        draw_ring(painter, pos2(r.left() + 6.0 + icon / 2.0, r.center().y), icon / 2.0 + 3.0, t, Color32::WHITE);
    }
    painter.galley(pos2(r.left() + 6.0 + icon + 6.0, r.center().y - g.size().y / 2.0), g, Color32::WHITE);
}

/// The System look: the pointer shape does the work; the destination in a plain tooltip.
fn draw_plain(painter: &egui::Painter, text: &str, pointer: Pos2, screen: Rect, dark: bool) {
    let pal = if dark { style::DARK } else { style::LIGHT };
    let g = painter.layout_no_wrap(clip_text(text, 60), FontId::proportional(12.5), pal.text);
    let r = place(pointer, g.size() + vec2(12.0, 6.0), screen);
    painter.rect_filled(r, 4.0, pal.paper);
    painter.rect_stroke(r, 4.0, Stroke::new(1.0, pal.hairline), egui::StrokeKind::Inside);
    painter.galley(r.min + vec2(6.0, 3.0), g, pal.text);
}

/// `text` cut to `n` characters with an ellipsis, so a long name can't stretch the card across
/// the window.
fn clip_text(text: &str, n: usize) -> String {
    if text.chars().count() <= n { text.to_string() } else { format!("{}…", text.chars().take(n - 1).collect::<String>()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn judges_specific_reasons() {
        let a = vec![p("/x/a"), p("/x/b.txt")];
        assert_eq!(judge(&a, Path::new("/x"), DropOp::Move, None), Verdict::Same);
        assert_eq!(judge(&a, Path::new("/x"), DropOp::Copy, None), Verdict::Go(DropOp::Copy));
        assert_eq!(judge(&a, Path::new("/x/a/deep"), DropOp::Move, None), Verdict::IntoSelf);
        assert_eq!(judge(&a, Path::new("/x/a"), DropOp::Copy, None), Verdict::IntoSelf);
        assert_eq!(judge(&a, Path::new("/y"), DropOp::Move, Some(false)), Verdict::Locked);
        assert_eq!(judge(&a, Path::new("/y"), DropOp::Move, Some(true)), Verdict::Go(DropOp::Move));
    }

    #[test]
    fn nouns_count_kinds() {
        assert_eq!(noun(&[p("/x/report.pdf")], &[false]), "report.pdf");
        assert_eq!(noun(&[p("/a"), p("/b"), p("/c")], &[true, true, true]), "3 folders");
        assert_eq!(noun(&[p("/a"), p("/b")], &[false, false]), "2 files");
        assert_eq!(noun(&[p("/a"), p("/b")], &[true, false]), "2 items");
    }

    #[test]
    fn wording_is_specific() {
        let items = vec![p("/x/a"), p("/x/b")];
        let dirs = [true, true];
        let (l, t, _) = wording(&items, &dirs, Path::new("/home/Projects"), Verdict::Go(DropOp::Move));
        assert_eq!((l, t.as_str()), (Look::Move, "Move 2 folders to Projects"));
        let (l, t, _) = wording(&items, &dirs, Path::new("/x"), Verdict::Same);
        assert_eq!((l, t.as_str()), (Look::No, "Already in this folder"));
        let (_, t, _) = wording(&items[..1], &dirs[..1], Path::new("/x/a/b"), Verdict::IntoSelf);
        assert_eq!(t, "Cannot move a folder into itself");
        let (l, t, _) = wording(&items, &dirs, Path::new("/srv"), Verdict::Locked);
        assert_eq!((l, t.as_str()), (Look::Locked, "Destination is read-only"));
    }

    #[test]
    fn right_drops_offer_a_copy_in_place() {
        let items = vec![p("/x/Photos")];
        let ops = |dest: &str, plain| choices(&items, Path::new(dest), plain, Some(true));
        // Back into its own folder: a duplicate (or a link), no move.
        let here = ops("/x", DropOp::Move);
        assert_eq!(here[0], (DropOp::Copy, "Create a copy here".to_string()));
        assert!(here.iter().all(|(op, _)| *op != DropOp::Move));
        // Elsewhere: what a plain drop does comes first.
        let there = ops("/y", DropOp::Copy);
        assert_eq!(there[0], (DropOp::Copy, "Copy here".to_string()));
        assert!(there.iter().any(|(op, w)| *op == DropOp::Move && w == "Move here"));
        // Nowhere to go: into itself, or a folder that can't be written to.
        assert!(ops("/x/Photos/2024", DropOp::Move).is_empty());
        assert!(choices(&items, Path::new("/y"), DropOp::Move, Some(false)).is_empty());
        let (l, t, _) = wording(&items, &[true], Path::new("/x"), Verdict::Go(DropOp::Copy));
        assert_eq!((l, t.as_str()), (Look::Copy, "Create a copy of Photos here"));
    }

    #[test]
    fn held_folders_open_once() {
        let mut d = Drag::default();
        let a = Path::new("/x/a");
        assert_eq!(d.hold(a, 10.0), 0.0);
        assert!(d.hold(a, 10.4) < 1.0 && d.take_open().is_none());
        assert_eq!(d.hold(a, 10.0 + SPRING), 1.0);
        assert_eq!(d.take_open().as_deref(), Some(a));
        // Still held there: it doesn't open again.
        d.hold(a, 12.0);
        assert!(d.take_open().is_none());
        // Another folder starts over.
        assert_eq!(d.hold(Path::new("/x/b"), 12.1), 0.0);
    }

    #[test]
    fn card_stays_on_screen() {
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let r = place(pos2(790.0, 590.0), vec2(200.0, 60.0), screen);
        assert!(screen.contains_rect(r));
        assert!(!r.contains(pos2(790.0, 590.0)), "never under the pointer");
    }
}
