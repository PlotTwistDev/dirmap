//! Previous and next file: one walk through a folder for every kind of preview.
//!
//! The preview pane, Quick Look (from Files or from the map) and the Storage Analysis preview
//! all step through files the same way, in the order the file list shows them (its sort, filter,
//! hidden-file setting and search results), never the treemap's spatial order. A scope narrows
//! the walk: every file, files Filescape can preview, files of the same kind as the one on show
//! (audio, images…), the same extension, or only the selected files.
//!
//! Stepping only moves the selection: it never rescans, re-lays out the map or reads anything
//! but names. The members of the walk are worked out once per folder, sort and scope (a cache
//! keyed on the order's identity), so the "24 of 430 files" counter costs nothing per frame
//! in folders of many thousands of files.

use super::*;
use crate::categories::Category;
use crate::kit::{self, Icon};

pub(super) use crate::settings::BrowseScope as Scope;

/// A step through the walk.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Step {
    Prev,
    Next,
    First,
    Last,
}

/// Which list the walk follows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Src {
    /// The Files workspace's active tab.
    Files,
    /// The tile picked in Storage Analysis: its folder, in the file manager's order.
    Map,
}

/// What the cache is for: the list's identity, the scope and what the scope compares with.
#[derive(Clone, PartialEq, Eq, Default)]
struct Key {
    src: Option<(bool, usize, usize, Vec<u32>)>,
    scope: Option<Scope>,
    like: String,
    selected: usize,
}

/// Previous/next state shared by every preview.
#[derive(Default)]
pub(super) struct Browse {
    key: Key,
    /// The files in the walk, ascending: (position in the list's order, file within a
    /// numbered set's row).
    members: Vec<At>,
    /// Shuffle: the files played in this round.
    played: std::collections::HashSet<At>,
    /// Audition Set: playing the numbered set on this row through (its row's name).
    pub audition_set: Option<Box<str>>,
    /// The Files cursor as last seen, to notice it moving some other way (a click): the file of
    /// a numbered set being previewed is then forgotten.
    last_cursor: Option<Box<str>>,
    /// Set when a step moved to another file: the preview keeps its zoom, pan and 3D angle from
    /// this file rather than starting afresh (a click elsewhere starts afresh).
    pub carry_from: Option<PathBuf>,
    /// Which list the preview being drawn belongs to, for its own previous/next buttons (the
    /// sound preview's transport). Set before each preview is drawn.
    pub src: Option<Src>,
    /// The frame the map's step keys were last read in (the map can be laid out twice a frame).
    map_keys_frame: Option<u64>,
}

impl Browse {
    /// True the first time in a frame.
    pub fn claim_map_keys(&mut self, frame: u64) -> bool {
        let first = self.map_keys_frame != Some(frame);
        self.map_keys_frame = Some(frame);
        first
    }
}

/// A file's kind for the Same kind scope, and the word for it in the counter.
pub(super) fn kind_noun(name: &str) -> (Category, &'static str) {
    let c = crate::categories::of(name);
    let noun = match c {
        Category::Audio => "sound files",
        Category::Video => "videos",
        Category::Images => "pictures",
        Category::Documents => "documents",
        Category::Code => "code files",
        Category::Models => "model files",
        Category::Archives => "archives",
        Category::DiskImages => "disk images",
        Category::Programs => "programs",
        Category::Applications => "applications",
        Category::Other => "files",
    };
    (c, noun)
}

/// Whether a file belongs in the walk. `in_set`: it's one of the numbered set on show.
fn admits(scope: Scope, name: &str, is_dir: bool, like: &str, selected: bool, in_set: bool) -> bool {
    if is_dir {
        return false;
    }
    match scope {
        Scope::Files => true,
        Scope::Previewable => crate::formats::by_name(name).is_some(),
        Scope::SameKind => kind_noun(name).0 == kind_noun(like).0,
        Scope::SameExt => crate::scan::ext_of(name).eq_ignore_ascii_case(crate::scan::ext_of(like)),
        Scope::Selected => selected,
        Scope::Set => in_set,
    }
}

/// A place in the walk: (position in the list's order, file within a numbered set's row).
pub(super) type At = (usize, usize);

/// Where a step lands among `members` (ascending), from `cur`. `None` when there's nowhere to
/// go (an end, without wrapping).
pub(super) fn land<T: Copy + Ord>(members: &[T], cur: Option<T>, step: Step, wrap: bool) -> Option<T> {
    let (first, last) = (*members.first()?, *members.last()?);
    match step {
        Step::First => Some(first),
        Step::Last => Some(last),
        Step::Next => match cur {
            None => Some(first),
            Some(c) => match members.partition_point(|&m| m <= c) {
                i if i < members.len() => Some(members[i]),
                _ => wrap.then_some(first),
            },
        },
        Step::Prev => match cur {
            None => Some(last),
            Some(c) => match members.partition_point(|&m| m < c) {
                0 => wrap.then_some(last),
                i => Some(members[i - 1]),
            },
        },
    }
}

/// A small random number (for Shuffle): no need for a crate.
fn random(n: usize) -> usize {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    (h.finish() % n.max(1) as u64) as usize
}

/// Where the walk stands: (1-based place, or None when the current item isn't in the walk;
/// how many; what they are).
pub(super) struct Place {
    pub at: Option<usize>,
    pub total: usize,
    pub noun: &'static str,
}

impl Place {
    /// "24 of 430 files", "– of 85 sound files".
    pub fn text(&self) -> String {
        let n = super::group(self.total as u64);
        match self.at {
            Some(a) => format!("{} of {n} {}", super::group(a as u64), self.noun),
            None => format!("– of {n} {}", self.noun),
        }
    }
}

impl App {
    /// The walk's scope in force: Selected only with two or more files selected, This
    /// numbered set only on a set's row; otherwise All files. An Audition Set run keeps to its set.
    fn browse_scope(&self, src: Src) -> Scope {
        if src == Src::Files && self.browse_set_row().is_some() && self.browse.audition_set.is_some() {
            return Scope::Set;
        }
        match self.settings.browse_scope {
            Scope::Selected if self.browse_selected_count(src) < 2 => Scope::Files,
            Scope::Set if src != Src::Files || self.browse_set_row().is_none() => Scope::Files,
            s => s,
        }
    }

    fn browse_selected_count(&self, src: Src) -> usize {
        match src {
            Src::Files => self.files.cur().selected.len(),
            Src::Map => self.browser.picked.len(),
        }
    }

    /// The numbered set the Files cursor is on: its row's entry.
    pub(super) fn browse_set_row(&self) -> Option<u32> {
        let t = self.files.cur();
        let l = t.listing.as_ref()?;
        let c = t.cursor.as_deref()?;
        let i = l.entries.iter().position(|e| &*e.name == c)? as u32;
        t.seqs.contains_key(&i).then_some(i)
    }

    /// The file of a numbered set Previous and Next stand on (or the row's own file), as its
    /// index in the set: 0 when the cursor isn't on a set.
    fn browse_sub(&self) -> usize {
        let t = self.files.cur();
        let (Some(l), Some(c), Some((head, member))) = (t.listing.as_ref(), t.cursor.as_deref(), t.peek.as_ref()) else { return 0 };
        if &**head != c {
            return 0;
        }
        let Some(row) = l.entries.iter().position(|e| &*e.name == c).and_then(|i| t.seqs.get(&(i as u32))) else { return 0 };
        row.members.iter().position(|&m| l.entries[m as usize].name == *member).unwrap_or(0)
    }

    /// Work out the walk's members for the list on show (cached), and where the current item
    /// stands. `None` when there's no list.
    fn browse_members(&mut self, src: Src) -> Option<(Option<At>, Scope, &'static str)> {
        let scope = self.browse_scope(src);
        match src {
            Src::Files => {
                let sub = self.browse_sub();
                let set_row = self.browse_set_row();
                let t = self.files.cur();
                let l = t.listing.as_ref()?;
                let cur = t.cursor.as_deref().and_then(|c| t.pos_of(c));
                let like_entry = cur.map(|p| {
                    let i = t.order[p];
                    t.seqs.get(&i).and_then(|r| r.members.get(sub)).copied().unwrap_or(i)
                });
                let like = like_entry.map(|i| l.entries[i as usize].name.to_string()).unwrap_or_default();
                let key = Key {
                    src: Some((false, t.order.as_ptr() as usize, t.order.len(), Vec::new())),
                    scope: Some(scope),
                    like: match scope {
                        Scope::SameKind => format!("{:?}", kind_noun(&like).0),
                        Scope::SameExt => crate::scan::ext_of(&like).to_ascii_lowercase(),
                        Scope::Set => format!("{set_row:?}"),
                        _ => String::new(),
                    },
                    selected: if scope == Scope::Selected { t.selected.len() } else { 0 },
                };
                if key != self.browse.key {
                    let mut members = Vec::new();
                    for (p, &i) in t.order.iter().enumerate() {
                        let e = &l.entries[i as usize];
                        let chosen = scope == Scope::Selected && t.selected.contains(&e.name);
                        match t.seqs.get(&i) {
                            // A numbered set: each of its files in turn.
                            Some(row) => {
                                for (k, &m) in row.members.iter().enumerate() {
                                    let me = &l.entries[m as usize];
                                    if admits(scope, &me.name, me.is_dir, &like, chosen, set_row == Some(i)) {
                                        members.push((p, k));
                                    }
                                }
                            }
                            None => {
                                if admits(scope, &e.name, e.is_dir, &like, chosen, false) {
                                    members.push((p, 0));
                                }
                            }
                        }
                    }
                    self.browse.members = members;
                    self.browse.key = key;
                }
                Some((cur.map(|c| (c, sub)), scope, noun_of(scope, &like)))
            }
            Src::Map => {
                let tree = self.shown_tree()?;
                let sel = self.selected.clone()?;
                let (&me, folder) = sel.split_last()?;
                let order = self.browser_order(&tree, folder);
                let dir = tree.at(folder)?;
                let like = dir.children.get(me as usize).map(|n| n.name.to_string()).unwrap_or_default();
                let cur = order.iter().position(|&i| i == me);
                let key = Key {
                    src: Some((true, Arc::as_ptr(&order) as usize, order.len(), folder.to_vec())),
                    scope: Some(scope),
                    like: match scope {
                        Scope::SameKind => format!("{:?}", kind_noun(&like).0),
                        Scope::SameExt => crate::scan::ext_of(&like).to_ascii_lowercase(),
                        _ => String::new(),
                    },
                    selected: if scope == Scope::Selected { self.browser.picked.len() } else { 0 },
                };
                if key != self.browse.key {
                    let picked = if self.browser.folder.as_slice() == folder { self.browser.picked.clone() } else { Default::default() };
                    self.browse.members = order
                        .iter()
                        .enumerate()
                        .filter(|(_, i)| {
                            let n = &dir.children[**i as usize];
                            let chosen = scope == Scope::Selected && picked.contains(i);
                            admits(scope, &n.name, n.is_dir, &like, chosen, false)
                        })
                        .map(|(p, _)| (p, 0))
                        .collect();
                    self.browse.key = key;
                }
                Some((cur.map(|c| (c, 0)), scope, noun_of(scope, &like)))
            }
        }
    }

    /// Where the walk stands now, for the counter.
    pub(super) fn browse_place(&mut self, src: Src) -> Option<Place> {
        let (cur, _, noun) = self.browse_members(src)?;
        let m = &self.browse.members;
        let at = cur.and_then(|c| m.binary_search(&c).ok()).map(|i| i + 1);
        Some(Place { at, total: m.len(), noun })
    }

    /// Whether a step would go anywhere (for greying out the buttons).
    pub(super) fn browse_can(&mut self, src: Src, step: Step) -> bool {
        let Some((cur, _, _)) = self.browse_members(src) else { return false };
        land(&self.browse.members, cur, step, self.settings.browse_wrap).is_some_and(|to| Some(to) != cur)
    }

    /// Move to the previous, next, first or last file in the walk. The list's selection,
    /// cursor and scroll follow, as does the map's selection; the preview's zoom and turn carry
    /// over to the new file. Returns the file moved to.
    pub(super) fn browse_step(&mut self, src: Src, step: Step) -> Option<PathBuf> {
        self.browse_step_wrap(src, step, self.settings.browse_wrap)
    }

    /// The same, wrapping at the ends or not whatever the setting (Loop Folder wraps).
    pub(super) fn browse_step_wrap(&mut self, src: Src, step: Step, wrap: bool) -> Option<PathBuf> {
        let (cur, scope, _) = self.browse_members(src)?;
        let to = land(&self.browse.members, cur, step, wrap)?;
        if Some(to) == cur {
            return None;
        }
        self.browse_go(src, to, scope)
    }

    /// Shuffle: a file of the walk not played yet in this round (a new round once all have
    /// been). Returns the file moved to.
    pub(super) fn browse_shuffle(&mut self, src: Src) -> Option<PathBuf> {
        let (cur, scope, _) = self.browse_members(src)?;
        if let Some(c) = cur {
            self.browse.played.insert(c);
        }
        let mut left: Vec<At> = self.browse.members.iter().copied().filter(|m| !self.browse.played.contains(m)).collect();
        if left.is_empty() {
            self.browse.played.clear();
            left = self.browse.members.iter().copied().filter(|m| Some(*m) != cur).collect();
        }
        let to = *left.get(random(left.len()))?;
        self.browse.played.insert(to);
        self.browse_go(src, to, scope)
    }

    /// Select a place in the walk.
    fn browse_go(&mut self, src: Src, to: At, scope: Scope) -> Option<PathBuf> {
        let before = match src {
            Src::Files => self.look_target().map(|(p, _)| p),
            Src::Map => self.map_target().map(|(p, _)| p),
        };
        let keep_selection = scope == Scope::Selected;
        let now = match src {
            Src::Files => {
                let dir = self.files.here().dir()?.to_path_buf();
                let t = self.files.tab();
                let l = t.listing.as_ref()?;
                let i = t.order[to.0];
                let name = l.entries[i as usize].name.clone();
                // A file inside a numbered set: the set's row is selected, the file previewed.
                let file = t.seqs.get(&i).and_then(|r| r.members.get(to.1)).map(|&m| l.entries[m as usize].name.clone()).unwrap_or_else(|| name.clone());
                t.peek = (file != name).then(|| (name.clone(), file.clone()));
                if !keep_selection {
                    t.selected = std::iter::once(name.clone()).collect();
                    t.anchor = Some(name.clone());
                }
                t.cursor = Some(name);
                t.scroll_to_cursor = true;
                dir.join(&*file)
            }
            Src::Map => {
                let tree = self.shown_tree()?;
                let sel = self.selected.clone()?;
                let (_, folder) = sel.split_last()?;
                let order = self.browser_order(&tree, folder);
                let mut path = folder.to_vec();
                path.push(order[to.0]);
                if !keep_selection {
                    self.browser.picked.clear();
                }
                let full = self.full_path(&path);
                self.select(path.clone());
                self.follow_later(path);
                full
            }
        };
        self.browse.carry_from = before;
        self.browse.last_cursor = self.files.cur().cursor.clone();
        Some(now)
    }

    /// Once a frame in Files: forget the numbered set file being previewed, and stop an
    /// Audition Set run, when the cursor has moved some other way.
    pub(super) fn browse_frame(&mut self) {
        let cur = self.files.cur().cursor.clone();
        if cur != self.browse.last_cursor {
            self.files.tab().peek = None;
            self.browse.audition_set = None;
            self.browse.last_cursor = cur;
        }
    }

    /// Keys for stepping, where a preview has them: ↑ ↓ ← → for previous and next, Home and
    /// End for first and last. Returns the step taken, if any.
    pub(super) fn browse_keys(&mut self, ctx: &egui::Context, src: Src) -> Option<Step> {
        use egui::{Key, Modifiers as M};
        if ctx.egui_wants_keyboard_input() {
            return None;
        }
        let step = ctx.input_mut(|i| {
            if i.consume_key(M::NONE, Key::ArrowDown) || i.consume_key(M::NONE, Key::ArrowRight) {
                Some(Step::Next)
            } else if i.consume_key(M::NONE, Key::ArrowUp) || i.consume_key(M::NONE, Key::ArrowLeft) {
                Some(Step::Prev)
            } else if i.consume_key(M::NONE, Key::Home) {
                Some(Step::First)
            } else if i.consume_key(M::NONE, Key::End) {
                Some(Step::Last)
            } else {
                None
            }
        })?;
        self.browse_step(src, step);
        Some(step)
    }

    /// The previous/next strip: ◀ "24 of 430 files" ▶, and a menu of scopes. `keys` names the
    /// keys that do the same ("← / →"), for the tooltips.
    pub(super) fn browse_bar(&mut self, ui: &mut egui::Ui, src: Src, keys: &str) {
        let pal = style::pal(ui);
        let Some(place) = self.browse_place(src) else { return };
        let (can_prev, can_next) = (self.browse_can(src, Step::Prev), self.browse_can(src, Step::Next));
        let mut go = None;
        ui.spacing_mut().item_spacing.x = 2.0;
        let key = |n: usize| keys.split('/').nth(n).map(str::trim).filter(|k| !k.is_empty()).map(|k| format!(" ({k})")).unwrap_or_default();
        let (prev_tip, next_tip) = (format!("Previous file{}", key(0)), format!("Next file{}", key(1)));
        if ui.add_enabled_ui(can_prev, |ui| kit::icon_button(ui, Icon::ArrowLeft, &prev_tip)).inner.clicked() {
            go = Some(Step::Prev);
        }
        let menu = egui::Button::new(egui::RichText::new(place.text()).size(12.0).color(pal.weak)).frame(false);
        egui::containers::menu::MenuButton::from_button(menu).ui(ui, |ui| {
            ui.label(egui::RichText::new("Previous and next go through").weak());
            for s in Scope::ALL {
                let usable = s != Scope::Selected || self.browse_selected_count(src) >= 2;
                let r = ui.add_enabled(usable, egui::Button::selectable(self.settings.browse_scope == s, style::mi(s.label())));
                let r = if s == Scope::Selected { r.on_disabled_hover_text("Select two or more files first") } else { r };
                if r.clicked() {
                    self.settings.browse_scope = s;
                    ui.close();
                }
            }
            ui.separator();
            if ui.add(egui::Button::selectable(self.settings.browse_wrap, style::mi("Wrap around at the ends"))).on_hover_text("After the last file, Next goes back to the first").clicked() {
                self.settings.browse_wrap = !self.settings.browse_wrap;
                ui.close();
            }
            ui.separator();
            if ui.button(style::mi("First file (Home)")).clicked() {
                go = Some(Step::First);
                ui.close();
            }
            if ui.button(style::mi("Last file (End)")).clicked() {
                go = Some(Step::Last);
                ui.close();
            }
        })
        .0
        .on_hover_text("Where this file is among the files Previous and Next go through. Click to choose which.");
        if ui.add_enabled_ui(can_next, |ui| kit::icon_button(ui, Icon::ArrowRight, &next_tip)).inner.clicked() {
            go = Some(Step::Next);
        }
        if let Some(s) = go {
            self.browse_step(src, s);
        }
    }
}

/// The counter's word for what the walk goes through.
fn noun_of(scope: Scope, like: &str) -> &'static str {
    match scope {
        Scope::Files => "files",
        Scope::Previewable => "previewable files",
        Scope::SameKind => kind_noun(like).1,
        Scope::SameExt => "files of this type",
        Scope::Selected => "selected files",
        Scope::Set => "files in this set",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_land_on_members() {
        let m = [2usize, 5, 9];
        assert_eq!(land(&m, Some(5), Step::Next, false), Some(9));
        assert_eq!(land(&m, Some(5), Step::Prev, false), Some(2));
        assert_eq!(land(&m, Some(9), Step::Next, false), None);
        assert_eq!(land(&m, Some(9), Step::Next, true), Some(2));
        assert_eq!(land(&m, Some(2), Step::Prev, true), Some(9));
        // From an item outside the walk (a folder, a text file between sounds).
        assert_eq!(land(&m, Some(3), Step::Next, false), Some(5));
        assert_eq!(land(&m, Some(3), Step::Prev, false), Some(2));
        assert_eq!(land(&m, Some(0), Step::Prev, false), None);
        assert_eq!(land(&m, None, Step::Next, false), Some(2));
        assert_eq!(land(&m, Some(5), Step::First, false), Some(2));
        assert_eq!(land(&m, Some(5), Step::Last, false), Some(9));
        assert_eq!(land::<usize>(&[], Some(1), Step::Next, true), None);
        // Files of a numbered set's row, one by one.
        let s = [(1, 0), (3, 0), (3, 1), (3, 2), (4, 0)];
        assert_eq!(land(&s, Some((3, 0)), Step::Next, false), Some((3, 1)));
        assert_eq!(land(&s, Some((3, 2)), Step::Next, false), Some((4, 0)));
        assert_eq!(land(&s, Some((3, 0)), Step::Prev, false), Some((1, 0)));
    }

    #[test]
    fn scopes_pick_files() {
        assert!(!admits(Scope::Files, "Drums", true, "", false, false));
        assert!(admits(Scope::Files, "notes.xyz", false, "", false, false));
        assert!(admits(Scope::SameKind, "b.flac", false, "a.wav", false, false));
        assert!(!admits(Scope::SameKind, "readme.txt", false, "a.wav", false, false));
        assert!(admits(Scope::SameExt, "B.WAV", false, "a.wav", false, false));
        assert!(!admits(Scope::SameExt, "b.aif", false, "a.wav", false, false));
        assert!(admits(Scope::Previewable, "a.png", false, "", false, false));
        assert!(!admits(Scope::Selected, "a.png", false, "", false, false));
        assert!(admits(Scope::Selected, "a.png", false, "", true, false));
    }
}
