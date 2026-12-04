# What's new

## Next version

Not released yet.

### Beta

- Filescape now says it's in beta: the window title reads **Filescape Beta**, and the reminder at start, **Help > About Filescape** and the version under Settings say so, with a link to tell us what you find. See [About Filescape](about.md#beta).

### How AI models are compressed

- AI Models recognises GPTQ, AWQ, EXL2, EXL3, MLX, bitsandbytes, HQQ, FP8, BitNet and LittleBit
  models from the files their publishers put beside them, and says which software runs each.
  Their parameter counts are now right (they were up to 8 times too low), and precision shows
  the method, such as **GPTQ 4-bit**.
- The Inspector's Overview shows **What Filescape can do** with each model, a **Compression &
  Efficiency** card (sizes at other precisions with this file among them, memory needed here,
  commercial use, and other versions on this computer) and a **Commercial use** line.
- **Will it run?** knows that integrated graphics share main memory, measures memory speed,
  gives a labelled speed estimate, and lists models that would run instead.
- **Get a model…** in Ask AI now offers four models Filescape has tried, Lightweight to Larger,
  and says which fit this computer. A model Filescape can't run has **Get a ready-made build…**.
- The Lab has a **Tasks** tab: 16 file jobs (explaining a log or code, pulling facts out of a
  CSV, following a format, remembering long text) scored by rules, to compare builds of a model.
  Speed results now also record the model's size on disk, load time and Filescape's memory use.

### Sharper font previews

- A font's specimen in the preview pane and Quick Look now fills the space it has and is drawn at
  your screen's own resolution, so it's sharp on Retina and other high-density displays. It's
  drawn in the theme's text colour, and a short pane shows fewer lines in larger type rather than
  shrinking them all. Font pictures on large map tiles are sharper too.

### Drag and drop

- Dragging files shows a card by the pointer: thumbnails or icons of up to three of the items in
  a stack, how many there are, their total size when it's known, and what a drop will do, such as
  **Move 5 items to Documents** or **Upload 8 files to nas**. Move is blue, Copy green, server
  transfers violet. The card changes as soon as you press or let go of the keys that switch
  between moving and copying.
- The folder, tab or path part under the pointer gets an outline and tint in the same colour,
  gliding from one to the next, without moving anything in the list.
- When a drop can't go somewhere, the card says why: **Already in this folder**, **Cannot move a
  folder into itself**, **Destination is read-only** (archives, or folders you can't change).
- Storage Analysis' file manager uses the same card and rules as Files.
- **Escape** cancels a drag.
- Hold dragged items over a folder, a part of the path or a sidebar place and it opens after a
  moment, with a ring filling on the card while you wait, so you can reach a folder deep down
  without letting go. Tabs show the same ring before they switch.
- The card lifts into place as you pick items up, its stack fans out, it glides into the folder
  you drop on and fades away if you cancel. The highlight slides from one folder to the next.
  None of this happens when your system is set to reduce motion (Reduce motion on macOS, Show
  animations off on Windows, animations off in GNOME).
- After a drop, the status bar says what really happened once the work is done: **Moved 5 items to
  Documents**, **Copied 3 of 5 items to Backup** with what was skipped or went wrong, and Undo
  where it can be undone. A copy that won't fit is refused before it starts (**Not enough space
  for this in Backup: it needs 12 GB, and the drive has 3 GB free**). Errors give the reason in
  words: no permission, the drive is full or read-only, a file too big for a FAT32 drive, a
  network location that isn't available.
- Lists, the Icons view, columns and the sidebar scroll when you drag items near their top or
  bottom edge.
- In Storage Analysis, drag a selected tile on the treemap, or a selected segment on the
  sunburst, to move or copy it into another folder there, into the file manager or onto a
  sidebar place. Items dragged from the file manager can be dropped onto the treemap and
  sunburst too: the folder under the pointer gets the outline. Dragging anything that isn't
  selected still pans the map.
- Drop files from Finder, Explorer or another app onto Filescape to copy them into the folder
  shown: the focused pane in Files and Remote (a server folder gets an upload), the file manager
  in Storage Analysis. While you hold them over the window, the folder is outlined and a card
  says what will happen. The system doesn't say where the pointer is until you let go, so it's
  the folder shown rather than the one under the pointer.
- Make links by dragging: **Alt** on Windows makes shortcuts, **⌥⌘** on a Mac makes aliases and
  **Ctrl+Shift** on Linux makes symbolic links, named as each system does (**report.pdf -
  Shortcut**, **report.pdf alias**, **Link to report.pdf**) when the name is taken. Alt no longer
  copies on Windows; Ctrl does.
- Drag with the right mouse button and Filescape asks what to do when you let go: **Move here**,
  **Copy here**, a shortcut, alias or link here, or **Cancel**, with what a plain drag would do
  first, in bold. Let go in the folder the items are already in, on empty space or among its
  files, and it offers **Create a copy here**, which duplicates them (**Photos copy**). With the
  left button, holding the copy key (**Ctrl**, **⌥** on a Mac) does the same straight away.
- Keys let go at the same moment as the mouse button no longer change what a drop does.
- Dragging pictures out of Filescape on a Mac shows the pictures themselves, not their icons.
- **Settings > General > Appearance > Drag and drop**: Enhanced (the card), Minimal (one line) or
  System (the system's pointer shapes).

### Drawing materials

- MaterialX documents (`.mtlx`) and USD text scenes (`.usda`) that hold a material can be drawn
  like shaders: **Render Shader** shows the material on the shader ball (or any of the other
  objects, under any of the lights) on the **Rendered** tab, and on its map tile. Filescape
  reads the surface (MaterialX's standard_surface, OpenPBR, UsdPreviewSurface, glTF PBR or
  unlit) and draws its own physically based version of it, with the pictures it names that sit
  next to it: colour, roughness, metalness, normal maps, emission, coat.
- Values the material sets get sliders and colour pickers, as a shader's parameters do.
- Parts of a node graph Filescape doesn't follow (noise, maths between pictures) are drawn at
  the surface's default and listed under **Adapted preview**, as are missing pictures.
- The **Nodes** tab (**Scene** for USD) keeps the tree of the material's nodes or the scene's
  prims beside the picture.

### Your own pictures in shaders

- Once a shader or material is drawn, **Pictures** lists the textures it reads. Each has a menu
  to draw it with a picture of your own (PNG, JPEG, WebP, TIFF, EXR and other picture files) in
  place of Filescape's reference picture or the picture the material names, and to put the
  original back. Your pictures last while Filescape is open and never change the file.

### Before and after

- **Before** shows what a shader starts from, so you can flick between the two: the picture a
  filter reads (yours, if you chose one), or the reference object as it is before a vertex
  shader moves it. Click it again for after.

## Version 0.4.0

Released 29 November 2026.

### A Windows installer

- Windows has an installer, `Filescape-windows-setup.exe`. It installs Filescape just for you, with
  no administrator password, adds it to the Start menu and removes it from **Settings > Apps**;
  running a newer setup replaces the old version in place. `/ALLUSERS` installs it for everyone.
  The zip is still there as a portable copy that runs from any folder. See
  [Installation and first launch](../getting-started/installation.md).

### Previous and next file in every preview

- Quick Look and the preview pane, in Files and Storage Analysis, have **◀** and **▶** with a
  counter such as **24 of 430 files**, to go through a folder one file at a time. Click the counter
  to go through all files, files with a preview, the same kind, the same extension or only the
  selected files. A picture's zoom and a 3D model's angle carry over. Quick Look opened from the
  map now steps through files too. See
  [Previous and next file](../views/file-manager.md#previous-and-next-file).

### Auditioning sounds

- A new sound preview: the waveform with loop regions and cue points, elapsed and total time,
  transport buttons and a volume that's remembered.
- **Auto-Audition** (off until you turn it on) plays each sound as it's selected, so you can go
  down a folder of samples with the arrow keys; videos can do the same. Only the file you stop on
  plays, and sounds only in the cloud are never played.
- **When a sound ends**: **Play All**, **Loop Folder** or **Shuffle**. Numbered sound sets can be
  opened up and auditioned one by one.
- In Quick Look, **Space** or **K** plays and pauses a sound or video, and **Shift+←**/**→** jump
  five seconds. See [Auditioning sounds](../views/file-manager.md#auditioning-sounds).
- Sounds and videos play on their own treemap tiles, and **Follow Selection** pans the map to the
  file you step to. See
  [Playing sounds and videos on a tile](../views/treemap.md#playing-sounds-and-videos-on-a-tile).

### The map keeps your place

- When the window or a pane changes size, the treemap keeps the item you were looking at in the
  same place instead of showing an unrelated part of the new layout, and Back and Forward find
  it again. **Lock Focus** pins an item so it stays in view whenever the map changes shape. See
  [Lock Focus and the focus actions](../views/treemap-navigation.md#lock-focus-and-the-focus-actions).

### Select with a box

- Drag a box from empty space in the Files list, icon grid or columns to select the items it
  touches. **Shift** adds to the selection, **Ctrl** (**⌘** on a Mac) flips items in or out, and
  **Escape** puts the old selection back.

### Swift modules

- `.swiftmodule` folders and `.swiftinterface` files show their platform, deployment target,
  architectures and Swift version, with the API as a searchable outline or as the interface in
  Swift colours. A prebuilt module in Xcode's toolchain finds the SDK interface it came from.

### Files known by what's inside

- A file whose name says one thing and whose contents say another is now previewed as what it
  really is. On a Mac, `.exs` files are often Logic sampler instruments rather than Elixir code,
  `.mts` files TypeScript rather than video, `.hdr` files XML rather than HDR pictures and `.tex`
  files RealityKit textures (TIFF pictures) rather than LaTeX.
- Text files with names Filescape doesn't know (property lists, `.strings` tables, `.tbd` stubs,
  `.pyi` and shader files) now show their first lines on map tiles too, not just in the preview pane.
- Files nothing can read show their **Bytes** in the preview pane and Quick Look: the first 64 KB as
  offsets, hexadecimal and characters, with **Text inside** listing the readable text found in them.
  See [Quick Look and the preview pane](../views/file-manager.md#quick-look-and-the-preview-pane).

### Web fonts

- WOFF and WOFF2 web fonts (`.woff`, `.woff2`) now show a specimen like any other font, in the
  preview, Icons view and on map tiles. The details say how small the web font is packed compared
  with the font inside it.

### Colour LUTs

- Colour look-up tables now preview like Apple's `.scube` colour cubes: a test picture before and
  after, slices through the cube, and **Export as .cube**. Read: Adobe and DaVinci Resolve `.cube`
  (3D and 1D), Autodesk `.3dl`, Sony Imageworks `.spi1d` and `.spi3d`, Cinespace `.csp`, the
  16-bit `.3dlut` cubes that camera makers' log-to-video conversions ship as, and Apple's
  compressed `.zcube` cubes. The details give the format, size, precision and input and output
  ranges. A 1D LUT is shown as the cube it makes.

### Property lists, JSON and strings tables

- Property lists (XML and binary), `.stringsdict` files, JSON and XML now open as a **Tree** of keys
  and values to fold open, with **Text** a click away. Binary property lists, which showed nothing
  before, also show their keys and values on map tiles.
- Apple strings tables (`.strings`) show as a table of keys and translations, and `.loctable` files,
  which hold every language at once, as a table per language.

### Colour profiles and palettes

- ICC colour profiles (`.icc`, `.icm`) show their gamut: the profile's primaries drawn over the
  colours the eye can see, beside sRGB's for comparison, with its tone curves underneath. The
  details give the profile's name, kind, white point, how much larger or smaller than sRGB it is,
  its curve and version. Profiles built only from lookup tables (most printer profiles) show their
  details and curves.
- Colour palettes show their swatches, one to a row with the colour's name and value; click a row
  to copy its hex value. Map tiles show the swatches as a grid. Read: Mac colour lists (`.clr`),
  Adobe Swatch Exchange (`.ase`), Photoshop swatches (`.aco`) and colour tables (`.act`), GIMP
  palettes (`.gpl`) and Xcode colour themes (`.xccolortheme`). CMYK and Lab swatches are shown
  converted to screen colours, without a colour profile, so they are close rather than exact.

### Shaders

- Shader files have their own preview: a **Shader** tab says which language and stage a shader is
  (GLSL, WGSL, HLSL, Metal, OSL, MDL and more), whether it could run on its own or needs a mesh,
  pictures, its app or missing files, the parameters it takes, what it includes and what it
  probably does, marking guesses as guesses. **Source** shows it in syntax colours, now for HLSL,
  Metal and OSL too. Compiled shaders (SPIR-V, Metal libraries, DirectX bytecode) show what their
  header says. Nothing is compiled or run. See [Previews](../views/file-manager.md).
- Map tiles of shaders show their language and stage, and Ask AI suggests shader questions
  (**What does this shader do?**, **Is it self-contained?**) with what Filescape read from it.

### Page through documents on the map

- A PDF's tile on the treemap now has its own page arrows and counter: point at it (or select it)
  and click **‹** **›**, press **←** **→**, hold **Shift** and turn the wheel, or click the counter
  to type a page. Each tile keeps its own page, so several documents can be compared side by side,
  and the pages stay put while you zoom, pan, resize or switch between Files and Storage
  Analysis. Pages are drawn at the size the tile is shown, sharp enough to read when you zoom in.
  See [Turning pages on a tile](../views/treemap.md#turning-pages-on-a-tile).
- Pages turn on the tiles of multi-page TIFFs and comic books (`.cbz`, which now show their
  first page on tiles and in Icons view too), and sheets and slides turn on spreadsheet and
  presentation tiles, shown as text.
- A document tile's **⋯** menu shows its page in the preview pane, keeps the tile and the pane
  in step if you like (off by default, so they can show different pages), goes back to the first
  page, opens the file or Quick Looks it at that page.

### Colour cubes

- Apple Core Image colour cubes (`.scube`), the look-up tables behind effects such as Noir,
  Chrome and Instant, preview as a test picture before and after, with slices through the cube,
  and **Export as .cube** saves one as a standard LUT for video and photo apps. See
  [Quick Look and the preview pane](../views/file-manager.md#quick-look-and-the-preview-pane).

### Charts of numbers

- NumPy arrays (`.npy`, `.npz`), MATLAB files (`.mat`), netCDF files (`.nc`) and Weka tables
  (`.arff`) preview as a chart: a line for a series, a heat map for a grid, with the range, mean
  and missing values in the details. Point at the chart to read the values. **Contents** lists
  an archive's arrays or a file's variables with their types and sizes. Arrays of Python objects
  are never unpickled, and MATLAB 7.3 and netCDF-4 files (which are HDF5) are named but not read.
- CSV files and spreadsheets with columns of numbers get a **Chart** beside the table, one line
  per column, and plain text files that are tables of numbers open on a chart. See
  [Quick Look and the preview pane](../views/file-manager.md#quick-look-and-the-preview-pane).

### Textures, icons and asset catalogs

- GPU textures preview as pictures: DDS, KTX, KTX2, ASTC and PVR files, compressed with BC1 to
  BC7, ETC1, ETC2, EAC, ASTC or PVRTC, or uncompressed. The largest picture is shown (the
  first mipmap level, face and layer), and the details give the compression, mipmaps and faces.
- Apple icon files (`.icns`) show their largest picture, with every size they hold, and Xcode
  asset catalogs (`.xcassets` folders) show a grid of their images, app icons and colours.

### Instruments, tunings and haptics

- SFZ sampler instruments show a key map: which sample plays on which keys and velocities, on a
  keyboard, with samples that aren't next to the file outlined in red.
- Scala tunings (`.scl`) chart how far each note is from equal steps, with a table of degrees.
- Apple haptic patterns (`.ahap`) draw their intensity and sharpness over time.
- Audio Unit presets (`.aupreset`) open as a tree and say which plug-in they're for.
- Core Audio (`.caf`), ringtone (`.m4r`), AIFF-C (`.aifc`) and Sun/NeXT (`.au`, `.snd`) sound files
  join the sound preview.

### Programs and AI models

- Programs and libraries show what they're built for and what they use, read from the file
  without running it: Mac programs and libraries (including universal ones, with each
  architecture), Linux programs, libraries and kernel modules, and Windows DLLs and drivers. The
  details give the processor, the oldest system it runs on, the libraries it needs and whether
  it's signed; the preview lists the libraries, sections and, for a DLL, what it exports. Files
  with no extension are recognised by their first bytes.
- WebAssembly modules (`.wasm`) list their imports and exports, with the language they were
  written in where the module says. Electron app archives (`.asar`) show their files as a tree.
- AI model files open in the preview pane as well as AI Models: GGUF and safetensors show their
  details and metadata, what their weights are stored as, and every tensor in a tree by name.
  ONNX and Core ML models (`.onnx`, `.mlmodel`, `.mlpackage`) show their inputs and outputs and
  count the operations they use. The weights are never loaded.

### Scenes and materials

- USD scenes (`.usda`, and text `.usd`) open as a **Tree** of their prims, from the top of the
  scene down, with each prim's type and properties, variant sets, and the files the scene uses
  (marked when missing). The details give the default prim, up axis, units, frames, how many
  prims of each type and how many materials. The text is a click away.
- USDZ packages list their files, and show their scene when it's stored as text. Binary USD
  files are named with their version but not read yet.
- MaterialX documents (`.mtlx`) show each material traced back through its shader to the nodes
  and textures that feed it, with node graphs and node definitions, and the textures it uses
  marked when missing. Includes aren't followed and nothing is compiled.
- RealityKit materials (`.rematerial`) open as a tree, and the details say which definition they
  build on and how many constants, colours and textures they set.

### Drawing shaders

- A shader's preview has a **Rendered** tab and a **Render Shader** button: GLSL (including
  WebGL, glslCanvas and ShaderToy-style shaders) and WGSL fragment shaders are drawn on the
  graphics chip in a separate helper, only when you click. Procedural shaders show as a flat
  picture, filters on a reference picture, and anything can be seen in **3D** on a shader ball
  under studio lights. Inputs the shader's app would supply (time, resolution, audio levels,
  textures) get reference values, and the preview says which: **Adapted preview**.
- The **Overview** tab now has **Diagnostics**: whether the shader compiles, with problems at
  the line of your file where they are, and whether and how it can be drawn.
- Map tiles of shaders have their own **Render Shader** button while you point at them, and
  keep the picture afterwards, without running the shader again, until the shader or a file it
  includes changes. Shaders are never run while scanning or browsing.
- Once a shader is drawn, its **3D** view can be turned by dragging, moved with a right-drag or
  Shift-drag, and zoomed with the wheel; double-click or **Reset** puts it back. Show it on a
  sphere, bevelled cube, torus, plane, cylinder or head as well as the shader ball, lit as
  **Studio**, **Outdoor**, **Neutral** or **High contrast**. The object, view and light stay
  the same as you go from shader to shader, so they're easy to compare.
- Shaders that move have **Play** and a time slider. They only play when you press it, and
  stop when you look at another file or switch away from Filescape.
- **Parameters**: a drawn shader's own inputs (a speed, a colour, an amount) get sliders and
  colour pickers under the picture, using the ranges the file gives where it gives them, and the
  picture follows as you change them. **Reset parameters** puts the file's values back; nothing
  is saved to the file.
- Vertex shaders (GLSL `.vert` and WGSL with a vertex stage) are drawn too: they move the
  reference object, which is finely divided so the movement shows, and the surface is shown in
  clay (or with the shader's own fragment stage). Matrices are filled from the 3D view's camera
  by their names (`projectionMatrix`, `modelViewMatrix`, `mvp`), so turning and zooming work.
- **Wireframe** shows the object's mesh over the shader, moving with it.
- Shaders that are see-through in places are shown over a checkerboard.

## Version 0.3.0

Released 28 November 2026.

### Ask AI in Files

- The Files preview pane has an **Ask AI** tab beside **Preview** and **Details**, and **Ask AI**
  buttons under the preview and in Quick Look. The selected file or folder is what you're asking
  about, with suggested questions for what it is: a licence, a log, code, a spreadsheet, a folder.
  It shares the loaded model with the AI Models workspace and has its own conversation, which
  **Open in AI Models** carries over. Picking something else mid-conversation asks before changing
  what the chat is about. See [Ask AI in Files](../views/ask-ai.md#ask-ai-in-files).
- Right-click a file, folder or several items for an **Ask AI** submenu: summarise, explain, compare,
  understand a folder's structure, what a project is for, storage use, possibly unnecessary files
  and related files. Selecting several items asks about all of them, with no limit on how many.
  See [From the right-click menu](../views/ask-ai.md#from-the-right-click-menu).
- Ask AI can now read PDFs (page by page), EPUB books, Word, PowerPoint, OpenDocument and Excel
  files, as well as plain text.
- When the model wasn't given everything, a **⚠ Partly included** line under the answer says
  what was left out, such as "pages 1 to 6 of 40" of a PDF, documents not read for lack of room,
  or "listed 40 of 1,250 items" of a large folder, and **Measured by Filescape** shows the sizes and dates Filescape
  measured itself, apart from the model's answer. See
  [Asking about files and folders](../views/ask-ai.md#asking-about-files-and-folders).
- Answers cite files and lines, like `[config.yaml:12]`, and **Cited** under the answer checks
  each one against what the model was given: real ones link to the file and show the line,
  made-up ones are crossed out. See
  [Asking about files and folders](../views/ask-ai.md#asking-about-files-and-folders).
- Ask AI can look at pictures with a model that can see, such as Gemma 3 or Qwen2.5-VL: Filescape
  loads its vision projector (the `mmproj` file beside it, or an Ollama model's projector) with it,
  and a selected picture gets **Describe this picture** and **What text is in it?**. See
  [Asking about pictures](../views/ask-ai.md#asking-about-pictures).
- Asking about an AI model file gives the model what Filescape reads from it (family, size,
  precision, context) and whether this computer could run it, instead of a guess from its name.
- Ask AI's conversations are easier to read, the same in AI Models, the Files tab and Quick
  Look: your questions in a tinted bubble, answers under the model's name with roomier lines
  and paragraphs, Markdown headings, lists, tables that scroll sideways and code blocks coloured
  by language with their own **Copy**. **Conversation text size** in Settings › Files › Ask AI
  sets their size apart from the rest of Filescape.
- A document too long for the model's context is no longer cut to its start: Ask AI includes the
  passages that match the question (for a licence, the clauses about commercial use or
  warranties), or passages from all through it for a general question, and says which lines
  went in. Small documents go in whole, and Ask AI works out the room from the context left after
  the conversation and the answer.
- Under each answer: **Copy**, **Copy as Markdown**, **Save** and **Write again**. When a file was
  only partly given, **Review the rest** asks again with the parts the model hasn't seen. The
  question box grows as you type, has a round Send button that turns into Stop, and **Jump to
  latest** brings you back to the end after scrolling up. A question too long for the model's
  context is sent again with less of the file instead of failing.
- Gemma 4 and gpt-oss thinking is shown under **Thought about it** instead of in the answer, and
  line references like `[12]` are checked when the question is about one file.
- Large folders: Ask AI describes a folder's shape first, the folders inside it up to three
  levels down, then its largest items, and never reads more files than fit in the model's
  context.
- Every Ask AI conversation ends with the same note: **Private · Local processing · Read-only**,
  "Local AI models can make mistakes…", and an **ⓘ** that explains the limits.

### Extract archives, now free

- Browsing into archives, **Extract Here** and **Extract To…** are free.
- RAR archives open like folders and extract, through 7-Zip or the bsdtar that comes with macOS
  and Windows (on Linux: 7-Zip, bsdtar or unar). tar.zst archives work too.
- Single compressed files (`.gz`, `.xz`, `.bz2`, `.zst`) can be unpacked with **Extract Here**.
- Mac disk images (DMG) show the files inside them in the preview, read through the system on a
  Mac and through 7-Zip on Windows and Linux.
- An **Extract** button under the preview, in Files and in Storage Analysis, and **Extract Here**
  and **Extract To…** on Storage Analysis's right-click menu. See [Archives](../views/file-manager.md#archives).

### Numbered data files aren't treated as frames

- Numbered files that aren't pictures, such as NumPy `.npz` archives, still group into one row in
  Files but show as a plain numbered set: no **Play**, and skipped numbers are a neutral note
  instead of an orange "missing frames" warning. See
  [Image sequences](../views/file-manager.md#image-sequences).

### Eject drives

- External drives, USB sticks, SD cards and disk images can be ejected from Filescape on macOS,
  Windows and Linux: the **⏏** button by a drive in the sidebar and in **Computer**, or **Eject**
  on its right-click menu. Disk images stored on a drive are ejected first, and when an app is
  still using the drive Filescape names it, with **Try Again** and **Force Eject**. See
  [Ejecting drives](../views/file-manager.md#ejecting-drives).

### Where a database's space goes

- SQLite previews show how much of the file each table takes, run the tabs largest first and
  open on the largest table, so a big database whose first table is empty no longer looks empty.
  Search-index tables are counted with their index, and the details name the three largest
  tables and any unused space a VACUUM would give back.

### Easier to read maps

- **Display > Detail on the map**: **Minimal**, **Balanced** or **Detailed** names and sizes on
  the tiles, with shares at Detailed. Remembered, and shared by Storage Analysis and the dock.
- The clicked item's ring now reads on any tile colour, and a zoomed-in map shows how far it's
  zoomed. See [How much is written on the tiles](../views/treemap.md#how-much-is-written-on-the-tiles).

### One map, two places

- The analysis dock in Files has the same toolbar as Storage Analysis, in a compact form:
  **Treemap** / **Sunburst**, **Follow**, **Colour**, and display options under **⋯**. It keeps its
  own colours.
- **Follow** can now follow the **left** or **right** pane as well as the active one or the
  selection, or be **Locked** on one folder.
- **Open in Storage Analysis** takes the dock's folder, view, colours and selection with it, and
  **Reveal in Files** (on Storage Analysis's right-click menu and Preview pane) goes the other way.
- The dock's information line says how much of a folder is only in the cloud.

### Panes that make room for the map

- The Preview pane beside the Storage Analysis map has **Preview** and **Details** tabs, opens by
  itself when you click a tile and folds away when nothing is selected. Pin it to keep it open.
  It remembers its width and tab, and has **Reveal in Files** to jump to the item in the Files
  workspace. See [The preview pane](../views/treemap.md#the-preview-pane).
- The Insights panel (File types, Sizes, Changes, Duplicates, Sequences) folds away too, with
  **Alt+I** (**⌥I**). Folded panes leave a narrow rail at the window's edge with a button for each.

### Totals, legend and storage under the map

- Under the Storage Analysis map, a strip of totals: **On disk**, **Logical size**, **Cloud only**,
  **Reclaimable**, **Files**, **Folders** and, with a filter on, **Matching**. The total the map is
  sized by is highlighted, and clicking another switches to it. Cloud-only data is never counted
  as on this computer. See [The summary under the map](../views/treemap.md#the-summary-under-the-map).
- A new legend shows each type's colour, size and share. Point to a type to see where those
  files are on the map, click to highlight them, and Ctrl+click (⌘-click) to highlight several.
  **All N types** lists every type, sortable by size, count or name. The Files dock uses the
  same legend.
- **Details** and **Storage** open the scan's details and the cloud storage breakdown, now a
  full-width bar with Reclaimable beside it. The status bar keeps to what's happening.

### A calmer Storage Analysis toolbar

- The controls above the map are one row now: **Treemap** / **Sunburst**, a **Size** menu, a
  **Colour** menu, **Filters**, a search box and a **Display** menu. Back, Forward, Up, Whole map
  and Zoom to selection sit beside a breadcrumb of the folder on the map, whose last part opens
  the scan controls. In a narrow window, menus fold into **⋯** instead of wrapping.
- Filters moved into a **Filters** panel that stays open while you use the map: file types,
  where files are stored, size presets and ranges, and a new **Last changed** filter (last 7 or
  30 days, last year, or untouched for over a year or five years).
- Each filter that's on shows as a removable chip under the toolbar, with **Highlight** /
  **Only matches**, the match count and **Clear all**. With no filter on, the row is hidden.
  See [Filtering overview](../filtering/overview.md).

### Storage Analysis keeps up with changes

- Files added, changed or removed after a scan now show in Storage Analysis by themselves: a
  download appears in the map a second or so after it finishes, and a file deleted in another
  app disappears. Downloads still being written (.crdownload, .part, Safari's .download) are left
  out until they're done. Turn it off under **Settings > General > Keep up with changes**. See
  [Changes after the scan](../getting-started/scanning.md#changes-after-the-scan).

### Gaussian splat scenes

- **SPZ** files (every version) and **PLY** splat scenes now preview in Files and Storage
  Analysis: the splats drawn for real on the graphics chip, to turn, move and zoom about, with
  their view-dependent colour (points where the graphics can't), the splat count, colour detail, size and
  the graphics memory it would need, and checks for invisible, oversized or stray splats. PLY
  files are told apart by their header, so meshes still show as models, and PLY point clouds now
  show their points instead of "no faces to show". See
  [Quick Look and the preview pane](../views/file-manager.md#quick-look-and-the-preview-pane).
- More splat formats: **compressed PLY** (PlayCanvas and SuperSplat), **SPLAT**, **KSPLAT**,
  **SOG** (bundled or loose), **GLB** files with Gaussian splats, and **web pages exported
  from SuperSplat**, whose embedded scene is read without running the page.
- Splat thumbnails in Icons view and on map tiles are drawn as real splats on the graphics
  chip, and map tiles show the format and splat count. Quick Look has **◀** and **▶** buttons
  for the previous and next file, and a camera button on a splat scene saves the view as a PNG
  of up to 4K.
- A splat scene's preview can show its splats as outlines or centres, or in false colour by
  opacity, size, crowding or distance; **Problems** picks out the splats the checks found,
  including a new check for floaters. There's also a box round the main body, a field of view
  control, and **W A S D** to move about. Turning a scene is smoother: pictures arrive while you
  drag, at half size, instead of only when you stop.
- The **Storage optimiser** under a splat scene's details measures how big it would be as SPZ,
  compressed PLY or standard PLY, and saves a converted copy, read back and checked, next to
  the original, which is kept. As SPZ, a trainer's PLY is often about a tenth of the size.
- **Compare Scenes** (Professional): select two splat scenes and right-click to see them side
  by side, split by a line you drag, or as their difference, turning together, with how alike
  the pictures are and both scenes' details side by side.
- **Splat scenes that change over time** play in the preview: 4D scenes (Space-Time
  Gaussians Lite PLYs) and numbered splat files in a folder, with a play button and a
  slider under the picture.
- **Big splat scenes** kept in chunks preview: streamed SOG (`lod-meta.json`), and XGRIDS LCC
  and LCC2, showing the most detailed level that fits. Chunks only in the cloud are counted,
  never downloaded.
- **Splat training folders** preview as a summary of what trained them, the photos and
  starting points used, and the scenes saved along the way. Professional adds what takes the
  space and a timeline of each saved scene by training step, with its splat count.

### The AI Models workspace

- **🖴 Storage** shows how much space AI models take, by app, and finds what can be freed: Ollama
  downloads no model uses, unfinished downloads and older Hugging Face versions. Extra copies of a
  model are listed for information only, since an app or extension may load either one. Each item
  lists what it changes, with one confirmation. Right-click a model and choose **Move
  to Trash…** to remove it properly: for Ollama, as `ollama rm` would. See
  [Freeing space](../views/ai-models.md#freeing-space). **Move to another drive…** moves an app's
  whole model folder and leaves a link, so the app finds its models as before (Professional). See
  [Moving models](../views/ai-models.md#moving-models-to-another-drive).
  **Shrink (quantise)…** in a model's right-click menu makes a smaller copy (Q8_0 to Q2_K), keeping
  the original (Professional). See [Shrinking a model](../views/ai-models.md#shrinking-a-model).

- **🔬 Lab** shows what a model would write next and how sure it is: each token coloured by its
  probability, the ten likeliest alternatives, and what temperature, top-k, top-p and min-p do to
  them. Pick a different token to see where the text goes instead. **Inside** shows how much each
  of the model's layers changes each word, and what each layer would predict if the model stopped
  there. **Steer** pushes a model towards one idea and away from another while it writes, beside
  what it writes unpushed. **Speed** tests how fast a
  model reads and writes on this computer, and keeps the results to compare. Free. See
  [The Lab](../views/model-lab.md).
- **💬 Ask AI** chats with a model already on this computer, run by Filescape itself: no Ollama,
  LM Studio or internet connection needed, and nothing you ask leaves the computer. It runs GGUF
  models, on the graphics chip of a Mac with Apple silicon and on the processor elsewhere. Ask AI
  is free. See [Ask AI](../views/ask-ai.md).
- **Ask AI About This…** in the right-click menus of Files and Storage Analysis asks about a file or
  folder: its size, dates and what it holds. Reading what's inside files is a tick box for each
  question. See [Asking about files and folders](../views/ask-ai.md#asking-about-files-and-folders).
- No model yet? **Get a small model…** in Ask AI downloads Qwen3 1.7B (1.7 GB) from Qwen's own
  page, after showing you its size, licence and the memory it needs. Filescape checks the file
  before using it, and a stopped download carries on where it left off.

- A new **✨ AI Models** workspace (**Ctrl+4**) lists the AI models on this computer: what Ollama,
  LM Studio and Hugging Face have downloaded, model files in Downloads and in folders you add, and
  those in the Storage Analysis scan. Each shows its size, format, family, parameters, precision
  and context length, read from the file without loading it. See
  [The AI Models workspace](../views/ai-models.md).
- Files that are byte-for-byte copies of another model are marked, as are Ollama downloads no
  installed model uses.
- `filescape --cli --models PATH` prints the same list.
- Double-click a model to inspect it: its architecture, layers, heads, vocabulary, licence and
  parameters, each tagged with where it comes from (the file, Filescape's own count, or the
  publisher's notes), how its numbers are stored, and every tensor and metadata entry, searchable
  and sortable. PyTorch checkpoints are never opened, since they can run code. See
  [Inspecting a model](../views/ai-models.md#inspecting-a-model).
- A model's **Health** finds missing parts, files cut short by a stopped download, damaged
  files, unsafe formats and size labels that don't add up, and can verify Ollama and Hugging Face
  downloads against their checksums.
- **Will it run?** estimates the memory a model needs at any context length and says whether it
  runs on this computer's graphics chip, split, on the processor, or not at all.
- Click a tensor to see a histogram and statistics of its numbers, and **Check the numbers** in
  Health samples every tensor for broken values or missing data.
- A model's **Tokens** show its vocabulary: which languages and kinds of text it covers, its
  special tokens and chat template, and every token, searchable.
- **Compare with…** puts two models side by side: their facts, where their space goes, how their
  numbers are stored, and which tensors and metadata differ, so you can tell two compressions of
  one model from two different models.
- A model's **Structure** shows its layers in order and draws the model as a map of its layers
  and tensors, coloured by what each part does or by how its numbers are stored.

### See what's in files on the map

- Zoom in on the treemap and tiles big enough show what's in the file: pictures, video frames,
  a PDF's first page, a sound's waveform, and the first lines of text, code and Word or
  OpenDocument documents. Rest the pointer on a video tile and it plays there, silently.
  They load in the background and never download cloud files. See
  [Previews on tiles](../views/treemap.md#previews-on-tiles).
- Storage Analysis has a preview pane beside the map: click a tile to see its preview and details
  (bytes, size on disk, share of the analysis, how a cloud file is stored, and a folder's largest
  items). **Alt+P** shows or hides it. Videos play right in the preview panes, and on macOS
  sound now pauses at once and can jump to any point. Word and OpenDocument files now preview as text in both
  workspaces.
- Markdown files preview formatted, with headings, lists, tables and links. **Raw** shows the
  text as written, and the preview panes remember which one you picked.
- Right-click any part of the path above the file list, or a tab, and choose **Copy Path**.
- SVG drawings now preview as pictures, on map tiles, in icon views and in the preview panes,
  sharp at any zoom, with **Source** to see the markup.
- Code previews in syntax colours, for about 200 languages, and the details say which language.
- Fonts preview as a specimen drawn in the font, with its family, style and glyph count; on
  tiles and in icon views they show a large "Aa".
- Sound previews show the album cover and the waveform, which fills in as it plays and jumps
  where you click, and the details list the title, artist, album, length and format.
- Camera RAW photos (CR2, CR3, NEF, ARW, DNG, RAF, ORF, RW2 and more) preview on tiles, in icon
  views and in the panes, from the preview the camera stores in the file, with the camera, lens
  and exposure in the details.
- HEIC (iPhone) and AVIF pictures preview through the system's own decoders.
- Photoshop documents (PSD and PSB) preview from the flattened picture saved with them.
- Spreadsheets (Excel and OpenDocument) preview as a table of their cells, sheet by sheet, and
  their first rows show on map tiles. Formulas and macros are never run.
- Word, PowerPoint and OpenDocument files preview formatted: headings, bold and italic, lists and
  tables, and each slide's title and points. Icon views show the picture of the first page or
  slide saved with them.
- EPUB books preview as formatted text, chapter by chapter, with the title and author in the
  details and the cover in icon views.
- JPEG XL pictures (.jxl) preview everywhere pictures do.
- SQLite databases preview as their tables, read-only, and CSV and TSV files as a table with
  their column names.
- Archives preview as a tree of folders, biggest first, with sizes, how much compression saved,
  and warnings about password-protected files, unsafe names and archives that unpack to a huge size.
- Pictures can be looked at channel by channel, HDR and OpenEXR pictures have an exposure
  slider, and multilayer OpenEXR files show each layer (render pass).
- Videos have a filmstrip under the picture (click a frame to play from there), and a video that
  starts black or with a title card is shown by a more telling frame.
- 3D models (STL, OBJ, PLY, glTF/GLB and 3MF) preview as a shaded model to turn about, and show
  in Icons view.
- Thumbnails are kept on disk between runs, so folders you've seen show their pictures at once.
  A new **Previews & thumbnails** page in Settings has presets, the cache's size and **Clear**,
  and switches for filmstrips, video pictures and 3D and MIDI thumbnails.
- Emails (.eml, .emlx) preview with the sender, recipients, date, text and a list of
  attachments. HTML mail is shown as plain text, so nothing in it is loaded (no tracking
  pictures). Mailboxes (.mbox) list their messages, contact cards (.vcf) show the contact or a
  list of contacts, and calendars (.ics) show the event or a list of events and to-dos.
- Map files preview as a drawing of their shapes: GPS tracks (.gpx) with the distance, climb,
  height, time and average speed; GeoJSON with its features and properties; and KML and KMZ
  (Google Earth) with their placemarks. No map is drawn behind them, since that would mean
  fetching it from the internet.
- DXF drawings preview as the drawing itself (lines, curves, circles and blocks, in their
  colours), with the AutoCAD version, units, layers and overall size. DWG, STEP and IGES files
  show what they say about themselves: the program that made them, the units, the author and the
  parts.
- Pages, Numbers and Keynote documents, and files from Sketch, Affinity, CorelDRAW, SketchUp,
  Blender, Cinema 4D and 3ds Max, preview from the picture the app saved inside them, with the
  version that saved them. Maya and Houdini scenes show their version, units and what's in them.
- Files from the Craft Apps (PhotoCraft, VectorCraft, EffectCraft, FigCraft, DesignCraft,
  TextureCraft, DeckCraft, AniCraft, MaterialCraft, FilmCraft and SoundCraft) preview from the
  picture or PDF the app saved inside them, with their pages, layers, size, length and the version
  that saved them. Filescape reads them itself, without the apps.
- Music projects, and FilmCraft, SoundCraft and EffectCraft projects, list the footage and sound
  files they use: where each one is (this drive, another drive, a network drive or the cloud), which
  are missing or only in the cloud, and their size together. Click one to show it in Files.
- After Effects projects (.aep, .aepx) show the version that saved them, their compositions and
  the footage files they use.
- LightCraft library folders preview like a file: their photos and albums, what the catalogue,
  thumbnail cache and imported photos take, and the photos used from other folders. PhotoCraft
  documents saved as a folder preview like the single-file ones.
- 12-bit and arithmetic-coded JPEGs now show, as do DICOM scans compressed with 12-bit JPEG.
- Photoshop documents list their layers: groups, hidden layers, text layers, smart objects and
  adjustments, and the names at the top of the stack.
- Krita, OpenRaster and Figma files show the picture saved inside them, with their layers. GIMP
  and Paint.NET pictures are drawn from their layers.
- FBX, COLLADA (.dae) and Alembic (.abc) models show as shaded clay to turn about, like other 3D
  models. AutoCAD DWG drawings are drawn, converted to DXF in a separate process first.
- Music projects from Ableton Live (.als), REAPER (.rpp), FL Studio (.flp) and Cubase or Nuendo
  (.cpr, .npr) show the version that saved them, the tempo, tracks, plugins and the sound files
  they use, marking any that aren't on this computer.
- DICOM medical scans and FITS astronomy images preview as pictures, with what they show
  and how they were taken. Patient names, IDs and birth dates are never shown.
- Disk images preview without being mounted: an ISO shows the files on the disc, virtual
  machine disks show their size and type, and Windows images list their editions.
- Disc images that use UDF (DVDs, Blu-ray discs and Windows install discs) list their files
  too.
- JPEG 2000 pictures (.jp2, .j2k) preview, and DICOM scans compressed with JPEG 2000,
  JPEG-LS or lossless JPEG now show their picture.
- Logic Pro projects preview with Logic's picture of the project window, tempo, key and
  sound files.
- **Steadier tile previews.** Previews on the Storage Analysis map no longer blink off and
  fade back in as you pan and zoom: a tile keeps its preview while the map sharpens, and sound
  waveforms hold their shape as tiles grow.
- **Roomier preview pane.** In Storage Analysis the preview takes all the room the details
  leave, and the details sit at the bottom of the pane.
- **Video timeline.** A video's filmstrip is a timeline: click it to play from there, or drag
  along it to scrub, the picture following back and forth. The video's sound is drawn under it
  when it has some. Dragging the time slider scrubs too.
- **Line numbers** beside the text of text files and scripts in previews.
- **Help › Supported Formats** lists every kind of file Filescape previews, what the preview
  shows and what reads it.
- MIDI files preview as a piano roll, with the length, tempo, tracks and instruments in the
  details.
- Quick Look works in Storage Analysis too: click a tile and press **Space**. **Full screen** (or
  **F**) fills the window with the preview, in both workspaces.
- PDFs preview every page, drawn by Filescape itself: scroll through them in the preview panes,
  with the title, page count and paper size in the details. Thumbnails and map tiles of PDFs are
  drawn the same way, so they no longer need a PDF tool installed on Linux.
- Files with a missing or wrong extension, such as a download saved as `file`, now preview by
  what they really are when Filescape can tell from their first bytes.
- **Help > About Filescape > Third-party licences** lists the open-source software Filescape is
  built with and the full text of each licence.

### What system files and folders are

- Filescape explains the files and folders you didn't make and whose names say little:
  `pagefile.sys`, `hiberfil.sys`, `WinSxS`, `System Volume Information`, `.Spotlight-V100`, the
  sleep image, `/proc`, the systemd journal, snap and Flatpak, and about 170 more on Windows,
  macOS, Linux and removable drives. It says what each one is, whether it's safe to delete, and
  how to make it smaller safely. The guide is built in and works offline.
- An info icon after the name in the file manager, the Storage Analysis list and the tree (hover
  it), a *What is this?* box in the preview pane, a note in the status bar over the map, and
  **What Is This?** in the right-click menus. See
  [What system files and folders are](../disk-usage/system-files.md).
- Free in every edition.

### Freeing up cloud space

- **Free Up Space** and **Always Keep on This Device** (Windows), or **Remove Download** and
  **Download Now** (macOS), in the right-click menu of cloud files and folders in the file
  manager, the Storage Analysis list and the tree. Filescape asks the system, which asks your
  cloud app: nothing is deleted, files stay in the cloud, and files with changes not yet
  uploaded are left alone. Keeping files that aren't downloaded asks first, saying how much would
  download. See [Freeing up space](../disk-usage/cloud-files.md#freeing-up-space-and-keeping-files-here).
- A **Reclaimable** size on the **Size** switch maps the space freeing up would give back, and
  the storage breakdown says how much that is. Click it to see where.
- On the command line, `--free-up PATH` and `--keep PATH` do the same (with Filescape Professional), and `--reclaimable` ranks a
  report by reclaimable space.
- One file at a time is free; folders, several items at once and the Reclaimable view are part of
  Filescape Professional.

### Cloud storage awareness

- Filescape recognises cloud folders and drives: Google Drive, OneDrive, SharePoint, iCloud
  Drive, Dropbox, Box, Nextcloud, ownCloud, pCloud, MEGA, Synology Drive, and drives mounted with
  rclone or other FUSE tools. Nothing is installed and no provider is contacted: Filescape looks
  where these services keep their folders. See [Cloud files](../disk-usage/cloud-files.md).
- A status icon after the name of each cloud file says whether it's **online only**, **partly
  downloaded**, **downloaded**, **always kept on this device** or **unknown**; hover it for what
  that means and which service it belongs to. Shown in the file manager, the Storage Analysis
  list and the tree.
- A **storage breakdown** under the map splits a scan into files not in the cloud, downloaded
  cloud files and data only in the cloud, with the share that is on this computer.
- A third size, **Cloud only**, on the **Size** switch maps where the data that isn't on this
  computer is.
- **Stored** filter chips show only online-only, downloaded, pinned or local files (Professional),
  and the Storage Analysis list gains **Stored** and other-size columns for cloud scans.
- A new **Cloud storage** page in Settings, with the default size, the icons and breakdown, asking
  before downloads, and whether to walk into mounted cloud drives (off by default).
- On Windows, OneDrive and other cloud placeholders no longer show as links in the file manager.

### Size on disk, and cloud files that stay in the cloud

- Filescape now reads two sizes for every file: its **size on disk** (what it really takes on
  this computer, as `du` and Explorer's "Size on disk" count it) and its **logical size**. The new
  **Size** switch above the map changes between them at once, without rescanning; everything
  follows it: the map, sunburst, folder list, File types, size histogram, summary, filters and
  the file manager's Size column. **On disk** is the default.
- Cloud folders (Google Drive, OneDrive, iCloud Drive, Dropbox, Box…) now show what they use
  on this computer: files that are only online take almost no space, instead of their full size.
  Hover an item to see both sizes and whether it's online only. See
  [Cloud files](../disk-usage/cloud-files.md).
- Filescape no longer downloads online-only files behind your back: no thumbnails for them,
  the preview asks first, **Find duplicates** skips them, **Compare contents** compares them by
  size and date, and the sequence player asks before playing frames that aren't downloaded.
- On macOS and Linux, files with several names (hard links) count once in sizes on disk.
- Snapshots now record both sizes. Snapshots saved by earlier versions still open; they're
  compared by logical size.
- The command-line report (`--cli`) prints both totals and counts online-only files; add
  `--logical` to rank by logical size.

### A redesigned Settings window

- Settings has a sidebar of pages with icons, and opens on the page you used last. Each page has
  a title, a line on what it's for, and its settings in grouped sections, each with a sentence on
  what it does. The window can be resized. See [Settings reference](../settings/reference.md).
- **Find a setting…** (or **Ctrl+F**) searches every setting by name or by everyday words such as
  "zoom", "threads", "hidden files" or "licence", and takes you to it.
- On/off settings are switches, choices are segmented buttons, and sliders show their value (drag
  or type it) with a reset button once changed.
- Pictures show what you're choosing: the themes, a folder list preview that follows the columns
  you pick, and a small treemap drawn with the current treemap settings, with the tile styles and
  presets as thumbnails. The Classic cushion settings only show when that style is chosen.
- **General** has a new **Interface size** (80% to 150%, which **Ctrl +** and **Ctrl −** also
  change and which is now remembered), an example for the size units, and an **Updates** section
  with your version, the last successful check, **Check now** and release notes.
- **Filtering** keeps rules as lists you add to, edit and remove from, with **Browse…** for
  folders, warnings for rules that can't work, common patterns to add with one click, a name
  tester, sizes in any unit and ages in days, weeks, months or years. A summary at the top says
  what's skipped and when a rescan is needed.
- **Advanced** has scanner thread profiles (Automatic, Low, Balanced, High, Network, Custom), a
  Permissions section that gives the right advice for Windows, macOS and Linux, and Diagnostics
  with the settings folder and system details to copy.
- **Licensing** shows your edition and state at a glance, a bar for the evaluation's days left,
  a **Paste** button for the licence key, and makes clear that a perpetual licence never expires
  even after its updates end.
- The footer has **Restore page defaults** and **Restore all…** (which asks first). **Apply** is
  greyed out until something changes, and **Cancel** or **Esc** undoes everything not applied.

### Update notices

- Filescape checks for a newer version each time it starts and, when there is one, says so at
  the top of the window, with a download link and whether your licence covers it. See
  [Updates](../settings/licensing.md#updates). Turn it off in **Settings > General**.
- **❓ Help > Contact Filescape…** (and **Contact Us…** in **About Filescape**) opens the contact
  form on filescape.app. See [Still stuck? Contact us](../troubleshooting/index.md#still-stuck-contact-us).

### A new look for the treemap

- Under the Storage Analysis map, a summary shows the scanned folder, its size and file count,
  and the file types taking the most space, each in its map colour. It follows the filters, so
  with **Larger than** or **Smaller than** set you see how much space the matching files take
  and of which types. Click a type to highlight it. See
  [The summary under the map](../views/treemap.md#the-summary-under-the-map).
- The treemap has a new **Modern** tile style, the same look as the map on filescape.app: soft
  pastel tiles, names and sizes written on the tiles, and the folders on screen outlined with dark
  name tags. The cushion look is still there as **Classic cushion** under
  **Settings > Treemap > Tile style**.
- Filescape has its own icon, the tile-grid logo from the website, in the window, the taskbar and
  the Dock.

### Files workspace

- Filescape now opens as a **file manager**. Browse your drives, folders and network shares straight
  away, with no scan. It has:
  - a sidebar with Home, Desktop, Documents, Downloads and the rest, favourites, drives with
    their space, and recent folders;
  - tabs that are restored next time;
  - Back, Forward and Up;
  - a path you can click or type in (**Ctrl+L**), including `\\server\share` paths;
  - a sortable Details list with a filter box and type-to-select;
  - Shift and Ctrl selection.

  See [The Files workspace](../views/file-manager.md).
- **A full file manager.** Copy, cut and paste (**Ctrl+C**, **Ctrl+X**, **Ctrl+V**), drag and
  drop, **F2** to rename and **Delete** to send to the Recycle Bin or Trash now work in Files.
  Drops move items on the same drive and copy them to another, as in Explorer and Finder, and the
  label by the pointer says which. See
  [Copying, moving and deleting](../views/file-manager.md#copying-moving-and-deleting).
- **Undo and name clashes.** **Ctrl+Z** undoes copies, moves, renames, new items and Move to
  Trash, putting deleted items back from the bin. When a copy or move meets a name that's taken,
  Filescape asks: Replace, Keep Both, Skip, or Merge for folders. See
  [Undo](../views/file-manager.md#undo).
- **Servers: SFTP, FTP and WebDAV.** Browse, copy to and from, rename and delete on servers as if
  they were drives, and analyse their folders. **Connect to Server…** saves them in the sidebar.
  SFTP checks the server's identity and signs in with your SSH agent, key files or a password;
  passwords are only ever kept in the system keychain, and only if you ask. FTP and plain-http
  WebDAV are marked as not encrypted. See
  [Servers: SFTP, FTP and WebDAV](../views/file-manager.md#servers-sftp-ftp-and-webdav).
- **Image sequences and a sequence player.** Numbered frames (`shot.1001.exr`, `shot.1002.exr`…)
  show as one row with their range and any missing frames, and copy, move, delete and drag as one
  item. Double-click one to play it from memory, with a timeline, loop, ping-pong, frame rates
  from 23.976 to 60, exposure and colour transforms (sRGB, Rec.709, Cineon log). Select two and
  press **Enter** to compare them with a wipe. EXR, DPX, PNG, TIFF and the other image types all
  play. See [Image sequences](../views/file-manager.md#image-sequences).
- **Two panes** (**Ctrl+\\**): two folders side by side or one above the other, each with its own
  tabs, sort and filter. Drag between them, or press **Shift+F5** to copy and **Shift+F6** to move
  to the other one. See [Two panes](../views/file-manager.md#two-panes).
- **Favourites.** Drag a folder onto the sidebar to bookmark it; nothing is moved. Reorder them by
  dragging, rename them, and sort them into groups. Pinned folders become favourites. See
  [Favourites](../views/file-manager.md#favourites).
- **Quick Look and a preview pane.** Press **Space** for a large preview, or **Alt+P** for a
  preview pane, with zoom and pan. Images (including OpenEXR and HDR) and text files. See
  [Quick Look and the preview pane](../views/file-manager.md#quick-look-and-the-preview-pane).
- **Four views.** Details, Icons, Columns (the folders above this one at the left, as in Finder)
  and Gallery (a large preview over a strip of pictures), from the buttons at the bottom right of
  the list. Icons and Gallery show pictures of images, videos and PDFs. Each folder remembers its
  own view, sort and grouping.
- **Groups.** **View > Group By** puts the Details list under headings by type, date or size.
- **Rename many items at once.** Select several items, or a sequence, and press **F2**: find and
  replace (with regular expressions), change case, add numbers or change the extension, with every
  new name shown before anything changes. See
  [Renaming many items](../views/file-manager.md#renaming-many-items).
- **Compare and sync folders.** With two panes, **View > Compare Folders…** shows what's only on
  one side, newer on one side or different, then copies one way, both ways or mirrors the left
  onto the right. Replaced and deleted items go to the bin, and Undo reverses a sync. See
  [Comparing and syncing folders](../views/file-manager.md#comparing-and-syncing-folders).
- **Search subfolders.** **🗐** beside the filter searches the folder and every folder below it,
  and **☆** keeps the search in the sidebar. See
  [Searching subfolders](../views/file-manager.md#searching-subfolders).
- **Colours, tags and notes.** Give items a colour, tags and a note from the right-click menu.
  The sidebar's **Tags** shows everything with a tag. See
  [Colours, tags and notes](../views/file-manager.md#colours-tags-and-notes).
- **Open With your own apps.** Add the programs you use for each type of file (Nuke, RV, a text
  editor) and open items in them from the right-click menu. See
  [Open With](../views/file-manager.md#open-with).
- **Redo** (**Ctrl+Y** or **Ctrl+Shift+Z**) after an Undo, and **F6** to move the keyboard to the
  sidebar and back.
- **LUTs in the sequence player.** **LUT…** shows frames through a `.cube` file. See
  [Playing a sequence](../views/file-manager.md#playing-a-sequence).
- **Archives.** Open zip, 7z and tar archives like folders, preview what's in them, and take
  things out with **Extract Here**, **Extract To…**, copy and paste or a drag.
- **Pause and queue.** Copies and moves show their progress in the status bar, can be paused,
  resumed and stopped, and ones started while another runs wait their turn.
- **Changes made by other programs** show up in the list by themselves, without **F5**.
- **Video, PDF and sound previews.** A frame from a video and a PDF's first page from the
  system's thumbnailers, and sound files play in the preview.
- **A smarter address bar.** Suggestions as you type, **Tab** completion, `%VAR%` and `$VAR`,
  `>` for commands and `@` for favourites. Each part of the path takes drops and has a menu of
  the folders inside it. See [Typing a path](../views/file-manager.md#typing-a-path).
- **New menu.** New folders and small valid starter files (text, Markdown, JSON, XML, CSV,
  scripts), plus your own templates: put any file or folder in the templates folder and New
  copies it. See [New folders and files](../views/file-manager.md#new-folders-and-files).
- **Network & Remote.** Mapped drives (including offline ones), network mounts, saved servers and
  **Connect to Server…** for SMB shares. The system asks for passwords; Filescape never sees them.
  See [Network & Remote](../views/file-manager.md#network--remote).
- **The analysis dock** (**Ctrl+J**) shows the treemap or sunburst of the folder you're in, under
  the list. Once a folder or drive is analysed, every folder inside it shows its treemap
  straight away as you browse, with no rescanning.
  - **Analyse Folder** scans in the background while you keep browsing.
  - **Refresh Analysis** rescans just one folder inside a bigger analysis.
  - The dock can follow the open folder, follow the selected folder, or stay pinned to one
    folder.
  - Selecting in the list outlines the item on the map, and clicking a tile selects it in the
    list. Tiles have the same right-click menu as the list.
  - A line above the map shows the folder's size, file and folder counts, its largest file and
    subfolder, and whether it has changed since it was analysed. The legend under the map
    highlights a file type when you click it.

  See [The analysis dock](../views/file-manager.md#the-analysis-dock).
- **Storage Analysis** is still the Filescape you know, with everything in it. **Ctrl+1** and
  **Ctrl+3** switch between the two workspaces, and each keeps your place.
- **A new look.** It has:
  - calmer panel colours in both themes, and one accent colour;
  - grouped toolbar buttons;
  - proper tabs, which you can drag to reorder;
  - resizable columns;
  - Comfortable or Compact rows (**View** menu);
  - a status bar that shows background work.
- Folder sizes from the last scan show in the Files list.
- Big folders and slow network drives never freeze the window: folders are read in the
  background, and a share that takes a while says so and can be cancelled.

### Linux distributions in the sidebar

- On Windows, your **WSL** distributions are listed under **Linux** in the sidebar, as in
  Explorer. Click one to browse its files.

### Windows' own right-click menu

- On Windows, **Show More Options** at the bottom of an item's right-click menu (or **Shift+F10**,
  or **Shift+right-click**) opens the menu Explorer shows, with what other apps add to it:
  7-Zip or PeaZip, Notepad++, PowerToys, antivirus scanners, **Send to** and the rest. See
  [Right-click menu](../views/file-manager.md#right-click-menu).

### Show in Files

- **Show** beside the filter in Files keeps only some kinds of file (Audio, Video, Images,
  Documents…), and with **🗐** gathers them from every subfolder. See
  [Showing only some kinds of file](../views/file-manager.md#showing-only-some-kinds-of-file).
- **The preview pane counts a selection** of several items by kind, with sizes. Click a kind to
  preview one of them.
- **Crashes are saved** to `crash.log` in Filescape's settings folder, and on Windows a message says
  what happened, so a crash can be reported.

### Fixes

- **Menus have icons**, in a column of their own so the names line up.
- **File names on map tiles are easier to read.** They sit on a dark backing and get bigger as
  you zoom in.
- **`pagefile.sys`, `swapfile.sys` and `hiberfil.sys` aren't counted as Programs** any more.
  They're Windows' memory saved to disk, and now count as Other.
- **Previews of UTF-16 text files**, such as PowerShell output, show the text instead of "No
  preview". **PDFs on Windows** show their first page without needing a PDF app's thumbnails.
- **The File Manager toolbar no longer overlaps itself on a narrow window.** Back, Forward, Up,
  the path and the filter now sit on the pane's own bar above the tabs, and on a narrow window
  the toolbar's buttons show only their symbols.
- **Resizing the window on Windows** no longer makes the panels shake. Filescape now draws with
  OpenGL there. `DIRMAP_RENDERER=wgpu` brings back DirectX 12.
- **Rename** no longer replaces a different file whose name differs only in capital letters
  (`readme` → `README`) on Linux and on case-sensitive Mac disks.

## Version 0.2.0

### File manager

- The folder list at the top is now a **file manager** like Finder or Windows Explorer, with the
  map still underneath. Choose **List**, **Icons**, **Columns** or **Tree**, each with every
  item's size and share of its folder. Sort by name, size, kind, items or date; click the path,
  use Back, Forward and Up, the arrow keys and type-to-select. Opening a folder zooms the map
  there, and zooming the map moves the file manager. See [The file manager](../views/file-browser.md).
- **Tabs**: **Ctrl+T**, **Ctrl+W**, **Ctrl+Tab**, middle-click a folder or **Open in New Tab**.
- **Select several items** with Ctrl- and Shift-click or **Ctrl+A**.
- **Rename** (**F2**), **New Folder** (**Ctrl+Shift+N**), **Copy**, **Cut** and **Paste**
  (**Ctrl+C**, **Ctrl+X**, **Ctrl+V**), and **drag and drop** onto folders, the path or tabs
  (hold **Alt** to copy).
- **Copy Path** is now **Ctrl+Shift+C**, since **Ctrl+C** copies the items.

### Help and documentation

- **Help Centre** built into Filescape: the complete manual, tutorials, keyboard and mouse
  references, filter syntax and troubleshooting, searchable and available offline. Open it from
  **❓ Help** in the toolbar.
- **F1** opens help for the part of the window under the pointer.
- More tooltips and **?** help links in the Settings window, the Custom filter and the side tabs.
- The status bar now says how many items couldn't be read after a scan.

### Custom filter and sequences

- **🔍 Custom** filter (**Ctrl+F**): wildcards, multiple patterns, exclusions with `!`, frame
  numbers with `#` and `{frame}`, padding and ranges, case-sensitive and match-all options,
  presets, recent patterns, examples and extension completion. See
  [Custom filter syntax](../filtering/syntax.md).
- **Highlight** or **Show matches only** for every filter, with a live match count.
- **Sequences** tab: numbered image and render sequences with frame ranges and missing frames.

### Right-click menus

- A WinDirStat-style right-click menu on the file manager, with keyboard shortcuts: Open, Copy
  Path, Select in Explorer, Command Prompt and PowerShell (Terminal elsewhere), Refresh Selected,
  Properties, Compute Hash (SHA-256), Add to Exclusion Filter, Delete Permanently, Delete to
  Recycle Bin, Remove Empty Folders, Empty Folder and Move to.
- A right-click menu on the File types list: Find all files of a type, Highlight, Copy
  Extension, Add to Exclusion Filter.
- Only changed items are read again after a file operation.

### Treemap

- Smooth zoom towards the pointer, panning with inertia, animated opening and closing of folders,
  Back and Forward (Alt+←/→ and the mouse's side buttons), Zoom to selection and Whole map.
- GPU drawing: only what's in view is worked out, so millions of files stay smooth.
- Interactive pointer lighting, a slight bevel, and tile labels that fade in.
- Navigation and effects settings under **⚙ Settings > Treemap**.

### Earlier in 0.2.0

- Windows: offer to run as administrator.
- Linux and macOS builds, a macOS app bundle and correct whole-disk scanning on macOS.
- Sunburst view, colour by age and change, size histogram, snapshots and comparison, duplicate
  finder.
- Wheel zoom, tile labels, hover information and kind and size filters.
- Live scan progress and live file manager, Explorer icons on Windows, the Settings window.
- Light theme fixes.

## Version 0.1

- First version: parallel scanning, drive list, file manager and cushion treemap.

## Related topics

- [Feature status](feature-status.md)
- [About Filescape](about.md)
