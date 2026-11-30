// What the studio scene shares with materials drawn in it (see `crate::material`): its
// lights and the tone curve. Each user declares `sc`, the scene's uniforms, itself.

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
    // From the frame back to the world, and the frame's size: for surfaces a vertex shader moved.
    inv_view_proj: mat4x4f,
    viewport: vec4f,
};

fn srgb(c: vec3f) -> vec3f {
    // Filmic-ish tone curve, then the sRGB transfer.
    let t = c / (c + vec3f(0.6)) * 1.6;
    return pow(clamp(t, vec3f(0.0), vec3f(1.0)), vec3f(1.0 / 2.2));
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

