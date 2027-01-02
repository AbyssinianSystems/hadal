# Phase 0b progress: shell 0.1 on iced

Started 2026-12-18. Code under `crates/` (root Cargo workspace). Unlike the spikes, this is the start of the real crates.

## Run it

- `cargo run -p abyss-hadal-shell --bin hadal`: GUI.
- `cargo run -p abyss-hadal-shell --bin hadal -- run examples/stub/edit.hcl`: headless. Runs a command file with no window and prints one line per command plus each document's state.
- `cargo run -p abyss-hadal-shell --bin hadal -- commands`: lists every command with its id, command set, kind, shortcut and parameters, then a `hadal` header that pins every set, to paste into a file. `--json` prints the same for programs, with the build id and the apps; `--json --engines` also starts each engine and adds its version (ADR-028).
- `hadal check FILE`: checks a command file (`-` for stdin) against the command registry without running it: the command set versions it pins, then each command's id and argument names and types, upgraded first if the pin is older (ADR-007). Prints `pins: reason` per bad pin or `command N: reason` per refused command; exit 1 if any is refused or the file does not parse. Not checked, because they depend on what is open at run time: whether a document is open, a command's own precondition, and values a handler looks up.
- `hadal serve [NAME] [--exit-on-stdin-eof]`: headless shell on a local socket (default name `hadal-shell`). Only the serving user can connect: Unix uses a socket file in a 0700 per-user folder (`$XDG_RUNTIME_DIR/hadal/NAME.sock`, else `<temp>/hadal-<uid>/NAME.sock`), Windows a named pipe with an owner-only DACL, and both sides check the peer runs as the same user. A connection opens with `hadal-ipc 2 <build id>` each way, and each response is one line of JSON with a result per command (ADR-028). Requests over 1 MiB are refused; each connection has its own reader thread, so an idle client blocks nobody. `hadal send [--to NAME] FILE` sends a command file (`-` for stdin) and prints the log; exit 1 if a command failed. With `--exit-on-stdin-eof` the server also stops when its stdin closes (Tide uses this, so a killed Tide takes its shell with it, #116). `app.quit` stops the server, which prints `stopping: app.quit from pid N` on stderr (ADR-013). Each request is logged to the log file with its number, client pid, outcome and duration.
- `tide validate|plan|build FILE`: the workflow orchestrator (`crates/abyss-hadal-tide`). Example: `cargo build -p abyss-hadal-shell -p abyss-hadal-stub -p abyss-hadal-adapter-stub -p abyss-hadal-tide`, then `./target/debug/tide plan examples/workflows/stub.tide.hcl` and `... build ...`. See `docs/phase-0b-notes.md`, "Workflow orchestrator v0".
- Stub files (`.hstb`) open through the out-of-process stub engine; `file.export` (File menu, `Mod+E`) writes one. Build `abyss-hadal-stub` and `abyss-hadal-adapter-stub` first: `hadal` looks for `hadal-app-stub` (or in `HADAL_APP_DIR`) and `hadal-adapter-stub` next to itself (or in `HADAL_ADAPTER_DIR`) and writes its manifest there on start. Tyrian is a program from its own repository (#312): `scripts/build-apps` builds the commit that `apps.toml` names, next to `hadal`.
- GUI flags: `--open FILE`, `--run FILE` (the same command file, run inside the GUI), `--palette QUERY`, `--menu NAME`, `--shot PNG` (in-app screenshot, then exit), `--bench` (100 MP pan and zoom path, prints timings, then exits; use a release build), `--bench-paint` (the same for painting on a 4K document).
- `hadal --steps FILE --out DIR`: runs a step file in the window and saves a screenshot after each step that asks for one, then exits; exit 1 names the step that failed (ADR-037). Example: `examples/stub/guide.steps.hcl`. With no display: `xvfb-run -a -s "-screen 0 3400x2200x24" ./target/debug/hadal --steps ...`.
- `scripts/build-guides`: builds the user guides in `docs/guide` and the command reference into a site, `out/guides/book` (ADR-038). `hadal-guide check docs/guide` runs the guides' commands with no window. The `gallery` workflow lists the guide screenshots a pull request changes. On each push to `main`, the `docs site` workflow publishes the site to `AbyssinianSystems/hadal-docs` (ADR-039); it needs that repo's GitHub App set up first.
- Pixels: `doc.new_test` (palette or command file; `pattern = "chart"` or `"large"`) or open a PNG, JPEG, TIFF or WebP file, which opens in Tyrian (build `abyss-hadal-adapter-image` and run `scripts/build-apps` first; found like the stub adapter). `tyrian.new` (File menu, "New canvas...") starts a blank canvas, and `file.export` writes a PNG, JPEG, TIFF or WebP. Drag with the left button to pan, wheel to zoom. In Tyrian the brush (B) and the eraser (E) paint with a left drag on the selected layer; then the middle button, or Space and a drag, pans (`docs/commands/brush.md`). Rect (M), Ellipse (Shift+M), Lasso (L) and Poly (Shift+L) select an area, and paint stays inside it.
- Colour gate: `cargo test -p gpu-canvas --test colour -- --nocapture`. Set `HADAL_REQUIRE_GPU=1` to fail instead of skip when no GPU adapter exists. CI sets it on all three OSes and installs lavapipe (`mesa-vulkan-drivers`) on Linux; each GPU test writes the adapter it ran on, or its skip, to the job summary (#56).
- Environment variables:
  - `HADAL_CONFIG_DIR`: where `layout.toml` and `settings.toml` live. The default is the OS config folder plus `Hadal`.
  - `HADAL_STATE_DIR`, `HADAL_CACHE_DIR`: the state folder (logs, crash reports) and cache folder. `hadal paths` prints every folder (ADR-004).
  - `HADAL_LOG` (else `RUST_LOG`): log filter in `EnvFilter` syntax, for example `info` or `warn,port_harness=debug`. Default: warnings on stderr, plus `hadal serve`'s stop line (ADR-013); Hadal's own crates at info in the log file.
  - `HADAL_TRACE`: a file for a timeline of a GUI run, to open in Perfetto (ADR-030). About 35 MB for a bench run.
  - `HADAL_TOKENS`: loads a token file from disk instead of the built-in dark set.
  - `HADAL_ADAPTER_DIR`: where `hadal` finds the adapters. The default is the folder `hadal` runs from.
  - `HADAL_APP_DIR`: where `hadal` finds the apps that are programs (`hadal-app-*`). The default is the same.
  - `HADAL_BIN`: the `hadal` that `tide build` starts (or `-hadal PATH`). The default is the one next to `tide`.
- Logs: `<state>/logs/hadal.YYYY-MM-DD.log` and `tide.YYYY-MM-DD.log`, daily, 14 kept; each line starts with the pid. Adapter stdout and stderr go there too, tagged with adapter label and pid. `hadal paths` shows the folder.
- Long frames: a GUI frame of 100 ms or more is one `long frame` line in the log, split by phase. `app.save_frame_times` (palette) writes the last 1,024 frames as CSV (ADR-030).
- `hadal --components`: the component sheet, every shared component in every state, for token review (ADR-002).
- `hadal --gallery DIR`: an image of each section of that sheet, then exit. The `gallery` workflow runs it on pull requests that touch the shell GUI, `design-components`, `design-tokens` or the token file, and lists the sections whose pixels changed in the job summary (#160). To compare two builds by hand: `scripts/gallery-diff BEFORE AFTER OUT`, with both captured on one machine.

## Crates

| Crate | Kind | What it holds |
| --- | --- | --- |
| `design-tokens` | standalone | Typed token structs loaded from TOML. Missing, unknown or malformed tokens are load errors. Has sRGB and linear helpers. |
| `design-components` | standalone | Every shared component state (button, workflow step, number field, layer row, colour picker, graph editor, select, menu, panel, toggle, checkbox, slider, tab, tooltip) resolved from tokens to plain values. Tests: every colour is a token, every required state exists, AA contrast. Generates `docs/component-states.md` (ADR-002). |
| `command-registry` | standalone | `CommandSpec` (id, kind, typed params, shortcut, menu), `CommandSet` (one version per owner, upgrade steps), `Registry` (pins, upgrades, validation, defaults, dispatch), `History` (undo and redo through commands), palette filter, `Shortcut` (`Mod` = Ctrl or Cmd) |
| `pen-input` | standalone | Pen pressure, tilt, rotation and eraser end, read from the system beside the toolkit. Windows only, a beta (#385) |
| `dock-layout` | standalone | Split tree of tabbed panel groups, with move and select operations, saved as TOML |
| `gpu-canvas` | standalone | Tiled image pyramid with mips averaged in linear light, view maths, tile cache with per-frame upload budget, test patterns, benchmark path. Feature `wgpu` adds the renderer. It is on in the crate's own defaults, but the workspace entry turns defaults off, so the core gets no GPU dependency and headless mode stays GPU-free; the shell turns `wgpu` on. |
| `colour-convert` | standalone | Pixels in a file's colour space (ICC profile, PNG colour chunks) to 8-bit sRGB for display, through `moxcms` (ADR-043, #172). Broken colour data is an error, never a panic. |
| `colour-widgets` | standalone | Colour picker (square or wheel), curves and levels, with RGB spaces and a gamut check (ADR-044, #23). Widgets are plain state: input in, a change and shapes out. Feature `wgpu` adds the renderer, on and off as in `gpu-canvas`. |
| `abyss-hadal-app` | suite | What an app is built on (ADR-062): `App`, `Painter`, `PortEngine`, `Images`, the messages between Hadal and an app (`Link`), and the descriptions an app gives of its panels (`panel.rs`), which Hadal draws. `wire` has the same messages as protobuf and both ends of a connection, for an app that is a program of its own (`design-app-interface.md`). It keeps the states of the app's documents and runs its engines. It does not depend on `abyss-hadal-core`. |
| `abyss-hadal-core` | suite | The core's side of the app seam: it names a document's states and never reads them. Documents, UI state, the shell's command set, HCL command files and recipes, `Shell::run` (the single entry point, one dispatch path through one `Context`). No UI toolkit, no app, no port dependency. |
| `abyss-hadal-stub` | suite, app 0 | The stub app behind `App`: `.hstb` files, `StubState`, `stub.invert` / `stub.set_tint` / `stub.clear_tint`, and the stub port's engine (desired-state sync and export). Binary `hadal-app-stub`: the first app that is a program of its own (#311). |
| `abyss-hadal-app-conformance` | suite | Checks an app's program from outside, for the app's own repository too. Binary `app-probe`: an app that crashes or hangs when told (`docs/design-app-interface.md`, #311). |
| `abyss-hadal-shell` | suite, binary `hadal` | iced GUI and headless front end; names no app. It draws the panels the apps describe (`gui/panels.rs`); a control of a kind it does not know is named in the panel, and the rest still works. The GUI turns every action into an `Invocation` for `Shell::submit`, which returns at once; loads and engine calls run off the UI thread as jobs (ADR-012). |
| `port-harness` | standalone | Engine port harness: wire format, supervisor, adapter runtime, tile pool, conformance runner |
| `abyss-hadal-port-stub`, `abyss-hadal-adapter-stub`, `abyss-hadal-port-stub-conformance` | suite | The stub port, its adapter (binary `hadal-adapter-stub`) and its conformance suite |
| `abyss-hadal-port-image`, `abyss-hadal-adapter-image`, `abyss-hadal-port-image-conformance`, `abyss-hadal-port-image-host` | suite | The image codec port (`design-image-port.md`), its adapter (binary `hadal-adapter-image`), its conformance suite, and the host side the shell and apps use |
| `abyss-hadal-tide` | suite, binary `tide` | Workflow orchestrator v0: parse, plan and build HCL workflows against `hadal serve` |
| `abyss-hadal-remora`, `abyss-hadal-remora-cli` | suite, binary `remora` in the second | Asset browser: folder scans, filters, ratings and tags in XMP sidecars (ADR-025) |
| `atomic-file` | standalone | One atomic replace for every file Hadal writes (Tide state, exports, layouts, recipes): random temp name in the same folder, fsync, rename, folder fsync on Unix (archive issue #84). `Pending` hands out the temp file's handle for writers in another process. |
| `abyss-hadal-log` | suite | Directory layout (`Paths`) and log setup for the binaries: stderr plus a daily log file, `HADAL_LOG` filter, panic logging and crash reports, build identity for `--version` (ADR-004, issue #51). Libraries only emit `tracing` events. |

Standalone crates import no suite code, and none depends on iced.

## Shell 0.1 items

| Item (`plan.md`, "Shell first") | Status |
| --- | --- |
| Window and docking: regions, dockable panels, document tabs, saved layouts | Built. All seven regions are present. Panels dock through `pane_grid`: drag a group by its tab bar, resize splits. Document tabs sit above the canvas. Their `×`, a middle click and a right-click menu close them (`doc.close`, `doc.close_others`, #259). `layout.save` writes the layout and it is restored on start. A panel tab can be dragged (issues #7, #70, ADR-019): onto another group's tab bar or the middle of its body to join it (`layout.move_tab`), onto another tab of its own bar to reorder (`layout.reorder_tab`), or onto an edge strip of any group's body to split it there (`layout.split_tab`). A line shows where the tab would land in a bar, and a see-through cover the part of a body it would take (`drop-target`, #171), and a release anywhere else does nothing. A group left empty by a move or split closes and its sibling takes the space. Undocking is #68. In the palette, the `layout.*_tab` commands show pickers (panel titles; groups named by place and their panels, such as "Right, bottom: History, Layers, Queue, Remora"); command files still take panel ids and depth-first group indices. Group indices shift when the tree changes, so a script's `group` can point elsewhere after a layout edit (stable group ids are a follow-up). |
| Design system: dark tokens from a text file on every shared component | Built (2026-12-19). Owner token review passed (2026-12-20): Rihoj reviewed the component sheet and approved it. Every colour, spacing, radius, type size and control size comes from `assets/tokens/dark.toml` (format 3 since ADR-015 added the checkerboard tokens). Every shared component in `design-system.md` resolves its states from tokens in `design-components` (ADR-002), following the canvas's component board; the shell's widgets use it, and `hadal --components` shows all of them. The token values are Claude Design v0, approved as they are. Inter and JetBrains Mono are bundled (2026-12-18). |
| Command registry: typed schema and version; palette, shortcuts, menus and history read from it | Built. The palette also builds a parameter form from the command's schema. |
| History as code: undo and redo through commands; export a session as a recipe | Built. History keeps one stack per document, and recipes are HCL. `recipe.apply` reloads a recipe, and a test shows export then reload gives the same state. |
| Headless mode: same binary, commands from a file or local IPC | Built. File: `hadal run`. Local IPC: `hadal serve` / `hadal send` (versioned protocol in `abyss-hadal-core/src/ipc.rs`); `tide build` drives it, and the gate tests cover it. |
| Workflow orchestrator v0 | Built (2026-12-18): `tide validate`, `plan`, `build`. Sources, ordered steps per file, pause, post-processors, state with content hashes, restart on failure. See `docs/phase-0b-notes.md`, "Workflow orchestrator v0". Pause approval is configurable: one shared approval (default) or one per file. |
| Engine port harness, stub adapter, conformance runner | Built (2026-12-18). Conformance passes end to end on both transports, Windows and WSL2 Linux: 30 cases pass, 2 process-only cases skip in process, 2 measured (32 passed before ADR-017 took "stale revision dropped" off the shared list on 2026-12-20). Wired into the shell: `.hstb` documents open, edit, undo and export through the out-of-process stub engine. macOS passes too, in CI and on a real Mac with the sandbox required (2026-12-22). See `docs/phase-0b-notes.md`, "Port harness" and "Mac run". |
| GPU viewport: 100 MP at 60 fps, plus the linear-light colour pipeline | Built. 100 MP pan and zoom holds vsync at the median and p99 on this machine, with occasional long stalls (numbers in `docs/phase-0b-notes.md`, "GPU viewport"). The first-frames stalls were the render thread building mips; fixed 2026-12-19, with a headless `pan_bench` and stall attribution in `hadal --bench`. Passed (2026-12-20): Rihoj approved the pass line, and RTX run 2 plus five more owner runs meet it ("Pan and zoom without mip stalls"). The colour gate (filtering and blending) passes on a non-sRGB and an sRGB target, on an RTX 5060 Ti and on llvmpipe (WSL2). Pan, wheel zoom and the view menu are commands (`view.pan`, `view.zoom_at`, `view.set`, zoom in and out, fit, actual size). Owner check passed (2026-12-20). |
| CI on three OSes | Built and green (2026-12-19): `.github/workflows/ci.yml` on `AbyssinianSystems/hadal`. REUSE, fmt and clippy, tests (gate tests included) and stub conformance on Linux, Windows and macOS (arm64), headless and workflow smoke, unsigned release binaries as artifacts (kept 14 days). First green run: commit `c6a6203`, run 50450002726. |

## Formats

Settled by ADR-006 (`adr/ADR-006-command-file-recipe-grammar.md`), ADR-007 (versions) and ADR-008 (paths). Command files and recipes share one HCL grammar (`crates/abyss-hadal-core/src/recipe.rs`):

```hcl
hadal {
  required_commands {
    stub = 1
  }
}

recipe {
  format = 2
  source = "../in/photo.hstb"
}

command "stub.set_tint" {
  color = "#FF8800"
}
```

- A command file is a list of `command` blocks, run in order. Relative paths resolve against the file's folder.
- The `hadal` header pins the version of each command set the file uses: `hadal` for the shell's own commands, the app id for an app's. A set used without a pin, or pinned at a version the build does not read, refuses the whole file before anything runs. Tide workflows have the same header.
- A file pinned at an older version is upgraded in memory as it is read (`CommandSet::upgrade`); the file is not changed. What a version bump needs is in ADR-007, "Bumping a version"; the versions so far are in `docs/commands/`.
- A recipe adds the `recipe` header and may hold edit commands only.
- History records each command as validated, with values normalised and defaults filled in. A recipe therefore states every parameter, even if a default changes later.
- `file.open` stores the absolute path in the session. `history.export_recipe` writes `source` and any path parameter relative to the recipe's folder, with `/` separators, and absolute only when no relative form exists, such as across Windows drives (ADR-008, archive issue #29). Moving a recipe without its files breaks it.
- `version` is reserved in a `command` block: there it is an error that points at the header. No command can have a parameter named `version`; the shell panics at start if one does.
- `recipe.apply` upgrades and validates every command before running any, so a bad recipe changes nothing.
- Layout files are TOML (`dock-layout`). Token files are TOML.

## Where the rest is

Read this file for status. Open the other two only for the section an issue touches.

- `docs/phase-0b-deviations.md`: "Deviations and second looks": where the build departs from the design docs, values Claude Design still has to confirm, and viewport notes. New deviations go there.
- `docs/phase-0b-notes.md`: the dated build notes and measurements, one section per piece of work: "Verified on Windows", "Port harness", "GPU viewport" (with "Dirty-tile invalidation", "Pan and zoom without mip stalls", "Upload time budget"), "Stub documents through the engine", "Engine tile path", "App seam", "Engine calls off the GUI thread", "Adapter sandbox and port link hardening", "Crash records and build identity", "Workflow orchestrator v0" and "0.1 gate notes" (hand runs, CI fixes, hands-on findings, "Second looks"). New notes go there, as a new dated section.

Older records cite these sections as `docs/phase-0b-progress.md`, "Section name"; the names did not change, only the file.

## 0.1 gate (2026-12-18)

The gate: "a stub app opens a file, runs one command from the GUI and the same command from a workflow file, and exports, on all three OSes."

Automated (`crates/abyss-hadal-tide/tests/gate.rs`, real processes: `tide`, `hadal`, `hadal-adapter-stub`):
- A workflow (`tide build`, through `hadal serve`) and a command file (`hadal run`, the same `Shell::run` path the GUI's palette, menus and `--run` use) open two stub files, invert, tint and export. The exports are byte-identical, differ from the inputs, and every pixel matches the CPU reference renderer (`abyss-hadal-port-stub-conformance`, `reference::render`, within 1 per channel; issue #57), so a render bug both paths share cannot pass. A second build is all cached.
- A shared pause stops the build until approved, then continues; the approval is remembered.
- A per-file pause lets one approved file through to export while the other waits, then the other.
- A failing step restarts, then fails, and nothing is recorded.

Done for the gate (owner):
- Token review (2026-12-20): passed. Rihoj approved the component sheet (`hadal --components`) with the v0 token values.
- GUI hands-on check (2026-12-20): passed. Rihoj cleared it after the fixes for the hands-on findings: archive issue #113 (archive PR #125), archive issue #114 (archive PR #124) and archive issue #115 (archive PR #126).

Hand runs, the CI fixes, the hands-on findings and the gate's second looks are in `docs/phase-0b-notes.md`, "0.1 gate notes".
