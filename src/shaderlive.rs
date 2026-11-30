//! Drawing a shader live, once the user has drawn it: the 3D view turned, zoomed and panned,
//! other objects and lights, and time moving. One picture at a time in the shader helper,
//! always the latest asked for, so a drag never queues up drawings. Never kept on disk: the
//! cached pictures are always of the standard view (see `crate::shaderrun`).

use crate::shadergeom::Shape;
use crate::shaderhelper::{Answer, Draw, Lighting};
use crate::shaderrun::View;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// How the user is looking at shaders: kept from file to file, so shaders can be compared on
/// the same object, from the same side, in the same light.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Look {
    pub shape: Shape,
    pub lighting: Lighting,
    pub yaw: f32,
    pub pitch: f32,
    pub zoom: f32,
    pub pan: [f32; 2],
    /// Seconds into the shader.
    pub time: f32,
    #[serde(default)]
    pub wireframe: bool,
}

impl Default for Look {
    fn default() -> Self {
        Look { shape: Shape::default(), lighting: Lighting::default(), yaw: Draw::YAW, pitch: Draw::PITCH, zoom: 1.0, pan: [0.0; 2], time: Draw::TIME, wireframe: false }
    }
}

impl Look {
    /// Whether `view` looks just as the cached picture does.
    pub fn standard(&self, view: View) -> bool {
        let d = Look::default();
        let time = (self.time - d.time).abs() < 1e-4;
        match view {
            View::Object => *self == Look { time: self.time, ..d } && time,
            _ => time,
        }
    }

    /// The camera, object and light put back, keeping the time and the wireframe.
    pub fn reset_view(&mut self) {
        *self = Look { time: self.time, wireframe: self.wireframe, ..Look::default() };
    }

    /// Whether the camera, object and light are as standard.
    pub fn is_reset(&self) -> bool {
        *self == Look { time: self.time, wireframe: self.wireframe, ..Look::default() }
    }

    pub fn draw(&self, view: View, size: [u32; 2]) -> Draw {
        let mut d = Draw::new(view, size[0], size[1]);
        d.time = self.time;
        if view == View::Object {
            d.yaw = self.yaw;
            d.pitch = self.pitch;
            d.zoom = self.zoom;
            d.pan = self.pan;
            d.shape = self.shape;
            d.lighting = self.lighting;
            d.wireframe = self.wireframe;
        }
        d
    }
}

/// Values the user set for a shader's inputs, by name.
pub type Values = Vec<(String, Vec<f32>)>;

/// Pictures the user chose for a shader's textures, by the texture's name.
pub type Pictures = Vec<(String, PathBuf)>;

/// What the user changed: values for the inputs and pictures for the textures.
pub type Inputs = (Values, Pictures);

/// A picture drawn live.
#[derive(Clone)]
pub struct Live {
    pub path: PathBuf,
    pub draw: Draw,
    pub set: Inputs,
    pub image: Arc<image::RgbaImage>,
    pub answer: Answer,
    /// Counts up with each picture.
    pub seq: u64,
}

#[derive(Default)]
struct State {
    want: Option<(PathBuf, Draw, Inputs)>,
    /// What the helper is drawing now.
    drawing: Option<(PathBuf, Draw, Inputs)>,
    running: bool,
    got: Option<Live>,
    failed: Option<(PathBuf, String)>,
    seq: u64,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(State::default))
}

/// Draw `path` as `d`, with the user's values and pictures `set`, when the helper is free (replacing
/// anything asked for before and not yet started). Only for a shader the user has drawn already.
pub fn ask(path: &Path, d: Draw, set: &Inputs) {
    let start = state(|s| {
        let wanted = (path.to_path_buf(), d, set.clone());
        if s.running {
            // Drawing already: this comes next, unless it's the one being drawn.
            s.want = (s.drawing.as_ref() != Some(&wanted)).then_some(wanted);
            return false;
        }
        if s.got.as_ref().is_some_and(|g| g.path == path && g.draw == d && &g.set == set) {
            return false;
        }
        s.want = Some(wanted);
        s.running = true;
        true
    });
    if start {
        std::thread::spawn(run);
    }
}

/// The latest picture drawn live of `path`.
pub fn latest(path: &Path) -> Option<Live> {
    state(|s| s.got.clone().filter(|g| g.path == path))
}

/// Why the last live drawing of `path` failed, if it did.
pub fn failed(path: &Path) -> Option<String> {
    state(|s| s.failed.clone().filter(|f| f.0 == path).map(|f| f.1))
}

/// Whether a picture is being drawn or waiting to be.
pub fn busy() -> bool {
    state(|s| s.running)
}

fn run() {
    // The last file read, kept so a drag doesn't check the file again for each picture.
    let mut ready: Option<(PathBuf, crate::shaderrun::Ready, String, Vec<crate::shaderhelper::Texture>)> = None;
    // The user's pictures, read once each.
    let mut chosen: std::collections::HashMap<(String, PathBuf), Option<crate::shaderhelper::Texture>> = Default::default();
    loop {
        let Some((path, d, set)) = state(|s| {
            let w = s.want.take();
            if w.is_none() {
                s.running = false;
            }
            s.drawing = w.clone();
            w
        }) else {
            return;
        };
        if ready.as_ref().is_none_or(|r| r.0 != path) {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            ready = crate::shaderrun::prepare(&path, None).map(|r| {
                let t = crate::shaderrun::load_textures(&r);
                (path.clone(), r, text, t)
            });
        }
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let (_, r, text, textures) = ready.as_ref().ok_or("It isn't a shader Filescape can read")?;
            let (lang, src, defaults) = r.source.as_ref().ok_or("Nothing to draw")?;
            // The user's pictures in place of the file's, or of the reference picture.
            chosen.retain(|k, _| set.1.contains(k));
            let mut all: Vec<crate::shaderhelper::Texture> = set.1.iter().filter_map(|(n, f)| chosen.entry((n.clone(), f.clone())).or_insert_with(|| crate::shaderrun::load_picture(n, f)).clone()).collect();
            all.extend(textures.iter().filter(|t| !set.1.iter().any(|(n, _)| n == &t.name)).cloned());
            let mut drawn = crate::shaderhelper::draw(lang, src, defaults, &set.0, &all, d)?;
            crate::shaderrun::only_used(&mut drawn.answer, text);
            Ok::<_, String>(drawn)
        }))
        .unwrap_or_else(|_| Err("Drawing failed".into()));
        state(|s| match r {
            Ok(drawn) => {
                s.seq += 1;
                s.got = Some(Live { path: path.clone(), draw: d, set: set.clone(), image: Arc::new(drawn.image), answer: drawn.answer, seq: s.seq });
                s.failed = None;
            }
            Err(e) => s.failed = Some((path.clone(), e)),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_standard_look_is_the_cached_picture() {
        let mut l = Look::default();
        assert!(l.standard(View::Object) && l.standard(View::Flat));
        l.yaw += 0.3;
        assert!(!l.standard(View::Object), "turned");
        assert!(l.standard(View::Flat), "the camera doesn't matter flat");
        l.time = 5.0;
        assert!(!l.standard(View::Flat));
        l.reset_view();
        assert_eq!(l.yaw, Draw::YAW);
        assert_eq!(l.time, 5.0, "reset keeps the time");
        l.wireframe = true;
        assert!(!l.standard(View::Object), "wireframe isn't the cached picture");
        l.reset_view();
        assert!(l.wireframe && l.is_reset(), "reset keeps the wireframe");
        let d = Look { shape: Shape::Torus, ..Look::default() }.draw(View::Flat, [10, 10]);
        assert_eq!(d.shape, Shape::Ball, "flat pictures have no object");
    }
}
