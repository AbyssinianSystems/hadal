# ADR-057: The Layer Engine Keeps What Is Below a Layer That Keeps Changing

Status: Approved
Date: 2026-12-23
Owners: Rihoj
Approvers: Rihoj
Amends: ADR-052 (settles its open question on keeping what is below)

## Context

A preview has 50 ms while a slider moves (`docs/design-engine-ports.md`, 3.6). Each change made the engine composite every layer again, also those below the slider's layer, which had not changed. ADR-052 left open whether to keep them.

A kept picture is not free. It takes 16 bytes per pixel, 133 MB for a 4K view, and the rendering that makes it takes longer than one that does not.

## Decision

- The engine keeps what is below a layer from the second change in a row to the same layer, with a rendering in between. A brush stroke counts like a slider.
- It does so in every group the layer is in, and only where at least two steps are below.
- When another layer changes, the kept pictures go.
- Any picture in the cache, also one under a blur, survives an edit if the steps that make it are the same as before. The engine compares the steps, and does not rely on the list of changed layers for it.
- The pictures count towards the cache limits the engine already has.

## Consequences and Tradeoffs

- A slider on the top one of 20 layers costs about a fifth of one near the bottom.
- The lowest layers gain nothing. That case rests on the speed of the loops alone.
- The second change in a row is slower than the first. A single edit, and opening a document, pay nothing.
- The GPU follows the same rule, because the rule is above the kernels. Its gain has not been measured.

## Related

- ADR-052 (layer engine on the CPU), ADR-054 (kernels), issue #188
- `docs/raster-engine.md`, "Speed"
