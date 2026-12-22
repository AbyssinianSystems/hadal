# Phase 0b build notes

Split out of `docs/phase-0b-progress.md` on 2026-12-20. Dated notes and measurements for each piece of shell 0.1 work. Status per item is in `docs/phase-0b-progress.md`; deviations are in `docs/phase-0b-deviations.md`. Add new work as a new dated section; do not read this file end to end, open the section you need.

## Verified on Windows (2026-12-18)

- After the viewport slice: `cargo test --workspace` passes 36 tests (adds gpu-canvas 7 unit tests plus the GPU colour gate, and core view and PNG tests). The same run passes on WSL2, where the colour gate runs on llvmpipe. In-app screenshots: the chart at Fit (pixel-checked), the palette and the View menu over the canvas, and the 100 MP image at 300% after `view.set`, `view.zoom_at` and `view.pan` from a command file. `hadal run examples/stub/edit.hcl` still works.
- First slice: `cargo test --workspace`: 25 tests pass. They cover:
  - tokens 5, registry 6, dock layout 3, core 10, GUI dock bridge 1;
  - validation errors, undo and redo, recipe round trip, refusing non-edit commands in recipes, relative paths, stopping at the first failure, layout save and load, a bad layout file falling back to the default.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean. `cargo fmt --check`: clean.
- `reuse lint`: compliant.
- `hadal run examples/stub/edit.hcl`: runs 5 commands and exports the recipe to `out/stub/`. A second command file applies it to a fresh document with the same state.
- Transitive licences listed in `PROVENANCE.md`: no GPL-3.0-only crate.
- In-app screenshots (iced `window::screenshot`, not desktop capture) show:
  - the document with its properties and history;
  - the palette filtered to `zo`;
  - the Edit menu open.

- Escape closes the palette in one press: a focused text field captures Escape, so navigation keys come through `iced::event::listen_with`. Written from the iced source and not checked by hand.

Not verified by the agent (owner hands-on):
- Clicking, typing and shortcuts in the GUI.
- Pane drag and resize, then save and restore.
- File dialogs.
- How it feels.

WSL2 (Ubuntu, Rust 1.100.1): `cargo test --workspace` passes (25 tests), and `hadal run examples/stub/edit.hcl` completes with `DISPLAY` and `WAYLAND_DISPLAY` unset, so headless mode needs no window system. No macOS run, no bare-metal Linux run, no GUI run on Linux.

## Port harness (2026-12-18)

Built as a skeleton (commit `3cc0e4a`) plus five parallel slices, merged and integrated here.

| Slice | Files |
| --- | --- |
| 1 Transport and adapter runtime | `port-harness/src/{wire,link,adapter}.rs` |
| 2 Supervisor (tokio) | `port-harness/src/{supervisor,manifest,spawn,spawn_windows,spawn_unix}.rs` |
| 3 Data plane | `port-harness/src/{pool,pool_windows,pool_unix}.rs` |
| 4 Stub port and adapter | `abyss-hadal-port-stub`, `abyss-hadal-adapter-stub` |
| 5 Conformance | `port-harness/src/conformance*.rs`, `abyss-hadal-port-stub-conformance` |

Run the end-to-end suite: `cargo test -p abyss-hadal-port-stub-conformance --test conformance -- --nocapture`. It is part of a plain `cargo test --workspace` (about 7 s; no longer ignored, #64). It builds the adapter binary; set `HADAL_ADAPTER_STUB_BIN` to skip that.

Tests that start real processes build them with a nested `cargo build`. Prebuilt binaries skip it: `HADAL_ADAPTER_STUB_BIN` (conformance, sandbox and orphan tests) and `HADAL_BIN` (Tide gate tests; `hadal-adapter-stub` must sit next to it). `HADAL_LOOSE_TIMING=1` turns the port-harness latency smoke check into a printout, for instrumented builds.

Coverage (Linux, `cargo-llvm-cov`): the child processes only count when they are built instrumented, so set the environment first and prebuild the binaries.

```
rustup component add llvm-tools-preview && cargo install cargo-llvm-cov --locked
export CARGO_TARGET_DIR=/tmp/covtarget; eval "$(cargo llvm-cov show-env --export-prefix)"; export CARGO_TARGET_DIR=/tmp/covtarget
cargo llvm-cov clean --workspace
cargo build --workspace --bins
HADAL_LOOSE_TIMING=1 HADAL_REQUIRE_GPU=1 cargo test --workspace --no-fail-fast -- --include-ignored
cargo llvm-cov report --ignore-filename-regex '(/tests?/|tests\.rs|conformance_tests\.rs|/examples/)'
```

Each shared case is also run against deliberately broken in-process adapters (`abyss-hadal-port-stub-conformance/tests/broken.rs`, #61) to prove it can fail for the reason it exists, with an unbroken control. One case cannot fail against a harness-based adapter: the `InvalidRequest` reply to an unknown frame comes from the runtime (covered in `port-harness/tests/transport_socket.rs`). "Stale revision dropped" is no longer a shared case: the host drops stale replies itself, so no adapter could fail it (#89, ADR-017); the supervisor test `stale_reply_is_dropped_as_cancelled` covers it.

Unix orphan protection: `abyss-hadal-port-stub-conformance/tests/orphan.rs` (#60) starts the real stub adapter under a shell host, completes the handshake, kills the host and checks the adapter leaves within 5 s (about 500 ms, one `getppid` poll). On Linux the test is the child subreaper and also checks exit code 3. This is the only guard on macOS, where it runs in CI.

Numbers (debug build, conformance perf case, 1,000 small round trips):

| | p50 | p99 |
| --- | --- | --- |
| Windows, out of process | 91 µs | 169 µs |
| Windows, in process | 48 µs | 130 µs |
| WSL2, out of process | 168 µs | 349 µs |
| WSL2, in process | 132 µs | 303 µs |

Release-build socket pings from slice 1: Windows p50 38.6 µs, p99 160.7 µs (spike 2 measured p99 22.8 µs on a quiet machine; these ran while other builds were compiling).

Fixed at integration:
- Slices 4 and 5 disagreed on test manifests: the adapter reports the hash of its bundled manifest, conformance re-serialised its own. Conformance now copies `stub-debug.toml` and `stub-fake-major.toml` byte for byte. Manifests name the program without an extension; `LoadedManifest::program_path` adds `.exe` on Windows.
- Adapter shutdown waited out the host's whole grace period (2 s) on both transports: the detached reader thread kept a sender, so the outgoing channel never closed. The reader's sender is now dropped when `serve` returns. Shutdown is about 1 ms; the suite went from 75 s to 9 s.
- A stub file whose header claims more pixels than it holds is `EngineError` (malformed), not `ResourceLimit`.
- `StubClient::attach` added for clients started elsewhere (conformance).

Known limits:
- Pool on macOS (#11, 2026-12-20): `shm_open` then `shm_unlink` at once, so no name outlives creation and a host crash leaks nothing. The adapter inherits the fd as fd 4 (`PoolSpec` id `fd:4`); an in-process adapter dups the host's fd. Windows uses sections freed with their last handle (duplicated into the adapter); Linux uses an anonymous memfd opened through `/proc/<pid>/fd`. Spawned adapters now get their inherited fds (grant channel 3, pool 4) through high temporary copies, so one source fd sitting on another's target is never clobbered.
- Over a socket, the adapter's stream closes only when its process exits (named pipes cannot half-close while the reader thread holds them). `adapter_main` exits right after draining.
- In-process adapters cannot be killed: a hung handler keeps its thread.
- macOS: the memory limit is declared only. `RLIMIT_AS` is not enforced there, and setting it to 512 MB failed every adapter spawn with `EINVAL` on the first CI run (arm64 processes reserve more address space than that at start). Since #11 (2026-12-20) a watchdog task samples the adapter's physical footprint (`proc_pid_rusage`, `ri_phys_footprint`, what Activity Monitor calls Memory) every 250 ms and kills it with SIGKILL once it is over the limit; the supervisor then restarts it as for any crash, and the log names the reason. Second look: it is a sampled cap, so an adapter can overshoot by what it allocates in one interval; the footprint counts memory differently from Linux `RLIMIT_AS` (address space) and the Windows job limit (committed memory), so one manifest limit is not the same cap on all three. Before killing, the watchdog checks the pid's parent and start time, so a reused pid is never killed.
- Linux parent-death signal untested; clippy not run on Linux (no clippy component for 1.100.1 in WSL).
- The adapter reads a whole stub file before checking its size limit.

Wired into the shell (see "Stub documents" below).

## GPU viewport (2026-12-18)

How colour works (`crates/gpu-canvas/src/render.rs`):
1. Mips are built on the CPU in linear light, weighted by alpha, then encoded back to sRGB bytes.
2. At upload, tiles are premultiplied in linear light and re-encoded. They sit in an `Rgba8UnormSrgb` atlas, so the GPU decodes before its bilinear filter and filters premultiplied values: a transparent neighbour does not darken an edge.
3. Tiles composite (premultiplied blending) over the surround colour in an `Rgba16Float` canvas-sized target, in linear light. `prepare` renders this pass and submits it itself.
4. `draw` copies that target 1:1 into iced's pass. It encodes to sRGB in the shader when the surface is not sRGB (iced's default), and leaves the encode to the hardware when it is.
5. Each atlas slot holds the tile plus a one-pixel border from its neighbours, so filtering across tile seams matches filtering inside one texture.
6. Sampling is bilinear below 100% zoom and nearest at 100% and above (2026-12-19, owner request), so each image pixel shows as a sharp square when magnified. `CanvasRenderer::sharp` switches it off.

Colour gate (`crates/gpu-canvas/tests/colour.rs`) checks, on both target kinds:
- A 1 px black and white checker at 50% reads 188, not 128. This only checks the CPU mip, because 50% uses mip level 1 exactly.
- A black and white edge sampled halfway between texels reads 188. This checks the GPU filter, so the gate renders with nearest sampling off. With it on, the same sample reads pure black or white.
- Blending: white at alpha 128 over the surround reads 190 (a gamma blend gives about 150), and an opaque to transparent edge sampled halfway reads 190. The first version of the renderer (straight alpha) read 140 there, a dark fringe; premultiplying at upload fixed it.
- Every pixel at 1x (sub-pixel offset), 2.5x and 3x (across tile seams) is within 2 levels of a CPU reference computed in linear light, including the translucent regions. The worst seen is 2 on the RTX: near the top edge at image (255.8, 2.2), beside the x = 256 tile seam, and at the top-left corner. llvmpipe stays within 1. Within tolerance, but the seam case is worth a second look if banding ever shows there.
- The surround is exactly #2C2C2C, and the flat patches are within 1 level.
- Negative control, run by hand: switching the renderer to gamma filtering fails the edge check (reads 128).
- Through the real iced surface: an in-app screenshot of the chart at Fit, decoded and checked with a script, has every flat patch exact, the surround exact #2C2C2C and alpha-128 white at 190.

Benchmark (`hadal --bench`, release, Windows, RTX 5060 Ti, 20 logical CPUs, vsync on, canvas about 1180x908 logical px, 900 frames on the Phase 0a path). Frame interval is measured on iced's `frames()` event. Ten runs:

- p50 16.68 to 16.76 ms and p99 19.0 to 22.1 ms in every run.
- Phase 0a iced slice, same path: p99 19.9 to 20.0, max 30.5 to 32.6. The extra linear pass costs nothing visible at the median.
- Long stalls: max per run was 22, 26, 27, 29, 29, 72, 77, 250, 405, 417 and 1,464 ms (frame 3 in two runs, else mid-path at frames 140, 391, 392 and 531). The ones checked had no tile uploads nearby, and the mip build had finished (about 100 ms). Cause unknown. These runs opened windows while the owner was typing elsewhere, so focus changes may explain some; a run on a quiet machine is needed before calling the 60 fps item passed. (Done: quiet RTX runs met the pass line, which Rihoj approved 2026-12-20; see "Pan and zoom without mip stalls".)
- `view.set` through `Shell::run`, once per frame: p50 0.01 ms, max 0.10 ms.
- Tile uploads: 459 tiles over 64 frames, at most 32 a frame (the budget), at most 56 tiles waiting on a coarser fallback. The CPU cost of building gutters, premultiplying and calling `write_texture` is p50 0.5 to 1.2 ms and max 3.5 to 12.9 ms per uploading frame. These are cold first uploads, measured on the CPU side only, not GPU transfer time and not dirty re-uploads after an edit. Dirty re-uploads now have their own bench (see "Dirty-tile invalidation" below).
- The 100 MP level 0 builds in about 45 ms here; mips build on a background thread in about 100 ms.

Not measured: scale factors other than 1, macOS in a window (headless: "Mac run"), Linux GUI. Vsync-off headroom: `pan_bench` (2026-12-19), RTX numbers in "RTX run 2".

### Dirty-tile invalidation (2026-12-19)

- `Pyramid::dirty_tiles(rect)`: every tile, at every level, whose uploaded pixels change when level-0 pixels in `rect` change. Per level the rect is scaled down (rounding out) and grown by one pixel, because each slot carries a one-pixel gutter from its neighbours: an edit in a tile's first or last column or row also dirties the neighbour, and a corner pixel dirties three neighbours.
- `CanvasRenderer::invalidate(image, pyr, rect)` marks the resident ones dirty. They keep drawing their old pixels until `prepare` re-uploads them into the same slot. Visible dirty tiles go first, ahead of new tiles, inside the same 32-tile budget; the rest show as `FrameInfo::stale` and wait. Off-screen dirty tiles wait until visible.
- The dirty root re-uploads only on frames that may fall back to it. Rebuilding it rebuilds every mip between it and level 0 (about 14 ms on the box below), which a brush at 100% should not pay per dab.
- `Pyramid::write_rgba8` writes level-0 pixels and drops the mip tiles above them, so they rebuild on next use. It takes `&mut self`; the shell holds pyramids in an `Arc`, and nothing in the shell edits pixels yet, so it is not wired there. (Superseded: engine edits use it since issue #43, see "Engine tile path".)
- Tests: tile marking (inside a tile, both sides of a seam, corners, mips, clipping) and cache behaviour in unit tests; `crates/gpu-canvas/tests/dirty.rs` renders on a GPU and checks that an edit in tile 1's first column shows only after `invalidate`, and shows on tile 0's side of the seam through its gutter. Removing the one-pixel growth fails it.

Bench, headless, no window: `cargo run --release -p gpu-canvas --example dirty_bench -- --reps 30`. 100 MP image, 1920x1080 offscreen; per scenario it repeats an edit and prepares frames until nothing visible is stale. It reports slots marked, frames to clean, upload CPU per frame (gutter, premultiply, mip rebuild, `write_texture`), and `prepare` plus a wait for the GPU, which includes the transfer.

Windows, RTX 5060 Ti (Vulkan, driver 610.88), release, 30 edits each, owner run 2026-12-19. p50 upload CPU per frame / p50 prepare + GPU wait (p99 of the latter in brackets):
- 100%, 32 px dab inside a tile (1 tile): 0.15 / 2.82 ms (3.56), one frame.
- 100%, 32 px dab on a tile corner (4 tiles): 0.56 / 3.35 ms (4.45), one frame.
- 100%, 1024x16 stroke (5 tiles): 0.69 / 3.47 ms (4.01), one frame.
- 100%, fill the visible area (45 tiles): 3.26 / 6.70 ms (8.47) per frame, two frames (budget 32), 12.6 ms p50 to clean (p99 14.0).
- Fit (level 3), 32 px dab: 5.34 / 8.10 ms (9.68), one frame.
- Fit, 2000x2000 fill: 57.8 / 60.8 ms (69.4) in one frame.

So at 100% every edit, up to a full-viewport fill, re-uploads inside one 16.7 ms frame with room to spare, and a brush dab costs well under 1 ms of CPU. At Fit, a dab fits a frame but a large fill stalls for about 60 ms: the mip rebuild below.

Smoke numbers (lavapipe, Vulkan software rasteriser, 4 CPUs in a cloud container, 10 edits each). p50 upload CPU per frame / p50 prepare + GPU wait:
- 100%, 32 px dab inside a tile (1 tile): 0.29 / 6.3 ms, one frame.
- 100%, 32 px dab on a tile corner (4 tiles): 0.98 / 7.2 ms, one frame.
- 100%, 1024x16 stroke (5 tiles): 1.24 / 7.4 ms, one frame.
- 100%, fill the visible area (45 tiles): 8.6 / 17.1 ms per frame, two frames (budget 32), 29.8 ms to clean.
- Fit (level 3), 32 px dab: 8.2 / 14.3 ms. Fit, 2000x2000 fill: 101 / 109 ms in one frame.

Second look: at zoomed-out views the cost is the mip rebuild, not the upload. `downsample` took about 2.4 ms per tile on the cloud box (roughly 40% less on the RTX box) and runs on the calling thread inside `prepare`, so a large edit at Fit stalled a frame for 60 ms (RTX box) to 100 ms (cloud). The ~6 ms floor in the frame column is lavapipe rasterising 1920x1080, not uploads.

macOS, Apple M4 Max (Metal, integrated GPU), macOS 26.4.1, release, 30 edits each, run 2026-12-19 by a friend of the owner on the archive PR #3 branch (before the downsample and off-thread rebuild changes below; the output's labels confirm it). p50 upload CPU per frame / p50 prepare + GPU wait (p99 of the latter in brackets):
- 100%, 32 px dab inside a tile (1 tile): 0.16 / 1.48 ms (1.54), one frame.
- 100%, 32 px dab on a tile corner (4 tiles): 0.61 / 1.93 ms (2.05), one frame.
- 100%, 1024x16 stroke (5 tiles): 0.81 / 2.13 ms (3.42), one frame.
- 100%, fill the visible area (45 tiles): 3.96 / 5.29 ms (8.10) per frame, two frames (budget 32), 9.2 ms p50 to clean (p99 12.4).
- Fit (level 3), 32 px dab: 1.49 / 2.79 ms (2.90), one frame.
- Fit, 2000x2000 fill: 17.4 / 18.7 ms (19.7) in one frame. Mip rebuild on the calling thread, as on the RTX box before the changes below; the M4 Max's CPU rebuilds about 3x faster.

Upload CPU at 100% matches the RTX box within 20% (0.16 vs 0.15 ms per dab, 3.96 vs 3.26 ms per 32-tile frame); the frame column is lower because the M4 Max finishes the GPU work sooner.

Phase 0a dirty-tile item: closed. Windows and macOS both re-upload every 100% edit, up to a full-viewport fill, within one 16.7 ms frame. The later changes touch only mip rebuilds and gutter building; their lavapipe before/after runs left the 100% rows unchanged within noise, so the item does not need a rerun on current main. A macOS rerun of `dirty_bench` on current main would still be worth having for the off-thread rebuild path (the Fit rows), which has no hardware numbers on macOS yet.

#### Faster `downsample` (archive issue #4 part 2, 2026-12-19)

- Image edges are worked out once per source tile, not per pixel: interior tiles take a plain 2x2 loop over row slices (no per-pixel bounds or edge checks), and only right and bottom edge tiles count in-image pixels.
- A source tile whose pixels are all opaque skips the alpha weighting.
- `f32::round` is a `roundf` call on baseline x86-64; encoding now rounds through f64 with the same result (round half away from zero), and the encode LUT is a fixed-size array so the lookup has no bounds check.
- Output is byte-identical: the old function is kept as `downsample_reference` (test only), and tests compare every mip tile of noise images (opaque, any alpha, mostly opaque, transparent, odd sizes, after writes) against it. Two deliberate mutations (an off-by-a-hair divide, a wrong edge count) both fail them.

Per tile, single thread, same cloud box: 2.14 to 0.45 ms opaque, 2.11 to 0.73 ms with alpha.

dirty_bench on lavapipe (same box as above, 30 edits each), p50 upload CPU per frame / p50 prepare + GPU wait, before and after:
- Fit, 2000x2000 fill (38 mip tiles rebuilt): 85.5 / 92.0 ms before, 22.4 / 29.0 ms after (p99 25.1 / 31.4). Still one frame, still over 16.7 ms.
- Fit, 32 px dab: 6.9 / 12.0 ms before, 1.7 / 6.3 ms after.
- 100% scenarios: unchanged within noise (they rebuild no mips).

Not under a frame on lavapipe: 38 tiles at 0.45 ms is about 17 ms of rebuild alone, before uploads.

Windows, RTX 5060 Ti (Vulkan, driver 610.88), release, 30 edits each, owner run 2026-12-19 on this branch. p50 upload CPU / p50 prepare + GPU wait (p99 of the latter in brackets), before and after:
- Fit, 2000x2000 fill: 57.8 / 60.8 ms (69.4) before, 14.5 / 17.6 ms (20.1) after. One frame, just over 16.7 ms.
- Fit, 32 px dab: 5.34 / 8.10 ms (9.68) before, 1.31 / 4.21 ms (5.49) after.
- 100% scenarios: unchanged within noise.

So option 1 takes the Fit fill from about four frames to just over one on the RTX box, and does not reach one. The rebuild cost grows with the edit's area, so a bigger fill or a slower CPU goes back over. Remaining options are in archive issue #4: rebuild mips off the UI thread (draw the stale tile meanwhile), or split the rebuild across threads inside `prepare`.

#### Mip rebuild off the calling thread (archive issue #4 option 2, 2026-12-19)

- An invalidated tile that is already resident, whose mips (or gutter neighbours' mips) were dropped by an edit, no longer rebuilds inside `prepare`. `prepare` hands a snapshot of the pyramid to one background worker and the slot keeps drawing its old pixels; a later `prepare` uploads the result. `FrameInfo::rebuilding` counts these tiles (they are included in `stale`), `FrameInfo::rebuild_ms` gives the job's wall time.
- Snapshots are cheap: tiles are `Arc`-shared, and `write_rgba8` copies a tile a snapshot still holds (copy on write), so edits never wait for a rebuild.
- Each tile records the generation of the last write that changed it. A rebuilt tile uploads only if no write since the snapshot touched it or the neighbours its gutter comes from; mips built in the snapshot join the live pyramid under the same rule. Otherwise the tile is marked dirty again and rebuilt.
- One job at a time, split across all cores but one. Tiles invalidated while a job runs wait for the next.
- New tiles (not resident) still build on the calling thread: their slot has nothing old to draw. (Superseded below: they now wait for their mips off the calling thread.)
- Tests: snapshot and copy on write, `unchanged_since` neighbourhood, `adopt` skipping changed mips (unit); on a GPU, a zoomed-out edit draws the old pixels while rebuilding, and a second edit during the rebuild wins, including the frame that receives the first, now stale, result. Removing either generation check fails a test.

dirty_bench on lavapipe (same box), Fit 2000x2000 fill, p50 (p95, max):
- Calling-thread upload CPU per frame: 0.01 ms (0.48, 0.54). Was 22.4 ms after option 1, 85.5 before.
- Frame, prepare + GPU wait: 6.9 ms (13.7, 18.7). Was 29.0 / 92.0 p50.
- Edit to new pixels on screen: 37 ms (48.9), 3 to 7 frames, old pixels drawn meanwhile.
- Background job: 27.7 ms wall time.
- Fit dab: frame 5.1 ms p50, new pixels after 2 frames (10.4 ms). 100% scenarios: unchanged (no mips rebuilt).

Second look: the frame p95 and max on lavapipe come from the rebuild threads competing with the software rasteriser for the same 4 cores; a hardware GPU does not rasterise on the CPU. The host must keep calling `prepare` while `FrameInfo::stale > 0` (the shell now does: see "Pan and zoom without mip stalls"); nothing in the shell edits pixels yet (backlog).

RTX run on main (owner, 2026-12-20; Windows, RTX 5060 Ti, Vulkan, driver 610.88, release, 30 edits each). p50 calling-thread upload CPU / frame prepare + GPU wait p50 (p99, max) / edit to new pixels drawn p50 (p99):
- Fit, 2000x2000 fill: 0.01 / 2.86 (3.39, 4.04) / 14.6 (15.3) ms, 4 to 5 frames, background job 9.19 ms p50 (max 10.2). Was one 60.8 ms frame (p99 69.4) at archive PR #3, 17.6 ms (p99 20.1) after the faster `downsample`.
- Fit, 32 px dab: 0.06 / 2.78 (2.92) / 5.59 (5.77) ms, 2 frames, background job 1.23 ms p50.
- 100% rows (no mips rebuilt): dab 0.08 / 2.73 (4.07), corner dab 0.25 / 3.01 (3.37), stroke 0.25 / 3.02 (3.37), visible-area fill 1.37 / 4.76 (5.62) per frame, 2 frames, 8.9 ms to clean (p99 9.6). At or below the archive PR #3 numbers (gutter building is faster and spread across cores since archive PR #12).

No frame on the RTX box exceeds 4.1 ms in any scenario: edits no longer cost frame time, only latency to new pixels (at most 15.3 ms p99 here, old pixels drawn meanwhile). Archive issue #4 is done.

### Pan and zoom without mip stalls (2026-12-19)

What was left on "100 MP at 60 fps": the windowed bench held vsync at p50 and p99 but had long stalls of unknown cause, and it measures at vsync, so it shows neither headroom nor which side of the frame a stall came from.

New headless bench, the renderer alone on the same 900-frame path (no window, no vsync, each run cold):

```text
cargo run --release -p gpu-canvas --example pan_bench -- --runs 5
cargo run --release -p gpu-canvas --example pan_bench -- --runs 5 --size 3840x2160
```

Options: `--mips renderer|background|prebuilt` (default renderer: only the renderer builds mips, as in the shell; background adds a `build_all_levels` thread from frame 0, the shell's old behaviour; prebuilt is the control with no mip work during frames), `--budget TILES` (uploads per frame), `--frame-ms MS` (budget and pacing period), `--no-pace`. Frames start on a 60 Hz clock unless `--no-pace`, so mip builds and detail lag play out in real time. Per run it prints `prepare` on the calling thread, `prepare` plus a GPU wait (an upper bound: it serialises CPU and GPU), upload CPU, frames over the budget, half and twice it with their uploads and level, the first frame with pixels, and detail lag (frames drawn from coarser fallbacks).

What it found (lavapipe, 4 CPUs): frame 0 took 350 to 660 ms. The first zoomed-out frame wanted the root tile, and `prepare` built its whole mip chain (every mip of the image) on the calling thread, racing the shell's background build. This matches the frame-3 stalls in the RTX `hadal --bench` runs (72 to 1,464 ms). Separately, the renderer's first use (pipelines, atlas) costs 100 to 260 ms on lavapipe; the bench now pays it before frame 0, and in the shell it lands in the first interval.

Changes:
- The plan gives a slot only to tiles whose mips exist (`Pyramid::gutter_ready`). Others go in `FramePlan::unbuilt`, draw from a coarser resident tile or not at all, and build on the renderer's background worker (`Pyramid::build_gutters`: only the missing tiles under them, level by level, split across cores). `FrameInfo::unbuilt` counts them. Nothing builds a mip on the calling thread any more. A fresh image at Fit shows the surround for a few frames, then the image.
- `tile_with_gutter` copies in-image rows whole instead of pixel by pixel (same bytes; a test compares with the per-pixel version), and an upload frame's gutters build across cores. A 32-tile upload frame: about 4.5 to 2.4 ms on the 4-CPU box.
- The canvas asks iced for another frame while the renderer reports owed work (`unbuilt + stale + deferred`), and once after any image or view change. Without it, a still window kept showing only the surround after opening the 100 MP image (checked under Xvfb, screenshot after 6 s with no input); with it the image appears. This also closes the backlog item "Redraw while tiles are stale".
- `hadal --bench` now prints, per interval over 25 ms, the longest `prepare` that started inside it, and labels it renderer (over half a frame), outside (`prepare` was quick: GPU, toolkit, present, compositor or OS), or startup (the first interval). It also counts window focus changes, so a run that was not quiet says so, and prints `prepare` stats and prepares waiting on mips.
- Tests: plan leaves unbuilt tiles without a slot and uploads them once built; `build_gutters` builds only what the keys need, and everything for the root; gutter matches the per-pixel reference; on a GPU, a fresh image's first zoomed-out frame uploads nothing and draws the surround, then settles to the image. Removing the readiness check fails that test (the first `prepare` takes 470 ms on lavapipe). The colour gate builds its mips first (it checks pixels, not timing).

pan_bench, lavapipe (4 CPUs, software rasteriser, smoke only), 1920x1080, mips in the background, 3 cold runs, before / after:
- Frame 0, prepare + GPU wait: 351 to 665 ms / 10 to 28 ms.
- prepare + GPU wait over all frames: max 665 ms / 26 ms; p99 19 to 20 / 15.7 ms; p50 5.2 to 6.5 ms either way (lavapipe rasterising on the CPU).
- Upload CPU per uploading frame: p95 9.2 to 14.6 ms / 5.2 ms.
- First frame with pixels: frame 0 to 5 (up to 37 ms), depending on whether the background mips beat the renderer's first use.
- 3840x2160: p50 25 ms, rasteriser-bound on lavapipe; needs real hardware.

Owner run on the RTX box (Windows, release, quiet machine: nothing else open, no typing):
```text
cargo run --release -p gpu-canvas --example pan_bench -- --runs 5
cargo run --release -p gpu-canvas --example pan_bench -- --runs 5 --size 3840x2160
cargo run --release -p abyss-hadal-shell --bin hadal -- --bench
```
The third, three times. Pass line for the item (Rihoj approved 2026-12-20): on the RTX box, `pan_bench` 1080p has no frame over 16.7 ms after frame 0, and `hadal --bench` on a quiet run has frame interval p99 under 1.5 frames with no slow frame labelled renderer.

#### RTX run 1 (owner, 2026-12-19, archive PR #12 head e1b957d)

Windows, RTX 5060 Ti (Vulkan, driver 610.88), 20 logical CPUs, release. This version of `pan_bench` ran frames back to back (no pacing) with a second mip builder from frame 0.

- `pan_bench` 1080p, 5 runs: prepare + GPU wait p50 0.16, p95 0.65, p99 2.89, max 21.17 ms. One frame over 16.7 ms (run 2, frame 68: 21.2 ms, 20.2 ms of it in `prepare`, 32 uploads at level 2), three over half. Upload CPU per uploading frame p50 0.34, p95 2.52 ms. Misses the proposed pass line by that one frame.
- `pan_bench` 4K, 5 runs: p50 0.31, p95 1.95, p99 3.59, max 18.08 ms. One frame over 16.7 ms (run 2, frame 23: 18.1 ms, 17.0 in `prepare`, 32 uploads at level 1), eleven over half, all 32-upload frames at frames 23 to 27.
- `hadal --bench`, one run, not quiet (focus gained at frame 0): interval p50 16.68, p95 17.17, p99 18.18, max 70.66 ms. The one slow frame (381, 71 ms) had a 0.2 ms `prepare`, so it came from outside the renderer. `prepare` p50 0.21, max 3.85 ms. No prepare waited on mips. Compared with the earlier runs (p99 19.0 to 22.1, frame-3 stalls up to 1,464 ms), the first-frames stall is gone.

Reading it:
- Every slow `pan_bench` frame was a 32-tile upload frame in the first tens of milliseconds after the mips landed, never during the steady pan. The same uploads cost 0.3 to 2.5 ms elsewhere in the run. At that moment two mip builders (the core's `build_all_levels` and the renderer's worker) had just been using every core, with the upload's gutter threads on top. Likely cause: CPU oversubscription, not the upload work itself. Not proven; the `--mips prebuilt` control below tests it.
- The "detail lag" of up to 1,250 ms was a bench bug: it converted frames to time at 60 fps, but the frames ran unpaced at about 0.27 ms each. The real stretch was about 20 ms.

Changes after run 1:
- The core no longer builds mips when an image is created (`Image::from_arc`); the renderer's worker builds the tiles it needs, once. Headless runs build none. Removes the duplicate build (was in `docs/backlog.md`).
- `pan_bench` paces frames at 60 Hz, times detail lag and the first frame with pixels on the frames' own clock, and gains `--mips renderer` (new default, matches the shell) and `--no-pace`.

Lavapipe after these changes (2 runs each, paced): `renderer` first pixels at frame 10 (167 ms, which is lavapipe's mip build time while it also rasterises), longest detail-lag stretch 183 ms; `background` and `prebuilt` first pixels at frame 0. Max frame 17 to 18 ms in all three modes (lavapipe rasterising).

RTX run 2, same quiet-machine rules:
```text
cargo run --release -p gpu-canvas --example pan_bench -- --runs 5
cargo run --release -p gpu-canvas --example pan_bench -- --runs 5 --mips prebuilt
cargo run --release -p gpu-canvas --example pan_bench -- --runs 5 --size 3840x2160
cargo run --release -p abyss-hadal-shell --bin hadal -- --bench
```
If the default run still shows a 32-upload frame over 16.7 ms and `prebuilt` does not, the cause is mip work competing for cores (next step: cap the worker below the core count). If both show it, it is the upload itself (next step: a time-based upload budget).

#### RTX run 2 (owner, 2026-12-19, archive PR #12 head 8670be9)

Same box. `pan_bench` paced at 60 Hz, mips built by the renderer only unless noted.

- 1080p, 5 runs: prepare + GPU wait p50 0.95, p95 4.57, p99 7.43, max 13.55 ms. 0 frames over 16.7 ms, 31 over half. First pixels at frame 2 or 3 (34 to 51 ms). Longest detail-lag stretch 67 ms (4 frames).
- 1080p `--mips prebuilt`, 5 runs: p50 0.94, p95 4.70, p99 7.53, max 13.93 ms. 0 over 16.7 ms, 31 over half. Same shape as the default, so with one mip builder the build no longer shows in frame times.
- 4K, 5 runs: p50 1.89, p95 5.74, p99 8.30, max 15.15 ms. 0 over 16.7 ms, 44 over half, mostly frames 838 to 866 (zooming back out, 16 to 32 uploads). Longest detail-lag stretch 234 ms (14 frames) in that zoom-out.
- `hadal --bench`, one run: interval p50 16.70, p95 19.76, p99 21.34, max 21.89 ms; no interval over 25 ms; `prepare` p50 0.21, max 4.61 ms; first pixels at prepare 5. The one focus change was the window gaining focus at frame 0 as it opened; the bench no longer counts that (it counts later changes), so this run was quiet.

Against the proposed pass line: passes. `pan_bench` 1080p has no frame over 16.7 ms (max 13.55), and `hadal --bench` p99 is 21.34 ms, under 1.5 frames (25 ms), with no slow frame labelled renderer. Rihoj approved the line on 2026-12-20, so the item passes.

Second looks:
- `hadal --bench` p95 and p99 (19.8, 21.3 ms) were higher than run 1 (17.2, 18.2). Five more owner runs on the same build (before the focus fix, so each still printed "not from a quiet run" for the frame-0 focus gain): p50 about 16.7, p95 about 17.25, p99 18.16, 17.90, 18.04, 18.09 and 17.68 ms; `prepare` max 4.70 ms; no slow frame labelled renderer. So the 21.34 ms run was noise, and all six runs pass the line.
- Two hitches outside `prepare` in those five runs: 62 ms (run 1, frame 698) and 417 ms (run 5, frame 280, `prepare` 0.7 ms, 6 uploads). Same size as the unexplained mid-path stalls in the first RTX runs (250 to 417 ms). In the backlog.
- The 32-upload frames are still the slowest renderer frames (up to 5 ms of `prepare` at 4K). Fine at 60 Hz; a 120 Hz panel (8.3 ms) needs the time-based upload budget, built since (issue #10, "Upload time budget" below); not yet measured on this box.

### Stale-tile redraw and post-edit tiles pinned by tests (issues #39, #40, 2026-12-21)

Both issues describe the renderer before "Pan and zoom without mip stalls", which fixed them: the canvas asks for frames while tiles are owed, and a tile whose mips an edit dropped waits for the background worker, drawn from its nearest resident ancestor. Neither case had its own test.

- `crates/gpu-canvas/tests/dirty.rs`: edit under tiles never on screen, pan to them, and check that the next `prepare` builds none of their mips, draws the ancestor with no holes, and later shows the edit.
- `viewport.rs` unit tests: the canvas asks for frames while `pending` is above zero and stops at zero.
- One gap closed: the canvas asks for a second frame after a change of image id or view, but not after an edit that keeps the id. Nothing edits that way yet (every edit makes a new image), but issue #43 will. The check now includes `Pyramid::generation`.

The ancestor can itself show pixels from before the edit until its own rebuild lands.

### Upload time budget (issue #10, 2026-12-20)

Tile uploads were capped by count only: 32 a frame, whatever they cost. The worst upload frame seen was 10.9 ms of CPU inside `prepare`, and a 120 Hz frame is 8.3 ms.

- `gpu_canvas::UploadBudget` (on `CanvasRenderer::uploads`) keeps the 32-tile cap and adds a time target, 4 ms of upload CPU per frame: about a quarter of a 60 Hz frame, half of a 120 Hz one. `prepare` times the part that scales with the tile count (gutters, premultiply, `write_texture`) and sets the next frame's count from it.
  - Over the target: the count drops to what would have fit at that frame's cost per tile, never under 4, so detail keeps arriving.
  - At half the target or less: the count doubles, up to the cap.
  - In between: no change. Cost per tile is not constant (batches under 8 tiles build on one thread), so the count follows measurements instead of one predicted number.
- The count is set before the frame is planned, because the plan hands out slots and quads. So the first slow frame still runs long; the frames after it do not. Cutting a frame short would mean planning again, or drawing slots with nothing in them.
- Fewer uploads a frame means coarser tiles on screen for longer (detail lag), not holes: the fallback path is the one the count cap already used.
- `FrameInfo::upload_budget` reports the count each frame. `pan_bench` prints how many upload frames ran under the cap and takes `--upload-ms MS` (a large value turns the time limit off); `--budget` now sets the cap. `hadal --bench` prints the lowest count.
- Tests: the steps above as unit tests; on a GPU, with a zero target (so it does not depend on machine speed), the second frame uploads 4 tiles, the rest wait on coarser tiles and everything still loads; with no time limit the count stays at 32.

Cloud box (4 CPUs, lavapipe, 3 paced `pan_bench` runs each, 1080p; smoke numbers only, lavapipe rasterises on the same cores):

| | time limit off (`--upload-ms 1000000`) | 4 ms target |
|---|---|---|
| Upload CPU per uploading frame, p50 / p95 / p99 / max | 1.53 / 4.80 / 6.25 / 7.35 ms | 1.59 / 3.74 / 5.65 / 6.13 ms |
| `prepare` p99 / max | 4.27 / 10.49 ms | 3.39 / 6.26 ms |
| Upload frames under the cap | 0 | 51 of 236, lowest 16 tiles |
| Longest detail-lag stretch | 11 frames, 183 ms | 12 frames, 200 ms |

Second looks:
- Not measured on real hardware. On the RTX box upload frames were at most about 5 ms at 4K, so the limit should rarely act there at 60 Hz; an owner `pan_bench` run (default, then `--frame-ms 8.33`) would show what it does at 120 Hz.
- The 4 ms target is a fixed number, not taken from the display's refresh rate. The renderer does not know the rate; a host can set `uploads.target_ms`.
- The maximum is not bounded: the slowest frame in the table (6.13 ms) is a first slow frame. Bounding it needs gutters built ahead on a worker (`docs/backlog.md`).

### Cheaper tile uploads (issue #49, 2026-12-22)

- Edge tiles: `write_tile_with_gutter` builds each row from the tile and its two side neighbours. Past the image edge it repeats the last pixel or the last row instead of looking up every pixel. Same bytes as before, checked against the per-pixel version, also for images that end on a tile seam or are one pixel wide.
- Aligned staging: a frame's tiles go through one buffer at 1280 bytes a row (a slot is 1032; copies need a multiple of 256), then one `copy_buffer_to_texture` per slot in the same command buffer as the draw. The gutter threads write into that memory themselves, so the repacking `write_texture` did on the calling thread is gone.
- Each gutter thread builds its tiles in one ordinary buffer and copies the result over, because staging memory can be uncached and slow to read. That replaces a new 267 KB buffer per tile. Background rebuilds still allocate one per tile.
- A background rebuild that outgrows the staging buffer (32 slots, 10.6 MB) gets a larger one for that frame only.
- wgpu's `StagingBelt` was tried first and was as fast here, but it panics on the first upload after the GPU device is lost, where `write_texture` did nothing. `Queue::write_buffer_with` returns `None` instead. A test covers it.

Cloud box (4 CPUs, lavapipe; smoke numbers only). One 100 MP tile, gutter plus premultiply, p50 of 2,000 on one thread, two rounds:

| | before | after |
|---|---|---|
| Interior | 0.048 to 0.060 ms | 0.039 ms |
| Right edge | 0.320 to 0.329 ms | 0.035 to 0.056 ms |
| Bottom edge | 0.308 to 0.313 ms | 0.034 to 0.050 ms |
| Corner | 0.317 to 0.346 ms | 0.041 to 0.050 ms |

`pan_bench --mips prebuilt --upload-ms 1000000` at 1080p, two runs each, old and new alternated:

| | before | after |
|---|---|---|
| Upload CPU per uploading frame, p50 | 2.02, 2.38 ms | 1.13, 1.05 ms |
| p95 | 6.52, 6.37 ms | 2.43, 2.10 ms |
| Max | 16.19, 8.62 ms | 4.45, 3.33 ms |
| `prepare` p99 | 6.06, 5.52 ms | 2.33, 2.20 ms |

Second looks:
- Not measured on a real GPU. The pixels now take one more copy on the GPU (staging to buffer to atlas) than `write_texture` needed; that should be small next to the frame, but lavapipe cannot show it. An owner `pan_bench` run at 4K would.
- Gutter threads are still started per upload frame.

### One CPU pool, visible mips first (ADR-036, issue #50, 2026-12-22)

- `cpu-pool` replaces the threads that tile uploads, pyramid builds and background rebuilds each started for themselves. Strict priorities per unit; the drawing thread helps with its own batch, so it never waits for a free worker.
- Background mip jobs come in three kinds, one at a time per image: visible tiles and edited slots, then the root, then the ring of tiles around the view. A job is replaced when a tile it lacks comes into view or one it works on leaves. The new job starts from what the old one built. A job that rebuilds edited slots always finishes, or an edit on every frame would cancel it on every frame.
- The renderer takes finished mips from a running job on every frame, so tiles appear as they are built. That is also why a job for a hidden image can simply be cancelled: at most the last few frames of its mips are lost.
- Image opens read tiles from the adapter a wave at a time on the load's thread and convert each wave on the pool.
- One tokio runtime for all ports, two file loads at once.

Cloud box (4 CPUs, lavapipe; smoke numbers only), 100 MP, 1080p canvas at 60 Hz, a fresh image each time, nine runs, two rounds with old and new alternated, median time until every visible tile is at full detail:

| | before | after |
|---|---|---|
| Open zoomed in at 50% | 283, 250 ms | 70, 78 ms |
| Jump to other tiles after 2 frames, 25% | 247, 265 ms | 146, 155 ms |
| Stop after a pan at 50% | 11, 12 ms | 12, 11 ms |

- Opening a 100 MP PNG (adapter in process, seven opens, two rounds): 809 to 875 ms before, 615 to 714 ms after.
- `pan_bench` at 1080p did not change beyond noise: its first view shows the whole image, so every mip is needed either way. First pixels after 200 to 234 ms before, 217 ms in the slowest run after.

Second look: not measured on a real GPU, on a machine with many cores, or with the 4K zoom-out from the RTX runs. Tide's input hashing still starts its own threads.

### Several canvases in one frame (issue #45, 2026-12-22)

iced keeps one pipeline per primitive type and runs every `prepare`, then every `draw`. Two canvases with different images, tried on the old renderer: both showed the second image, and both uploaded their tiles again on every frame. The uniforms and instances were never at risk, because `prepare` submits its own pass; what the second canvas overwrote was the offscreen texture, the origin and the tile cache.

- Per canvas (`CanvasId`): the offscreen texture and the origin, which `draw` reads. The shell's id comes from the widget's own state, so nothing hands out ids by hand.
- Shared: pipelines, staging, the tile atlas (256 MB, so not one per canvas) and the upload budget. Tiles are keyed by image id and tile. Two canvases on one image upload it once.
- Upload budget: canvases still waiting for tiles split it evenly.
- Background rebuilds: one job in flight per image, on the same single worker. A result waits for its own image; before, one that landed while another image was prepared was dropped.
- A canvas not prepared for two frames is dropped. Its image's tiles stay until other images need the slots, so switching document tabs back does not upload again. A new frame starts when a canvas is prepared a second time, so hosts have no end-of-frame call to make.
- When the canvases on screen want more tiles than the atlas has slots (961), the later one stays coarser in places. They do not evict each other every frame.

Tests: `crates/gpu-canvas/tests/canvases.rs` on a GPU, and the cache's unit tests. Also run once by hand: the shell patched to show two canvases on one document at two zooms, under Xvfb.

`pan_bench --mips prebuilt` with one canvas, cloud box (4 CPUs, lavapipe; smoke numbers), three rounds of 4,500 frames, old and new alternated: `prepare` p50 0.16 to 0.17 ms before, 0.16 to 0.18 ms after; p99 1.98 to 2.13 and 1.99 to 2.08 ms. No measurable change.

Second looks:
- Not measured with two canvases on a real GPU, or on Windows and macOS outside CI.
- iced shares one renderer between windows that redraw on their own clocks. A second window that sits still while the first animates would lose its texture and may lose tiles, and make them again on its next redraw. Hadal has one window today.

### Mac run (issue #173, 2026-12-22)

A friend of the owner ran the benches and the sandbox tests on their own Mac: M4 Max (14 cores, 36 GB, Metal), macOS 26.4.1, release benches, commit `c86d04e`. The Mac was on battery the whole time, and whether Low Power Mode was on was not recorded, so read these as a floor, not the best this machine does.

`pan_bench`, 5 cold runs of 900 paced frames each, prepare + GPU wait:

| | p50 | p95 | p99 | max | frames over budget |
|---|---|---|---|---|---|
| 1080p, 60 Hz | 1.86 ms | 3.31 ms | 5.41 ms | 7.95 ms | 0 of 4,500 |
| 4K, 60 Hz | 2.00 ms | 5.33 ms | 7.04 ms | 10.34 ms | 0 of 4,500 |
| 4K, 120 Hz (`--frame-ms 8.33`) | 1.86 ms | 4.47 ms | 6.06 ms | 10.59 ms | 6 of 4,500 |

- The approved pass line is for the RTX box, but the Mac's 1080p run meets its `pan_bench` half: no frame over 16.7 ms. The windowed `hadal --bench` half was not run on the Mac.
- 4K at 120 Hz is not clean: 6 frames ran over 8.33 ms, in 4 of the 5 runs. The bench lists only each run's first 20 slow frames, which shows 3 of the 6. All 3 are frame 102, the first frame of a 32-tile upload burst at level 0 (8.7 to 10.1 ms, 4.9 to 5.8 ms of it in `prepare`). Waiting for the GPU after each frame makes these upper bounds.
- 4K at 60 Hz: 10 frames over half the budget, 8 to 32 uploads each.
- Upload CPU per uploading frame, p50 / p95 / max: 1.25 / 3.31 / 4.79 ms at 1080p, 2.34 / 4.42 / 5.84 ms at 4K, 1.71 / 3.47 / 8.12 ms at 4K and 120 Hz. The upload time limit lowered the tile count on 15, 31 and 20 uploading frames.
- First pixels at frame 1 or 2 (17 to 20 ms). Longest detail lag 66 ms at 1080p, 234 ms at 4K, 117 ms at 4K and 120 Hz.

`dirty_bench`, 30 edits each, p50 against the 2026-12-19 run on an M4 Max ("Dirty-tile invalidation" above):

| | upload CPU per frame, before / now | prepare + GPU wait, before / now | edit to clean, now |
|---|---|---|---|
| 100%, dab in one tile | 0.16 / 0.11 ms | 1.48 / 1.43 ms | 1.43 ms |
| 100%, dab on a tile corner | 0.61 / 0.29 ms | 1.93 / 1.62 ms | 1.63 ms |
| 100%, 1024x16 stroke | 0.81 / 0.41 ms | 2.13 / 1.74 ms | 1.74 ms |
| 100%, fill the visible area | 3.96 / 0.99 ms | 5.29 / 2.35 ms | 4.70 ms (was 9.2) |
| Fit, 32 px dab | 1.49 / 0.13 ms | 2.79 / 1.45 ms | 2.91 ms |
| Fit, 2000x2000 fill | 17.4 / 0.08 ms | 18.7 / 1.59 ms | 4.42 ms |

The Fit rows are the first Mac numbers for the off-thread mip rebuild: the slowest frame after a 2000x2000 fill is 2.98 ms, where the rebuild on the calling thread took 18.7 ms. The rebuild itself takes 1.91 ms p50 on the worker.

Sandbox, with `HADAL_SANDBOX=require`: all three tests in `abyss-hadal-port-stub-conformance/tests/sandbox.rs` pass, and every stub adapter in them logged `sandbox_init` applied. Under the same setting both conformance suites pass on both transports: stub 30 passed, 2 skipped, 2 measured; image 36 passed, 2 skipped, 2 measured. The run's `HOME` was a temporary folder, so an adapter started from a real home folder was not covered.

### Windows sandbox run (issue #173, 2026-12-22)

On the owner's Windows machine (Core Ultra 7 265F, Windows 11 build 26300.10251), as a normal user, debug build, fresh clone at `e0b9372`. The three commands, in this order:

```powershell
cargo test --locked -p port-harness --lib sandbox -- --nocapture
$env:HADAL_SANDBOX='require'
cargo test --locked --no-fail-fast -p abyss-hadal-port-stub-conformance --test sandbox --test conformance -- --nocapture
cargo test --locked -p abyss-hadal-port-image-conformance --test conformance -- --nocapture
```

- `port-harness` sandbox unit tests: 5 of 5 pass, among them 12 callers creating one AppContainer profile at once, 5 rounds.
- `tests/sandbox.rs`: all three tests pass. All 19 confined stub adapters logged `applied [AppContainer hadal.hadal.adapter.stub ...]`, 18 of them started six at a time. The probe could not read a user file, write beside it, connect over TCP or start a process.
- Conformance with the sandbox required, both transports: stub 30 passed, 2 skipped, 2 measured; image 36 passed, 2 skipped, 2 measured.
- 1,000 small round trips, p50 / p99: stub 144 / 307 µs out of process and 49 / 108 µs in process; image 133 / 318 µs and 52 / 117 µs.

Second looks:
- Inside the container, Windows points `TEMP` at the container's own folder (`%LOCALAPPDATA%\Packages\hadal.hadal.adapter.stub\AC\Temp`), not at the private temp dir the host made. The probe's temp write landed there and its file was still there after the run. So on Windows the temp folder is shared by every adapter with the same id, the host's sweep does not clean it, and the log line says `scratch: false`. The access the outer copy grants on the host's temp dir was not exercised.
- Six adapters started at once became ready one after another, about 0.4 s apart, so the last took about 3 s. The cause was not looked at.
- The stub's AppContainer profile already existed on this machine (created 2026-12-21). The image adapter's was created by this run.
- The gate test was not part of this run.

### Frame watchdog and present timing (issue #54, ADR-030, 2026-12-22)

- Every GUI frame is split into update, view, wait, draw, acquire, render and present (`abyss-hadal-core/src/frames.rs`). Acquire and present are wgpu's own spans around `get_current_texture` and `present`.
- `hadal --bench` prints stats per phase, and each frame over 25 ms by phase, after its older numbers. Those run from present to present, so they differ a little from the `frames()` intervals above them.
- In normal use, a frame of 100 ms or more is one `long frame` line in the log. `app.save_frame_times` saves the last 1,024 frames.

Cloud box (4 CPUs, lavapipe under Xvfb, release; smoke numbers, the software rasteriser runs inside render and present):
- 902 frames: total p50 19.0, p99 26.7, max 198 ms. Update, view, draw and acquire together stay under 1 ms at p99.
- The two frames over 100 ms were frame 1 (first use) and the first frame with uploads: 26 tiles, 198 ms, `prepare` 7.9 ms, nearly all of it in render. The RTX box's frame 3 has the same shape (26 uploads, 180 ms, `prepare` 6.4 ms).
- Lead for that frame: in two `HADAL_TRACE` runs, a single `Queue::submit` spent 161 and 197 ms in wgpu's `drop command buffer trackers`, right after the first uploads. That is wgpu freeing resources of finished work, not drawing or uploading. Which resource, and whether the RTX frame is the same, is not known. The span lands in `prepare` or in iced's own submit, whichever submits first once the work is done.
- 12 s idle after opening the 100 MP image: no line for the idle time.

To capture a timeline on Windows:
```text
cargo build --release -p abyss-hadal-shell --bin hadal
$env:HADAL_TRACE = "trace.json"; .\target\release\hadal.exe --bench
```
Open `trace.json` in https://ui.perfetto.dev. The trace itself costs some time per frame, so take frame statistics from a run without it.

#### RTX hitch traced (2026-12-22)

Windows, RTX 5060 Ti (driver 610.88), release, no focus changes in the first four runs.

First, `6808db8` as merged, three clean runs and one with `HADAL_TRACE`:
- Interval p50 16.7, p99 21.3 to 21.9 ms. Two runs had one hitch each: 323 ms (frame 670) and 374 ms (frame 868), all but about 1 ms of it in wait. No uploads, `prepare` 0.3 ms.
- The software-GPU lead above does not apply here: `drop command buffer trackers` took at most 0.44 ms, and the 26-upload frame stayed under 25 ms.

Then ten traced runs of a local build with spans added to iced's and winit's event loop (not in the repo). Three hitched: 266, 395 and 379 ms. In each:
- The redraw had already been requested. `MsgWaitForMultipleObjectsEx` returned at once, so the thread was not waiting for a message.
- One `PeekMessageW` call then took 215 to 322 ms; an ordinary frame spends about 0.01 ms there. In the run listed in full, it held 10 rounds of `WM_SETTINGCHANGE` and `WM_THEMECHANGED` with frame repaints, after 12 queued `WM_DWMCOLORIZATIONCOLORCHANGED`. `WM_PAINT` came after that, and the frame itself took about 1 ms.
- A second thread that wakes every 2 ms was never late, so neither the process nor the machine was frozen.

Why it happens on this box:
- The desktop slideshow changes the wallpaper every 60 s, and Windows takes the accent colour from the picture.
- Every hitch fell on a full minute. Over all 14 runs, the 5 that crossed one hitched and the 9 that did not had none.
- A separate listener saw the `ImmersiveColorSet` broadcast just after a full minute, and the wallpaper and accent values in the registry changed over the same minute.

Confirming test, same day: the accent colour set by hand, the slideshow left running, and three more traced runs timed to cross a full minute. None hitched.

| | Automatic accent (the 379 ms run) | Manual accent (three runs) |
|---|---|---|
| Slowest frame after the first 10 | 379 ms | 22.4 ms |
| Longest `PeekMessageW` call | 322 ms | 0.24 ms |
| Theme messages received | 36 | 0 |

The wallpaper was seen to change during two of the three; the first run had no such check. So the trigger is Windows changing the accent colour, not the new wallpaper. Automatic accent was not switched back on to see the hitch return.

Still open (#145, not planned soon):
- About 60% of the long call is inside the window's message handlers. Where the rest goes, and why one change sends so many rounds, is not known.
- The 2026-12-19 stalls are the same size, but have no clock times to match. The 180 ms frame 3 of 2026-12-20 did not recur and is not explained by this.

For later runs: turn the automatic accent colour off, and keep the screen unlocked. Behind the lock screen a run drew about 4 frames a second, all of it in acquire.

## Stub documents through the engine (2026-12-18)

- `abyss-hadal-stub/src/engine.rs` (moved from `abyss-hadal-core/src/engine.rs` by the app seam, 2026-12-20): desired-state sync. The documents stay the truth (document list, `StubState`); after every command the shell syncs the engine to it: opens new `.hstb` documents, applies the state difference as `StubDelta`s, re-renders and replaces the document's image; closes documents that went away. Undo, redo and `recipe.apply` therefore reach the engine with no engine-specific code in history.
- A file the engine refuses does not stay open; the command fails with the engine's error.
- `file.export` (v1, App kind, File menu, `Mod+E`, `path`) syncs, then asks the engine to write the file. It fails clearly for a document with no engine (test images, PNGs).
- The engine starts on the first stub file, out of process, through the port harness. `hadal` writes the adapter's manifest next to the adapter on start.
- `examples/stub/photo.hstb` (192x128) replaces `photo.raw`; `edit.hcl` now exports.

## Engine tile path (ADR-029, issue #43, 2026-12-22)

What changed, from the adapter to the screen:
- Tiles are 256 px, two renders in flight per adapter worker, and the adapter builds its lookup tables once per state change instead of once per tile.
- The pool holds only tiles in flight (16 slots, 4 MiB). `StubClient::render` hands the pixels back in host memory.
- `Reply::Applied` carries an edit's dirty rects; only the tiles under them render again.
- The engine keeps a pyramid per document and swaps the new tiles in (`Pyramid::replace_tiles`). The shell gets a snapshot under the same image id, and takes over the mips the canvas had built for untouched tiles.
- The canvas marks changed tiles from the generations in the pyramid (`CanvasRenderer::invalidate_changed`).
- The stub reads a file into one buffer and exports in 1 MB blocks, and `MALLOC_ARENA_MAX=2` keeps glibc's arenas from using up `RLIMIT_AS`.

Release build, adapter out of process with its shipped manifest, headless shell, cloud box with 4 cores. Edit is `stub.invert`, p50 / max of 15:

| Image | Open before | Open after | Edit before | Edit after | Export before | Export after |
| --- | --- | --- | --- | --- | --- | --- |
| 1920x1080 | 102 ms | 21 ms | 88 / 96 ms | 4.9 / 7.7 ms | 21 ms | 13 ms |
| 4000x2000 | 402 ms | 54 ms | 324 / 351 ms | 15.8 / 23.0 ms | adapter out of memory | 49 ms |
| 7000x4700 | 6000x5000: adapter out of memory | 186 ms | none | 60.5 / 117 ms | none | 130 ms |

Tests: `abyss-hadal-stub/tests/stub_app.rs` (only dirty tiles render, same image id, renders overlap, a failed render is made good by the next command), `abyss-hadal-port-stub-conformance/tests/large.rs` (33 MP through the real adapter process), `gpu-canvas/tests/dirty.rs` (edits under one id on a GPU).

Second looks:
- The table stops at the shell. Mips and uploads after an edit are the canvas's, unchanged, and not measured here. Nothing was measured on Windows or macOS, or on a real GPU.
- A 33 MP edit is over the 50 ms preview budget.

## App seam (ADR-003, archive issue #123, 2026-12-20)

- `App` trait in `abyss-hadal-core` (`src/app.rs`): `id`, `commands` (through `AppCommands`, which refuses any id outside `<app>.`), `file_types`, `new_doc` returning `Box<dyn DocState>`, `engines` (one `PortEngine` per port). Apps are passed to `Shell::new(config, apps)`; the `hadal` binary links them in `main.rs` (`apps()`).
- `DocState` is blanket-implemented for any `Clone + PartialEq + Debug + Send + 'static` type, so an app's state is a plain struct (the tests use a bare `u32` and `String`). Apps read it back with `Document::state_as::<S>()` and edit it with `Context::edit_active::<S>(..)`, which builds the undo.
- One dispatch path: every command runs through `Registry::execute` with `&mut Context`. Undo, redo, `history.export_recipe`, `recipe.apply` and `file.export` are ordinary handlers. History lives in the context; a handler (and the edit path) takes the active document's history out while it borrows the context, then puts it back. `SHELL_BUILTINS` and the string match are gone. A handler sets its status line with `Context::say`.
- Engines: one per port name, kept in the context. The shell syncs every engine after every command. `file.export` asks the engines of the document's app. (Since ADR-012 each engine runs on its own worker thread and syncs only when its documents changed.)
- Visibility: `Shell` and `Document` fields are private, with read accessors. UI state (`layout`, `palette_open`, `quit_requested`, `viewport`) is a `pub(crate)` struct only shell commands reach; `Shell::set_viewport` is the one setter for host state.
- The stub is app 0 in `crates/abyss-hadal-stub`, keeping `stub.invert`, `stub.set_tint`, `stub.clear_tint` at v1. `abyss-hadal-core` no longer depends on `abyss-hadal-port-stub`, `port-harness`, `tokio` (directly) or `design-tokens`.
- Proof: `crates/abyss-hadal-core/tests/app_seam.rs` links two dummy apps through the public API only (one with an in-process engine: sync, refuse, export; one without), and the gate test passes unchanged.
- Second looks:
  - Behaviour change: `file.open` now refuses a file no app declares ("no app opens .raw files"). Before, any file opened as a pixel-less stub document. PNG files and test images open as shell documents (app `shell`) with no app state, so `stub.*` commands now fail on them instead of silently doing nothing.
  - Deviation from ADR-003 wording: the stub port's desired-state sync lives in the stub app crate, not the port crate. Putting it in `abyss-hadal-port-stub` would make the port crate depend on the core, and Cargo feature unification would then link the core into the adapter binary in a workspace build. Settled by ADR-005: the engine stays in the app crate while one app uses the port, and moves to `abyss-hadal-port-<name>-host` when a second app does.
  - The shell's command groups are `app`, `doc`, `file`, `history`, `layout`, `palette`, `recipe`, `view` (`SHELL_GROUPS`). ADR-003 lists six; `app.quit` and `palette.*` already existed, so `app` and `palette` are reserved too, plus `shell` for shell-owned documents.
  - App bugs (prefix, duplicate id, two apps claiming one file type) panic at `Shell::new`, like the registry's duplicate checks. Every suite start hits them, so CI catches them.
  - `history.undo` and `history.redo` with nothing to undo now fail as `CommandError::Failed("nothing to undo")` rather than `CommandError::Nothing`: handlers return `String` errors. Same text.
  - The GUI's Properties panel and the export file dialog still know the stub by name (they downcast to `StubState`; the dialog filters `.hstb`). The app trait has no UI part yet; a toolkit-neutral panel description is future work.
  - `hadal run` prints each document's app and, for non-stub apps, the state's debug form: `doc 1 photo.hstb (stub): invert=true tint=#FF8800 ...`.
  - `Shell::engine_pid` now takes a port name.
  - Merged with archive PR #125 (needs-document precondition) and archive PR #126 (palette pickers): the precondition check runs in the one dispatch path before any handler, `AppCommands` panics on an app edit not marked `needs_document`, and layout pickers read `Shell::choices` (UI state) instead of the old `Workspace::choices`.

## Engine calls off the GUI thread (ADR-012, archive issue #74, 2026-12-20)

- Each `PortEngine` runs on its own worker thread (`abyss-hadal-core/src/jobs.rs`), started in `Shell::new`, joined on drop. Requests carry a snapshot of the documents; pixels and refusals come back as a `Done` the shell applies.
- `Shell::submit(inv)` runs the command and returns `(result, jobs)` at once; the GUI runs each `Job` on its own thread and passes the `Done` to `Shell::finish`, which may start more jobs. `Shell::run`, `run_text`, `run_file`, recipes, IPC and `--bench` wait on each job, so scripts stay sequential. Replaces `run_deferred`, `finish_load` and `defer_loads`.
- One request per engine at a time; edits made meanwhile coalesce into one sync of the latest state. A sync goes out only when the documents changed for that engine, so view, palette and layout commands send nothing.
- `file.export` queues an export carrying its own snapshot: the file holds the edits made before it, none after. Its status line goes from "Exporting PATH" to "Exported PATH (N bytes)".
- Status bar: the oldest running job ("Waiting for stub engine", "Exporting ...", "Loading NAME") plus "(+N more)" stays up until it finishes.
- Engine requests over 50 ms log a warning (`engine request over budget`, with port, request and ms); faster ones log at debug.
- Tests: `crates/abyss-hadal-core/tests/engine_jobs.rs` (gated engine: submit returns while the engine is held, coalescing, export ordering, headless waits, a failing engine reports once without looping, a panicking engine reports "engine stopped", drop joins the worker).
- Second looks:
  - Behaviour change in the GUI: an engine error (a file the engine refuses, a failed sync) shows in the status bar after the command returned, not as the command's error. A refused stub file appears as a tab for a moment, then closes. Headless runs are unchanged.
  - Pixels lag the document state by one request: Fit scale and view commands see the previous image until the engine answers.
  - A failed engine request is retried by the next command of any kind, as before (every command synced). Finishing a job never retries.
  - `hadal run` log lines for `file.open` on a PNG and `doc.new_test` now say "Opened NAME" (the load's line) instead of the command title.
  - Each request clones every document's app state; fine for parameter structs, not for a layer tree.
  - The GUI uses one short-lived thread per job to wait on the worker. Cheap at this rate; a subscription on one channel is the alternative.
  - History still records an edit before the engine accepts it. Since ADR-016 (issue #42, 2026-12-20) a refused edit does not linger in scripts: headless runs (`hadal run`, command files, IPC, Tide) undo what the command did to the document's history, send the engine the state it last accepted and end the error with `; rolled back`. `recipe.apply` is all or nothing (a failing edit undoes the ones before it; a refused result rolls the whole recipe back). The GUI keeps the edit and marks the document: `(out of sync)` on its tab and a note in the status bar until the engine accepts a sync; any command retries, Undo takes the edit back. The mark is a stand-in, not on the component board (Claude Design should confirm). Tests: `command-registry` (`rollback_takes_back_everything_since_the_mark`), `abyss-hadal-core/tests/engine_jobs.rs` (headless rollback, recipe, GUI flag through `Shell::out_of_sync`); the GUI's own drawing of the mark has no test.
  - Engine health (issue #52, 2026-12-20). Each `PortEngine` reports `health()` (not started, up or down; adapter pid; restarts over the session; why it last went down or could not start; adapter and engine versions), read after every request. `Shell::engines()` returns it per port with busy and out-of-sync flags, the `app.engine_status` command prints one line per engine (GUI, command files and IPC), and the status bar shows `<port> engine down` or the restart count (stand-in cells, not on the component board). Recovery: when the stub adapter's supervisor has ended (restarts exhausted), the stub engine drops it at the start of its next sync and starts a new one with a fresh restart budget, then reopens every document from its source and current state. Any command triggers that, since every command retries a failed sync; headless `app.engine_status` answers with the state after the retry. A document the engine held before is no longer closed when the engine cannot reopen it; only a first open is refused. Limits: health is as of the engine's last request, so an adapter that dies while idle shows on the next one; the last-loss reason covers permanent losses and failed starts, not a restart that succeeded; there is no separate `engine.restart` command. Test: `abyss-hadal-stub/tests/stub_app.rs`, `a_dead_engine_reports_down_and_recovers_on_the_next_command` (in-process adapter; not yet run against a killed out-of-process adapter).
  - Not checked by hand in a window yet: the Windows GUI hands-on (open a stub file, edit quickly, export) is Rihoj's.

## Adapter sandbox and port link hardening (ADR-014, archive issues #71, #72, #84, 2026-12-20)

- Sandbox (`port-harness/src/sandbox*.rs`): Linux Landlock and seccomp, macOS `sandbox_init`, Windows AppContainer relaunch. Applied after the handshake and pool open, single-threaded, before the first request. The adapter logs `sandbox: applied [...]` and names any layer the OS lacks. `HADAL_SANDBOX=require` fails instead; `off` disables it.
- File grants (`grant.rs`): the host opens user files and sends handles with the request (`SCM_RIGHTS` on fd 3 on Unix, `DuplicateHandle` on Windows). `WIRE_VERSION` 2. The stub opens, restores and exports through grants; exports go to an `atomic-file` temp file the host commits after `Exported`.
- Pool (`pool.rs`): the host keeps the lease table; `HostPool::read` copies the slot out and checks it against the host's table, never the shared one.
- Port link (archive issue #72): socket names carry 64 random bits; the host accepts only the pid it spawned (on Windows also that pid's child, the confined copy) and checks `Hello.pid` against the socket peer. Adapter temp dirs are created 0700 with random names and swept when their host pid is dead.
- Atomic writes (archive issue #84): Tide state and checksums, `layout.save`, `history.export_recipe` and stub exports all go through `atomic-file`.
- Tests: `abyss-hadal-port-stub-conformance/tests/sandbox.rs` runs the real stub adapter under `require` and probes read of a user file, write beside it, write in its temp dir, TCP and exec (only the temp write may work); the same probe in process shows each step is real. Fails as expected with `HADAL_SANDBOX=off`. Passes on Linux 6.18 (Landlock ABI 7).
- Second looks:
  - macOS and Windows layers compile and pass clippy but had not run when this was written. Both have since passed in CI and on real machines ("Mac run" and "Windows sandbox run", 2026-12-22). The original ask was: run the conformance suite (`cargo test -p abyss-hadal-port-stub-conformance`), the sandbox test and the gate test on both before merge.
  - Default is best effort: on a kernel without Landlock the adapter runs with seccomp only and says so in its log.
  - Windows leaves persistent ACEs on the adapter binary, its folder and declared folders, and an AppContainer profile per adapter id.
  - Stub schema hash and wire version changed; old adapters are refused at handshake.

## Crash records and build identity (issue #51, 2026-12-20)

No new decision: ADR-004 already set aside `crashes/` under the state folder and listed crash reports as a follow-up.

- **Build identity**: `hadal --version`, `tide --version` and `hadal-adapter-stub --version` (also `-V`) print one line, for example `hadal 0.1.0 (commit 794d155..., linux x86_64)`. The commit is compiled in from `HADAL_COMMIT`, which the CI build job sets; a local build says `commit dev`. The same version and commit are in each log's start line and at the top of every crash report.
- **Crash reports**: every panic in `hadal` or `tide` still goes to the log with a backtrace, and now also to its own file, `<state>/crashes/<app>.<UTC time>.<pid>.txt` (build line, time, pid, thread, arguments, message, backtrace). The path is printed on stderr. The newest 20 are kept. The next time the GUI starts it says once, in the status bar and the log, how many new reports there are and where. A panic that is caught (a job, a mip rebuild) is reported the same way.
- **Adapter**: it is sandboxed and writes no files. Its panic hook prints the build line and a backtrace on stderr, which the host already copies into its log tagged with the adapter and pid.
- **GUI jobs**: a load or engine job that panics now reports what the panic said in the status bar (`...: failed (panicked: ...)`) instead of `thread panicked`.
- **Mip rebuild worker** (`gpu-canvas`): a job that panics is caught on the worker. The renderer counts it (`FrameInfo::rebuild_failures`), keeps the old pixels, marks the tiles stale again and retries after `REBUILD_RETRY` (1 s), so a job that always fails costs one attempt and one crash report a second, not one a frame. If the worker thread is gone, the next job starts a new one. Before, the next frame panicked on the render thread with `rebuild thread`. GPU test: `a_failed_rebuild_is_counted_and_retried`.
- **CI debug symbols**: the build job compiles with line tables and keeps them out of the binaries. They go to a second artifact per OS, `hadal-0.1-symbols-<OS>-<sha>`: `.debug` files on Linux (split with `objcopy`, linked by `.gnu_debuglink`), `.pdb` on Windows, `.dSYM` on macOS. The job also checks that each binary's `--version` names the commit it was built from.

Second looks:
- The symbols steps for Windows and macOS could not be run locally; the first build on `main` after the merge is their first real run. The Linux steps were run by hand.
- The shell does not show `rebuild_failures` anywhere yet; the signal is the crash report, the log line and tiles that stay stale.
- A crash report is plain text from the panic hook. A hard abort (stack overflow, `abort()`, a GPU driver fault) writes none.

## Workflow orchestrator v0 (2026-12-18)

`crates/abyss-hadal-tide`, binary `tide`. Parser, expression evaluator and planner started from spike 3 (`spikes/hcl-workflow`).

```hcl
hadal {
  required_commands {
    stub = 1
  }
}
source "folder" "stubs" {
  path = "../stub"
  glob = "*.hstb"
}
build "invert_and_tint" {
  sources = ["source.folder.stubs"]
  step "stub" "invert" {
    command "stub.invert" {}
  }
  post-processor "export" {
    path = "out/${input.stem}.hstb"
  }
  post-processor "checksum" {}
}
```

- Steps hold the same `command` blocks as command files and recipes, or `recipe = "file.hcl"`. `on_failure { restart { attempts = N } }` retries a step.
- Expressions: `var.*`, `input.{path,dir,name,stem,ext}`, `file()`. `-var name=value` overrides defaults.
- `tide validate`, `plan` and `build` check every step command with the shell before anything runs (issue #101): Tide sends the plan's distinct commands to `hadal check -` and reports each refusal with its build, step and first input. So all three need `hadal` (`-hadal PATH`, then `HADAL_BIN`, then next to `tide`); a shell that cannot be run is an error, not a skipped check. The registry stays in `hadal`, which links every app (ADR-003); Tide links none. Second look: the commands inside a step's `recipe` file are not checked until `recipe.apply` runs (it validates them all before running any), and the check starts one extra `hadal` process per Tide run (`plan` and `build` start another to ask for the build and engine versions, ADR-028).
- `tide plan` prints `+` to run, `=` cached, `||` pause, `>` post-processor. `tide build` starts one `hadal serve` per build, sends each step over local IPC, exports, and records the result. Diagnosability (archive issue #81): the state file is test-written before any step (a read-only or missing folder fails at once, with nothing run); each request has a timeout (`-timeout SECONDS`, default 600, 0 for none) after which Tide stops the shell and names the commands in flight; a lost connection names the commands and the shell's exit status; the shell's stdout is drained and its stderr goes to Tide's log (target `tide::shell`), warnings and errors also to Tide's stderr.
- State: `<workflow>.tidestate.toml` next to the workflow (git-ignored), or `-state PATH`. Per input: a key (SHA-256 of the input bytes, the step commands, the post-processors, the hadal build id and the versions of the engines the input uses, ADR-028) and each output with its SHA-256. An input is cached when its key matches and every output is unchanged on disk. Approvals are kept there too, each with the key of the input it was given for (ADR-022). Every path in the state (inputs, outputs, per-file approvals) is relative to the workflow's folder with `/` separators, the ADR-008 rule, and the key hashes paths the same way (`input.path`, `input.dir`, recipe and export paths), so a project that moves or is checked out elsewhere stays cached (issue #12). State format 3; a format 1 file (absolute paths) is read and rewritten, and its inputs rerun once because the key changed. Approvals in format 1 and 2 files are dropped, so their pauses ask again. An export path outside the workflow's folder is stored as `../..` steps, so moving the project away from it reruns those inputs. A failed input is not recorded, so it reruns. During a build the state is written at most every 2 s after finished inputs, and always at a pause, a failure and the end, so a crash loses at most 2 s of finished inputs (they rerun). `tide plan` streams and hashes inputs and recorded outputs in parallel (issue #47: 400 inputs of 4 MB plan in 0.40 s instead of 1.47 s on 4 cores). A file two sources match is one input.
- Pauses: every file runs the steps before the pause, then (owner decision, `decisions.md`):
  - `approval = "shared"` (default): the build stops (exit 3) until `-approve NAME`; one approval continues every file as it is then.
  - `approval = "per_file"`: each file waits on its own. `-approve NAME=FILE` (file name, or path from the workflow's folder) lets that file continue and export; the build exits 3 while any file waits. `-approve NAME` approves every file.
  - Approvals are remembered in state until the input or its planned work changes (ADR-022). A waiting file reruns its steps up to the pause on the next build (the steps are cheap and deterministic; nothing is kept between runs but state).
- Not in v0, as `workflow-language.md` says: conditionals, parallel branches, remote runners, schedules, policies (`policy` blocks are refused with a clear error).
- Exit codes: 0 done, 1 error, 2 usage, 3 waiting at a pause.

## 0.1 gate notes

The gate itself, the automated test and the owner checks are in `docs/phase-0b-progress.md`, "0.1 gate".

Run by hand on Windows: `hadal --open examples/stub/photo.hstb --run out/gate/gui.hcl --shot out/gate/gui.png` (GUI window, in-app capture) exported the same bytes as `hadal run` and as `tide build` of `examples/workflows/stub.tide.hcl` (SHA-256 `40c85c84c02b...`). WSL2 Linux: workspace tests (154 pass), conformance, `hadal run` and `tide build`, same SHA-256.

Checks on Windows: `cargo test --workspace` 155 pass, 2 ignored; conformance 32 pass, 2 skipped, 2 measured; clippy `-D warnings` and fmt clean; `reuse lint` compliant.

CI (2026-12-19, run 50450002726 on `c6a6203`): every job passes on Linux, Windows and macOS, including the gate tests and conformance on both transports, and the unsigned builds. Fixes the first runs needed:
- macOS: the adapter's `RLIMIT_AS` failed every spawn with `EINVAL`; the memory limit is now declared only on macOS. Two tests adjusted (no limit expected on macOS; `/var` resolves to `/private/var`). The watchdog progress test ticks every 25 ms instead of 50 ms after one flake.
- Later flakes (2026-12-19): the 25 ms tick still missed the 150 ms watchdog once on macOS, so the supervisor tests now give every loss span wide headroom (deadline and watchdog 1 s, 25 missed pings, 5 s handshake) and wait on conditions instead of fixed sleeps. On Windows `child_dies_when_job_handle_closes` caught a real leak, not a flake: the job's grandchild (`ping`) was still exiting with the temp dir as its working dir when the dir was removed, so removal failed silently. Dropping the job guard now terminates the job and waits (up to 2 s) for it to empty, and temp dir removal retries briefly on Windows and logs if it still fails.
- Windows: the runner checks out with CRLF, which broke two token tests; `.gitattributes` pins LF.
- CI runs tests with `--no-fail-fast`.

Second look: the Linux artifact was about 70 MB against about 8 MB on Windows and macOS, because `debug = 1` embeds DWARF in Linux binaries. The CI build now sets `CARGO_PROFILE_RELEASE_STRIP=debuginfo`: DWARF goes, symbols stay, so backtraces still name functions but lose line numbers. Locally `tide` went from 45 MB to 4.3 MB. Local release builds keep `debug = 1`. Since issue #51 the debug info is built again, split out of the binaries and uploaded as a separate symbols artifact ("Crash records and build identity").

CI speed (2026-12-20): debug and test builds use line tables only; the test job runs everything, including conformance on both transports, in one `cargo nextest run` (binaries in parallel; `sleeper` excluded as it is a child process, not a test); doc tests moved to the lint job; only `main` writes rust-cache; the unsigned build no longer waits for the checks and does not generate release debug info it then strips. Local run: `cargo test --workspace` stays the way to run tests by hand.

Hands-on findings (2026-12-20):
- Finding (archive issue #113): with no document open, Export and Export recipe still opened a save dialog. Fixed with a command precondition: `CommandSpec::needs_document()`, checked by `Shell::run` before any handler, builtin or file write, and by `Shell::ready` for the GUI. Marked: `file.export`, `file.close`, `history.export_recipe`, `recipe.apply`, every `stub.*` edit and every `view.*` command. Without a document the menu items and palette rows show disabled (muted text, no press), a shortcut opens no dialog and notes why in the status bar, and a command file fails with "Export needs an open document (`file.export`)" with nothing written. A unit test fails any edit not marked; a shell test runs every marked command with no document.

Second looks:
- Disabled menu items and palette rows (archive issue #113) are not on the canvas's "Shared components and states" board. They use `text.muted` for the label, as the disabled toggle and checkbox do; the shortcut column is muted either way, so a disabled row reads only by its title. Palette rows stay listed when disabled so the command can still be found.
- PNG decoding lived in the core (`image_io.rs`) until the shared image codec port landed (issue #72, 2026-12-22, ADR-031).
- `tide build` with no pause runs file by file (2026-12-19, owner approved): each input opens, runs every step and its post-processors, is recorded in state and closes before the next opens, so only one document is open at a time and peak memory no longer grows with batch size. Output and state are unchanged. The log changes order: each file's step, export and close lines now come together, in input order, where before the steps interleaved across files. Tests: `apply.rs` unit tests count open documents with a fake shell; the gate test checks the grouped log.
- Builds with pauses keep running segment by segment: every file opens and finishes the steps before a pause, and a file closes once it is done (after its post-processors, or when it starts waiting at a per-file pause). A batch with a pause still holds every input until the first reaches its post-processors. A build whose only pauses are `per_file` could also run file by file (each file stops at its own unapproved pause); not done, the approved scope covered no-pause builds only.
- The headless smoke in CI runs the example workflow, which writes to `out/` in the checkout. Since issue #63 it checks results, not only exit codes: `hadal run` reports the export and the document's state and the export and recipe files exist; `tide plan` shows one input to run; the first `tide build` runs the steps and writes the export and checksum; the second reports the input cached and runs no step. It uses its own `-state` file under the runner's temp folder.
- CLI process tests (issue #63): `abyss-hadal-shell/tests/cli.rs` runs `hadal` (usage and exit 2 for bad arguments, `commands`, `paths`, `run`, `send` from a file and stdin against a live `hadal serve`, failures on stderr with exit 1); `abyss-hadal-tide/tests/cli.rs` runs `tide` (usage, `validate`, `-var`, `plan`, `-state`). Not covered as processes: the GUI flags beyond being refused when malformed (they need a window), and `tide build`, which the gate tests (`tests/gate.rs`) already run as a process.
