# Design: engine ports and out-of-process IPC

Status: proposed, 2026-12-13. Owner decisions 1 to 4 of section 8 taken 2026-12-18 (all as proposed) and recorded in `decisions.md`. Decision 5 (painted strokes in the recipe) is still open. Other parts settle when built and measured.

Scope: the shared port harness (transport, buffers, lifecycle, conformance) plus one worked port (raster, the hardest live-preview case). The other eight ports follow the same pattern and get their own specs in their app's handoff packet.

## 1. Requirements

Functional:
- Apps call engines only through a port: a Rust trait defined by what the tool needs.
- Adapters run in a separate process by default. Swapping an engine touches only the adapter.
- The same adapter serves the GUI and headless runs (workflow steps, export queue).
- Each port has a conformance suite. An adapter is accepted when it passes.
- Adapters declare what they may touch (folders, network, GPU) in a manifest (`workflow-language.md`, layer 5).
- An adapter crash or hang never takes down the app or loses user work.

Non-functional:
- Live preview fast enough that out of process feels the same as in process (budgets in section 4).
- macOS, Windows, Linux with one code path above the transport.
- Deterministic enough for workflow caching: same inputs, same adapter and engine version, outputs within tolerance.
- Engine version and licence recorded per adapter, since the licence decision later decides which engines stay.

Constraints:
- Rust everywhere. Engines are mostly C/C++, reached through `-sys` FFI crates inside the adapter only.
- Shell 0.1 needs the harness and one stub adapter, not real engines.
- The harness is a standalone crate with no suite imports.

## 2. High-level design

```
 App process (GUI or headless)                      Adapter process (one per engine)
 ┌─────────────────────────────────────┐            ┌─────────────────────────────────┐
 │ Commands -> document model (truth)  │            │ Port server (dispatch)          │
 │        │                            │  control   │        │                        │
 │        v                            │  socket /  │        v                        │
 │ Port client (typed trait)  ─────────┼─named pipe─┼─> engine shim (Rust)            │
 │        │                            │            │        │  FFI                   │
 │ Supervisor (spawn, ping, restart)   │            │        v                        │
 │        │                            │            │  C/C++ engine (GEGL, LibRaw...) │
 │ Buffer pool (owns shared memory) ───┼── shared ──┼─> reads/writes leased tiles     │
 │        │                            │   memory   │                                 │
 │        v                            │            └─────────────────────────────────┘
 │ GPU canvas: upload dirty tiles      │
 └─────────────────────────────────────┘
```

Three decisions shape everything else.

### 2.1 The app owns the truth; the adapter is a rebuildable cache

- The app's document model (recipe plus command history, plus host-owned pixel data where it exists) is authoritative.
- The adapter holds engine state (a GEGL graph, a decoded RAW, an MLT playlist) derived from it.
- Restart after a crash and "reload the edit stack from text" become the same code path: start an adapter, push the full state, carry on.
- Every request carries `(document_id, revision)`. Replies carry the revision they were computed for. The app drops stale replies.

### 2.2 Desired-state sync where the engine is a graph

Terraform-style, which fits the as-code direction:
- `set_state(rev, full)` sends the full engine-neutral graph. Used on open, restart and recipe reload.
- `apply_delta(rev, delta)` sends changes. Used on every edit.
- The adapter diffs against its engine graph and applies the changes. The harness supplies a generic graph diff helper.
- Engines that are naturally graphs (GEGL, MLT, the material graph) fit this well. Imperative engines (PDFium, qpdf, Tesseract) use plain request/response operations instead. The harness does not force either.

### 2.3 Two planes: control and data

- Control plane: small typed messages over a local socket (Unix domain socket on macOS and Linux, named pipe on Windows). Requests, replies, progress, cancellation, events.
- Data plane: shared memory buffers for tiles, frames and audio blocks. Pixels never travel on the control channel; messages carry buffer handles.

Why, in numbers:

| Item | Size |
| --- | --- |
| 100 MP image, RGBA 8-bit | 400 MB |
| 100 MP image, RGBA 16-bit float | 800 MB |
| 100 MP image, RGBA 32-bit float | 1.6 GB |
| One 256x256 tile, RGBA16F | 512 KiB |
| Tiles in a 100 MP image | about 1,530 |
| 4K viewport frame, RGBA8 | 33 MB |
| Full 4K frames at 60 fps, RGBA8 | 2 GB/s |
| A 200 px brush dab touches | at most 4 tiles (about 2 MB RGBA16F) |

Serializing whole frames through a socket at 2 GB/s is not viable. Dirty tiles in shared memory are: a brush stroke moves a few MB per frame and the copy is one memcpy into a GPU upload.

## 3. Deep dive

### 3.1 Process model

- One adapter process per engine per app instance. Documents are multiplexed by `document_id`.
- Headless batch: a warm pool of N adapters (N from config, default number of cores / engine `max_concurrency`). Workers get a `reset` between files.
- Recycle a pooled adapter after K files or above an RSS limit. Long-running C libraries leak; recycling is cheaper than chasing every leak.
- Trade-off: one process for all documents means one crash drops every document's engine cache. Host state is intact (2.1), so the cost is replay time, not data. Process per document would isolate better but multiplies memory and spawn cost.

### 3.2 Lifecycle and supervision

States: `Spawning -> Handshaking -> Ready <-> Busy -> Draining -> Stopped`, plus `Lost -> Restarting`.

Handshake (adapter sends first, host accepts or rejects):
- Harness wire protocol version.
- Port name and port version (semver). Host rejects a major mismatch.
- Adapter name and version, engine name and version, engine licence as SPDX id.
- Capabilities: optional features of the port this adapter implements (e.g. `raster.blend.color_dodge`, `raster.depth.f32`).
- `max_concurrency`: how many requests the engine can run at once safely. Stated per adapter, because thread safety varies per C library and must be checked per engine, not assumed.
- Manifest echo: the adapter repeats the id and hash of its manifest. The manifest itself is a static text file shipped next to the adapter binary (config as code); the shell reads it before spawn, because job objects, rlimits and environment scrubbing apply at spawn time. A handshake whose hash differs from the file is rejected.

Health:
- Crash: detected by the control channel closing or the child exiting.
- Process hang: a ping on a dedicated adapter thread, every 1 s, 3 misses = lost.
- Engine call hang: the ping thread can still answer while a worker thread is stuck inside C code. Each operation class has a deadline in its port spec; exceeding it marks the adapter lost.
- Batch operations (export, render) use a no-progress watchdog instead of an absolute deadline: lost if no progress event arrives within the operation's progress interval.
- Lost adapters are killed (not asked to exit), then restarted.

App death:
- Adapters must die with the app, including when the app crashes. Linux: parent-death signal on the child. Windows: adapters live in a job object with kill-on-close. macOS: no parent-death signal, so the adapter watches its control channel and its parent pid and exits when either goes away.
- Named shared memory must not outlive the app. Prefer anonymous mappings passed by handle (memfd or fd passing on Unix, inherited or duplicated handles on Windows), which the OS frees when the last process closes them. If a named fallback is needed, names carry the app pid and the app sweeps stale ones at startup.

Restart policy: one struct used by the supervisor and by workflow `on_failure { restart { attempts = N } }`, so the GUI and workflows behave the same.
- `attempts`, `backoff` (exponential, capped), `window` (reset counter after a quiet period).
- After restart: push `set_state` for every open document, then retry the in-flight request once if the operation is marked idempotent.
- After attempts run out: the document stays open and editable, previews show an "engine unavailable" state, exports fail with `AdapterLost`.

### 3.3 Requests, cancellation, coalescing

- Every request has an id, a priority lane and an optional deadline.
- Lanes: `interactive` (brush, preview), `background` (thumbnails, mip levels), `batch` (export). Interactive jumps the adapter's queue.
- Cancellation: `cancel(id)`. The adapter checks a cancel flag between tiles or chunks. C engines that offer no hook finish the current chunk and then drop the result.
- Coalescing: slider drags issue preview requests faster than they finish. A new preview request for the same `(document, view)` supersedes queued ones; only the latest runs. This is the main reason slider previews stay smooth over IPC.
- Progress and events are one-way messages tagged with the request id.

### 3.4 Data plane: buffer pool and tile leases

- The app owns the shared memory pool. Adapters never allocate shared buffers; they get leases.
- A lease is `(buffer_id, generation, access: read | write)`. Generation increments on reuse, so a stale handle is detectable.
- Writes are copy-on-write: the adapter writes into fresh tiles, the reply lists them, and the app swaps them in atomically on commit.
  - A crash mid-write leaves the committed tiles untouched, provided read leases are mapped read-only in the adapter. Otherwise a stray pointer in C code can corrupt committed pixels before the crash. Requirement: committed tiles are mapped read-only in the adapter, which sets the mapping granularity (one mapping per tile, or per page-aligned tile group). Covered by a robustness case (3.9).
  - Cost: extra memory for in-flight tiles. The pool needs a budget and an eviction policy to disk.
- The pool carries tiles across; it does not store them (ADR-029). The host copies a finished tile into its own memory and frees the slot, so the pool is sized for the renders in flight, not for the documents. Read leases remain for engines that need earlier pixels back.
- Raster layer pixels live in host-owned tiles, so painted work survives an adapter crash because the memory belongs to the app.
- How painted strokes appear in the recipe and in undo is open (section 8): the hard rules say the edit stack is a text recipe and undo goes through commands. Either strokes are stored as replayable dab commands (pure recipe, but slow replay and engine determinism needed) or as pixel sidecar files the recipe references by hash (fast, but the recipe is not self-contained). Old tiles could serve as an undo cache under either option, not as the source of truth.
- Large source assets (RAW files, video) are read by the adapter directly from paths the app grants. The app does not ship file bytes over IPC.

### 3.5 Getting pixels to the wgpu viewport

| Option | How | Pros | Cons |
| --- | --- | --- | --- |
| A. CPU shared memory, then upload | Adapter writes tiles to shared memory; app uploads dirty tiles with a wgpu texture write | One path on all three OSes; simple; works for CPU engines (GEGL, LibRaw) | A copy per dirty tile; too slow for full-frame GPU output at 4K 60 fps |
| B. Shared GPU textures | Adapter renders on GPU into a texture exported through an OS handle (DXGI shared handle, IOSurface, dma-buf); app imports it | No CPU copy; needed for GPU-native engines | Different code per OS; wgpu external-memory import support must be verified; GPU context sharing across processes is fragile |

Proposal: A for 0.1. Phase 1 engines are mostly CPU. Revisit B when a GPU-native engine needs full-frame live output (3D viewport in Phase 5, possibly motion previews in Phase 4).

An edit's reply lists the rects it can change; the host renders the tiles under them, several requests in flight, and the canvas uploads only those (ADR-029). Engine tiles are the canvas's 256 px tiles.

Pan and zoom never cross IPC. The app keeps rendered tiles and a mip pyramid in its GPU cache; the 60 fps pan/zoom target in shell 0.1 is a host-only path. The adapter is asked only for tiles the cache lacks.

### 3.6 Latency budgets per interaction class

Proposed pass/fail numbers. All budgets are p99 on all three OSes on the reference machines. Every row is measured twice, out of process and through the in-process transport with the same harness, so a miss can be attributed to IPC or not. "Added latency" means out-of-process minus in-process.

| Class | Budget (p99) | Measured in | Notes |
| --- | --- | --- | --- |
| Control round trip, small message | < 1 ms (p50 < 100 µs reported) | Spike 2 | Baseline for everything else |
| Brush stroke: input event to frame submitted | added latency < 3 ms | Spike 2 (synthetic) | Vsync and compositor excluded: they cost the same in process. Dabs batched per frame; dirty tiles only |
| Slider-drag preview: change to frame submitted | < 50 ms total, added < 5 ms | Spike 2 (synthetic) | Preview resolution, coalesced |
| Pan and zoom | 60 fps | Spike 1 | Host cache only, no IPC |
| Spawn plus handshake | < 200 ms | Spike 2 | Hidden by warm pool in batch |
| Batch export throughput | within 10% of in-process | Phase 1 | Needs a real engine: 200-file RAW batch |
| Restart plus replay | < 2 s for a reference document | Phase 1 | Needs a real engine; reference document defined then |

In-process exception: "out of process by default" implies one. Proposed criteria, for the owner to accept or change:
- Only for an interaction class that misses its budget out of process after shared memory, coalescing and batching are in place, and
- only with the same port trait and an in-process transport, so it stays swappable, and
- the crash-isolation loss is written down in an ADR (`adr/`).

Likely first candidate: real-time audio monitoring. At 48 kHz a 128-sample buffer is 2.7 ms. A process hop per block risks missed deadlines, especially under Windows scheduling. Default plan without an exception: the real-time audio callback stays in the app and plays from a ring buffer the adapter renders ahead into. Live effect monitoring with an adapter in the path is where this may break.

### 3.7 Error model

| Error | Meaning | Who handles |
| --- | --- | --- |
| `InvalidRequest` | Host sent something the port spec forbids | Bug; fail loudly in debug builds |
| `Unsupported` | Capability not offered by this adapter | App hides or disables the feature |
| `EngineError` | Engine refused or failed this input | Shown to user; workflow step fails |
| `ResourceLimit` | Out of memory, size limit | Retry at lower resolution, or fail |
| `Cancelled` | Superseded or cancelled | Silent |
| `AdapterLost` | Crash, hang, deadline | Supervisor restarts; maps to workflow restart policy |

Workflow step states (`workflow-language.md`) map directly: `EngineError` and exhausted `AdapterLost` give `failed` (`color.status.error`); a restart in progress stays `running`.

### 3.8 Security manifest: declared vs enforced in 0.1

The plan says the shell enforces the manifest. Real sandboxing differs per OS, so 0.1 should be explicit about what it enforces.

Proposed 0.1 (owner decision):
- Enforced, cheap and portable: the adapter gets only paths the app grants (passed per request, not discovered); environment scrubbed; working directory set to a per-adapter temp dir; memory and process limits through Windows job objects and rlimits on Unix.
- Declared and logged only: network access and folder access outside granted paths. A violation is not blocked in 0.1.
- Later, per OS: Landlock and seccomp on Linux, the macOS sandbox, Windows AppContainer. Each needs its own spike; none is assumed to be straightforward with a C engine that loads plugins, fonts or GPU drivers.

Superseded 2026-12-20 by [ADR-014](../adr/ADR-014-adapter-sandbox.md): adapters now confine themselves per OS (best effort by default, `HADAL_SANDBOX=require` to fail closed), and user files cross as host-opened handles, not paths. An adapter that computes on a GPU declares `gpu = true` ([ADR-050](../adr/ADR-050-gpu-in-the-sandbox.md)).

Licence note: the process boundary is relevant to how engine licences apply, so each adapter records its engine's SPDX id in the handshake. This design does not claim the boundary settles any GPL question; that belongs to the licence decision after 0.1.

### 3.9 Conformance runner

The harness provides the runner. Each port provides cases and fixtures.

- Functional cases: input, operation, expected output compared with a per-port tolerance metric, never byte equality (GPU and SIMD paths are not bit-identical across OSes).
  - Raster: max channel delta plus ΔE2000 for colour-managed output.
  - Audio: sample delta plus loudness within tolerance.
  - PDF: structural comparison (page count, text, objects) plus rendered comparison.
- Capability-gated cases: run only if the adapter declares the capability; the report lists what was skipped.
- Protocol cases, shared by every port: handshake, major version mismatch rejected, unknown message answered with `InvalidRequest`, cancel mid-operation. Dropping a stale reply is the host's job (2.1), so it is tested in the harness's supervisor, not against adapters (`adr/ADR-017-stale-replies-host-side.md`).
- Robustness cases, shared: kill the adapter mid-write and check committed tiles are intact; an adapter that writes to a read lease faults instead of corrupting it; malformed input files give `EngineError`, not a crash; deadline exceeded gives `AdapterLost` and restart.
- Performance: measured and reported in 0.1, gating only once baselines exist per OS.
- Fixtures: small ones in the repo; large ones (100 MP, long video) generated procedurally by a fixture tool so the repo stays small.

Workflow cache keys include port version, adapter version, engine version and the capabilities used, so swapping an engine invalidates cached outputs.

### 3.10 Wire format and Rust choices

Wire format options:

| Option | Pros | Cons |
| --- | --- | --- |
| Rust types + serde + compact binary codec (postcard or bincode class) | No IDL, no codegen, fastest to build, Rust is the only language anyway | Positional encoding: weak schema evolution; host and adapter must match |
| Protobuf (prost) | Field-level evolution, language-neutral | Codegen step, second type system to keep in step |
| Cap'n Proto | Zero-copy reads | Heavier API; bulk data already goes through shared memory, so the win is small |

Proposal: Rust types with serde and a compact codec for 0.1, guarded by the version handshake. Host and adapters build from one workspace, so version skew is unlikely, but a stale adapter binary left in a build folder is not. A positional codec decodes a mismatched message silently into wrong values, so every connection opens with a fixed preamble before any serde message: magic bytes, wire protocol version, and a hash of the port's message schema generated at build time. The hash covers the types of every frame (the port's messages, the harness's own frames and what they contain) and the constants each port lists in `WIRE_CONSTS`; comments and other source text do not count (#65). Mismatch closes the connection with a clear error. Revisit the codec if adapters are ever built outside the repo. Settled in `adr/ADR-001-repo-per-app.md`: adapters stay in hadal; the first adapter built outside it moves that port's wire format into `AbyssinianSystems/Contracts` and onto protobuf.

Crate candidates for the spike to compare, not choices:
- Transport: `interprocess` (sockets and named pipes), Servo's `ipc-channel` (channels plus shared memory, built for a multi-process browser), plain `tokio` local sockets.
- Shared memory: `shared_memory`, `memmap2` with OS handle passing (fd passing over Unix sockets; handle duplication on Windows).

Rust-specific notes:
- Host side uses async (tokio) for the supervisor and request multiplexing: many in-flight requests, timers and child processes on few threads.
- Adapter side uses plain threads, not async. C engines block, and blocking inside an async runtime stalls it. One reader thread, one ping thread, a worker pool sized to `max_concurrency`.
- Shared memory needs `unsafe`. The harness wraps it once in a small audited module that exposes safe lease types; port and adapter code never touch raw pointers.

### 3.11 Crate layout

| Crate | Contains | Suite imports |
| --- | --- | --- |
| `port-harness` | Transport trait and socket/pipe impls, in-process transport, framing and codec, buffer pool and leases, supervisor and restart policy, handshake types generic over a port descriptor, conformance runner core, graph diff helper | None (standalone, publishable later) |
| `abyss-hadal-port-<domain>` | The port trait, message types, capabilities, host client, adapter dispatch | Harness only |
| `abyss-hadal-port-<domain>-conformance` | Cases and fixture generators | Port and harness |
| `abyss-hadal-adapter-<engine>` | Adapter binary; FFI through a `-sys` crate | Port and harness |
| `abyss-hadal-adapter-stub` | Shell 0.1 stub adapter, passes the shared protocol and robustness cases | Port and harness |

Traits in the harness: `PortDescriptor` (name, version, message types), `Transport`, `BufferPool`, `ConformanceCase`. Concrete in the harness: socket and pipe transports, the in-process transport, the shared memory pool, the supervisor.

### 3.12 Worked example: raster port

Built 2026-12-22; the contract is `design-raster-port.md`. What changed from the sketch that stood here (ADR-048):

- `create_document` and `set_state` are one request, `SetDocument`.
- The host sends layer pixels tile by tile (`WriteTile`); the sketch did not say how they got there.
- `render_region` with a scale is `RenderTile` with a level, one 256 px tile each (ADR-029).
- `export` is gone: the image codec port writes files.
- `paint_dabs` comes with our own brush engine (`raster-engine.md`, step 4).
- New: listing and choosing a GPU or CPU, with types every port shares (`port_harness::device`, ADR-049).
- `capabilities` is the handshake, and `reset` is `Close`.

The port speaks in the tool's terms (layers, blend modes, masks), not an engine's (nodes, pads, buffers). A second adapter implements the same list.

### 3.13 Stub port for shell 0.1

The shell 0.1 gate needs "a stub app opens a file, runs one command, exports". The stub adapter needs a port of its own that touches both planes:
- `open(path) -> DocumentId`: reads a small image-like file (raw RGBA with a tiny header) into host-owned tiles.
- `set_state(doc, rev, { invert: bool, tint: Color })` and `apply_delta`: exercises desired-state sync.
- `apply_delta` answers with the rects the delta can change, worked out from the delta alone (ADR-029).
- `render_tile(doc, rev, tile, out: Lease)`: writes one 256 px tile through the data plane. The host keeps several in flight.
- `export(doc, rev, path)`: writes the result; long enough (configurable sleep) to exercise progress and the watchdog.
- Debug operations, enabled only in test builds: `crash_now`, `hang_worker`, `hang_process`, `write_to_read_lease`. They drive the robustness cases.
- `device`: lists and chooses a device, like the raster port (ADR-049). `--pretend-gpu` adds a GPU that renders like the CPU, and `lose_device` loses it.

### 3.14 Shell 0.1 cut line

In shell 0.1:
- Socket/pipe transport with preamble, in-process transport.
- Handshake, manifest file read before spawn, supervisor with ping, deadlines, watchdog, restart policy.
- App-death cleanup on all three OSes.
- Minimal buffer pool: fixed budget, leases with generations, copy-on-write commit, read-only mapping of committed tiles.
- Conformance runner with the shared protocol and robustness cases; the stub port and adapter.
- Latency histograms in a log.

Waits for Phase 0c or Phase 1:
- Tile eviction to disk, pool budgets per document.
- Warm adapter pools and recycling for batch runs.
- Undo tile cache.
- Graph diff helper (the stub's state is too small to need one).
- Any manifest enforcement beyond the 0.1 split in 3.8.

## 4. Scale and reliability

- Memory: a 100 MP RGBA16F document is 800 MB before undo and in-flight tiles. The pool needs a budget (config), eviction of cold tiles to a swap file, and a per-document cap with a clear error.
- Failover: adapter loss is routine, not exceptional (3.2). User work lives in the app process and on disk.
- App crash: out of scope for this design; covered by the crash journal in ADR-045 (decided, not built). Host-owned shared memory dies with the app.
- Monitoring: the supervisor exposes per-adapter state, restart count, request latency histograms per lane, and pool usage. Shown in a debug panel and written to a local log; headless runs print a summary.

## 5. Phase 0a spike 2 plan

Build the harness core, the in-process transport, and a dummy adapter that echoes, sleeps or writes tiles on request. Measure on macOS, Windows and Linux, each case both out of process and in process:
- Small-message round trip p50/p95/p99 for each transport candidate.
- Shared-memory tile write, commit and wgpu upload throughput, for 256 and 512 px tiles.
- Simulated brush loop: dabs at 120 Hz, dirty tiles to screen, end-to-end latency.
- Simulated slider drag with coalescing on and off.
- Spawn plus handshake time; kill and restart plus replay of a synthetic graph.
- Hang detection: dummy adapter blocks a worker in a sleep; confirm deadline triggers.

Exit: every 3.6 row marked "Spike 2" met, or a named in-process exception proposed with numbers. Rows marked "Phase 1" are measured when the first real engine adapters exist.

## 6. Trade-offs

| Decision | Chosen | Gave up |
| --- | --- | --- |
| Out of process by default | Crash isolation, engine swap touches one binary, licence boundary recorded | Latency, memory for shared buffers, more moving parts |
| App owns truth | Crash recovery = reload; recipes stay authoritative | Replay cost on restart; adapters must be fully rebuildable |
| Desired-state graph sync | Declarative, easy restart, diffable | Diff logic per adapter; awkward for imperative engines (they skip it) |
| Host-owned copy-on-write tiles | Painted work survives crashes; atomic commits | Extra memory, pool management, per-tile mappings |
| CPU shared memory to GPU | One portable path | A copy per tile; insufficient for GPU-native full-frame engines |
| Rust-only wire format | Fast to build, no codegen | Weak schema evolution if adapters ever leave the repo |
| One process per engine | Lower memory and spawn cost | One crash drops every document's engine cache |

## 7. Revisit when

- A GPU-native engine needs full-frame output at 60 fps: add shared GPU textures (3.5 option B).
- Adapters are built outside this repo: move to protobuf or similar.
- Public release approaches: make `HADAL_SANDBOX=require` the default (ADR-014).
- Restart replay exceeds budget for real documents: snapshot engine state, or process per document.
- Remote or farm rendering is wanted: the control plane can run over TCP, the data plane cannot; needs a different bulk transport.

## 8. Decisions only the owner can make

Answered 2026-12-18: 1 to 4 accepted as proposed (see `decisions.md`). 5 is open.

1. In-process exceptions: allowed at all, and with the criteria in 3.6?
2. Sandbox level for 0.1: the declared-vs-enforced split in 3.8, or stricter?
3. Host-owned copy-on-write pixel tiles (3.4): accept the memory cost for crash safety?
4. Wire format: Rust-only codec for 0.1 with a schema-hash preamble (3.10)?
5. Painted strokes in the recipe (3.4): replayable dab commands, or pixel sidecar files referenced by hash? Affects the raster recipe format, undo and file formats (an open item in `decisions.md`).

## 9. Deserves a second look

- Desired-state sync assumes the app can describe engine state as a graph. True for raster, video and material graph; check each port before reusing the pattern.
- Copy-on-write tiles plus an undo cache can double memory on large documents. Needs a real budget number from the spike.
- Read-only mapping per tile means thousands of mappings for a 100 MP document. Check the per-OS mapping limits and costs in spike 2 before committing to that granularity.
- C engines that start their own threads, load plugins or open GPU contexts may misbehave under job objects, rlimits or later sandboxes. Check per engine.
- Audio real-time monitoring is the most likely place out of process fails (3.6).
- Windows named-pipe latency is the least known number here. Spike first.
- GPU-heavy Phase 4 and 5 apps (motion, 3D) are where option A runs out. Not a 0.1 problem, but the port specs for those domains should not assume CPU tiles.
- Engine thread safety, Windows buildability and licence are per-engine facts to verify in each app spike, not assumptions.
