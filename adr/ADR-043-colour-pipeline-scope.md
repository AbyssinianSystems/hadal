# ADR-043: Cuttle 0.1 Honours a File's Colour Profile; Wide-Gamut Display Is 0.2

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

Terms used here:

- **Colour space:** what an image's numbers mean. "Red 255" is a different, more saturated red in Adobe RGB than in sRGB. sRGB is the common one, and what most screens and web images use.
- **ICC profile:** a small block inside an image file that says which colour space its numbers are in.
- **Gamut:** the range of colours a space or a screen can show. A wide-gamut screen (most Macs, many newer monitors) shows more saturated colours than sRGB has.
- **Clipping:** replacing a colour the target cannot show with the nearest one it can.

The image codec port already hands over each file's colour data (ADR-009, ADR-031), but nothing uses it. The viewport reads whole-number samples as sRGB and float samples as linear light with sRGB primaries. An Adobe RGB photo therefore looks washed out (#172).

Showing colours outside sRGB is a separate, larger job. Hadal is on wgpu 27, because iced 0.14 is, and wgpu 27 has no setting for a window's colour space. wgpu 30 added one. The canvas also uploads 8-bit sRGB tiles.

| Option | For | Against |
| --- | --- | --- |
| Read the profile in 0.1, wide-gamut display in 0.2 | Colours are right on ordinary screens soon; no wait for iced and wgpu | Saturated colours are clipped on screen until 0.2 |
| Both in 0.1 | Full result at once | Cuttle 0.1 waits for a new iced or our fork |
| Neither in 0.1 | No work | Photos with a profile look wrong in a photo editor |

## Decision

**Cuttle 0.1**

- The viewport converts from the file's colour space to sRGB for display. Colours outside sRGB are clipped on screen only.
- The document keeps its own colour space, depth and pixel values. Opening a file never converts it, edits work in its own space, and an export keeps its profile unless the user asks for another space. So 0.1 loses no colour that 0.2 could show.
- A PNG can carry several kinds of colour data. The order is the PNG specification's: cICP, then ICC, then the sRGB chunk, then gAMA with cHRM.
- With no colour data, whole-number samples are sRGB and float samples are linear light with sRGB primaries, as today. This settles ADR-031's open question.
- A profile that is broken or does not fit the image does not stop the file opening. It is treated as having no colour data, and the user is told.
- Conversion runs in the host, in process, in a standalone toolkit-neutral crate that uses `moxcms` (BSD-3-Clause OR Apache-2.0). Every tile bound for the screen needs it, whichever engine made it, so it does not belong in the image adapter.
- CMYK files stay refused (ADR-031).

**Cuttle 0.2**

- The canvas shows wide-gamut colours on screens that have them (#180). HDR is not part of it.

## Consequences and Tradeoffs

- 0.1 is right on sRGB screens, not on every screen. On a wide-gamut Mac everything Hadal draws may look too vivid: wgpu 27 does not tell macOS that the window is sRGB. wgpu fixed this in 30.0.2. On Windows it depends on the system's automatic colour management.
- ICC profiles come from untrusted files and are now parsed in the shell's process, an exception to engines behind ports, like fonts (ADR-024). `moxcms` is Rust, but its SIMD paths use `unsafe`. The codec port caps a profile at 4 MiB, and the crate must turn a parser panic into "no colour data".
- `moxcms` is already in the tree through `image`, so it is not a new dependency.
- Opening a file with a profile costs one conversion per tile. It has to be measured on a 100 MP file when it is built.
- Cuttle's raster port must carry a document's colour space, as the sketch in `docs/design-engine-ports.md` 3.12 does.

## Open Questions

- What to do with HDR PNGs (cICP with a PQ or HLG curve) in 0.1: refuse them, or clip them to sRGB with a notice.
- Whether the 0.2 canvas uses the monitor's calibration profile or leaves that to the OS.

## Related

- Issues #172 (the 0.1 work), #180 (the 0.2 work), #35 (iced fork and wgpu upgrades)
- ADR-009 and ADR-031 (image codec port), ADR-024 (the other in-process parser)
- `docs/design-image-port.md`, "Colour"
- [wgpu changelog](https://github.com/gfx-rs/wgpu/blob/trunk/CHANGELOG.md), 30.0.0 (surface colour spaces) and 30.0.2 (sRGB on wide-gamut Macs)
