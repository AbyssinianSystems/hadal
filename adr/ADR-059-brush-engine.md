# ADR-059: Strokes Are Stored as Points and Settings, and Painted by Our Own Brush Engine

Status: Approved
Date: 2026-12-23
Owners: Rihoj
Approvers: Rihoj
Settles: decision 5 of `docs/design-engine-ports.md`, section 8 (painted strokes in the recipe)

## Context

ADR-047 has us build our own brush engine, for CPU and GPU, without libmypaint's code. `docs/raster-engine.md`, "Brushes", lists what it needs, and says that a stroke is stored as its points and settings. The older port design left that open:

| Option | For | Against |
| --- | --- | --- |
| Points and settings in the recipe | The recipe is plain text and complete. The brush can change later | Replaying takes time. Two devices can differ by a rounding step |
| Finished pixels in files beside the recipe | Fast, and the same everywhere | The recipe is not complete without them, and nothing in it can be edited |

The app, the port and the engine also need one description of a brush.

## Decision

- **A stroke is its points, its settings and a seed.** `brush.stroke` carries all of them as text. Tiles are only a cache for undo.
- **`brush-model`** describes brushes and strokes, writes them as text and has the command set `brush`, with a command for every setting. The port's messages carry its types. It paints nothing.
- **`brush-engine`** paints, on the CPU and the GPU, on top of `raster-engine`: same GPU, same formula generator and the same split between a thin interface and kernels (ADR-054). It knows tiles, not documents or ports.
- **Where dabs go** is worked out once, on the CPU in `f64`, for both devices. It depends on the points in order, never on how many came at once.
- **Two ways to paint.** Most brushes collect the stroke by itself and lay it on the layer, so its opacity is a ceiling however often it crosses itself. A brush with smudge works in the wet: each dab picks up colour from the layer, mixes, and changes the layer.
- **Smudge picks up one colour for a dab**, the average under it, and not a copy of the pixels.
- **Pigment** is two-constant Kubelka-Munk over six bands, with our own spectra for red, green and blue, fitted to the published CIE curves.
- **The port** gets strokes as `StrokeBegin`, `StrokeAdd`, `StrokeEnd` and `StrokeCancel`, and `ReadTile` to fetch what was painted. Until a stroke ends, the host keeps its points and sends them again after a crash.

## Consequences and Tradeoffs

- An adapter that dies in the middle of a stroke loses nothing the user did.
- Opening a recipe with thousands of strokes takes as long as painting them. A cache of tiles has to cover that.
- A recipe made on a GPU can come out a step different on a CPU. Smudging can carry such a difference along.
- A taper at the end shows only when the stroke ends: its length is not known before.
- One colour for a dab is cheap and works the same with every tip, but it blurs detail that a finger would drag along. Dragging pixels would be a second kind of smudge.
- Pigment gives believable greens and not a match for any real paint.

## Related

- ADR-007 (command versions), ADR-047 (own raster engine), ADR-048 (raster port), ADR-054 (kernels), issue #199
- `docs/raster-engine.md`, "The brush engine"; `docs/design-raster-port.md`, "Strokes"; `docs/commands/brush.md`
