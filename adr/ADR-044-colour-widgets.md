# ADR-044: Colour Widgets Are Plain State That Returns Shapes, and Always Know Their Colour Space

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

Cuttle and every other visual app need a colour picker, a wheel, curves and levels (issue #23). `docs/plan.md` asks for a standalone, colour-managed crate that draws through wgpu and takes input through "the suite's own small input interface". That interface did not exist: this is the first crate with interactive widgets. The viewport colour pipeline (#172) is not decided either, so nothing can say yet which space a document or a window is in.

## Decision

- The crate is `colour-widgets`. A widget is plain state. The host sends it `Input` (press, move, release, cancel, key) in the widget's own coordinates and gets a `Change`: `Live` while dragging, `Done` once at the end, `Cancelled`. One `Done` is one command, so a drag is one undo step.
- A widget draws nothing itself. It returns a list of `Shape`s, and one renderer draws them in one instanced call. Text stays with the host.
- `Input` lives in this crate for now. It moves to a crate of its own when the second widget crate (timeline or node graph) needs it.
- A picker always has a `Space`: primaries, white point and transfer curve. Gradients are converted to the display's space per pixel, in linear light, clipped per channel, and `Convert::show` says when a colour was out of gamut. The host names both spaces; the shell passes sRGB for the display until #172 is settled.
- In a linear space the picker's axes follow the sRGB curve, so dark tones are not squeezed into a few pixels. The values it returns are still linear.
- Curves are monotone cubics (Fritsch and Carlson), 2 to 16 points: rising points never make a curve that dips or overshoots. Curves and levels work on stored values, not light.

## Consequences and Tradeoffs

- The same widgets work in iced now and in another toolkit later; only the thin adapter in the shell (`gui/colour.rs`) knows iced.
- The colour maths exists twice, in Rust and in WGSL. A GPU test presses all over both pickers in four spaces and compares the pixel with the picked colour.
- `Space` covers matrix RGB only. Profiles with lookup tables and CMYK need #172 and a real colour engine.
- Pickers hold 0 to 1. HDR values are clipped on the way in.
- Buffers are made again for each widget and frame. They are a few kilobytes, and this leaves no cache to evict.

## Open Questions

- Keys work in the crate but the shell does not send them: iced's shader widget has no keyboard focus.
- Whether apps outside Hadal's own curves need other interpolation, for example to match an engine's. Decide with the raster port.

## Related

- Issue #23, issue #172 (colour pipeline)
- ADR-002 (component state table), ADR-011 (crate naming)
