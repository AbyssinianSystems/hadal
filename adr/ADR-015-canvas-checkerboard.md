# ADR-015: Checkerboard Behind Transparent Pixels

Status: Approved
Date: 2026-12-20
Owners: Rihoj
Approvers: Rihoj

## Context

The canvas composited the image straight over the surround colour, so transparent and translucent pixels looked like surround and the image edge disappeared wherever the image was transparent (issue #9; `docs/phase-0b-progress.md`, viewport notes). Raster editors show a checkerboard behind transparent pixels. The hard rules say every colour and size comes from the token file, and `gpu-canvas` is a standalone crate that takes no tokens.

## Decision

- `gpu-canvas` draws an optional checkerboard (`render::Checker`: light and dark colour as opaque linear RGB, square size in the renderer's pixels). It fills the image's screen rectangle in the linear float target before the tiles, which then blend over it (premultiplied, in linear light, as before). Off by default, so the colour gate and benches still composite over the surround.
- Squares keep the same screen size at every zoom and are anchored at the image's top-left corner, so they move with the image when it pans and do not swim under it.
- The shell turns it on for every image canvas from three new tokens: `color.canvas.checker.light` `#4A4A4A`, `color.canvas.checker.dark` `#3A3A3A` (zero chroma, both lighter than `canvas.surround` `#2C2C2C`, so the image edge shows), and `canvas.checker.size` 8 logical px (scaled to physical pixels by the shell).
- The token file moves to format 3. Format 2 files are refused with a clear error, as format 1 files were.

## Consequences

- Transparent pixels read as transparent, and the image edge is visible on a transparent image.
- One extra full-rectangle draw per frame into the float target: cheap next to the tile draw, no texture, no uploads.
- While tiles are still loading, their area shows the checkerboard instead of the surround.
- Token values are guesses in the style of the v0 dark set; Claude Design should confirm them and add them to the canvas token table.

## Open Questions

- Whether apps need a per-document choice (checker size, colours, or a flat matte colour) as other editors offer. Not planned for 0.1.

## Related

- Issue #9
- ADR-002 (previous token format change)
- `docs/design-system.md`, colour tokens
