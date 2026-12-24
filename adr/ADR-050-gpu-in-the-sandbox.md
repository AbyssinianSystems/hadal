# ADR-050: Adapters Declare GPU Use, and Kernels Are Written Twice

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj
Amends: ADR-014 (adds a GPU rule to the sandbox and answers its open question on GPU adapters)
Amended by: ADR-054 (formulas for a single pixel are written once; the other kernels stay written twice)

## Context

- ADR-047 puts the raster engine on CPU and GPU, in a sandboxed adapter. Whether a graphics driver works under ADR-014's sandbox was open, and a failure would have changed the design.
- The spike (`docs/gpu-sandbox.md`) found that it works. Linux and macOS need more opened; Windows needs nothing.
- ADR-047 also left open whether one kernel source can serve both devices. The spike tried CubeCL against hand-written WGSL and plain Rust.

| Option for kernels | For | Against |
| --- | --- | --- |
| CubeCL for both | Each operation is written once | Slower for some kernels as tried (level with WGSL for three of four on an RTX 5060 Ti), fails in the Linux sandbox without `/proc`, adds LLVM and about 70 MB, alpha |
| WGSL and plain Rust | Small, stable tools; fastest or level as tried; the CPU version is an independent check on the GPU one; the layer engine (ADR-052) already has its CPU half in plain Rust | Every operation is written twice |

## Decision

- An adapter manifest may say `gpu = true` under `[declared]`. Left out, it is false, and the sandbox is what it was.
- With it, Linux and macOS open what a graphics driver needs, listed in `docs/gpu-sandbox.md`. Everything else stays shut.
- Only adapters that compute on a GPU declare it. File decoders never do.
- Kernels are written twice: WGSL through wgpu for the GPU, plain Rust for the CPU. The CPU version is the reference, and each operation's tests compare the two.

## Consequences and Tradeoffs

- A hijacked GPU adapter can attack the graphics driver, which runs with full rights. That is the price of using the GPU at all. Files are still decoded in a different adapter that has no GPU access.
- Windows does not enforce the declaration: any adapter there can reach the driver.
- Twice the kernels for 205 operations. The GPU tests catch the two drifting apart.
- Manifests set a memory limit that fits the driver. The spike needed 2.6 GB of address space on Linux.

## Open Questions

- Behaviour on real cards on Linux, above all NVIDIA's driver, whose files the spike could name but not try. Settled 2026-12-24: a GTX 1660 Ti works on Linux with NVIDIA's driver and with the open source one, once one more folder is open (issue #236). In Windows an RTX 5060 Ti works.
- Whether CubeCL is worth another look once it is past alpha.

## Related

- ADR-014 (sandbox), ADR-029 (engine tiles), ADR-047 (own raster engine), ADR-049 (the user picks the device), issue #198
