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

## Later phases (not built)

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
