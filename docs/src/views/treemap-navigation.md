# Navigating the treemap

The treemap works like a map application: zoom in towards what you're pointing at, drag to move
around, and step back when you're done. Every movement is animated so you can see where you've
gone; you can turn that off in **⚙ Settings > Treemap > Smooth zoom**.

## Zooming towards the pointer

Turn the **mouse wheel** forward over the map to zoom in. The spot under the pointer stays
under the pointer, so you can point at something tiny and keep turning the wheel until it fills
the window. Turn the wheel back to zoom out again. You can also:

- **Pinch** on a trackpad, or hold **Ctrl** (**⌘** on a Mac) while scrolling.
- Press **+** (or **=**) and **−** to zoom in and out around the pointer, or around the middle
  of the map if the pointer isn't over it.

Spinning the wheel quickly adds up into one smooth zoom. You can zoom in about ten million
times: far enough for a 1-byte file on a multi-terabyte drive to fill the window. Zooming out stops when the whole folder
fits; to go further up, see [Returning to the parent folder](#returning-to-the-parent-folder).

**⚙ Settings > Treemap > Zoom sensitivity** changes how far each wheel step zooms.

## Panning

When you're zoomed in, **drag** with the left or middle mouse button to move the map. The pointer
becomes a hand. Let go while still moving and the map coasts to a stop (when Smooth zoom is on). Dragging never selects
anything, so you can't select by accident.

## Moving files on the map

A drag that starts on a **selected** tile picks up the selection instead of panning, with the
same card by the pointer as in the file manager. Drop it on another folder's tiles to move it
there (or copy it, holding the same keys as in the file manager), or carry it to the file manager
or a sidebar place. Items dragged from the file manager can be dropped on the map too: the folder
under the pointer, or the folder holding the file under it, is outlined. The sunburst works the
same way with segments, and its middle stands for the folder shown. Escape cancels.

## Selecting

**Click** a rectangle to select that file. Its path appears in the status bar and the file
manager shows it, in the folder that holds it. Selecting in the file manager or another tab selects it on the map too.

## Opening a folder

**Double-click** a rectangle to open the folder that holds that file. The folder grows out of its
place in the map until it fills the window, and the breadcrumbs above the map show where you are.
If the file is directly in the folder already on screen, double-clicking zooms in to frame it
instead.

You can also click a folder name in the breadcrumbs (🏠 *scan* › *folder* › …) to jump straight to
it.

## Zooming to the selection

**Zoom to selection** (⌖) in the toolbar brings the selected file or folder into view, as large as
fits. If it isn't inside the folder on the map, Filescape first moves out to a folder that holds
both, then zooms in to the selection; the breadcrumbs show that folder, not the selection's own.
Double-click the selection to open its own folder. Use it after selecting something in the file
manager, the Duplicates or Sequences tab, or a **Find all** list.

## Returning to the parent folder

**Right-click** the map, or press **↑** in the toolbar, to go up one level:

- If you're zoomed in, it zooms out to the folder around what you're looking at.
- If the whole folder is already in view, it goes to the folder above, shrinking back into its
  place.

**Whole map** (⌂) (or **Home**) returns to the complete scan.

## Back and Forward

Filescape remembers the places you've looked at (the folder and the part of it on screen) once
you've stopped there for a moment, up to 200 of them.

| Action | Mouse | Keyboard | Toolbar |
|---|---|---|---|
| Back | Mouse button 4 (back) | **Alt+←** | **◀** |
| Forward | Mouse button 5 (forward) | **Alt+→** | **▶** |

Going back after zooming, panning and opening folders retraces your steps exactly.

## Resizing keeps your place

A treemap fills the space it has, so when the map changes shape (you resize the window, maximise
it, open or close a panel such as the preview pane, or move between Storage Analysis and the map
in Files) the folder is laid out again and the tiles move. Filescape keeps the file or folder you
were looking at in view, at about the same size and in about the same place, as if you were
looking at the same spot through a differently sized window. It picks what to keep, in order:

1. the selected file or folder, while it's mostly on screen and no bigger than the map;
2. the tile under the pointer when you last zoomed with the wheel;
3. otherwise the tile in the middle of the map.

If the map gets too small for it, Filescape zooms out just enough to keep it all on screen. While
you're still dragging the window edge the map is scaled; once you stop it's laid out for the new
shape and the old layout fades into the new one (at once if **Smooth zoom** is off). Making the map
smaller and then bigger again brings back exactly what you had. Fully zoomed out, the map stays
fully zoomed out. Nothing is read from disk again.

### Lock Focus and the focus actions

To keep one file or folder in view whatever happens to the map, select it and choose **Lock
Focus** from the **⏷** beside **Zoom to selection** (in Storage Analysis and above the map in
Files), or right-click its tile in the Files map and choose **Map Focus > Lock Focus**. The locked
tile shows a small lock, and a **Focus locked** chip in the bottom left corner of the map unlocks
it when clicked. While it's locked, the map keeps that item in view whenever it changes shape,
including when you move between Storage Analysis and the map in Files. You can still pan and zoom
freely: the lock never pulls the view back while you move around, it only decides what stays on
screen when the map is laid out again. If the locked item is deleted or filtered out, the lock
moves to the nearest folder above it that's still shown.

The same menu has:

| Item | What it does |
|---|---|
| **Focus on Item** | Zoom to the item with a little room around it (the same as **Zoom to selection**). |
| **Centre on Item** | Move the item to the middle of the map without changing the zoom. |
| **Fit Item to View** | Zoom until the item fills the map. |
| **Return to Previous View** | The same as **Back**. |
| **Lock Focus** / **Unlock Focus** | As above. |

**Back** and **Forward** also remember what you were looking at in each place, so going back to
a place after the map has changed shape finds that item again rather than the same part of the
old layout.

## Clicking during an animation

Clicks are ignored while a folder is opening or closing (a fraction of a second), so a quick
double-click can't land on the wrong tile. Wheel zooming still responds. Dragging moves the map
once the folder has finished opening or closing: hold the button and keep dragging.

## Related topics

- [Mouse controls](../reference/mouse.md)
- [Keyboard shortcuts](../reference/keyboard.md)
- [Navigate a dense treemap](../tutorials/dense-treemap.md)
- [The sunburst](sunburst.md)
