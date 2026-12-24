# GPU in the adapter sandbox: results

Measured 2026-12-22 (build machines), 2026-12-23 (graphics card in Windows) and 2026-12-24 (graphics card in Linux) for issue #198 with `spikes/gpu-sandbox`. Decision: `adr/ADR-050-gpu-in-the-sandbox.md`.

## Does it work?

Yes on all three systems, with every sandbox layer required, with one exception: **NVIDIA's own driver on Linux does not work in the sandbox yet** (#236).

| System | Device | Sandbox as it was | With `gpu = true` |
| --- | --- | --- | --- |
| Linux, cloud machine | llvmpipe (software) | No device found | Works |
| Linux, Fedora 45 laptop | NVIDIA GTX 1660 Ti mobile, open source driver (nouveau/NVK, Mesa 26.2.3) | No device found | Works |
| Linux, the same laptop | The same card, NVIDIA's driver 620.85.02 | No device found | **Card hidden**, only llvmpipe (software) found |
| Windows 11 desktop | NVIDIA RTX 5060 Ti (driver 610.88), Vulkan and DX12 | Device listed, not computed on | Works, nothing extra opened |
| Windows, CI | Microsoft Basic Render Driver (software) | Works | Works, nothing extra opened |
| macOS, CI | Apple Paravirtual device (the Mac's GPU, through a virtual machine) | No device found | Works |

With `gpu = true` the adapter was still refused a user's file, that file's folder, a write next to it, a network connection and starting a program, on the build machines and on the laptop with both drivers.

NVIDIA's Linux driver reads the folder `/usr/share/glvnd/egl_vendor.d` while it loads. The sandbox refuses that, and the driver gives up before it opens the card. With the same file rules plus that folder, in a script outside Hadal, the card opened 3 times out of 3. The fix is not made or tried in Hadal's own sandbox.

Two notes from the desktop:

- The folder could be listed there, though its files could not be read or written. The probe had put its test file next to its own program, and the Windows sandbox lets an adapter read the folder its program is in (`relaunch` in `sandbox_windows.rs`). The build machine ran it from another folder. The probe now uses a folder of its own; the desktop was not run again.
- Starting a program was refused with the sandbox off too, by the process limit every adapter has. So that line says nothing about the AppContainer itself.

## What `gpu = true` opens

| System | Opened | Cost |
| --- | --- | --- |
| Linux | Read: system libraries, Vulkan driver lists and settings, `/sys/devices`, `/sys/dev/char`, `/proc/driver/nvidia`. Read, write and device calls: `/dev/dri`, `/dev/nvidia*`, `/dev/dxg` | A hijacked adapter can attack the graphics driver in the kernel, and can read which hardware the machine has |
| macOS | The GPU's kernel service, shared surfaces, Apple's shader compiler service, `/Library/GPUBundles` | The same, plus Apple's compiler service |
| Windows | Nothing | An AppContainer can already reach the graphics driver, so every adapter there can, GPU or not |

The macOS rules are a small subset of those in Chromium's [GPU process profile](https://chromium.googlesource.com/chromium/src/+/refs/heads/main/sandbox/policy/mac/gpu.sb), and the Linux device names were checked against its [file list](https://chromium.googlesource.com/chromium/src/+/refs/heads/main/content/common/gpu_pre_sandbox_hook_linux.cc). No code was copied.

## A 4K frame

Five half-float layers at 3840 x 2160, drawn, copied back and read by the host through the shared pool. Median milliseconds, sandbox on. The budget is 50 ms.

| System | Tiles | Draw | Bring back | Total |
| --- | --- | --- | --- | --- |
| Windows, RTX 5060 Ti, Vulkan | 135 (whole frame), half float | 1.2 | 16.3 | 17.9 |
| Windows, RTX 5060 Ti, Vulkan | 135, 8-bit | 1.0 | 10.3 | 11.5 |
| Windows, RTX 5060 Ti, Vulkan | 4, half float | 1.1 | 0.4 | 1.6 |
| Windows, RTX 5060 Ti, DX12 | 135, half float | 1.3 | 18.9 | 20.4 |
| Linux, GTX 1660 Ti, NVIDIA's driver, **no sandbox** | 135, half float | | | 20.0 |
| Linux, GTX 1660 Ti, NVIDIA's driver, **no sandbox** | 135, 8-bit | | | 13.7 |
| Linux, GTX 1660 Ti, NVIDIA's driver, **no sandbox** | 4, half float | | | 2.1 |
| macOS, CI | 135, half float | 11.4 | 11.9 | 24.7 |
| macOS, CI | 135, 8-bit | 10.3 | 8.4 | 19.3 |
| macOS, CI | 4, half float | 10.3 | 1.3 | 11.9 |
| Windows, software | 135, half float | 148.1 | 29.8 | 178.2 |
| Linux, software | 135, half float | 34.8 | 31.4 | 66.0 |

- "Bring back" is copy and map, tiles into the pool, and the host reading the pool. Columns are medians of their own, so they do not add up exactly.
- On the RTX 5060 Ti nearly all the time goes into bringing the frame back, not drawing it. The worst of 50 whole frames took 23.9 ms.
- On the GTX 1660 Ti the worst of 50 whole half-float frames took 30.4 ms. Only the totals were kept. The open source driver was not timed.
- Software devices draw on the CPU, so their draw times say nothing about a GPU.
- The sandbox made no difference beyond the noise between runs.
- Highest memory use: 2.6 GB of address space on Linux, which is what its limit counts, and 1.1 GB on Windows with one device. It reached 3.6 GB on the desktop, where one adapter went through three devices in turn. A GPU adapter needs a higher `memory_mb` than the 512 the stub has.

## One kernel source or two

One blend mode (multiply) and one blur (41 taps each way, two passes) on a 4K float image, best of 10, in milliseconds. "Plain Rust" uses every core and no hand-written SIMD.

| Kernel | System | Plain Rust | CubeCL on the CPU | WGSL | CubeCL on the GPU |
| --- | --- | --- | --- | --- | --- |
| Multiply | Windows, RTX 5060 Ti, Vulkan | 14.9 | 20.7 | 1.05 | 1.08 |
| Blur | Windows, RTX 5060 Ti, Vulkan | 43.5 | 46.8 | 2.29 | 3.26 |
| Multiply | Windows, RTX 5060 Ti, DX12 | 14.8 | 20.7 | 1.14 | 1.12 |
| Blur | Windows, RTX 5060 Ti, DX12 | 43.3 | 46.8 | 4.40 | 4.45 |
| Multiply | macOS | 10.7 | 40.2 | 9.8 | 11.5 |
| Blur | macOS | 182 | 354 | 24.4 | 56.8 |
| Multiply | Windows, software GPU | 10.4 | 21.6 | 49.4 | 119 |
| Blur | Windows, software GPU | 338 | 319 | 3761 | 3744 |
| Multiply | Linux, software GPU | 9.8 | 22.1 | 11.1 | 20.2 |
| Blur | Linux, software GPU | 340 | 299 | 438 | 419 |

All four agree within 3e-7 per channel.

CubeCL 0.11.4 does what it says: one source ran on both. **On the graphics card speed does not decide it:** CubeCL matched WGSL except for the blur on Vulkan, and its CPU side was about level with plain Rust on the blur. What speaks against it here:

- Multiply is 1.4 to 4 times slower than plain Rust on the CPU. The blur is 1.4 times slower than WGSL on the card with Vulkan and 2.3 times slower on the Mac. Neither CubeCL kernel was tuned, and neither was the plain Rust.
- Its CPU side fails in our Linux sandbox: it sizes its memory from `/proc/meminfo`, which is closed, and then refuses to allocate. Opening `/proc` fixed it.
- Its CPU side did not build as published: a newer `llvm-sys` breaks it, so the spike pins 231.0.0. The build downloads a prebuilt LLVM.
- It took the stripped adapter from 40 MB to 112 MB, CPU side against none.
- The first multiply took 30 to 40 s to compile on the Windows software device, on the desktop and in CI. On the card it took about 0.1 s.
- It calls itself alpha and says to expect breaking changes between minor versions.

What was chosen: two sources, with formulas for a single pixel written once (`adr/ADR-054-one-text-for-pixel-formulas.md`).

## Not tested

- An AMD or Intel card, on any system.
- NVIDIA's Linux driver in the sandbox with the missing folder opened (#236).
- Whether an adapter without `gpu = true` can compute on the card in Windows. It can list it, and nothing there would stop it.
- A Mac outside a virtual machine.
- Linux systems that keep drivers outside `/usr` and `/lib`, such as NixOS.

## Run it again

`cargo build --release --features cube-cpu` in `spikes/gpu-sandbox`, then `target/release/gpu-probe 50`. It prints these tables as Markdown.
