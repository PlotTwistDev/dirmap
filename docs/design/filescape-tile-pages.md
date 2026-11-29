# Paging through documents on treemap tiles

Rich's brief (29 Nov 2026): turn document tiles from static first-page thumbnails into small
viewers. Each tile keeps its own page, controls appear on hover or selection and grow with the
tile, and nothing changes the map's layout. All basic navigation is Free. AI comparison, batch
extraction and semantic search are Pro candidates only and are not part of this work.

## Format audit: what can really be paged

A format gets controls only where every page can be drawn reliably by what Filescape already
ships (permissive licences, no big new dependencies).

| Format | What Filescape has today | Paging | Plan |
|---|---|---|---|
| PDF | hayro draws every page (pure Rust, `pdfview.rs`) | Yes | Stage 1 |
| Multi-page TIFF | `tiff` crate, already built in through `image` | Yes, each image in the file | Stage 2 |
| Comic book zip (CBZ) | `zip` + `image` | Yes, each picture in name order | Stage 2 |
| Excel, ODS, Numbers-as-xlsx | `calamine` reads every sheet | Sheets, as cell text | Stage 2 |
| PowerPoint, ODP (pptx/odp) | `officedoc` reads each slide's title and points | Slides, as text cards, not drawn slides | Stage 2 (labelled as slide text) |
| EPUB | own reader, text blocks | Chapters, as text | Later: the reader joins chapters into one block list |
| Word, ODT (docx/odt) | text only; pages depend on layout Word does at print time | No | Keep first lines |
| DOC, PPT (old binary Office) | nothing | No | — |
| Pages, Keynote | only the picture of the first page saved inside | No | — |
| XPS, OXPS | nothing; a renderer would be a big new dependency | No | — |
| CBR (RAR comics) | RAR only through an outside program (7-Zip, bsdtar, unar) | Not on tiles | Maybe later, on demand in the pane |

Password-protected, damaged and over-256 MB PDFs keep the system's first-page picture and get
no arrows.

## Design

- `src/pages.rs`: one engine for every pageable format. `unit_of(name)` says whether a file can
  be paged and what its parts are called; `open(path)` returns a `Source` with `count()` and
  `draw(page, max)`. New formats are added here only.
- `src/app/tilepages.rs`: per-tile state and drawing, shared by the Files dock map and Storage
  Analysis (both draw through `treemap_panel`).
  - Page per file path for the whole session, so camera, layout, resize, panels and view
    switches never affect it (independent of the focus-preservation work in `mapview.rs`).
  - Documents open on two worker threads only for tiles being looked at (pointed at for 180 ms,
    selected, already turned, or larger on screen than the 1024 px sharp thumbnail). At most 4
    open at once, closed after 20 s unused.
  - Pages drawn at the smallest of 512/1024/1600/2400 px covering the tile, neighbours ahead at
    up to 1024 px, in a 256 MB texture cache (least recently drawn evicted). Queued work for
    tiles no longer drawn is dropped each frame. The last page shown stays until the new one is
    ready. File version (size + mtime) invalidates both caches.
  - Controls: counter always once pages are known (corner pill on small tiles); arrows on hover,
    selection or for 1.2 s after a turn; first/last and click-to-type on big tiles. Clicks on
    controls are taken before the map's select/zoom handling.
- Input: ←/→ for the selected tile (Alt+←/→ stay Back/Forward), Shift+wheel over a tile whose
  pages are known (the plain wheel always zooms), clicks on arrows and counter.
- Only local files (`tilepreview::readable_here`): no cloud downloads, servers or archives.

## Stages

1. Engine + PDF on tiles: per-tile pages, arrows, counter, typed page, first/last, keys,
   Shift+wheel, progressive resolution, caches. Help pages and shortcuts.
2. More formats: multi-page TIFF (`tiff` crate, already built in), CBZ (also gets first-page
   thumbnails), spreadsheet sheets and slide text (text units, drawn once at any size).
3. Preview pane: a ⋯ menu on big tiles with Show This Page in the Preview Pane, Keep in Step
   with the Preview Pane (off by default; PDF pages and sheets, through `preview::pane_goto` /
   `pane_page`), Back to the First Page, Open and Quick Look at the tile's page. Not done: the
   optional thumbnail strip, and opening the external app at the tile's page (no reliable way
   across apps and systems).
