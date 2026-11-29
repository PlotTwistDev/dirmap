# Shader previews

Status: phase 1 built (recognition, classification, Shader Inspector, tile badges, Ask AI
questions). Phases 2 to 6 await approval. Audit and full plan: the "Shader previews: audit and
recommended approach" doc (29 Nov 2026).

## What we found

A read-only scan of a real Mac found 3,135 shader-like files: mostly GLSL libraries (Blender,
MaterialX), 508 `.metallib` (120 of them GPU-driver bitcode runtimes rather than Metal libraries),
651 `.mtlx`, OSL and `.oso`, OBS `.effect`, iWork/GarageBand GLSL, and a project's 53
glslCanvas-style visualisers whose uniforms live in a sibling `../preamble.glsl` the app joins on
(not `#include`d). Several extensions lie: `.sl` (Blender studio lights), `.mdl` (Siri speech
models), `.fs` (F#), `.ps` (PostScript), `.metal` files that are SceneKit surface snippets.

## Phase 1 (this change): read, never run

- `src/shader.rs`: language from the extension, proved by content where the extension is shared;
  then a reader per language finds version, stages, entry points, parameters (with the meaning of
  well-known names), textures, inputs/outputs, includes (looked for next to the file, at most two
  folders up, 256 KB each), names used but not declared (and a sibling preamble that declares
  them), workgroup size, conventions (ShaderToy, glslCanvas, SpriteKit, ISF, Unity…) and guessed
  purposes. Every guess is labelled (`Sure::Guess`, "by its name", "guessed from the code").
- `Standalone` verdict: self-contained, needs reference inputs, needs pictures, needs geometry,
  no picture (compute), library, needs its app, engine only, compiled.
- Compiled shaders (`.spv`, `.metallib`, `.cso`, `.dxil`, `.dxbc`): header only (SPIR-V entry
  points and execution modes, MTLB function names and types, DXBC/DXIL shader model).
- UI: Shader / Source tabs in the preview pane and Quick Look (`preview::shader_view`), a
  "Shader" row in Details, `GLSL · Fragment` badges on large map tiles, `Sort::Shader` questions in
  Ask AI with `Info::summary()` sent along (`askabout::add_shaders`).
- HLSL, Metal, OSL and similar borrow the C++ grammar for syntax colours.

## Phase A: decode and draw on request

- `src/shaderrun.rs`: adapts WebGL, glslCanvas and ShaderToy GLSL to what naga reads (`#version
  450`, bindings, separate textures and samplers), joining includes and a folder's
  `preamble.glsl`, with a line map so naga's errors point at the user's file and line. Checks GLSL,
  WGSL and SPIR-V with naga, plans the views (2D, filter, 3D) from the entry point's inputs and
  texture use, and keeps the drawn pictures (PNG and a JSON note) in the cache keyed by the
  renderer version, the view, and the size and date of the shader and every file it uses.
- `src/shaderhelper.rs`: `filescape --shader-worker`, a child process that talks length-prefixed
  JSON on stdin/stdout. One draw at a time, killed after 6 s (20 s to start). Source ≤ 256 KB,
  pictures ≤ 1024². A 64² probe measures GPU time; a draw estimated over 1.5 s is made smaller
  (for 3D, the wrapped picture), and a shader whose probe alone is over budget is refused.
  Uniforms are filled by name with reference values and reported; textures get a reference
  picture, sky cube or noise volume.
- `src/shadergeom.rs`, `src/shaderscene.wgsl`: the shader ball, ground, reference pictures and a
  studio scene (key, fill and rim light, ambient, Fresnel reflection, a ground fading into the
  background), made in code.
- UI: Rendered / Overview / Source tabs (Source until something is drawn), the view switch, an
  **Adapted preview** note, and **Render Shader** on hovered or selected map tiles. Tiles show
  the cached picture; finished draws invalidate tiles through a generation count.
- A separate process stops a runaway shader from taking the app down and lets us kill it, but
  can't stop a GPU hang: the driver's own watchdog (TDR on Windows, Metal's on macOS) does that.

## Phase B: interactive 3D and animation

- `src/shaderlive.rs`: once a shader has been drawn, pictures that differ from the cached
  standard view (turned, another object or light, another time) are drawn live in the helper,
  latest request wins, smaller while dragging or playing. `Look` (object, light, camera, time)
  is persisted globally so it holds across Previous/Next; playing is per file and stops when
  the window loses focus or the file changes. Nothing live is cached on disk.
- `shadergeom::Shape`: shader ball, sphere, bevelled cube (rounded box from six face grids),
  torus (normals against the ring), plane, cylinder (lathe, uv by arc length) and an original
  stylised head (a sphere with muzzle, brow, sockets and ears; no third-party mesh).
- `shaderhelper::Lighting`: Studio, Outdoor, Neutral, High contrast rigs; `Draw` gained `pan`,
  `shape` and `lighting` (serde defaults keep older requests valid).

## Later phases (not built)

C: parameters, vertex displacement on a subdivided mesh, wireframe.

The earlier list, for reference:

2. Parse with naga (`glsl-in`, `spv-in`) for exact diagnostics, through a text adapter (naga needs
   GLSL 440+ and separate textures and samplers; a spike parsed 84 of 100 real files).
3. Render self-contained fragment shaders in a helper process (`Filescape --shader-worker`) after
   a click: source ≤ 256 KB, ≤ 1024² pictures, a 64×36 cost probe, 2 s timeout then kill, one
   render at a time. A spike rendered nine visualisers with wgpu off-screen.
4. Animation (only when activated; paused off-screen, unfocused, or with reduced motion) and
   temporary parameter controls with Reset.
5. Post-processing shaders on a reference picture.
6. Vertex and surface shaders on reference geometry.

All of the above is Free. Pro candidates only: batch comparison, custom geometry, dependency
graphs, advanced diagnostics.
