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

## Phase C: parameters, vertex displacement, wireframe

- Parameters: the helper records the float scalars and vectors (up to 4) it fills that have no
  standard meaning (`Answer.params`); `Request::Set` sends the user's values, which win over the
  file's defaults by name. The app keeps them per file for the session only (never written to
  the file or the cache) and draws live when any are set. Ranges come from `// 1.0, [0.0, 3.0]`
  comments (`Adapted.ranges`), else a guess from the value. `only_used` keeps to names the file
  itself uses, so a shared preamble's inputs aren't offered.
- Vertex stages: `shaderrun::mesh_vertex_entry` is a vertex entry point that takes inputs at
  locations (one that takes none just covers the frame for its fragment stage and is drawn as
  before). GLSL goes to the helper as `glsl-vertex`. Inputs are fed from the mesh by role
  (position, normal, texture coordinates; anything else gets the material flag); `mat4`s are
  filled from the 3D camera by name (projection, view or model-view, both, else identity).
  Without its own fragment stage the surface is Filescape's clay (`fs_clay` in a copy of the
  scene shader at group 3): position comes back from the frame and depth through the inverse
  view-projection, the normal from screen-space derivatives, with a faint checker in its
  texture coordinates when it passes them on. Only the 3D view; geometry, tessellation and mesh
  stages still aren't drawn. The cost probe is a 64×64 3D drawing; vertex-only cost doesn't
  scale with picture size.
- Wireframe: `Geometry.lines` (about 48 lines each way per grid, shader part only), drawn as a
  line list after the surface, blended, pulled slightly forward with `frag_depth`; for vertex
  stages through the shader's own vertex stage so the lines move with the surface.
- Flat pictures keep alpha: see-through parts go over a checkerboard, unless the picture is
  see-through all over (most likely an alpha left at zero), which is shown opaque.

## Phase D (Rich's phase 4): advanced material systems

Rich said "proceed" (30 Nov). His Mac has no real MaterialX materials (its 651 `.mtlx` are
libraries in Blender, Xcode and the system), 19 `.usda` scenes with UsdPreviewSurface, and
`.usdz` files that mostly hold binary `.usdc`, which isn't read. Stages:

1. Materials on the reference objects (built). `src/material.rs` reads the first material of a
   `.mtlx` (standard_surface, open_pbr_surface, UsdPreviewSurface, gltf_pbr, surface_unlit) or a
   `.usda` (UsdPreviewSurface with UsdUVTexture) into slots (base colour and weight, metallic,
   roughness, specular, coat, emission, opacity, normal, occlusion), each a value or a picture.
   Graphs are followed only through images and simple steps (normalmap, convert, extract,
   swizzle, constant, multiply by a value); anything else is the surface's default, with a note.
   `material::wgsl` writes a WGSL fragment shader: the file's values in a `Material` uniform
   named after the file's inputs (so they become sliders), pictures as `texN` textures, GGX
   lighting from the studio (`sc: Scene` at group 2, filled with the scene's uniforms by the
   helper; `shadercommon.wgsl` is shared with the scene shader), normal maps through a
   derivative tangent frame. `shader::read_file` gives such files an `Info` (`Lang::MaterialX` /
   `Lang::Usd`, the pictures as includes, so the cache key follows them); `shaderrun` plans them
   for the 3D view only. Pictures are read by the app (≤ 64 MB files, made ≤ 1024 px) and sent
   after the `Load` message (`Request::Load.textures`, ≤ 8), with mipmaps made in the helper.
   The preview keeps the file's tree on a **Nodes**/**Scene** tab.
2. The user's own pictures for a shader's or material's textures (built). Under the
   parameters, **Pictures** lists the 2D textures drawn with the reference picture (from the
   helper's `reference` list) and a material's `texN` pictures, each with a menu: choose a picture
   (`asking::ask_into`, async rfd) or put the original back. Choices are per file for the session
   (`shaderlive::Inputs = (Values, Pictures)`), so any choice draws live; the live thread reads each
   picture once (`shaderrun::load_picture`) and sends it in place of the file's by name. The
   helper matches a texture by its name or the name plus `_fst` (GLSL's split samplers). Cubes,
   volumes and arrays keep their reference pictures. The cached picture is always the file's own.
3. Before and after (built). `Draw.before` asks the helper for what the shader starts from: in
   the flat views the picture it reads (the first picture sent, else the reference picture),
   stretched to the frame as the shader's coordinates see it (`before_picture`); in the 3D view
   the reference object unmoved, in the same clay (`fs_object` with `sc.params.y`). The preview
   offers **Before** as a toggle in the flat views of shaders that read a picture, and in the 3D
   view of vertex stages; it's per file for the session and draws live. A toggle rather than a
   side-by-side wipe, since the live drawing keeps one picture at a time.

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
