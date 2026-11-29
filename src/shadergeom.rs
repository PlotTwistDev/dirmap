//! Reference geometry and pictures for shader previews, made in code so nothing is shipped:
//! the shader ball and the other reference objects ([`Shape`]), a ground, the reference
//! picture, sky and noise volume. The head is our own, made from a sphere with bumps.

use std::f32::consts::PI;

/// A mesh: the shader's part ([`Geometry::material_indices`] first indices) then the rest.
pub struct Geometry {
    pub points: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    /// 1 where the shader goes, 0 for neutral parts (the ball's stand).
    pub material: Vec<f32>,
    pub indices: Vec<u32>,
    pub material_indices: usize,
    /// A wireframe of the shader's part: pairs of points, about 48 lines each way per grid.
    pub lines: Vec<u32>,
}

impl Geometry {
    fn new() -> Geometry {
        Geometry { points: Vec::new(), normals: Vec::new(), uvs: Vec::new(), material: Vec::new(), indices: Vec::new(), material_indices: 0, lines: Vec::new() }
    }

    /// A grid of `cols` × `rows` quads; `at(u, v)` gives the point and its texture
    /// coordinates for u, v in 0..=1. Normals are worked out from the faces, facing away from
    /// `centre`.
    fn grid(&mut self, cols: usize, rows: usize, material: f32, centre: [f32; 3], at: impl Fn(f32, f32) -> ([f32; 3], [f32; 2])) {
        self.grid_from(cols, rows, material, |_| centre, at);
    }

    /// [`Geometry::grid`], with normals facing away from `inside(p)` for each point (a ring's
    /// nearest point for a torus).
    fn grid_from(&mut self, cols: usize, rows: usize, material: f32, inside: impl Fn([f32; 3]) -> [f32; 3], at: impl Fn(f32, f32) -> ([f32; 3], [f32; 2])) {
        let base = self.points.len() as u32;
        for r in 0..=rows {
            for c in 0..=cols {
                let (p, uv) = at(c as f32 / cols as f32, r as f32 / rows as f32);
                self.points.push(p);
                self.uvs.push(uv);
                self.material.push(material);
                self.normals.push([0.0; 3]);
            }
        }
        let w = cols as u32 + 1;
        if material > 0.5 {
            // Every so many rows and columns, so the wireframe reads at any mesh density.
            let (cs, rs) = ((cols / 48).max(1) as u32, (rows / 48).max(1) as u32);
            for r in (0..=rows as u32).step_by(rs as usize) {
                for c in 0..cols as u32 {
                    self.lines.extend_from_slice(&[base + r * w + c, base + r * w + c + 1]);
                }
            }
            for c in (0..=cols as u32).step_by(cs as usize) {
                for r in 0..rows as u32 {
                    self.lines.extend_from_slice(&[base + r * w + c, base + (r + 1) * w + c]);
                }
            }
        }
        let first = self.indices.len();
        for r in 0..rows as u32 {
            for c in 0..cols as u32 {
                let a = base + r * w + c;
                self.indices.extend_from_slice(&[a, a + w, a + 1, a + 1, a + w, a + w + 1]);
            }
        }
        // Face normals summed at the corners (seams share positions, so look them up by place).
        let mut acc: std::collections::HashMap<[i32; 3], [f32; 3]> = std::collections::HashMap::new();
        let key = |p: [f32; 3]| [(p[0] * 1e4) as i32, (p[1] * 1e4) as i32, (p[2] * 1e4) as i32];
        for t in self.indices[first..].chunks(3) {
            let (a, b, c) = (self.points[t[0] as usize], self.points[t[1] as usize], self.points[t[2] as usize]);
            let n = cross(sub(b, a), sub(c, a));
            for &i in t {
                let e = acc.entry(key(self.points[i as usize])).or_insert([0.0; 3]);
                for k in 0..3 {
                    e[k] += n[k];
                }
            }
        }
        for i in base as usize..self.points.len() {
            let p = self.points[i];
            let mut n = norm(acc.get(&key(p)).copied().unwrap_or([0.0, 1.0, 0.0]));
            if dot(n, sub(p, inside(p))) < 0.0 {
                n = [-n[0], -n[1], -n[2]];
            }
            self.normals[i] = n;
        }
    }

    /// A surface of revolution about the y axis from a profile of (radius, height) points.
    fn lathe(&mut self, profile: &[(f32, f32)], segments: usize, material: f32, centre: [f32; 3]) {
        let n = profile.len() - 1;
        // Texture coordinates run along the profile by length, so a picture isn't squashed
        // onto its short steps.
        let mut along = vec![0.0f32];
        for w in profile.windows(2) {
            let l = ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt();
            along.push(along.last().unwrap() + l);
        }
        let total = along[n].max(1e-6);
        self.grid(segments, n, material, centre, |u, v| {
            let i = ((v * n as f32).round() as usize).min(n);
            let (r, y) = profile[i];
            let a = u * 2.0 * PI;
            ([r * a.cos(), y, r * a.sin()], [u * 2.0, 1.0 - along[i] / total])
        });
    }
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn norm(a: [f32; 3]) -> [f32; 3] {
    let l = dot(a, a).sqrt();
    if l < 1e-12 { [0.0, 1.0, 0.0] } else { [a[0] / l, a[1] / l, a[2] / l] }
}

/// The standard shader ball: a ball with grooves and a recessed disc facing the camera, on a
/// stepped stand. The ball wears the shader; the stand stays neutral grey.
pub fn shader_ball() -> Geometry {
    let mut g = Geometry::new();
    let centre = [0.0, 1.12, 0.0];
    let radius = 0.82;
    // The grooves are rings about an axis turned towards the default camera.
    let axis = norm([0.45, 0.2, 0.87]);
    let seam = norm(cross(axis, [0.0, 1.0, 0.0]));
    g.grid(256, 192, 1.0, centre, |u, v| {
        let (theta, phi) = (v * PI, u * 2.0 * PI);
        let d = [theta.sin() * phi.cos(), theta.cos(), theta.sin() * phi.sin()];
        let a = dot(d, axis).clamp(-1.0, 1.0).acos();
        // Smooth grooves (sharp steps alias at any mesh density).
        let groove = |at: f32, width: f32, depth: f32| depth * (-((a - at) / width).powi(2)).exp();
        let disc = 0.022 * (1.0 - smoothstep(0.30, 0.33, a));
        let mut r = radius * (1.0 - disc - groove(0.33, 0.012, 0.03) - groove(0.43, 0.009, 0.025) - groove(0.63, 0.01, 0.025));
        if a > 0.75 {
            r *= 1.0 - 0.025 * (-(dot(d, seam) / 0.008).powi(2)).exp(); // a seam round the back
        }
        // Texture coordinates go round twice, so a square picture isn't stretched.
        ([centre[0] + d[0] * r, centre[1] + d[1] * r, centre[2] + d[2] * r], [u * 2.0, 1.0 - v])
    });
    g.material_indices = g.indices.len();
    let stand = [(0.0, 0.0), (0.78, 0.0), (0.8, 0.02), (0.8, 0.07), (0.78, 0.09), (0.6, 0.11), (0.56, 0.16), (0.5, 0.2), (0.42, 0.28), (0.34, 0.33), (0.0, 0.33)];
    g.lathe(&stand, 96, 0.0, [0.0, 0.12, 0.0]);
    g
}

/// A reference object a shader can be shown on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize)]
pub enum Shape {
    #[default]
    Ball,
    Sphere,
    Cube,
    Torus,
    Plane,
    Cylinder,
    Head,
}

impl Shape {
    pub const ALL: [Shape; 7] = [Shape::Ball, Shape::Sphere, Shape::Cube, Shape::Torus, Shape::Plane, Shape::Cylinder, Shape::Head];

    pub fn label(self) -> &'static str {
        match self {
            Shape::Ball => "Shader ball",
            Shape::Sphere => "Sphere",
            Shape::Cube => "Bevelled cube",
            Shape::Torus => "Torus",
            Shape::Plane => "Plane",
            Shape::Cylinder => "Cylinder",
            Shape::Head => "Head",
        }
    }

    /// The object, resting on the ground and about as big as the shader ball.
    pub fn geometry(self) -> Geometry {
        match self {
            Shape::Ball => shader_ball(),
            Shape::Sphere => sphere(),
            Shape::Cube => bevelled_cube(),
            Shape::Torus => torus(),
            Shape::Plane => plane(),
            Shape::Cylinder => cylinder(),
            Shape::Head => head(),
        }
    }
}

/// A sphere of `radius` round `centre`, its radius changed by `shape(direction)` (1 is round).
fn blob(centre: [f32; 3], radius: f32, shape: impl Fn([f32; 3]) -> f32) -> Geometry {
    let mut g = Geometry::new();
    g.grid(192, 128, 1.0, centre, |u, v| {
        let (theta, phi) = (v * PI, u * 2.0 * PI);
        let d = [theta.sin() * phi.cos(), theta.cos(), theta.sin() * phi.sin()];
        let r = radius * shape(d);
        ([centre[0] + d[0] * r, centre[1] + d[1] * r, centre[2] + d[2] * r], [u * 2.0, 1.0 - v])
    });
    g.material_indices = g.indices.len();
    g
}

fn sphere() -> Geometry {
    blob([0.0, 0.9, 0.0], 0.9, |_| 1.0)
}

/// A cube with rounded edges: each face a grid, its points pushed onto the rounded box. Each
/// face shows the whole picture.
fn bevelled_cube() -> Geometry {
    let mut g = Geometry::new();
    let (h, r) = (0.68f32, 0.1f32);
    let centre = [0.0, h, 0.0];
    // Each face: its normal axis and sign, and the two axes across it.
    let faces: [(usize, f32, usize, usize); 6] = [(0, 1.0, 2, 1), (0, -1.0, 2, 1), (1, 1.0, 0, 2), (1, -1.0, 0, 2), (2, 1.0, 0, 1), (2, -1.0, 0, 1)];
    // More rows near the edges, where the bevel bends.
    let bend = |t: f32| {
        let x = t * 2.0 - 1.0;
        x.signum() * x.abs().powf(0.6)
    };
    for (axis, sign, a, b) in faces {
        g.grid(48, 48, 1.0, centre, |u, v| {
            let mut p = [0.0f32; 3];
            p[axis] = sign * h;
            // Mirrored faces keep their pictures the right way round.
            p[a] = bend(u) * h * if (axis == 0 && sign < 0.0) || (axis == 2 && sign > 0.0) { 1.0 } else { -1.0 } * if axis == 2 { -1.0 } else { 1.0 };
            p[b] = bend(v) * h * if axis == 1 { 1.0 } else { -1.0 };
            let inner = [p[0].clamp(-(h - r), h - r), p[1].clamp(-(h - r), h - r), p[2].clamp(-(h - r), h - r)];
            let off = norm(sub(p, inner));
            let q = [inner[0] + off[0] * r, inner[1] + off[1] * r + centre[1], inner[2] + off[2] * r];
            (q, [u, 1.0 - v])
        });
    }
    g.material_indices = g.indices.len();
    g
}

fn torus() -> Geometry {
    let mut g = Geometry::new();
    let (big, small, y) = (0.62f32, 0.3f32, 0.82f32);
    // Stood up a little towards the camera, so the hole shows.
    let tilt = 0.9f32;
    let turn = |p: [f32; 3]| [p[0], p[1] * tilt.cos() - p[2] * tilt.sin() + y, p[1] * tilt.sin() + p[2] * tilt.cos()];
    let ring = move |p: [f32; 3]| {
        // Back to the flat torus, then the nearest point on its middle circle.
        let q = [p[0], (p[1] - y) * tilt.cos() + p[2] * tilt.sin(), -(p[1] - y) * tilt.sin() + p[2] * tilt.cos()];
        let l = (q[0] * q[0] + q[2] * q[2]).sqrt().max(1e-6);
        turn([q[0] / l * big, 0.0, q[2] / l * big])
    };
    g.grid_from(192, 96, 1.0, ring, |u, v| {
        let (a, b) = (u * 2.0 * PI, v * 2.0 * PI);
        let r = big + small * b.cos();
        (turn([r * a.cos(), small * b.sin(), r * a.sin()]), [u * 3.0, v])
    });
    g.material_indices = g.indices.len();
    g
}

/// A square standing up, a little tilted back: for pictures and patterns.
fn plane() -> Geometry {
    let mut g = Geometry::new();
    let (s, lean) = (0.95f32, 0.12f32);
    // Finely divided, for shaders that move its points.
    g.grid(128, 128, 1.0, [0.0, 1.0, -5.0], |u, v| {
        let y = 1.0 + (0.5 - v) * 2.0 * s * lean.cos();
        let z = -(0.5 - v) * 2.0 * s * lean.sin();
        ([(u - 0.5) * 2.0 * s, y, z], [u, 1.0 - v])
    });
    g.material_indices = g.indices.len();
    g
}

fn cylinder() -> Geometry {
    let mut g = Geometry::new();
    let (r, h, b) = (0.6f32, 1.5f32, 0.06f32);
    // Rounded rims, so the sides and the caps shade apart.
    let mut profile = vec![(0.0, 0.0)];
    for k in 0..=6 {
        let a = k as f32 / 6.0 * PI / 2.0;
        profile.push((r - b + b * a.sin(), b - b * a.cos()));
    }
    for k in 0..=6 {
        let a = k as f32 / 6.0 * PI / 2.0;
        profile.push((r - b + b * a.cos(), h - b + b * a.sin()));
    }
    profile.push((0.0, h));
    g.lathe(&profile, 128, 1.0, [0.0, h / 2.0, 0.0]);
    g.material_indices = g.indices.len();
    g
}

/// A stylised head: a sphere with a muzzle, a brow, eye sockets and ears, facing the camera.
fn head() -> Geometry {
    let face = norm([0.45, 0.05, 0.87]);
    let side = norm(cross([0.0, 1.0, 0.0], face));
    let at = |x: f32, y: f32, z: f32| norm([face[0] * z + side[0] * x, y, face[2] * z + side[2] * x]);
    let bump = |d: [f32; 3], c: [f32; 3], width: f32, height: f32| height * (-(1.0 - dot(d, c)) / (width * width)).exp();
    let muzzle = at(0.0, -0.3, 1.0);
    let brow = at(0.0, 0.25, 1.0);
    let eyes = [at(-0.33, 0.12, 1.0), at(0.33, 0.12, 1.0)];
    let ears = [at(-1.0, 0.25, -0.15), at(1.0, 0.25, -0.15)];
    let chin = at(0.0, -0.75, 0.6);
    let mut g = blob([0.0, 1.0, 0.0], 0.72, |d| {
        let mut k = 1.0 + 0.08 * d[1];
        k += bump(d, muzzle, 0.3, 0.34) + bump(d, brow, 0.25, 0.08) + bump(d, chin, 0.3, 0.05);
        for e in eyes {
            k -= bump(d, e, 0.12, 0.12);
        }
        for e in ears {
            k += bump(d, e, 0.12, 0.22);
        }
        k
    });
    // Short neck so it sits on the ground.
    g.lathe(&[(0.0, 0.0), (0.42, 0.0), (0.42, 0.03), (0.3, 0.12), (0.24, 0.4), (0.0, 0.4)], 64, 0.0, [0.0, 0.2, 0.0]);
    g
}

/// The ground: a large disc at height 0.
pub fn ground() -> Geometry {
    let mut g = Geometry::new();
    g.grid(64, 24, 0.0, [0.0, -1.0, 0.0], |u, v| {
        let (a, r) = (u * 2.0 * PI, (v * v) * 30.0);
        ([r * a.cos(), 0.0, r * a.sin()], [u, v])
    });
    g.material_indices = 0;
    g
}

/// The reference picture filters and textures get (RGBA, sRGB): a simple landscape with a
/// sun, over a band of colour patches and a grey ramp, so colour, contrast and blur changes
/// all show. Rows are bottom first, as GL shaders expect texture coordinates to run.
pub fn reference_picture(n: usize) -> Vec<u8> {
    let mut px = vec![0u8; n * n * 4];
    let patches: [[f32; 3]; 8] = [[0.75, 0.2, 0.2], [0.9, 0.6, 0.15], [0.9, 0.85, 0.2], [0.3, 0.65, 0.25], [0.2, 0.6, 0.7], [0.2, 0.3, 0.75], [0.55, 0.3, 0.7], [0.85, 0.85, 0.85]];
    for y in 0..n {
        for x in 0..n {
            let (u, v) = (x as f32 / n as f32, y as f32 / n as f32);
            let c: [f32; 3] = if v > 0.82 {
                // Colour patches, then a grey ramp.
                if v < 0.91 {
                    patches[((u * 8.0) as usize).min(7)]
                } else {
                    let g = (u * 10.0).floor() / 9.0;
                    [g, g, g]
                }
            } else {
                let hill = 0.55 + 0.06 * (u * 9.0).sin() + 0.04 * (u * 23.0 + 1.0).sin();
                let sun = ((u - 0.7).powi(2) + (v - 0.25).powi(2)).sqrt();
                if v > hill {
                    let t = (v - hill) / (0.82 - hill);
                    let stripe = if ((u * 40.0 + t * 8.0).floor() as i32) % 2 == 0 { 0.92 } else { 1.0 };
                    [(0.25 - 0.1 * t) * stripe, (0.5 - 0.15 * t) * stripe, (0.2 - 0.05 * t) * stripe]
                } else if sun < 0.07 {
                    [1.0, 0.92, 0.7]
                } else {
                    let t = v / hill;
                    [0.35 + 0.45 * t, 0.55 + 0.35 * t, 0.9 - 0.1 * t]
                }
            };
            let i = (y * n + x) * 4;
            for k in 0..3 {
                px[i + k] = (c[k].clamp(0.0, 1.0) * 255.0) as u8;
            }
            px[i + 3] = 255;
        }
    }
    let row = n * 4;
    let flipped: Vec<u8> = px.chunks(row).rev().flatten().copied().collect();
    flipped
}

/// Six faces of a sky: blue above, a bright horizon, grey ground below.
pub fn reference_sky(n: usize) -> Vec<u8> {
    let mut px = Vec::with_capacity(n * n * 4 * 6);
    for face in 0..6 {
        for y in 0..n {
            for x in 0..n {
                let (u, v) = (x as f32 / n as f32 * 2.0 - 1.0, y as f32 / n as f32 * 2.0 - 1.0);
                // The direction's height for this face (+x, -x, +y, -y, +z, -z).
                let h = match face {
                    2 => 1.0,
                    3 => -1.0,
                    _ => -v / (1.0 + u * u + v * v).sqrt(),
                };
                let c = if h > 0.0 { [0.45 + 0.4 * (1.0 - h), 0.6 + 0.3 * (1.0 - h), 0.95] } else { [0.4, 0.38, 0.35] };
                px.extend(c.iter().map(|c| (c * 255.0) as u8));
                px.push(255);
            }
        }
    }
    px
}

/// A volume of smooth noise.
pub fn reference_volume(n: usize) -> Vec<u8> {
    let mut px = Vec::with_capacity(n * n * n * 4);
    for z in 0..n {
        for y in 0..n {
            for x in 0..n {
                let f = |a: usize, s: f32| (a as f32 * s).sin();
                let v = 0.5 + 0.25 * (f(x, 0.4) * f(y, 0.3) + f(z, 0.5) * f(x + y, 0.2));
                let b = (v.clamp(0.0, 1.0) * 255.0) as u8;
                px.extend_from_slice(&[b, b, b, 255]);
            }
        }
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ball_is_whole_and_faces_out() {
        let g = shader_ball();
        assert!(g.material_indices > 0 && g.material_indices < g.indices.len());
        assert!(g.indices.iter().all(|&i| (i as usize) < g.points.len()));
        // Normals on the ball point away from its centre.
        let n = g.normals[g.points.len() / 4];
        let p = g.points[g.points.len() / 4];
        assert!(dot(n, sub(p, [0.0, 1.12, 0.0])) > 0.0);
        assert_eq!(reference_picture(64).len(), 64 * 64 * 4);
        assert_eq!(reference_sky(8).len(), 8 * 8 * 4 * 6);
    }

    #[test]
    fn every_shape_is_whole_and_faces_out() {
        for s in Shape::ALL {
            let g = s.geometry();
            assert!(g.material_indices > 0, "{s:?}");
            assert!(g.indices.iter().all(|&i| (i as usize) < g.points.len()), "{s:?}");
            assert!(g.normals.iter().all(|n| (dot(*n, *n) - 1.0).abs() < 1e-3), "{s:?} has a bad normal");
            // Nothing under the ground, and something near the camera's target height.
            assert!(g.points.iter().all(|p| p[1] >= -1e-3), "{s:?} goes under the ground");
            assert!(g.points.iter().any(|p| p[1] > 0.9), "{s:?}");
            assert!(!g.lines.is_empty() && g.lines.len() % 2 == 0 && g.lines.iter().all(|&i| (i as usize) < g.points.len()), "{s:?} wireframe");
        }
        // The torus's inside faces the hole.
        let t = torus();
        let i = (0..t.points.len()).min_by(|&a, &b| {
            let l = |p: [f32; 3]| p[0] * p[0] + (p[1] - 0.82) * (p[1] - 0.82) + p[2] * p[2];
            l(t.points[a]).total_cmp(&l(t.points[b]))
        }).unwrap();
        let p = t.points[i];
        assert!(dot(t.normals[i], [-p[0], 0.82 - p[1], -p[2]]) > 0.0);
    }
}
