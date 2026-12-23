# ADR-058: A Transform Is Part of a Layer's Place, Not a Filter

Status: Approved
Date: 2026-12-23
Owners: Rihoj
Approvers: Rihoj

## Context

Batch 2 of the raster engine (issue #189) is GEGL's 13 transforms: moving, scaling, rotating, reflecting, slanting, perspective, tiling. In GEGL each is an operation that turns one picture into another. Our layers already have an offset, and adjustments already run on everything below them, so there were two places to put a transform.

| Option | For | Against |
| --- | --- | --- |
| An operation (`Op`), as an adjustment or a filter | One mechanism for every batch | It sees only the canvas, so what lies outside is cut off. Two in a row blur twice |
| New pixels, written by the app | Nothing new in the engine | Every change starts from worse pixels, and sends all of them |
| Part of where a layer is | The pixels stay as painted, off the canvas too. Changing a rotation again costs no quality | Adjustments and whole groups cannot have one directly |

## Decision

- A pixel layer and a painted mask have an optional `transform` next to their `offset`: a 3 x 3 matrix and a sampling (Nearest, Linear or Cubic). The 13 operations are this, the offset, and one more field, `repeat`. The matrix comes first, then the offset.
- Several transforms in a row are one matrix, multiplied by the app. To transform a group, the app does it to each layer in it, masks included.
- **Sampling** is defined in the port, on `Sampling`. Cubic is Keys' with a = -1/2 (Catmull-Rom), which leaves a picture that is not resized as it is.
- **Shrinking averages.** The filter widens with the picture's steps, so a smaller picture does not flicker. From half size down, an engine may read smaller copies, and only needs to come close to the definition.
- **Repeat** shows a rectangle of the layer everywhere, before the transform. It is not a fill pattern with settings of its own.

## Consequences and Tradeoffs

- "Apply transform" (making the pixels the new ones) is a render that the app writes back. The engine does not need to know.
- Fills, adjustments and masks that follow brightness, hue or detail cannot be transformed. Nothing in batch 2 needs it.
- Strokes (ADR-059) are refused on a transformed or repeated layer. They would need the brush itself transformed, so the app applies the transform first.
- Transforming a group with a blur in it transforms the layers but not the blur's radius. The app has to scale the radius, or render the group first.
- Cubic is sharper than GEGL's `cubic`, which softens even without resizing. Someone comparing the two will see a difference.
- One filter width per axis of the picture: squashing one way by more than 8 to 1 softens the other way too.

## Related

- ADR-047 (own raster engine), ADR-048 (raster port), ADR-054 (kernels), issue #189
- `docs/raster-engine.md`, "Batch 2"; `docs/design-raster-port.md`, "Transforms"
