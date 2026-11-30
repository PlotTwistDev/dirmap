// The reference scene for shader previews: a neutral studio background, a ground, and the
// reference object lit by a key, a fill and a rim light with soft ambient and reflections.
// Colours are linear; the result is tone-mapped and written as sRGB-encoded values.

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




@fragment fn fs_object(i: V) -> @location(0) vec4f {
    let t = textureSample(pic, samp, i.uv).rgb;
    // The shader's picture is sRGB-encoded: back to linear before lighting.
    let tex = pow(t, vec3f(2.2));
    var albedo = select(vec3f(0.22), tex, sc.params.x > 0.5 && i.m > 0.5);
    if (sc.params.y > 0.5 && i.m > 0.5) {
        // Clay, as a vertex stage with no fragment stage is shown.
        let c = floor(i.uv * 8.0);
        albedo = vec3f(0.30, 0.26, 0.22) * select(1.0, 0.8, ((i32(c.x) + i32(c.y)) & 1) == 1);
    }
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

// The wireframe: a thin dark line, a little in front of the surface so it isn't hidden by it.
struct Wire { @builtin(position) pos: vec4f };
struct WireOut { @location(0) c: vec4f, @builtin(frag_depth) depth: f32 };

@fragment fn fs_wire(i: Wire) -> WireOut {
    var o: WireOut;
    o.c = vec4f(0.02, 0.02, 0.03, 0.55);
    o.depth = i.pos.z * 0.9998;
    return o;
}

// A surface a vertex shader moved, in Filescape's clay: where it is comes back from the
// frame and its depth, and which way it faces from how that changes across the frame.
fn clay(p: vec4f, uv: vec2f, has_uv: bool) -> vec4f {
    let ndc = vec4f(p.x / sc.viewport.x * 2.0 - 1.0, 1.0 - p.y / sc.viewport.y * 2.0, p.z, 1.0);
    let w = sc.inv_view_proj * ndc;
    let world = w.xyz / w.w;
    let n = cross(dpdx(world), dpdy(world));
    var albedo = vec3f(0.30, 0.26, 0.22);
    if (has_uv) {
        // A faint checker in its texture coordinates, so stretching shows.
        let c = floor(uv * 8.0);
        let odd = (i32(c.x) + i32(c.y)) & 1;
        albedo = albedo * select(1.0, 0.8, odd == 1);
    }
    return vec4f(srgb(shade(albedo, n, world, 30.0, 0.25)), 1.0);
}
