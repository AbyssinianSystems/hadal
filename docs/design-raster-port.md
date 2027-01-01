# Design: raster port

Status: built, 2026-12-22 (`tyrian` issue #3), extended 2026-12-23 with the layer engine (issue #188), strokes (issue #199) and transforms (issue #189), and 2027-01-01 with selections and fills (#349). Decisions: ADR-047 (own engine), ADR-048 (this contract), ADR-052 (the extension), ADR-058 (transforms), ADR-059 (strokes). Harness, tiles, sandbox and conformance runner: `design-engine-ports.md`.

One port composites layered documents for Tyrian. Out of scope: files (the image codec port) and colour conversion (the host, ADR-043).

| Crate | Holds |
| --- | --- |
| `abyss-hadal-port-raster` | Layer graph, messages, descriptor, limits, host client (`RasterClient`) |
| `abyss-hadal-adapter-raster` | The adapter on our own engines, `raster-engine` and `brush-engine` (binary `hadal-adapter-raster`), on CPU and GPU |
| `abyss-hadal-port-raster-conformance` | The suite any adapter must pass, the reference compositor, a fake adapter (`hadal-raster-fake`, tests only) |

Exact types and value ranges are in the code: `graph.rs` and `messages.rs`, and `device.rs` in `port-harness`.

## Contract

Port name `raster`, version 1.0.0.

| Request | Does |
| --- | --- |
| `Device(List)` | Lists each GPU once, and each processor |
| `Device(Use)` | Changes device, and drops every document |
| `SetDocument` | Creates or replaces a document: size, depth, colour space, layer graph. It starts without tiles |
| `ApplyDelta` | Applies a list of graph edits, all or none |
| `WriteTile` | Replaces or clears one tile of a layer's pixels or mask |
| `RenderTile` | Composites one 256 px canvas tile at a level (1/2^level of full size) |
| `StrokeBegin` | Starts a stroke on a layer's pixels or mask: brush, symmetry, seed and images |
| `StrokeAdd` | Paints on through more points |
| `StrokeEnd` | Ends the stroke and lists the tiles it changed |
| `StrokeCancel` | Ends the stroke and puts the layer back |
| `ReadTile` | Copies one tile of a layer out, for the host to keep |
| `Select` | Changes what is selected, and lists the tiles in which something is |
| `WriteSelection` | Replaces or clears one tile of the selection |
| `ReadSelection` | Copies one tile of the selection out, for the host to keep |
| `Fill` | Puts a colour on a layer's pixels or mask, and lists the tiles it changed |
| `Close` | Drops a document |
| `Debug` | Tests only |

- The host owns the document. The adapter's copy is a cache.
- A refused request changes nothing.
- Both edits answer with the canvas area they can have changed, blurs above included, at every preview level. A blur in a preview reads whole preview pixels, so it can reach up to twice its radius. The host renders only the tiles under the area.
- Graph checks are shared code (`Graph::validate`), so host and adapter refuse the same graphs.

### Devices

The types and messages are `port_harness::device`, the same for every port, because the choice is one setting for all apps (ADR-049).

- A device has an id, a name, a type (CPU, discrete, integrated or other GPU), a driver and a thread count.
- A choice is automatic (the fastest GPU that passes the adapter's start-up check, else the CPU; an adapter may still do small work on the CPU, with the same tolerance), a GPU by id, or a CPU by id with a limit on threads. An adapter starts on the CPU.
- Every engine builds ids the same way, so a saved choice fits all of them: `gpu:<vendor>:<device>:<n>` from the PCI ids, `cpu:<n>` for a processor. `n` tells identical ones apart.
- A refused choice keeps the old device. An unknown id is `InvalidRequest`; a GPU that fails its check is `EngineError`.
- An adapter never changes device by itself. After losing its GPU it answers `Lost` to everything about a document, until the next `Use`.

### Tiles

- 256 x 256, at the document's depth (`U8`, `U16`, `F32`), native byte order. Pixels are RGBA with straight alpha, masks one sample per pixel.
- Layer tiles count from the layer's own origin and can be negative. `offset` moves a layer or a mask without sending pixels again.
- A missing pixel tile is transparent. A missing mask tile has the mask's `outside` value.
- Rendered tiles are transparent black past the canvas edge.
- In `F32`, a sample that is not finite counts as 0, and alpha and masks are clamped to 0 to 1.

### Strokes

Brushes and points are the types of `brush-model`. Capability: `raster.brush`.

- `RenderTile` shows an open stroke as far as it is painted, under the layers above it.
- A document has one stroke at a time, and takes no edits until it ends.
- The result depends on the points in order, not on how they were split into requests. The same stroke gives the same pixels on the same device.
- A stroke has an id, so that a late request of one given up cannot reach the next.
- A layer or mask that is transformed or repeats takes no strokes (`InvalidRequest`): the points are canvas positions, and dabs are only moved from there. The app applies the transform first.
- `StrokeAdd` and `StrokeEnd` have 120 seconds: a request can hold hundreds of large dabs.

### Selections and fills

Exact definitions are on `SelectStep`, `Area` and `FillPaint` in `selection.rs`. Capabilities: `raster.selection` and `raster.fill`.

- A selection is one number from 0 to 1 per canvas pixel, in tiles at the document's depth. It is pixels and not a shape, so that soft edges, masks and later selecting by colour need nothing more.
- A document starts without one, and everything can be painted. That is not the same as a selection of nothing.
- Steps: a rectangle, an ellipse or a polygon, in place of the selection or combined with it like a shape in a mask; all, nothing, invert; feather, grow and shrink. Dropping it goes back to none.
- While there is a selection, a stroke or a fill changes each pixel as much as it is selected. The result is mixed with what was there, with premultiplied colour. A tile in which nothing is selected is neither changed nor listed.
- A fill covers the canvas, not the whole layer. It paints, paints behind, paints inside or erases, as a stroke does, and is refused on the same planes.
- What is not selected at all keeps every bit, also the colour of a pixel that does not show.
- `Select` and `Fill` can take long on a large canvas, so they have no deadline but a watchdog of 30 s, and the adapter reports progress.
- All of it is refused while a stroke is open. The selection moves with no layer, and is not in the rendered picture: drawing its outline is the host's job.
- The host makes a mask from a selection, and back, from the tiles: both have one sample per pixel.

### Limits

| Limit | Value | Over it |
| --- | --- | --- |
| Canvas | 2^27 pixels (about 134 MP) | `ResourceLimit` |
| Layers | 8,192 | `ResourceLimit` |
| ICC profile | 4 MiB | `ResourceLimit` |
| Groups in groups | 32 | `InvalidRequest` |
| Steps in a mask | 32 | `InvalidRequest` |
| Blend ranges on a layer | 8 | `InvalidRequest` |
| Operations in a document that read past a pixel | 256 | `ResourceLimit` |
| Offsets, tiles from their origin, and the sides of a `repeat` | 2^23 pixels | `InvalidRequest` |
| Numbers in a transform | 10^9, and the matrix needs an inverse | `InvalidRequest` |
| Preview level | 10 (1/1024) | `InvalidRequest` |
| Corners of an area | 32,768 | `InvalidRequest` |
| Radius of a feather, and of growing and shrinking | 500 pixels | `InvalidRequest` |
| Image of a brush | 1024 pixels each way | `InvalidRequest` |
| Length of a stroke | The engine's (`raster-engine.md`, "The brush engine") | `ResourceLimit`, and the stroke is gone |

An adapter that runs out of memory for tiles answers `ResourceLimit`. An ICC profile without a valid header is `EngineError`.

### Capabilities

`Normal`, `U8`, groups, masks, clipping and previews always work. Everything else has a name the adapter declares (`raster.blend.multiply`, `raster.op.invert`, `raster.depth.f32`, `raster.blend_if`, `raster.transform`, `raster.repeat`). Using something undeclared is `Unsupported`.

## Compositing

Layers composite bottom to top, on the stored numbers, in the W3C Compositing Level 1 model. `b` is what is below, `s` the layer, `C` a colour, `a` an alpha, `B` the blend formula.

- **Pixel layers, fill layers and isolated groups:** colour `(1 - ab) * Cs + ab * B(Cb, Cs)` with alpha `as * mask`, combined with `b` by the layer's `Composite` operator, then mixed with `b` by `opacity * ranges`. For Over, the default, that is the same as an alpha of `as * mask * opacity * ranges`. An isolated group first composites its layers on nothing.
- **Pass-through groups:** the layers inside composite straight onto what is below. The result is mixed with what was below by the group's `mask * opacity`. Such a group must be Normal and not clipped, and has no blend ranges.
- **Adjustment layers:** the operation runs on everything below in the same isolated group. Its result goes through the blend formula, then is mixed with what was below by `mask * opacity * ranges`, with premultiplied alpha.
- **Clipping:** a clipped layer belongs to the nearest unclipped layer below it in its group, which must be a pixel layer, a fill layer or an isolated group. It changes that layer's colour, `Cb + (B(Cb, Cs) - Cb) * as * mask * opacity * ranges`, and never its alpha. The base's mask, opacity, blend mode and operator apply after.
- **Operators:** the W3C Porter-Duff set. Everything but Over is for unclipped pixel layers, fill layers and isolated groups, and not with Dissolve.
- **Hidden layers** take what is clipped to them, or inside them, with them.

Blend formulas are on `BlendMode`: the 16 W3C modes, plus Linear Dodge, Linear Burn, Subtract, Divide, Dissolve, Darker and Lighter Color, Vivid, Linear and Pin Light, and Hard Mix. Dissolve picks whole pixels with a fixed noise (`dissolve_threshold`), so every engine picks the same ones; previews show the average.

**Blend ranges** (Blend If): each names a colour, the layer's own or the one below, a channel and a band. `ranges` is the product of how well each fits. Where nothing is below, a range on what is below allows everything.

**Masks** start as 1 and run through a list of steps:

- A shape joins by intersect, add, subtract or exclude, inverted or not. It is painted, or follows the brightness, hue or detail of what is below or of the layer itself.
- A filter runs any operation except the alpha clamp on the mask so far, as on an opaque grey picture.
- A disabled mask counts as 1 and keeps its tiles.

Colours outside 0 to 1 exist only in `F32`. Normal, Multiply, Darken, Lighten, Difference and Linear Dodge use them as they are; the other modes clamp both colours first.

Operations so far: Invert, Levels, Box Blur, Slope/Offset/Power, Clamp Alpha. Any of them works as a layer and in groups, and all but Clamp Alpha on masks. The rest arrive with the batches in `raster-engine.md`.

## Transforms

A pixel layer and a painted mask can have a `transform`: a 3 x 3 matrix that takes a position in the plane to one on the canvas, before `offset` is added, and a sampling. Exact definitions are on `Transform` and `Sampling` in `graph.rs`.

- The tiles stay as painted. Changing a transform sends a matrix, not pixels.
- Nearest, Linear and Cubic, on premultiplied colour. The filter widens when the picture shrinks. Where it shrinks to half or less, adapters may use smaller copies and are held to the preview tolerance.
- A layer's transform does not move its mask: each has its own.
- `repeat` shows the layer's pixels from its origin to a width and height side by side everywhere, before the transform.

## Host client

`RasterClient` hides the sync rules. A `RasterDoc` holds the graph and all tiles.

- After a restart, a failed edit or an edit whose future was dropped, the next call sends the whole document first. A call that loses the adapter is repeated once.
- `use_device` works with documents open: each is sent again when it is next used.
- The client moves to the CPU when the GPU is lost, does not come back after a restart, or takes the adapter down twice. `device()` says which device is in use, and why the client left the GPU. It stays on the CPU until the next `use_device`. These rules are `port_harness::device_client`, shared by every port.
- `follow_device` is `use_device` for the user's setting: a device this machine lacks becomes Automatic, and one that does not work becomes the CPU. `device()` says why.
- `begin_stroke`, `add_points` and `end_stroke` paint; `paint` does all three. Tiles of an open stroke are only in the adapter. The host keeps the points and sends them again after a restart, and has the tiles once the stroke ends.
- `select` and `fill` fetch the tiles they changed before they return, so the host always has all of them. `set_selection` puts an earlier selection back, and sends only the tiles that differ.
- If the engine refuses a stroke, the document is as it was before it.
- A clone of a `RasterDoc` is a snapshot to go back to, and shares its tiles.
- If the engine refuses an edit the port allows, `RasterDoc` keeps it. The caller keeps it too or goes back to a clone, so both answers to refused edits work: commands roll back, the GUI keeps the edit.

## Conformance

An adapter's test calls `all_cases` with its launchers and runs them in the parts of `suite_in_parts`, as `tests/conformance.rs` does for the fake.

- Every picture case runs once per listed device. In process each gets a fresh adapter. Out of process the cases of a part share one per device, and one that fails is followed by a fresh adapter, so every case runs both on a new adapter and on a used one. Cases that crash the adapter or choose devices start their own. A case fails if the client had to leave the device. A device the machine lacks is not tested, so a GPU needs a machine with one.
- Pictures are compared premultiplied with the reference: one 8-bit step in `U8`, 4 of 65,535 in `U16`, 0.0001 in `F32`, 0.03 in previews and for layers that shrink to half or less.
- Every edit case keeps old tiles outside the reported area, so a report that is too small fails.
- Strokes are checked for what the host relies on, and one plain dab against a circle. How brushes look is tested in `brush-engine`. The fake paints with that engine too, on the CPU.
- Selections are compared with one worked out pixel by pixel. Strokes inside a selection are compared with the same stroke without one, mixed by how much is selected. The fake uses the engine's selections.
- `tests/faults.rs` breaks the fake in one way at a time (`Fault`) and checks that the case meant for each one fails, at the expected step.

## Adding an operation

1. Follow the rules in `raster-engine.md`: the formula comes from papers, standards or public documentation, never from GEGL's source.
2. Add it to `Op`, with its formula, parameter ranges, capability and reach.
3. Add it to the reference, with a test against values worked out by hand.
4. Add a case, and a fault if it can go wrong in a new way.

## Second looks

- Blending on stored numbers darkens soft edges between saturated colours, as in other editors by default. Blending in linear light would be a document setting.
- The four modes beyond W3C and the clamping rule are Claude's picks.
- Darker and Lighter Color compare brightness (0.3, 0.59, 0.11). Adobe's documentation speaks of the sum of the channels.
- A range on what is below allows a transparent backdrop, while a mask that follows it is 0 there.
- Cubic (Catmull-Rom) and averaging in Linear when shrinking are Claude's picks. GEGL does neither (`raster-engine.md`, "Batch 2").
- Dissolve noise depends on the layer's id, so a copied layer dissolves differently.
- `raster-engine.md` puts more in Tyrian 0.1 than this version carries. Paint simulation (issue #202) changes tiles without an edit, so the adapter must report them itself: the harness has events for that, and this port's `Event` type is still empty. Adding any of these changes the message types, which is fine while host and adapter are built together (ADR-048).
- The limits and formulas of selections are Claude's picks. Large radii are slow: growing by 500 pixels on 24 MP takes seconds.
- A brush that smudges picks up paint from where it was not let through, until the stroke ends.
- The suite has run on software GPUs only, not on a real one.
- `n` in a GPU's id follows PCI addresses. An engine whose graphics API does not report them could swap two identical cards.
- One tolerance serves all devices. Real GPUs may need a wider one for some filters.
- A refused ICC header is `EngineError` here, while ADR-043 has the host open such files as untagged. The host must check before it gets here.
- Speed is in `raster-engine.md`. It leaves out the port: a copy per tile, and the app's own upload.
