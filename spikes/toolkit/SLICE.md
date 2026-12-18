# Toolkit slice spec (Phase 0a spike 1)

Every candidate (iced, Slint, GPUI, thin own toolkit) builds the same slice so the numbers compare.

## Contents

1. Window with the dark token set loaded from `tokens.toml` (colours, spacing, radius, type size). No hard-coded colours in slice code.
2. Docking, minimum:
   - two splits (left panel, centre canvas, right panel), resizable;
   - tabs in at least one panel group;
   - move a tab from one group to another;
   - save the layout as text and restore it on start.
3. GPU canvas in the centre panel: a 100-megapixel image (10000 x 10000 RGBA8, generated procedurally at start, never a committed fixture), tiled 256 px with a mip pyramid, pan with drag, zoom with wheel around the cursor.
4. Command palette (Ctrl+K, per `design-system.md`): a text field filtering commands from the shared command registry; Enter runs the selected command. At least: `view.zoom_in`, `view.zoom_out`, `view.fit`, `view.actual_size`, `layout.save`, `layout.reset`.
5. A scripted benchmark mode (`--bench`) that runs a fixed pan and zoom path and prints frame-time statistics.

## Shared code (toolkit-neutral, no toolkit imports)

- `canvas-core`: image pyramid, viewport maths, visible-tile selection with coarser-level fallback, GPU tile-slot cache (LRU), upload queue with a per-frame budget. No wgpu dependency.
- `canvas-render/renderer.rs`: one wgpu renderer source file compiled against each toolkit's wgpu major (27 iced, 30 Slint, 31 thin). Every `cfg` needed for a version difference is counted.
- `cmd-registry`: typed, versioned commands; fuzzy filter for the palette.
- `tokens`: load and validate `tokens.toml`.

## Measurements per slice

- Frame time p50, p99 and frames over 16.7 ms on the scripted path; vsync on and off; standalone vs embedded.
- Dirty-tile upload cost per frame.
- What came built in vs hand-built (docking, text field, list).
- Lines of slice code (excluding shared crates), release binary size, cold start to first frame, idle memory, clean release build time, licence.
- Owner checklist (cannot be judged by the agent): IME, screen reader, keyboard focus order, feel of drag and resize.

## Timebox

Each toolkit slice gets a fixed budget. Running out of budget is itself a result and is recorded with what was missing.
