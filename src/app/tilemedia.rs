//! Playing sounds and videos on their treemap tiles: a play/pause button on big enough sound and
//! video tiles, the playhead over a sound's waveform (click to seek) and a progress bar along a
//! playing video. The tile and the preview share the one preview player (`Look::player`,
//! `Look::video`), so pressing play on a tile selects it and the preview pane shows the same
//! state. Follow Selection keeps the file stepped to with ↑/↓ or Previous/Next in view.

use super::*;
use eframe::egui::{Pos2, Vec2};
use super::preview::Content;
use std::path::Path;
use std::time::{Duration, Instant};

/// Tiles smaller than this get no play button.
const MIN_W: f32 = 120.0;
const MIN_H: f32 = 76.0;
/// How long stepping must rest before the map pans to the file (so held keys don't fling it).
const FOLLOW_AFTER: Duration = Duration::from_millis(250);

/// A control drawn on a media tile, for the map's clicks.
#[derive(Clone)]
pub(super) struct MCtl {
    pub rect: Rect,
    pub abs: Vec<u32>,
    pub path: PathBuf,
    pub act: MAct,
}

#[derive(Clone, Copy)]
pub(super) enum MAct {
    PlayPause { video: bool },
    /// Click along the bar (or waveform) from `rect.left()`.
    Seek { video: bool },
}

/// The stepped-to file waiting to be brought into view, and since when.
#[derive(Default)]
pub(super) struct Follow {
    pub want: Option<(Vec<u32>, Instant)>,
    /// A sound started from its tile and its length (not every player can tell).
    pub sound_len: Option<(PathBuf, Option<f64>)>,
}

/// The playing state of a tile's file in the shared player, if it's the one loaded.
struct Playing {
    playing: bool,
    position: f64,
    length: Option<f64>,
}

impl App {
    /// The shared player's state for `path`, when that's what it holds.
    fn tile_playing(&self, path: &Path, video: bool) -> Option<Playing> {
        let look = &self.files.look;
        if video {
            look.video.as_ref().filter(|v| v.video.path == path).map(|v| {
                let st = v.video.state();
                Playing { playing: st.playing, position: st.position, length: st.info.and_then(|i| i.duration) }
            })
        } else {
            look.player.as_ref().filter(|p| p.path == path).map(|p| {
                let st = p.state();
                // The player may not know the length; the preview or the tile's start read it.
                let known = || match look.cached(path) {
                    Some(Content::Sound { info, .. }) => info.secs,
                    _ => self.follow.sound_len.as_ref().filter(|(p, _)| p == path).and_then(|(_, l)| *l),
                };
                Playing { playing: st.playing, position: st.position, length: st.length.or_else(known) }
            })
        }
    }

    /// The newest frame of the video the preview plays, when it's this tile's.
    pub(super) fn tile_video_frame(&mut self, ctx: &egui::Context, path: &Path) -> Option<(egui::TextureId, Vec2)> {
        let v = self.files.look.video.as_mut().filter(|v| v.video.path == path)?;
        // Kept playing by the tile even when no preview pane shows it.
        self.files.look.seen = self.files.look.tick;
        v.frame(ctx)
    }

    /// Draw the play button, playhead or progress on a sound or video tile. `inner` is the tile
    /// inside its frame, `strip_top` the top of its name strip.
    pub(super) fn draw_tile_media(&mut self, p: &egui::Painter, inner: Rect, strip_top: f32, abs: &[u32], path: &Path, video: bool, alpha: f32) {
        if inner.width() < MIN_W || inner.height() < MIN_H || alpha < 0.6 {
            return;
        }
        let st = self.tile_playing(path, video);
        if st.is_some() {
            self.files.look.seen = self.files.look.tick;
        }
        let ctx = p.ctx().clone();
        let pointer = ctx.pointer_hover_pos();
        let playing = st.as_ref().is_some_and(|s| s.playing);
        // The position: a playhead over the waveform, a bar along a video.
        if let Some(s) = &st {
            let frac = s.length.filter(|l| *l > 0.0).map(|l| (s.position / l).clamp(0.0, 1.0) as f32);
            if video {
                let bar = Rect::from_min_max(pos2(inner.left() + 6.0, strip_top - 7.0), pos2(inner.right() - 6.0, strip_top - 3.0));
                p.rect_filled(bar, 2.0, Color32::from_white_alpha(60));
                if let Some(f) = frac {
                    p.rect_filled(Rect::from_min_max(bar.min, pos2(bar.left() + bar.width() * f, bar.bottom())), 2.0, Color32::WHITE);
                }
                self.tile_prev.media.push(MCtl { rect: bar.expand2(vec2(0.0, 5.0)), abs: abs.to_vec(), path: path.to_path_buf(), act: MAct::Seek { video } });
            } else {
                let strip = if inner.height() >= 60.0 { 22.0 } else { 0.0 };
                let area = Rect::from_min_max(inner.min + vec2(6.0, 6.0), pos2(inner.max.x - 6.0, inner.max.y - 6.0 - strip));
                if let Some(f) = frac {
                    let x = area.left() + area.width() * f;
                    p.rect_filled(Rect::from_min_max(area.min, pos2(x, area.bottom())), 0.0, Color32::from_white_alpha(28));
                    p.line_segment([pos2(x, area.top()), pos2(x, area.bottom())], Stroke::new(1.5, Color32::WHITE));
                }
                self.tile_prev.media.push(MCtl { rect: area, abs: abs.to_vec(), path: path.to_path_buf(), act: MAct::Seek { video } });
            }
            if playing {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
        }
        // Play / pause, in the bottom-left corner above the name.
        let d = (inner.height() * 0.22).clamp(24.0, 34.0);
        let at = pos2(inner.left() + 8.0 + d / 2.0, strip_top - 10.0 - d / 2.0);
        let r = Rect::from_center_size(at, vec2(d, d));
        let hot = pointer.is_some_and(|q| r.contains(q));
        p.circle_filled(at, d / 2.0, Color32::from_black_alpha(if hot { 220 } else { 160 }));
        p.circle_stroke(at, d / 2.0, Stroke::new(1.0, Color32::from_white_alpha(90)));
        let ink = Color32::WHITE.gamma_multiply(alpha);
        let s = d * 0.22;
        if playing {
            for dx in [-0.45, 0.45] {
                p.rect_filled(Rect::from_center_size(pos2(at.x + dx * s, at.y), vec2(s * 0.5, s * 1.7)), 1.0, ink);
            }
        } else {
            let pts = vec![pos2(at.x - s * 0.6, at.y - s), pos2(at.x + s, at.y), pos2(at.x - s * 0.6, at.y + s)];
            p.add(egui::Shape::convex_polygon(pts, ink, Stroke::NONE));
        }
        self.tile_prev.media.push(MCtl { rect: r, abs: abs.to_vec(), path: path.to_path_buf(), act: MAct::PlayPause { video } });
    }

    /// A tile's media control under the pointer (drawn last frame).
    pub(super) fn tile_media_at(&self, p: Pos2) -> Option<MCtl> {
        self.tile_prev.media_last.iter().rev().find(|c| c.rect.contains(p)).cloned()
    }

    /// Act on a click on a tile's media control: the tile is selected (so the preview shows the
    /// same file), then played, paused or moved to where it was clicked.
    pub(super) fn tile_media_click(&mut self, ctx: &egui::Context, c: &MCtl, at: Pos2) {
        if self.selected.as_deref() != Some(&c.abs[..]) {
            self.select(c.abs.clone());
        }
        let video = matches!(c.act, MAct::PlayPause { video: true } | MAct::Seek { video: true });
        match c.act {
            MAct::PlayPause { .. } => {
                if self.tile_playing(&c.path, video).is_some() {
                    self.toggle_media(&c.path);
                } else {
                    self.tile_start(ctx, &c.path, video);
                }
            }
            MAct::Seek { .. } => {
                let f = ((at.x - c.rect.left()) / c.rect.width().max(1.0)).clamp(0.0, 1.0) as f64;
                let Some(len) = self.tile_playing(&c.path, video).and_then(|s| s.length) else { return };
                let to = f * len;
                if video {
                    if let Some(v) = self.files.look.video.as_ref() {
                        v.video.seek(to);
                        v.video.play();
                    }
                } else if let Some(p) = self.files.look.player.as_ref() {
                    p.seek(to.min((len - 0.05).max(0.0)));
                    p.play();
                }
            }
        }
    }

    /// Start the shared player on a tile's file (a tile's file is always on this computer).
    fn tile_start(&mut self, ctx: &egui::Context, path: &Path, video: bool) {
        let look = &mut self.files.look;
        look.audition = None;
        if video {
            look.player = None;
            if crate::video::supported() {
                self.tile_prev.drop_hover_video();
                let ctx = ctx.clone();
                let v = crate::video::Video::start(path, true, move || ctx.request_repaint());
                self.files.look.video = Some(preview::VideoView::new(v));
            } else {
                let v = path.to_path_buf();
                self.files.spawn(move || crate::media::play_video(&v));
            }
        } else {
            look.video = None;
            look.player = Some(crate::media::Player::start_at(path, self.settings.preview_volume));
            self.follow.sound_len = Some((path.to_path_buf(), crate::soundinfo::read(path).secs));
        }
        self.files.look.seen = self.files.look.tick;
    }

    /// Ask the map to bring a file reached by stepping into view, once stepping rests.
    pub(super) fn follow_later(&mut self, abs: Vec<u32>) {
        if self.settings.follow_selection {
            self.follow.want = Some((abs, Instant::now()));
        }
    }

    /// Once a frame on the map: pan to the stepped-to file if it's off screen or cut off, once
    /// stepping has rested. Only pans (never changes folder or lays the map out again), and only
    /// within the folder on screen.
    pub(super) fn follow_tick(&mut self, ctx: &egui::Context, tree: &Node, bounds: Rect) {
        let Some((abs, since)) = &self.follow.want else { return };
        let wait = FOLLOW_AFTER.saturating_sub(since.elapsed());
        if !wait.is_zero() {
            ctx.request_repaint_after(wait);
            return;
        }
        let abs = abs.clone();
        self.follow.want = None;
        if self.map.dragging || self.map.in_transition() || self.selected.as_deref() != Some(&abs[..]) {
            return;
        }
        let Some(r) = self.map.screen_rect_of(tree, bounds, &abs) else { return };
        let inside = bounds.shrink(4.0);
        // Tiny tiles count as seen once their middle is on screen.
        let seen = if r.width() < 24.0 || r.height() < 24.0 { inside.contains(r.center()) } else { inside.contains_rect(r) };
        if !seen {
            let feel = self.feel();
            self.map.centre_on(tree, &abs, &feel);
        }
    }
}
