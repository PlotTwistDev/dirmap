// The reference scene for shader previews: a neutral studio background, a ground, and the
// reference object lit by a key, a fill and a rim light with soft ambient and reflections.
// Colours are linear; the result is tone-mapped and written as sRGB-encoded values.

struct Light { dir: vec4f, col: vec4f };
struct Scene {
    view_proj: mat4x4f,
    eye: vec4f,
    key: Light,
    fill: Light,
    rim: Light,
    sky: vec4f,
    bounce: vec4f,
    bg_top: vec4f,
    bg_bottom: vec4f,
    // x: 1 when the object wears the shader's picture.
    params: vec4f,
};

@group(0) @binding(0) var<uniform> sc: Scene;
@group(0) @binding(1) var pic: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;

struct Full { @builtin(position) pos: vec4f, @location(0) uv: vec2f };

@vertex fn vs_full(@builtin(vertex_index) i: u32) -> Full {
    let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0;
    var o: Full;
    o.pos = vec4f(p, 1.0, 1.0);
    // Rows are flipped on reading back: uv.y = 1 is the top of the finished picture.
    o.uv = vec2f(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return o;
}

fn srgb(c: vec3f) -> vec3f {
    // Filmic-ish tone curve, then the sRGB transfer.
    let t = c / (c + vec3f(0.6)) * 1.6;
    return pow(clamp(t, vec3f(0.0), vec3f(1.0)), vec3f(1.0 / 2.2));
}

@fragment fn fs_background(i: Full) -> @location(0) vec4f {
    let t = smoothstep(0.0, 1.0, i.uv.y);
    let c = mix(sc.bg_bottom.rgb, sc.bg_top.rgb, t);
    // A soft vignette.
    let d = length(i.uv - vec2f(0.5, 0.55));
    return vec4f(c * (1.05 - 0.35 * d * d), 1.0);
}

struct V {
    @builtin(position) pos: vec4f,
    @location(0) world: vec3f,
    @location(1) n: vec3f,
    @location(2) uv: vec2f,
    @location(3) m: f32,
};

@vertex fn vs_mesh(@location(0) p: vec3f, @location(1) n: vec3f, @location(2) uv: vec2f, @location(3) m: f32) -> V {
    var o: V;
    o.pos = sc.view_proj * vec4f(p, 1.0);
    o.world = p;
    o.n = n;
    o.uv = uv;
    o.m = m;
    return o;
}

fn ambient(n: vec3f) -> vec3f {
    return mix(sc.bounce.rgb, sc.sky.rgb, n.y * 0.5 + 0.5);
}

fn light(l: Light, albedo: vec3f, n: vec3f, v: vec3f, shine: f32, spec: f32) -> vec3f {
    let d = normalize(-l.dir.xyz);
    let diff = max(dot(n, d), 0.0);
    let h = normalize(d + v);
    let s = pow(max(dot(n, h), 0.0), shine) * spec * (shine + 2.0) / 8.0;
    return (albedo * diff + vec3f(s)) * l.col.rgb * l.col.a;
}

fn shade(albedo: vec3f, n0: vec3f, world: vec3f, shine: f32, spec: f32) -> vec3f {
    var n = normalize(n0);
    let v = normalize(sc.eye.xyz - world);
    if (dot(n, v) < 0.0) { n = -n; }
    var c = albedo * ambient(n) * 0.55;
    c += light(sc.key, albedo, n, v, shine, spec);
    c += light(sc.fill, albedo, n, v, shine, spec);
    let rim = pow(1.0 - max(dot(n, v), 0.0), 3.0);
    c += rim * sc.rim.col.rgb * sc.rim.col.a * 0.35;
    let f = 0.04 + 0.96 * pow(1.0 - max(dot(n, v), 0.0), 5.0);
    c = mix(c, ambient(reflect(-v, n)), f * spec * 0.6);
    return c;
}

@fragment fn fs_object(i: V) -> @location(0) vec4f {
    let t = textureSample(pic, samp, i.uv).rgb;
    // The shader's picture is sRGB-encoded: back to linear before lighting.
    let tex = pow(t, vec3f(2.2));
    let albedo = select(vec3f(0.22), tex, sc.params.x > 0.5 && i.m > 0.5);
    return vec4f(srgb(shade(albedo, i.n, i.world, 40.0, 0.3)), 1.0);
}

@fragment fn fs_ground(i: V) -> @location(0) vec4f {
    let r = length(i.world.xz);
    // Contact shadow under the object, fading into the background far away.
    let shadow = mix(0.45, 1.0, smoothstep(0.35, 1.6, r));
    let lit = shade(vec3f(0.13), vec3f(0.0, 1.0, 0.0), i.world, 8.0, 0.0) * shadow;
    let far = smoothstep(2.0, 8.0, r);
    // Fades into the background where the floor meets it.
    let bg = mix(sc.bg_bottom.rgb, sc.bg_top.rgb, 0.45);
    return vec4f(mix(srgb(lit), bg, far), 1.0);
}
