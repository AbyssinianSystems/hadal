# ADR-047: Cuttle Runs on Our Own Raster and Brush Engine, on CPU and GPU

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj
Partly supersedes: ADR-042, the bullet that Hadal ships GEGL with its GPL filters. Its licence rules stand.

## Context

The plan was to wrap GEGL, babl and libmypaint for the raster editor. The spike (Cuttle's `docs/engine-spike.md`) showed that they can carry Cuttle 0.1, with nine conditions. It also showed:

- Plain Rust redrew the same five 4K layers in 73 ms against GEGL's 121 ms. That was a test loop with three blend modes, not an engine.
- Several blend modes, per-channel curves and the smaller layer copies for zoomed-out previews had to be ours either way.
- A 4K preview of five layers missed the 50 ms budget on the CPU of the test machine, in GEGL, and plain Rust would miss it too.

| Option | For | Against |
| --- | --- | --- |
| Wrap GEGL and libmypaint | Filters and brushes exist today | The nine conditions; a C stack on three systems; behaviour is not ours; CPU only as we built it |
| Own layers, their filters and brushes | Filters arrive early | Two engines to ship, and pixels cross between them |
| Own layers, filters and brushes | One engine in Rust, on CPU and GPU | 205 operations and a brush engine to write and test, on two kinds of device |

Rihoj chose the third on 2026-12-22, because layers matter most to the product.

## Decision

**Engine**

- Layers, blend modes, adjustments, filters and brushes run on our own Rust engine. GEGL, babl and libmypaint do not ship.
- Every GEGL operation an editor can use gets an equivalent. `docs/raster-engine.md` lists all 241 and says what happens to each.
- The engine is the standalone crate `raster-engine`, and brushes are `brush-engine`. Both sit behind the raster port and run in their own process like every other adapter.
- Cuttle 0.1 ships when the whole engine is built, brushes included, on both CPU and GPU.

**No code from the engines we replace**

- No code from GEGL, babl or libmypaint is copied, translated or ported. Whoever writes an operation does not work from their source. They work from published papers, standards, and what the public documentation says an operation does.
- Tests compare outputs only. The Cuttle spike makes the reference images. Nothing in hadal builds or links those libraries.
- Where a reference output is wrong, the published formula decides.

**CPU and GPU**

- Every operation and brush runs on both. An exception needs Rihoj's word and is listed in `docs/raster-engine.md`.
- The user picks the device: Automatic, a named GPU, or the CPU. With a CPU, they can pick which one on a machine with several, and how many threads to use.
- The choice is one setting in the shell, shared by every app (ADR-049). It is a typed command, so workflow files can set it too.
- Automatic uses the fastest GPU that passes a start-up check, else the CPU. A GPU that fails while running falls back to the CPU, and the status bar says so.
- The CPU result is the reference. The GPU must match it within each operation's stated tolerance, not bit for bit.

## Consequences and Tradeoffs

- This is far more work than wrapping GEGL, and 0.1 waits for all of it.
- Two devices double the test matrix. CI runners have no GPU, so CI tests the GPU code on a software driver and real cards are checked on Rihoj's machines.
- Working without the source takes longer where an operation is poorly documented. Its behaviour then comes from its outputs.
- Recipes store our operation names and parameters, so a filter's behaviour is part of our command versions once it ships.
- Files made with GEGL, GIMP or MyPaint are not expected to match pixel for pixel, and MyPaint brush files are not read.

## Open Questions

- GPU access inside the adapter sandbox. ADR-014 left open whether a GPU driver works under it. This is tested before any GPU code is written, because a failure changes the design. Settled by ADR-050: it works.
- One kernel source for both devices, or two. CubeCL says it compiles one Rust source for both; its fitness here is untested. Settled by ADR-050: two.
- What headless runs use when nothing is set. Proposed: the CPU, so a workflow gives the same file on every machine.
- Two identical GPUs cannot be told apart by wgpu 27, the version hadal uses. Later versions report a bus ID.

## Related

- ADR-001 (adapters live in hadal), ADR-011 (crate names), ADR-014 (sandbox), ADR-029 (engine tiles), ADR-042 (engine licences), ADR-043 (colour), ADR-049 (device setting)
- `docs/raster-engine.md`, `docs/design-engine-ports.md` 3.12
- Cuttle issues #2, #3 and #4
