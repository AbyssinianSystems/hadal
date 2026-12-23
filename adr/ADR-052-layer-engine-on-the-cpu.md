# ADR-052: The Layer Engine Renders Tile by Tile on the CPU, With the Same Pixels on Every Processor

Status: Approved
Date: 2026-12-23
Owners: Rihoj
Approvers: Rihoj
Amended by: ADR-054 (settles the open question on sharing formulas with the GPU half), ADR-057 (settles the one on keeping what is below)

## Context

ADR-047 has us write our own engine, and ADR-048 fixed the port it sits behind. Issue #188 asks for the layer half, and Rihoj added more blend modes, Blend If, live and combined masks, and filters on masks. The port did not carry those. The GPU half waits for GPU use in the adapter sandbox (issue #198), so the CPU half came first.

The first version kept pixels as RGBA and took about 400 ms for five layers at 4K. The compiler could not turn its loops into vector instructions.

## Decision

- The engine is a standalone crate, `raster-engine`, without dependencies or threads. The adapter, `abyss-hadal-adapter-raster`, runs it out of process and decides how many tiles render at once.
- Every canvas tile is worked out on its own from a list of steps. A tile must equal the same part of one pass over the canvas, bit for bit, and tests hold it to that.
- Results do not depend on the processor. The loops are plain Rust, compiled a second time for AVX2 and chosen at run time. Fused multiply-add stays off, and powers use our own function, because both differ between machines.
- Channels are separate lists while the engine works, and loops run on blocks of 64 pixels. That is what made them fast.
- Previews shrink the layers first and composite after, at full depth or 16 bits.
- The port gains Porter-Duff operators, fill layers, blend ranges, seven blend modes, two operations, and masks made of steps. Host and adapter ship together, so its version stays 1.0.0.
- The base layer's mask now applies after what is clipped to it, like its opacity. Before, a mask that follows the layer's own brightness could not have seen the clipped layers.

## Consequences and Tradeoffs

- On 4 shared virtual CPUs a preview fits its 50 ms budget up to a 1080p view. At 4K it takes about 125 ms. Numbers: `docs/raster-engine.md`.
- `raster-engine` allows `unsafe` in one file, for the call into the AVX2 build.
- Leaving out fused multiply-add and AVX-512 costs some speed.
- A GPU will not give the same bits. It gets the port's tolerances.
- The adapter is not in the packaged builds yet, because no app uses it.

## Open Questions

- Whether to keep what is below the layer being changed, so a slider near the top costs less.
- Whether the GPU half shares its formulas with the CPU half or is written a second time (issue #198).

## Related

- ADR-047 (own engine), ADR-048 (port contract), ADR-029 (tiles, dirty rects)
- Issue #188 (layer engine), issue #198 (GPU in the sandbox)
