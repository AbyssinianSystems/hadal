# ADR-048: The Raster Port Carries Layers, and the Host Keeps the Pixels

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

ADR-047 puts Cuttle's own engine behind the raster port. The port was a sketch (`docs/design-engine-ports.md`, 3.12) and had to become messages and tests before the engine is written. The sketch left these open:

- Where layer pixels live, and how an engine gets its earlier output back (ADR-029's open question).
- What compositing means exactly: clipping, pass-through groups, adjustment layers with a blend mode, colours outside 0 to 1.
- How the user's choice of GPU or CPU (ADR-047) reaches the engine, and what happens when a GPU fails.
- How a suite can be trusted before there is an engine to run it on.

Options for layer pixels:

| Option | For | Against |
| --- | --- | --- |
| Host sends each changed tile; the adapter keeps a copy | An edit elsewhere sends no pixels; the shared pool stays small; a crash loses nothing | Every layer is in memory twice |
| Adapter reads the host's tiles from shared memory | One copy | The pool must hold every open document, which ADR-029 moved away from |
| Host lends the needed tiles with each render | One copy | Every render of 20 layers carries 20 tiles per tile |

## Decision

- The host owns the document. It sends tiles as they change, the adapter keeps a copy, and after a restart the host sends the document again. This settles ADR-029's open question: an engine never needs its output back, because it has its input.
- The graph is a flat list of layers with a parent each. Edits are typed (`Set`, `Place`, `Remove`) and a list of them applies whole or not at all.
- Operations are a typed list in the port, one entry per operation, each with a capability name. An adapter may lack any of them, and any blend mode except Normal, but must say so.
- Compositing works on the document's stored numbers, as image editors do by default. The document's colour space is carried for operations that will need it.
- Only Normal, Multiply, Darken, Lighten, Difference and Linear Dodge keep colours outside 0 to 1 in float documents. The other modes are not defined there and clamp first.
- Files stay out of the port: a host renders tiles and hands them to the image codec port.
- The adapter lists its devices, each GPU once and at least one CPU, and the host picks one or leaves it to the adapter. An adapter never changes device by itself. It reports a lost GPU, and the host client moves the work to the CPU and says so. The client does the same when a GPU brings the adapter down twice. The types and messages for this are in `port-harness`, for every port (ADR-049).
- Brushes are not in this version. Their messages come with our own brush engine (`docs/raster-engine.md`, step 4).
- The suite compares with a reference compositor written for clarity, in `f64` over the whole canvas. Every picture case runs once per device, with the same tolerances. A fake adapter with a CPU and a pretend GPU proves the suite: correct, it passes; with any of its deliberate faults, the case meant for that fault fails.

The full contract is `docs/design-raster-port.md`.

## Consequences and Tradeoffs

- Layer pixels take twice the memory: a five-layer, 100 MP, 8-bit document is up to 2 GB in the app and 2 GB in the engine.
- Changing device sends every open document again, because the adapter drops its copies.
- A workflow's results can differ slightly between devices, so a cache key for them must name the device.
- Adding an operation changes the message types, so host and adapter must be built from the same version. They already ship together.
- The fake and the suite share the reference, so a wrong formula there passes both. The reference's own tests check each blend mode against values worked out by hand.
- Previews may differ from the full-size picture by up to 3% per channel, so an engine can shrink layers first.

## Open Questions

- Whether the doubled memory needs a way for the adapter to drop cold tiles and ask for them again. Measure with the real engine.
- Whether an adapter can reach a GPU from inside the sandbox (issue #198). If not, the device messages stand, but the sandbox has to change. Settled by ADR-050: it can, when its manifest says so.
- How strokes appear in recipes (`docs/design-engine-ports.md`, section 8, decision 5), which the brush messages depend on.

## Related

- ADR-047 (own engine), ADR-049 (device choice in the shell), ADR-029 (tiles, dirty rects), ADR-043 (colour), ADR-016 (refused edits)
- Cuttle issue #3 (this port), issue #188 (the layer engine)
