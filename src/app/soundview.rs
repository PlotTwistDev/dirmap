//! The sound preview: the waveform first, a transport row under it (previous file, stop,
//! play/pause, next file, loop), the time, the volume and the Auto-Audition switch, with the
//! format along the top. Fewer controls show as the preview gets smaller.
//!
//! One player at a time (`Look::player`): moving to another file drops the old one before the
//! new one starts, so sounds never overlap. The volume is a setting, so it carries from file to
//! file and between runs.

use super::browse::{Src, Step};
use super::*;
use crate::fsys::listing::Entry;
use crate::kit::{self, Icon};
use eframe::egui::{Pos2, Vec2};
use std::path::Path;

/// What the sound preview draws, taken from the preview's cache.
pub(super) struct Sound {
    /// The file to play (a fetched copy for one on a server).
    pub play: PathBuf,
    pub peaks: Option<Arc<[f32]>>,
    /// The waveform is still being read.
    pub reading: bool,
    pub cover: Option<egui::TextureHandle>,
    pub secs: Option<f64>,
    pub summary: String,
    pub loops: Vec<(f64, f64)>,
    pub cues: Vec<f64>,
}

/// A transport button's look.
#[derive(Clone, Copy)]
enum Glyph {
    Prev,
    Next,
    Stop,
    Play,
    Pause,
}

/// Draw a transport glyph centred in `r`.
fn glyph(p: &egui::Painter, r: Rect, g: Glyph, c: Color32) {
    let m = r.center();
    let s = r.height().min(r.width()) * 0.5;
    let tri = |dir: f32, cx: f32| vec![pos2(cx - dir * s * 0.45, m.y - s * 0.55), pos2(cx + dir * s * 0.55, m.y), pos2(cx - dir * s * 0.45, m.y + s * 0.55)];
    match g {
        Glyph::Play => {
            p.add(egui::Shape::convex_polygon(tri(1.0, m.x + s * 0.08), c, Stroke::NONE));
        }
        Glyph::Pause => {
            for dx in [-0.3, 0.3] {
                p.rect_filled(Rect::from_center_size(pos2(m.x + dx * s, m.y), vec2(s * 0.28, s * 1.1)), 1.0, c);
            }
        }
        Glyph::Stop => {
            p.rect_filled(Rect::from_center_size(m, vec2(s * 0.95, s * 0.95)), 1.5, c);
        }
        Glyph::Prev | Glyph::Next => {
            let dir = if matches!(g, Glyph::Next) { 1.0 } else { -1.0 };
            p.add(egui::Shape::convex_polygon(tri(dir, m.x - dir * s * 0.1), c, Stroke::NONE));
            p.rect_filled(Rect::from_center_size(pos2(m.x + dir * s * 0.55, m.y), vec2(s * 0.18, s * 1.1)), 0.5, c);
        }
    }
}

/// A round transport button; `big` for play/pause.
fn transport(ui: &mut egui::Ui, at: Pos2, big: bool, g: Glyph, enabled: bool, tip: &str) -> bool {
    let pal = style::pal(ui);
    let d = if big { 38.0 } else { 28.0 };
    let r = Rect::from_center_size(at, vec2(d, d));
    let resp = ui.interact(r, ui.id().with(("transport", tip)), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    if big {
        p.circle_filled(r.center(), d / 2.0, if resp.hovered() { pal.accent } else { pal.accent.gamma_multiply(0.85) });
    } else if resp.hovered() && enabled {
        p.circle_filled(r.center(), d / 2.0, pal.well);
    }
    let c = if big { Color32::WHITE } else if enabled { pal.text } else { pal.weak.gamma_multiply(0.5) };
    glyph(p, r.shrink(if big { 11.0 } else { 7.0 }), g, c);
    resp.on_hover_text(tip).clicked() && enabled
}

impl App {
    /// The ⋯ menu beside the transport: Stop at the end, Play All, Loop Folder, Shuffle, and for
    /// a numbered set, Audition Set.
    fn play_after_menu(&mut self, ui: &mut egui::Ui, r: Rect, src: Src, path: &Path) {
        use crate::settings::PlayAfter;
        let pal = style::pal(ui);
        let active = self.settings.play_after != PlayAfter::Stop || self.browse.audition_set.is_some();
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::left_to_right(egui::Align::Center)));
        let set = if src == Src::Files { self.browse_set_row() } else { None };
        let set_len = set.and_then(|i| self.files.cur().seqs.get(&i)).map(|r| r.members.len());
        // The dots are drawn (not every font has "⋯").
        crate::kit::icons::paint(ui.painter(), r.shrink(7.0), Icon::More, if active { pal.accent } else { pal.text });
        egui::containers::menu::MenuButton::from_button(egui::Button::new("").frame(false).min_size(r.size()))
            .ui(&mut child, |ui| {
                ui.label(egui::RichText::new("When a sound ends").weak());
                for a in [PlayAfter::Stop, PlayAfter::Next, PlayAfter::LoopAll, PlayAfter::Shuffle] {
                    let tip = match a {
                        PlayAfter::Stop => "Stop when it ends",
                        PlayAfter::Next => "Go on to the next file and play it, stopping after the last",
                        PlayAfter::LoopAll => "Go on to the next file, back to the first after the last",
                        PlayAfter::Shuffle => "Play the files in a random order, each once",
                    };
                    if ui.add(egui::Button::selectable(self.settings.play_after == a, style::mi(a.label()))).on_hover_text(tip).clicked() {
                        self.settings.play_after = a;
                        ui.close();
                    }
                }
                if let Some(n) = set_len {
                    ui.separator();
                    if ui.button(style::mi(&format!("Audition Set ({n} files)"))).on_hover_text("Play each file of this numbered set in turn, from the first: round robins, velocity layers…").clicked() {
                        // From the set's first file, then on through the set only.
                        self.browse.audition_set = self.files.cur().cursor.clone();
                        if let Some(row) = set {
                            let first = self.files.cur().seqs.get(&row).and_then(|r| r.members.first()).copied();
                            let t = self.files.tab();
                            if let (Some(f), Some(l), Some(c)) = (first, t.listing.as_ref(), t.cursor.clone()) {
                                let name = l.entries[f as usize].name.clone();
                                t.peek = (name != c).then(|| (c, name.clone()));
                                if let Some(dir) = self.files.here().dir().map(Path::to_path_buf) {
                                    self.files.look.player = None;
                                    self.files.look.want_play = Some(dir.join(&*name));
                                }
                            }
                        }
                        ui.close();
                    }
                }
            })
            .0
            .on_hover_text(match (self.browse.audition_set.is_some(), self.settings.play_after) {
                (true, _) => "Auditioning this set".to_string(),
                (_, a) => format!("When a sound ends: {}", a.label()),
            });
        let _ = path;
    }

    /// Auto-Audition: once a sound (or video) has stayed selected for the delay, ask for it to
    /// play. Called each frame the preview shows `path`; rapid steps only leave the last one.
    pub(super) fn audition_tick(&mut self, ctx: &egui::Context, path: &Path, e: &Entry) {
        let look = &mut self.files.look;
        if look.auditioned.as_deref().is_some_and(|a| a != path) {
            look.auditioned = None;
        }
        if look.want_play.as_deref().is_some_and(|w| w != path) {
            look.want_play = None;
        }
        let on = match preview::kind_of(&e.name) {
            preview::Kind::Media(crate::media::Media::Audio) => self.settings.audition_sound,
            preview::Kind::Media(crate::media::Media::Video) => self.settings.audition_video && crate::video::supported(),
            _ => false,
        };
        let here = look.player.as_ref().is_some_and(|p| p.path == path) || look.video.as_ref().is_some_and(|v| v.video.path == path);
        // Never for files only in the cloud: playing would download them.
        if !on || here || look.auditioned.as_deref() == Some(path) || e.not_local() {
            look.audition = None;
            return;
        }
        let now = ctx.input(|i| i.time);
        let since = match &look.audition {
            Some((p, t)) if p == path => *t,
            _ => {
                look.audition = Some((path.to_path_buf(), now));
                now
            }
        };
        let wait = self.settings.audition_delay_ms as f64 / 1000.0 - (now - since);
        if wait <= 0.0 {
            look.audition = None;
            look.auditioned = Some(path.to_path_buf());
            look.want_play = Some(path.to_path_buf());
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(Duration::from_secs_f64(wait));
        }
    }

    /// Start, pause or resume the sound in the preview.
    fn sound_play_pause(&mut self, play: &Path, path: &Path) {
        let vol = self.settings.preview_volume;
        let look = &mut self.files.look;
        match &look.player {
            Some(p) if p.path == path => {
                if p.state().playing {
                    p.pause();
                } else {
                    p.play();
                }
            }
            _ => {
                let mut p = crate::media::Player::start_at(play, vol);
                // Known by the file shown, even when a fetched copy plays.
                p.path = path.to_path_buf();
                look.player = Some(p);
            }
        }
    }

    /// Play or pause what the preview shows, for Space and K. False when it isn't a sound or
    /// a video (so Space can close Quick Look instead).
    pub(super) fn toggle_media(&mut self, path: &Path) -> bool {
        match preview::kind_of(&path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()) {
            preview::Kind::Media(crate::media::Media::Audio) => {
                match &self.files.look.player {
                    Some(p) if p.path == path => {
                        if p.state().playing {
                            p.pause();
                        } else {
                            p.play();
                        }
                    }
                    // Started once the preview has read it (it knows which copy to play).
                    _ => self.files.look.want_play = Some(path.to_path_buf()),
                }
                true
            }
            preview::Kind::Media(crate::media::Media::Video) => {
                match &self.files.look.video {
                    Some(v) if v.video.path == path => {
                        if v.video.state().playing {
                            v.video.pause();
                        } else {
                            v.video.play();
                        }
                    }
                    _ => self.files.look.want_play = Some(path.to_path_buf()),
                }
                true
            }
            _ => false,
        }
    }

    /// Jump `by` seconds in the sound or video playing in the preview (Shift+← / →).
    pub(super) fn seek_media(&mut self, path: &Path, by: f64) {
        if let Some(p) = self.files.look.player.as_ref().filter(|p| p.path == path) {
            let st = p.state();
            let to = (st.position + by).max(0.0);
            p.seek(st.length.map_or(to, |l| to.min((l - 0.05).max(0.0))));
        } else if let Some(v) = self.files.look.video.as_ref().filter(|v| v.video.path == path) {
            let st = v.video.state();
            v.video.seek((st.position + by).max(0.0));
        }
    }

    /// The sound preview, filling `size`.
    pub(super) fn sound_view(&mut self, ui: &mut egui::Ui, path: &Path, e: &Entry, size: Vec2, snd: Sound) {
        let pal = style::pal(ui);
        let (r, _) = ui.allocate_exact_size(size, Sense::hover());
        if self.files.look.want_play.as_deref() == Some(path) {
            self.files.look.want_play = None;
            if !self.files.look.player.as_ref().is_some_and(|p| p.path == path) {
                self.sound_play_pause(&snd.play, path);
            }
        }
        let st = self.files.look.player.as_ref().filter(|p| p.path == path).map(|p| p.state()).unwrap_or_default();
        // Loop File: start again at the end.
        if st.ended && self.files.look.loop_file && let Some(p) = self.files.look.player.as_ref().filter(|p| p.path == path) {
            p.seek(0.0);
            p.play();
        }
        // At the end: Play All, Loop Folder or Shuffle go on to the next sound (Loop File, above,
        // comes first). The finished player is dropped so this happens once, even with the pane
        // and Quick Look both showing it.
        if st.ended && !self.files.look.loop_file && self.files.look.player.as_ref().is_some_and(|p| p.path == path) {
            use crate::settings::PlayAfter;
            let src = self.browse.src.unwrap_or(Src::Files);
            let after = if self.browse.audition_set.is_some() { PlayAfter::Next } else { self.settings.play_after };
            let next = match after {
                PlayAfter::Stop => None,
                PlayAfter::Next => self.browse_step_wrap(src, Step::Next, false),
                PlayAfter::LoopAll => self.browse_step_wrap(src, Step::Next, true),
                PlayAfter::Shuffle => self.browse_shuffle(src),
            };
            match next {
                Some(p) => {
                    self.files.look.player = None;
                    self.files.look.want_play = Some(p);
                }
                None => self.browse.audition_set = None,
            }
        }
        let length = st.length.or(snd.secs).filter(|l| *l > 0.0);
        let inner = r.shrink2(vec2(12.0, 8.0));
        // What fits: the header and the bottom row go first when it's small.
        let roomy = inner.height() >= 230.0;
        let header_h = if roomy { 46.0 } else { 0.0 };
        let bottom_h = if inner.height() >= 170.0 { 30.0 } else { 0.0 };
        let transport_h = 46.0;
        let time_h = 18.0;
        let wave_h = (inner.height() - header_h - bottom_h - transport_h - time_h - 16.0).clamp(24.0, 240.0);
        let block = header_h + wave_h + time_h + transport_h + bottom_h + 16.0;
        let top = inner.center().y - block / 2.0;
        let w = inner.width().min(720.0);
        let left = inner.center().x - w / 2.0;
        let mut y = top;

        if header_h > 0.0 {
            // The cover (or a sound icon), then the format and the tags beside it.
            let art = Rect::from_min_size(pos2(left, y + 3.0), vec2(40.0, 40.0));
            match &snd.cover {
                Some(t) => {
                    let ts = t.size_vec2();
                    let f = (40.0 / ts.x).min(40.0 / ts.y);
                    ui.painter().image(t.id(), Rect::from_center_size(art.center(), ts * f), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
                None => {
                    ui.painter().rect_filled(art, 6.0, pal.well);
                    crate::kit::icons::paint(ui.painter(), art.shrink(10.0), Icon::Wave, pal.accent);
                }
            }
            let tx = art.right() + 10.0;
            let line1 = if snd.summary.is_empty() { e.ext().to_ascii_uppercase() } else { snd.summary.clone() };
            ui.painter().text(pos2(tx, y + 12.0), Align2::LEFT_CENTER, line1, egui::FontId::proportional(13.0), pal.text);
            let mut bits = Vec::new();
            if let Some(l) = length {
                bits.push(crate::media::clock(l));
            }
            if !snd.loops.is_empty() {
                bits.push(if snd.loops.len() == 1 { "loop".into() } else { format!("{} loops", snd.loops.len()) });
            }
            if !snd.cues.is_empty() {
                bits.push(format!("{} cue points", snd.cues.len()));
            }
            ui.painter().text(pos2(tx, y + 31.0), Align2::LEFT_CENTER, bits.join(" · "), egui::FontId::proportional(12.0), pal.weak);
            y += header_h;
        }

        // The waveform, with what has played in the accent colour and the playhead.
        let wr = Rect::from_min_size(pos2(left, y), vec2(w, wave_h));
        let done = length.map_or(0.0, |l| (st.position / l).clamp(0.0, 1.0) as f32);
        ui.painter().rect_filled(wr, 4.0, pal.well.gamma_multiply(0.5));
        if let Some(l) = length {
            // Loop regions shaded, cue points as ticks along the top.
            for (a, b) in &snd.loops {
                let (xa, xb) = (wr.left() + (a / l) as f32 * wr.width(), wr.left() + (b / l).min(1.0) as f32 * wr.width());
                ui.painter().rect_filled(Rect::from_min_max(pos2(xa, wr.top()), pos2(xb, wr.bottom())), 0.0, pal.accent.gamma_multiply(0.12));
                for x in [xa, xb] {
                    ui.painter().vline(x, wr.y_range(), Stroke::new(1.0, pal.accent.gamma_multiply(0.6)));
                }
            }
            for c in &snd.cues {
                let x = wr.left() + (c / l).min(1.0) as f32 * wr.width();
                ui.painter().add(egui::Shape::convex_polygon(vec![pos2(x - 4.0, wr.top()), pos2(x + 4.0, wr.top()), pos2(x, wr.top() + 6.0)], pal.weak, Stroke::NONE));
            }
        }
        match &snd.peaks {
            Some(peaks) => {
                let bars = peaks.len().max(1);
                let bw = wr.width() / bars as f32;
                let mid = wr.center().y;
                let p = ui.painter().with_clip_rect(wr);
                for (i, v) in peaks.iter().enumerate() {
                    let x = wr.left() + i as f32 * bw;
                    let h = (v * wr.height() * 0.46).max(0.75);
                    let c = if (i as f32 + 0.5) / bars as f32 <= done { pal.accent } else { pal.weak.gamma_multiply(0.6) };
                    p.rect_filled(Rect::from_min_max(pos2(x + bw * 0.15, mid - h), pos2(x + bw.max(1.2) * 0.85, mid + h)), 0.5, c);
                }
            }
            None if snd.reading => {
                ui.painter().text(wr.center(), Align2::CENTER_CENTER, "Reading waveform…", egui::FontId::proportional(12.0), pal.weak);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
            }
            None => {
                ui.painter().text(wr.center(), Align2::CENTER_CENTER, "No waveform for this file", egui::FontId::proportional(12.0), pal.weak);
            }
        }
        let playing_here = self.files.look.player.as_ref().is_some_and(|p| p.path == path);
        if playing_here && length.is_some() {
            let x = wr.left() + done * wr.width();
            ui.painter().vline(x, wr.y_range(), Stroke::new(1.5, pal.text));
        }
        // Click (or drag) to jump there; a click before it plays starts it there.
        let resp = ui.interact(wr, ui.id().with(("sound-wave", path)), Sense::click_and_drag());
        if let Some(l) = length
            && (resp.clicked() || resp.drag_stopped())
            && let Some(pos) = resp.interact_pointer_pos()
        {
            let at = ((pos.x - wr.left()) / wr.width()).clamp(0.0, 1.0) as f64 * l;
            if !playing_here {
                self.sound_play_pause(&snd.play, path);
            }
            if let Some(p) = self.files.look.player.as_ref().filter(|p| p.can_seek()) {
                p.seek(at);
            }
        }
        resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Click to play from there");
        y += wave_h + 4.0;

        // Elapsed and total.
        // Tenths for short sounds (most samples last a few seconds).
        let short = length.is_some_and(|l| l < 60.0);
        let clock = |t: f64| if short { format!("0:{:04.1}", t.max(0.0)) } else { crate::media::clock(t) };
        let font = egui::FontId::monospace(11.5);
        ui.painter().text(pos2(left, y + 7.0), Align2::LEFT_CENTER, clock(st.position), font.clone(), pal.weak);
        if let Some(l) = length {
            ui.painter().text(pos2(left + w, y + 7.0), Align2::RIGHT_CENTER, clock(l), font, pal.weak);
        }
        y += time_h + 4.0;

        // Previous file, stop, play/pause, next file, and loop.
        let src = self.browse.src.unwrap_or(Src::Files);
        let cy = y + transport_h / 2.0;
        let cx = inner.center().x;
        let (can_prev, can_next) = (self.browse_can(src, Step::Prev), self.browse_can(src, Step::Next));
        if transport(ui, pos2(cx - 84.0, cy), false, Glyph::Prev, can_prev, "Previous file") {
            self.browse_step(src, Step::Prev);
        }
        if transport(ui, pos2(cx - 44.0, cy), false, Glyph::Stop, playing_here, "Stop") {
            if let Some(p) = &self.files.look.player {
                p.stop();
            }
        }
        let (g, tip) = if st.playing { (Glyph::Pause, "Pause (Space or K in Quick Look)") } else { (Glyph::Play, "Play (Space or K in Quick Look)") };
        if transport(ui, pos2(cx, cy), true, g, true, tip) {
            self.sound_play_pause(&snd.play, path);
        }
        if transport(ui, pos2(cx + 44.0, cy), false, Glyph::Next, can_next, "Next file") {
            self.browse_step(src, Step::Next);
        }
        let lr = Rect::from_center_size(pos2(cx + 84.0, cy), vec2(28.0, 28.0));
        let lresp = ui.interact(lr, ui.id().with(("sound-loop", path)), Sense::click());
        if self.files.look.loop_file {
            ui.painter().circle_filled(lr.center(), 14.0, pal.accent.gamma_multiply(0.25));
        } else if lresp.hovered() {
            ui.painter().circle_filled(lr.center(), 14.0, pal.well);
        }
        crate::kit::icons::paint(ui.painter(), lr.shrink(7.0), Icon::Refresh, if self.files.look.loop_file { pal.accent } else { pal.text });
        if lresp.on_hover_text(if self.files.look.loop_file { "Looping this file: click to stop looping" } else { "Loop this file" }).clicked() {
            self.files.look.loop_file = !self.files.look.loop_file;
        }
        // What happens at the end, and Audition Set, in a small menu.
        self.play_after_menu(ui, Rect::from_center_size(pos2(cx + 122.0, cy), vec2(28.0, 28.0)), src, path);
        y += transport_h;

        if bottom_h > 0.0 {
            // Auto-Audition at the left, the volume at the right.
            let row = Rect::from_min_size(pos2(left, y + 4.0), vec2(w, bottom_h - 4.0));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::left_to_right(egui::Align::Center)));
            let ui = &mut child;
            ui.spacing_mut().item_spacing.x = 6.0;
            let mut on = self.settings.audition_sound;
            if kit::toggle(ui, &mut on).on_hover_text("Play each sound as soon as it's selected (Settings › Previews › Playback)").changed() {
                self.settings.audition_sound = on;
                // Turned on while a sound is selected: play it now.
                if on && !playing_here {
                    self.files.look.auditioned = Some(path.to_path_buf());
                    self.files.look.want_play = Some(path.to_path_buf());
                }
            }
            ui.label(egui::RichText::new("Auto-Audition").size(12.0).color(pal.weak));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut vol = self.settings.preview_volume;
                ui.spacing_mut().slider_width = if w >= 360.0 { 90.0 } else { 56.0 };
                let s = ui.add(egui::Slider::new(&mut vol, 0.0..=1.0).show_value(false)).on_hover_text(format!("Volume: {:.0}%", vol * 100.0));
                if s.changed() {
                    self.settings.preview_volume = vol;
                }
                // Players take a new volume when the change settles (Linux players restart).
                if (s.drag_stopped() || (s.changed() && !s.dragged())) && let Some(p) = &self.files.look.player {
                    p.set_volume(vol);
                }
                ui.label(egui::RichText::new(if vol <= 0.001 { "Muted" } else { "Volume" }).size(12.0).color(pal.weak));
            });
        }
        if let Some(err) = &st.error {
            ui.painter().text(pos2(inner.center().x, wr.bottom() - 10.0), Align2::CENTER_CENTER, err, egui::FontId::proportional(12.0), pal.weak);
        }
        if st.playing || self.files.look.want_play.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(60));
        }
    }
}
