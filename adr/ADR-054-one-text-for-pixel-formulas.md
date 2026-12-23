# ADR-054: Pixel Formulas Are Written Once, Other Kernels Twice, Behind One Interface

Status: Approved
Date: 2026-12-23
Owners: Rihoj
Approvers: Rihoj
Amends: ADR-050 (its clause that every kernel is written twice), ADR-052 (settles its open question on sharing formulas)

## Context

ADR-050 has kernels written twice, in WGSL for the GPU and plain Rust for the CPU. For 205 operations that is a lot of text to keep the same by hand. Most of it is short arithmetic on one pixel, where the two versions differ only in spelling.

| Option | For | Against |
| --- | --- | --- |
| CubeCL | Everything is written once | What ADR-050 found: alpha, LLVM and 70 MB, trouble in the Linux sandbox |
| rust-gpu | Everything is written once, in Rust | Another compiler to ship and pin |
| Two sources, by hand | No tools | Every formula twice |
| Two sources, with a thin wrapper and a small generator | No tools either; formulas once; loops can suit each device | A restricted way of writing formulas; a mistake in one is on both sides |

## Decision

- Two sources, WGSL and plain Rust, with a wrapper and a generator. Not CubeCL, not rust-gpu, and no general compiler of our own.
- **Wrapper:** `raster_engine::kernels::Kernels` has one function per operation. The CPU's kernels and the GPU's are behind it, and what runs on which pixels in which order is written once above it. One test runs every operation on both and compares them.
- **Generator:** a formula that needs only its own pixel is written once in `formulas.rs`. A macro of about 30 lines makes it a Rust function and a piece of WGSL. It copies text, and allows only what both languages read the same way.
- **By hand, twice:** everything else. Loops, blurs and other filters that look at neighbours, reading and writing tiles, and arithmetic on whole numbers.
- The generator stays that small. A formula that does not fit is written twice, not worked around with more generator.

## Consequences and Tradeoffs

- A new blend mode is one formula and one line in a table.
- The CPU's version no longer checks the GPU's formulas independently: a wrong formula is wrong on both. The port's conformance suite does, with a reference compositor of its own that shares no code with the engine. A new formula needs a case there.
- Moving the CPU's formulas over changed none of its output and none of its speed.
- Formulas read a little oddly for Rust: `select(no, yes, (condition))`, `return` at the end, one name per value.

## Related

- ADR-047 (own raster engine), ADR-050 (GPU in the sandbox), ADR-052 (layer engine on the CPU), issue #188
- `docs/raster-engine.md`, "Kernels"
