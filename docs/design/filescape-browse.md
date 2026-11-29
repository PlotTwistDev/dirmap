# Continuous browsing, media playback and Auto-Audition

Rich's brief of 29 Nov 2026, "Universal File Navigation, Media Playback and Auto-Auditioning".
Everything here is **Free**. Spectral analysis, sample classification, key/BPM detection and
similarity matching are only ideas for Professional later and are not built.

## What was there before

- Files: ↑/↓ moves the list's cursor and the preview pane follows it. Quick Look (embedded and in
  its own window) had ◀ ▶ and ↑/↓, through every item including folders.
- Quick Look from the map had no previous/next at all (`look.from_map`).
- Sound preview: cover or icon, a waveform with click-to-seek, Play/Pause and a time bar. Nothing
  plays until Play is pressed; there's no volume. Playback: AVAudioPlayer (macOS), MCI (Windows),
  ffplay/mpv as a child process (Linux).
- Numbered files fold into one row (`views::fold_sequences`), sounds included, with no way to
  audition the members.
- Sound tiles draw a waveform; video tiles play silently under a resting pointer.
- Treemap ←/→ turn pages of the selected document tile (tile pages, PR #184).

## Shortcuts (decided with Rich, 29 Nov)

| Key | Sound / video in Quick Look | Other files in Quick Look |
|---|---|---|
| Space | Play / pause (Media-aware, default) | Close |
| Esc | Close | Close |
| K | Play / pause | – |
| ← / →, ↑ / ↓ | Previous / next file | Previous / next file |
| Shift+← / → | Seek back / forward | – |
| Home / End | First / last file | First / last file |

A setting, **Quick Look Spacebar Behaviour**: Media-aware (default) or Classic (Space always
closes, K plays). Keycap hints along the bottom of Quick Look show the keys for the file on show.
In the Files list ↑/↓ keep moving the list's cursor (folders included); on the map ↑/↓ step through
the selected tile's folder (←/→ stay with document pages).

## Stages (one PR each)

1. **Shared previous/next** (`src/app/browse.rs`). One walk for every preview: the Files tab's
   order, or for the map the tile's folder in the Storage Analysis file manager's order. Scopes:
   all files (default), files with a preview, same kind, same extension, selected files. Wrap off
   by default. Counter "24 of 430 files" with the scope menu, ◀ ▶ in the preview pane, the
   Storage Analysis preview and Quick Look; ←/→/↑/↓/Home/End in Quick Look (from the map too);
   ↑/↓ on the map. Members cached per (order identity, scope, kind) so the counter is free per
   frame. A step carries image zoom/pan and the 3D angle to the next file (a click elsewhere
   resets them). Settings › Previews › Browsing. Keycap hints in Quick Look.
2. **Sound preview and Auto-Audition.** Waveform first (cover small beside the name), transport
   row (previous, play/pause, stop, loop, next), volume (per platform: AVAudioPlayer volume, MCI
   `setaudio`, ffplay `-volume`), elapsed/total, sound facts (rate, bit depth, channels, format,
   peak from the waveform; loop points and cue markers only where the file has them). Auto-Audition
   for sound and, separately, video: off by default, a short delay (default 120 ms) so held keys
   only play where they stop, one player at a time, the old one dropped before the new starts.
   Space/K/Shift+←/→ and the Spacebar setting.
3. **Play All, Loop and Shuffle; numbered sound sets.** Modes: Manual, Auto-Audition, Play All
   (advance on end), Loop File, Loop Folder (the walk, wrapping), Shuffle (a shuffled walk). The
   common ones in the transport row, the rest in a ⋯ menu. Numbered sound sets (round robins,
   velocity layers) can be expanded in the list without turning grouping off; scope "This
   numbered set"; Audition Set plays the members one after another, never mixed into one stream.
   Picture sequences keep the sequence player.
4. **Tile controls.** Play/pause, progress and seek on big enough sound tiles (the waveform),
   play on video tiles (explicit, with progress), sharing the one preview player so the pane and
   the tile show the same state. Follow Selection (reveal the stepped-to tile with the focus
   system, never re-laying out the map; off while auditioning fast).

## Rules

- Stepping never rescans, re-lays out the map or reads more than names; previews load as before
  (background, cancelled when the selection moves on).
- Cloud-only and server files: the existing download confirmation applies; Auto-Audition never
  downloads.
- Shader previews (another thread) must not run a shader because navigation reached it; LUT
  previews should keep their reference picture app-wide, not per file, so it carries over.

## What stage 4 built

- `src/app/tilemedia.rs`: a play/pause button on sound and video tiles at least 120 x 76 points,
  the playhead over a sound's waveform and a progress bar on a video, both click to seek. Starting
  from a tile selects it and uses `Look::player` / `Look::video`, so the pane shows the same state;
  the tile marks the player as seen, so it keeps playing with the pane closed. A video started
  from the tile draws its frames on the tile (`VideoView::frame`, shared texture) instead of the
  silent hover video.
- Follow Selection (`settings.follow_selection`, on): a map step asks for a reveal; after 250 ms
  of rest, if the tile is off screen or cut off, `MapView::centre_on` pans to it. Only within the
  folder on screen.
