# Phase 0a results

Started 2026-12-13. Code under `spikes/` (Cargo workspace). Spikes are throwaway: they answer questions, they are not the start of the real crates.

Machine: Intel Core Ultra 7 265F (20 threads), 16 GB RAM, RTX 5060 Ti, Windows 11 Home. Linux numbers come from WSL2 Ubuntu on the same machine (6 vCPUs, 5 GB). No macOS machine was available.

Toolchain: Rust 1.100.1 stable MSVC on Windows (installed for this phase with rustup), Rust 1.89.0 in WSL (spikes 2 and 3); 1.100.1 added alongside in WSL for the spike 1 checks.

## Spike 3: hcl-rs parsing a Packer-style workflow

Crate: `spikes/hcl-workflow`. Run: `cargo run -p hcl-workflow -- plan hcl-workflow/fixtures/portrait.wf.hcl`. Tests: `cargo test -p hcl-workflow` (10 pass).

Built:
- `model.rs`: the suite workflow model (variables, sources, builds with ordered steps, pauses and post-processors, policies). No HCL types.
- `expr.rs`: the suite's own expression model and evaluator, with a `Scope` trait so load-time (`var.*`, `file()`) and export-time (`output.*`) evaluation use different roots.
- `parse.rs`: the only module that touches hcl-rs. Maps `hcl::Body` into the model and collects all errors, not just the first.
- `plan.rs`: validation (unknown apps, sources, policies, undeclared references), variable resolution with `-var` overrides, per-file plan expansion, policy checks against output metadata.

Results:
- The example workflow from `workflow-language.md` parses into the model, validates and plans: 3 inputs from the folder glob, 9 per-file tasks in order, two chained post-processors.
- Policy conditions stay as expressions until export and evaluate against output metadata. Missing metadata is an error, not a silent pass.
- Speed: a 224 KB workflow with 500 builds and 5,000 steps parses into the model in about 18 ms (release). Not a concern.
- Out-of-scope v0 features (`for` expressions, template directives, splats, unknown block types) are rejected with a reason.

Findings:
1. The example syntax in `workflow-language.md` was invalid HCL: `on_failure { restart { attempts = 2 } }`. HCL allows only one attribute in a single-line block, not a nested block. hcl-rs follows the spec and reports line and column. Example fixed in the doc.
2. hcl-rs expression evaluation cannot carry context: custom functions are plain `fn` pointers, so `file()` cannot know the workflow's directory without a global. It also cannot leave `output.*` unevaluated for later. Confirms the plan: hcl-rs parses, the suite evaluates in its own model. The evaluator is about 200 lines.
3. `hcl::parse` drops source positions, so semantic errors ("unknown app `photoshop`") cannot point at a line. `hcl-edit` (same author, already a dependency) keeps byte spans; a test shows a step block's span maps to the right line. The real parser should walk `hcl-edit`'s tree for positions.
4. Nothing needed an upstream fix.

Owner question raised by the spike:
- How does a `pause` behave with per-file runs? The spike treats it as a barrier: every file finishes the steps before the pause, then one review, then every file continues. The alternative is a pause per file. The docs don't say; the spike's choice is an assumption, not a decision.

Verdict: pass. HCL plus hcl-rs is fine for the workflow front end. Use `hcl-edit` for spans in the real orchestrator.

## Spike 2: out-of-process engine IPC latency

Crate: `spikes/ipc-latency`. Run: `cargo run --release -p ipc-latency`. One binary acts as host and, when spawned with `adapter`, as the dummy adapter. Raw reports: `spikes/ipc-latency/report-windows.md`, `report-windows-load.md` (every core busy, `ABYSS_LOAD=1`), `report-linux-wsl2.md`. Windows numbers below are from the second idle run; the first run matched within noise.

Built, following `design-engine-ports.md`:
- Control plane: length-prefixed postcard frames over `interprocess` local sockets (named pipes on Windows, Unix sockets on Linux), with a magic plus protocol-version preamble.
- In-process baseline: the same adapter code with channel transport, no serialization. Every interactive case runs both ways.
- Data plane: named shared memory (`CreateFileMappingW` / `shm_open`) with per-view read-only or read-write mappings. Pixels never cross the socket.
- Adapter: a reader thread that answers pings at once, and a worker thread for real work with optional preview coalescing.

Results (p99 unless noted):

| Measure | Windows idle | Windows, all cores busy | Linux (WSL2) idle | Budget |
| --- | --- | --- | --- | --- |
| Control round trip, out of process | 22.8 µs (p50 14.9) | 16.5 µs (max 9.9 ms) | 75.5 µs (p50 36.7) | < 1 ms |
| Control round trip, in process | 1.5 µs | 1.6 µs (max 17 ms) | 59.0 µs | baseline |
| Brush loop, out of process (4 tiles + 1 ms compute) | 1.34 ms | 8.76 ms | 1.98 ms | |
| Brush loop, in process | 1.33 ms | 8.09 ms | 1.94 ms | |
| Brush added latency (out minus in) | p99 +14 µs | p99 +0.66 ms | p99 +43 µs | < 3 ms |
| Slider final preview, coalescing on (10 runs) | median 31.1, worst 35.2 ms | median 38.4, worst 48.9 ms | 26.1 ms (1 run) | < 50 ms |
| Slider final preview, coalescing off (1 run) | 1,751 ms | 1,800 ms | 1,796 ms | |
| Spawn to handshake | 6.0 ms | 100 ms | 0.8 ms | < 200 ms |
| Kill to new adapter ready | 9.4 ms | | 1.7 ms | |
| Tile write throughput, shared memory | 20.8 GB/s (in process 20.4) | 20.4 GB/s | 17.2 GB/s | |
| Hung worker caught by request deadline | at 503 ms (500 ms deadline) | | at 516 ms | |
| Write to a read-only lease | adapter dies (0xC0000005), tile intact | | adapter dies (SIGSEGV), tile intact | |
| 1,530 read-only views of 512 KiB (100 MP RGBA16F) | map 3.5 ms, unmap 3.1 ms | | map 7.3 ms, unmap 3.5 ms | |
| 6,100 views (400 MP) | map 14.1 ms | | map 48.7 ms | |

The slider numbers are dominated by the simulated 20 ms of work per preview; what matters is coalescing on vs off.

Findings:
1. Out-of-process control latency is far inside budget on both OSes. With pixels in shared memory, the brush loop's IPC cost is lost in the noise. The design's "out of process by default" holds for raster-style work.
2. Windows named pipes did not deadlock with one thread blocked reading while another wrote on the same pipe. The design doc flagged Windows pipe latency as the least known number; it came out best of the two.
3. Coalescing is not optional: without it the last slider preview lands 1.7 s late on both OSes.
4. Per-tile read-only mappings are cheap enough on both OSes: 6,100 views map in tens of milliseconds and no mapping limit was hit. The "second look" item in the design doc is answered for Windows and Linux.
5. Under full CPU load the brush p99 rises to about 8 to 9 ms in both modes: scheduling hurts both equally, and the out-of-process extra stays under 1 ms. The slider's worst case under load (48.9 ms) is at the edge of the 50 ms budget, almost all of it simulated work. Worth rechecking with real engine timings.
6. As predicted, a ping thread keeps answering while the worker hangs. Request deadlines are needed, and they work.
7. WSL2 numbers are VM numbers: even in-process round trips are 30 µs (thread wakeups across vCPUs). Treat Linux results as an upper bound until measured on bare metal.
8. `interprocess` 2.4 deprecates `Stream::split` in favour of sharing `&Stream`; the harness should follow that.

Not measured yet:
- macOS (no machine).
- Bare-metal Linux.
- wgpu upload of dirty tiles (belongs with the GPU canvas in spike 1). Measured later in Phase 0b on Windows and macOS: `docs/phase-0b-progress.md`, "Dirty-tile invalidation".
- Real engines: batch export throughput and restart-plus-replay stay Phase 1 measurements, as the design doc says.
- `ipc-channel` as an alternative transport. `interprocess` already passes with a wide margin, so this is low priority.
- 512 px tiles (only 256 px tested).
- Linux under load.
- Audio real-time monitoring.

Verdict: provisional pass. Every spike-2 budget is met on Windows (idle and loaded) and on Linux under WSL2. No in-process exception is needed for raster-style interaction on the evidence so far. It was to become a full pass after macOS and bare-metal Linux runs and the wgpu upload measurement. The upload measurement is done (`phase-0b-progress.md`, "Dirty-tile invalidation"); the macOS and bare-metal Linux runs were dropped by Rihoj on 2026-12-20, so the verdict stays as it is.

## Spike 1: UI toolkit

Slice spec: `spikes/toolkit/SLICE.md`. Status: iced, Slint and GPUI slices built and measured on Windows; the thin toolkit was built only as far as the canvas (the baseline). All four check clean on Linux (WSL2). Not run on macOS or bare-metal Linux; those runs were dropped by Rihoj on 2026-12-20 because iced is already chosen.

### Renderer and embedding check (from the fetched crate sources, 2026-12-13)

The plan fixes "GPU viewport on wgpu regardless of toolkit" and "UI crates draw through wgpu". So the first question is how each toolkit renders and how it hosts our own wgpu canvas.

| Toolkit | Version | Licence | Renders with | wgpu major | Hook for our wgpu canvas | Source |
| --- | --- | --- | --- | --- | --- | --- |
| iced | 0.14.0 | MIT | wgpu (tiny-skia fallback) | 27 | `shader` widget: custom wgpu pipeline on iced's device | crates.io |
| Slint | 1.19.1 | GPL-3.0 or royalty-free or commercial | femtovg (OpenGL) or software by default; femtovg-wgpu opt-in | 29 or 30 (`unstable-wgpu-29/30` features) | Import a wgpu texture as an image through the `unstable-wgpu` API | crates.io |
| GPUI | git main, rev `b0c463b` | Apache-2.0 | Metal (macOS), DirectX 11 (Windows), wgpu (Linux) | none on Windows and macOS | `Surface` element exists only on macOS (CVPixelBuffer). No hook on Windows | crates.io 0.3.0 has no platform backends; git dependency needed |
| Thin own toolkit | | | wgpu directly | 31 (latest) | Native | crates.io |

Latest wgpu is 31.0.1.

### Shared code built

Under `spikes/toolkit/`:
- `canvas-core` (408 lines, no wgpu): procedural 100 MP image (10000 x 10000 RGBA8, 1,600 tiles of 256 px), mip pyramid, viewport maths, visible-tile selection that falls back to the nearest resident coarser tile, LRU GPU slot cache, per-frame upload budget (32 tiles = 8 MB), deterministic 15 s pan and zoom path for benchmarks.
- `canvas-render/renderer.rs` (226 lines): one wgpu renderer source file, included by the baseline, iced and Slint slices and compiled against each slice's wgpu major. Tiles live in one 8192 x 8192 atlas (1,024 slots); one instanced draw call per frame.
- `tokens` (TOML token file from `design-system.md`, validated on load) and `cmd-registry` (typed, versioned commands, fuzzy palette filter).

Cost of supporting three wgpu majors (27, 30, 31) from one renderer file: 5 version differences behind 7 `cfg` attributes (pipeline layout `immediate_size` and optional bind group layouts, optional vertex buffer layouts, `multiview` renamed `multiview_mask`, a new required `texture_binding_view_dimension` field in 31). wgpu 30 already has most of 31's changes. Small, but every wgpu major bump is a code change.

### Results (Windows, RTX 5060 Ti, 59 Hz display, 1920 x 1080 window)

Frame numbers: 899 intervals per run over the same 15 s pan and zoom path, 3 runs each, done serially with nothing else running. Ranges are across the 3 runs. The display runs at 59 Hz, so a vsync frame is 16.95 ms; "dropped" counts intervals over 1.5x the median.

| | Baseline (winit + wgpu 31) | iced 0.14 | Slint 1.19 | GPUI (rev `b0c463b`) |
| --- | --- | --- | --- | --- |
| Canvas path | Own surface | `shader` widget, iced's wgpu 27 device, no copy | Offscreen wgpu 30 texture per frame, imported as `slint::Image` (one extra full-canvas pass) | No wgpu: each tile becomes a CPU `RenderImage` that GPUI uploads to its own DirectX atlas |
| Vsync on: p50 / p99 / max (ms) | 16.95 / 19.5 to 19.9 / 20.5 to 20.7 | 16.94 / 19.9 to 20.0 / 30.5 to 32.6 | 16.93 / 19.7 to 19.9 / 52.3 to 54.8 | 16.95 / 17.0 to 17.1 / 17.2 to 17.5 |
| Dropped of 899 | 0 | 1 | 1 | 0 |
| Vsync off: p50 / p99 (ms) | 0.68 / 2.8 to 2.9 | 0.56 / 2.0 to 2.1 | not possible (see finding 3) | not measured |
| First frame (see note) | 0.66 to 0.76 s from process start | 0.51 to 0.55 s after image build | 0.35 to 0.38 s after image build | 0.17 s after image build |
| Tile upload per frame (budget 32 tiles, 8 MB) | p99 1.1 ms; 689 tiles (172 MB) over the path | not measured | not measured | p99 2.0 ms to build the GPUI images (CPU side only; GPUI's own upload not visible) |
| Idle working set (no bench, 6 s after start) | 972 MB | 908 MB | 896 MB | 605 MB |
| Clean release build (cold target dir, warm registry) | 30 s | 39 s | 70 s | 67 s |
| Release binary | 7.8 MB | 11.2 MB | 20.9 MB | 11.1 MB |
| Slice code (incl. tests) | 226 lines | 507 lines | 510 lines | 230 lines |
| Docking | none | `pane_grid` built in (split, resize, drag panes, drop on edges); tabs inside a pane hand-built | none; hand-built fixed three columns, drag splitters, tab bars | not built (`gpui-component` 0.13 has a dock; not tried) |
| Move tab to another group | n/a | command only (pane_grid drags whole panes, not tabs) | command only | not built |
| Layout as text | n/a | hand-built writer and parser over `pane_grid::Configuration`; round-trip unit test passes | hand-built (widths and tab lists); parse unit test passes | not built |
| Palette (Ctrl+K) | none | built-in `text_input`, overlay, rows | std-widgets `LineEdit`, overlay, rows | not built |
| Tokens | clear colour only | custom `Theme` palette plus per-widget style closures | `global Theme` set from `tokens.toml`; std-widgets keep their own Fluent accents | colours on `div`s |
| AccessKit in the toolkit source | no | no (none in iced 0.14 crates) | yes (winit backend dependency) | yes (`gpui` dependency) |
| Licence | MIT / Apache-2.0 deps | MIT | GPL-3.0, royalty-free or commercial | Apache-2.0 |
| WSL2 `cargo check` (Rust 1.100.1) | pass | pass | pass | pass |

Notes on the table:
- First frame: the baseline's clock starts at process start (before the 70 ms image build), the others start after the image build, so the row is not a ranking.
- Idle memory is dominated by the procedural image pyramid held in RAM (about 530 MB), so it does not isolate toolkit overhead. The wgpu slices sit about 300 MB above GPUI; not investigated.
- Slint showed one early stall of 136 to 456 ms per run in earlier runs, while other builds were running; it did not reproduce in the serial runs.
- GPUI runs with `--shot` showed one 46 to 50 ms frame: that is the synchronous `PrintWindow` capture inside `render()`. The GPUI row uses 3 runs without capture.

How the frame numbers compare: each slice timestamps at a different point (baseline at the start of each redraw, iced on the `frames()` event, Slint in `BeforeRendering`, GPUI in `render()`), so none is a true present-to-present measurement. GPUI's p99 (17.1 ms) is tighter than the bare baseline's, which says more about where it is measured than about GPUI. Read the table as "all four hold vsync on this path with at most one dropped frame"; do not rank on p99 or max. Vsync-off headroom exists only for the baseline and iced.

What was exercised, not just compiled:
- Canvas render, pan and zoom path: all four, checked by in-app capture at frame 300 (iced `window::screenshot`, Slint `take_snapshot`, GPUI own-window `PrintWindow` because GPUI's screenshot API is only in its test and headless contexts).
- Palette open and filtering: iced and Slint, `--palette zo` capture shows the two zoom commands.
- Layout text: iced round trip and Slint parse, by unit test (`cargo test -p slice-iced -p slice-slint`).
- Captures are reproducible with `--shot PATH` (and `--palette QUERY` for iced and Slint); they are not kept in the repo.
- Not exercised: mouse pan and zoom, splitter drag, pane drag, tab clicks, keyboard focus, running palette commands, layout save to disk and reload. These go to the owner checklist.

### Findings

1. **Three wgpu majors or none.** The four candidates use wgpu 27, 30 and 31, or no wgpu (GPUI on Windows and macOS). A shared canvas crate cannot link one wgpu; it compiles per major (cost above) or keeps its logic wgpu-neutral (as `canvas-core` does) with a thin renderer per major.
2. **GPUI cannot host a wgpu canvas on Windows or macOS.** The slice works around it by handing tiles to GPUI as CPU images. That held vsync here, but every engine output has to pass through CPU memory into GPUI's atlas, and the plan's "one GPU viewport on wgpu" rule cannot hold. GPUI also needs a git dependency pinned to a commit.
3. **Slint cannot run vsync-off.** Its femtovg-wgpu renderer hard-codes `PresentMode::AutoVsync` (`i-slint-renderer-femtovg` `wgpu.rs`). Fine for an editor; it means Slint has no headroom number. Its wgpu integration is behind `unstable-` features, and the default renderer is OpenGL.
4. **Colour: the toolkit's target format decides how tiles are decoded.** The first iced and Slint captures were too dark. iced picks a non-sRGB surface (its default `web-colors` feature) and with Slint an `Rgba8UnormSrgb` offscreen target gave a dark image and an `Rgba8Unorm` one a correct image. The shared atlas was `Rgba8UnormSrgb`, so tiles were decoded to linear and, on iced at least, never re-encoded. The fix (atlas format follows the target's sRGB-ness) makes all four agree with the source bytes within filtering. The consequence for an imaging suite: on iced and Slint the canvas now filters in gamma space, on the baseline in linear space. Correct colour handling has to be designed into the viewport per toolkit, not assumed. GPUI's image path was correct with no work.
5. **One Cargo workspace may not hold every stack.** With GPUI added to the shared workspace, wgpu-hal 30 (Slint) failed to build on a `windows` crate type mismatch through `gpu-allocator`. It cleared after removing GPUI from the workspace and re-resolving; the exact cause was not isolated. GPUI now has its own workspace and lockfile.
6. **Mips must be built off the render thread.** Building mip levels lazily inside a frame caused a 197 ms stall on the first zoom-out. Here they are built up front in parallel (31 ms); real engines produce them in the adapter.
7. **Ready toolkits still leave docking work.** iced's `pane_grid` is the only built-in docking; tab dragging between groups is missing there too. Slint has no docking or splitter widget.
8. **Styling std widgets.** Slint's std-widgets `LineEdit` draws its own Fluent accent (a pink focus underline), not the token accent. Theming them fully needs custom styles or own widgets.

### Thin own toolkit

Built only as the baseline: winit 0.30 plus wgpu 31 with the shared canvas. No text input, IME, accessibility tree, menus (muda) or dialogs (rfd) were built. The decision rule's condition ("the thin toolkit already handles text editing, IME and accessibility acceptably") is therefore not demonstrated by this spike.

### Owner checklist (needs a person at the machine)

- Feel: pan with the mouse, wheel zoom, splitter and pane drag in iced and Slint (`spikes/target/release/slice-iced.exe`, `slice-slint.exe`). Run without `--bench`.
- Keyboard: Ctrl+K opens the palette, Enter runs the first result, Escape closes, focus returns sensibly.
- Layout: `layout.save` from the palette, restart, layout comes back.
- IME: type Japanese or Chinese into the palette in each toolkit.
- Screen reader: Narrator over each slice. iced has no AccessKit, so expect nothing; Slint and GPUI include AccessKit, but that is not evidence it works.
- ~~macOS and bare-metal Linux runs of the same benches.~~ Dropped 2026-12-20.

### Recommendation (for the owner to decide)

Under the decision rule a ready toolkit should be picked, because the thin toolkit's text, IME and accessibility clause is not met. Among the ready ones, on this evidence:
- **iced** best fits the plan's wgpu rule: our renderer runs on its device with no copy, vsync-off headroom exists, it has built-in docking, and it is MIT. Second looks: no accessibility support in 0.14; it is pinned to wgpu 27 (four majors behind); tab drag between groups must be built.
- **Slint** works but via an extra texture pass, has no docking, no vsync-off, an unstable wgpu API and a licence that needs reading. It does ship AccessKit.
- **GPUI** has the cleanest frame pacing on this path but cannot put a wgpu canvas on screen on Windows or macOS, which breaks the plan's viewport rule unless that rule changes.

Recommendation: iced, with accessibility as the open risk to weigh.

Decision (owner, 2026-12-17): iced. Recorded in `decisions.md` and `plan.md`. Accessibility and wgpu upgrades come later through an iced fork; the viewport colour pipeline (linear-light filtering) moves into Phase 0b.
