# Hadal plan

As of 2026-12-13. Mirrors the plan doc at https://claude.ai/artifact/5dYBjuGfdAUF5ZHkXfmPBu.

## Goal and constraints

13 creative apps on one shell, with one dark theme, one interaction model and one automation language. Each app wraps an existing open source engine behind a swappable port.

- Dark theme first; light theme derived later from the same tokens.
- GUI design comes from Claude Design, not from this repo's planning.
- Shell first. No app starts until the shell 0.1 gate passes.
- 0.1 is internal feasibility testing, not a release. It proves each engine embeds, performs and runs headless.
- Suite licence: GPL-3.0-or-later (decided 2026-12-17). Each engine and crate is checked against it as it is added.
- Engines are wrapped, never called directly.
- Automation and everything-as-code are core (see `workflow-language.md`).
- Native and fast. macOS, Windows, Linux.

## Name, ownership and business

- Suite name: Hadal, after the deepest ocean zone. Apps use deep-sea names, listed in `names.md`. Ten apps and the asset browser with crowded names were renamed on 2026-12-22 (ADR-055).
- "AbyssForge" is an existing, separate Go project (abuse-signal scoring service). Never use it for the suite.
- Owner: Rihoj personally, under the Abyssinian Systems label. Not a registered business. No entity, bank account or funds until further notice.
- Business goal: keep the project alive and compete with existing creative tools. No open core, no dual licence.
- Money model when funds are allowed: sponsors and grants first, optional paid store builds later. A fiscal host can hold funds without forming a company.
- Contributor terms: DCO, not a CLA.
- Competing means: Adobe file interop after 0.1 (PSD, AI, INDD, Lightroom catalogues), Adobe-style shortcut sets, migration guides, and leading with consistency and automation rather than feature parity.
- Before the repo goes public or accepts outside code: licence and DCO in place. No attorney review (dropped 2026-12-20, BDR-010 in AbyssinianSystems).

## Risks worth watching

- Scope: 13 apps on three operating systems is years of work. Shell-first and feasibility-only 0.1 keep steps small.
- The shared feel comes from the shell, not the theme. Building apps first and theming later gives 13 reskinned apps.
- Automation can swallow the project. Workflow engine v0 stays small: steps, per-file runs, one pause, plan and apply. No conditionals or remote runners yet.
- Several candidate "engines" are whole apps (darktable, Scribus, Inkscape, Kdenlive). Wrap their libraries (LibRaw, HarfBuzz, lib2geom). Every engine pick is a candidate until its spike passes.
- An engine, or a library it loads, may not fit GPL-3.0-or-later. No candidate is ruled out so far, and no GPL-3.0-only part ships (ADR-042). The port layer and its conformance tests keep a replacement cheap.
- Rust has few ready-made pro widgets, so the reusable crates list is real work before apps move.

## Architecture

Layers, top to bottom; each calls only the layer below:

1. GUI shell (windows, docking, tokens, palette, shortcuts) and workflow orchestrator (headless, runs HCL files with plan and apply, policy checks on export). Both send commands.
2. Command API: one typed, versioned command per action. History records commands, so any session saves as code.
3. Apps and shell services: 13 apps plus asset browser, export queue, font manager, generative. No engine code in apps.
4. Engine ports: one stable interface per domain (raster, vector, RAW, timeline, audio, text, PDF, 3D, inference), plus one shared image codec port for reading and writing flat image files (ADR-009).
5. Engine adapters (0.1: our own raster engine (ADR-047); wrap LibRaw, FFmpeg, PDFium and others; separate processes; pass conformance tests). Later: replacement engines (other libraries or home-built) on the same port.

Rules:
- A tool never calls an engine library directly.
- A port is defined by what the tool needs, not by what the first engine offers.
- Each port has a conformance test suite; any adapter or replacement is accepted when it passes.
- Adapters run out of process by default: engine crashes don't take the app down, and swapping an engine touches only the adapter.
- GUI and workflow files drive the same command API.
- One GPU viewport component serves every canvas and timeline.

## Stack

Decided: Rust for apps, shell, orchestrator and shared crates. GPU viewport on wgpu regardless of toolkit.

UI toolkit: iced (decided 2026-12-17 after the Phase 0a spike; results in `phase-0a-results.md`). Our wgpu canvas runs on iced's own device through the `shader` widget; `pane_grid` is the docking base. Accessibility (AccessKit) and wgpu upgrades come later through an iced fork under GPL-3.0-or-later. Slint was equal in feel; GPUI cannot host a wgpu canvas on Windows or macOS; the thin own toolkit did not meet the decision rule.

Licence: GPL-3.0-or-later. Provenance follows REUSE (SPDX headers, `LICENSES/`, `PROVENANCE.md`, `reuse lint` in CI).

## Reusable crates

Where a mature app would pull in a ready-made library and Rust has none, build a standalone crate that can be published later.

| Crate | What it does | Used by |
| --- | --- | --- |
| Dock layout | Dockable, tabbed, saveable panel layouts | Shell |
| GPU canvas | Tiled wgpu viewport for huge images, pan, zoom, overlays | Raster, RAW, vector, layout, 3D |
| Colour widgets | Picker, wheel, curves, levels; colour-managed | All visual apps |
| Timeline widget | Tracks, clips, trimming, keyframe lanes | Video, audio, motion, 2D animation |
| Node graph editor | Nodes, ports, wiring, groups, minimap | Material graph, compositing, workflow view |
| Command registry | Typed versioned commands, palette, undo history, export as recipe | Shell, every app |
| Workflow engine | Packer-style source/build/post-processor model, plan/apply/state, HCL front end | Orchestrator |
| Media policy engine | Rules checked against image, audio, video, PDF outputs | Export queue |
| Port harness | Out-of-process adapter pattern and conformance test runner | Every engine adapter |
| Design tokens | Load, validate, hot-reload token files | Shell |

Rules:
- A crate never imports suite code. Suite concepts move into the crate or become traits.
- UI crates are toolkit-neutral: draw through wgpu, take input through the suite's own small input interface.
- Nothing is published until the API has held through one app phase. The crate publishing licence is still open (`decisions.md`).
- Fixes to upstream crates (e.g. hcl-rs) go upstream as PRs, not private forks.
- Publishing creates support work. Publish only crates worth maintaining.

## Shell first

Shell 0.1 must prove:
- Window and docking: the named regions, dockable panels, document tabs, saved layouts.
- Design system: dark token set from Claude Design loaded from a text file, applied to every shared component.
- Command registry: every action registered with a typed schema and version; palette, shortcuts, menus and history read from it.
- History as code: undo/redo through commands; history panel exports a session as a recipe file.
- Headless mode: the same binary runs with no window and executes commands from a file or local IPC.
- Workflow orchestrator v0: parses one workflow file, prints a plan, applies it against the headless shell with a stub app.
- Engine port harness: the port pattern, one stub adapter out of process, the conformance runner.
- GPU viewport: pans and zooms a 100-megapixel image at 60 fps.
- Builds: CI produces unsigned builds for macOS, Windows, Linux on every merge to `main`.

Gate: a stub app opens a file, runs one command from the GUI and the same command from a workflow file, and exports, on all three OSes.

## App roster

13 apps carry 21 Adobe products: 6 fold in as workspaces, 4 become shell services (asset browser, export queue, font manager, generative). Cut: Web editor (Dreamweaver), Structured docs (FrameMaker). Names are working names.

Names of apps and services: see `names.md`.

| # | App | Replaces | Folded in | Candidate engine | 0.1 feasibility goal | Phase |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | Raster editor | Photoshop | Paint (Fresco) | Own Rust engine on CPU and GPU (ADR-047) | The full engine in `raster-engine.md`: layers, blend modes, brushes, selection, adjustments and filters, on CPU and GPU, with the device chosen by the user; PNG/JPEG/TIFF export; colours follow the file's ICC profile (wide-gamut display is 0.2, ADR-043); pressure brushes | 1 |
| 2 | Photo library and RAW | Lightroom Classic | | rawler, then LibRaw; developing is our own (ADR-066) | Import folder, rate, develop exposure/WB/crop; edits in text sidecars; batch export headless | 1 |
| 3 | PDF tool | Acrobat Pro | | PDFium, qpdf, Tesseract | View, merge, split, reorder, annotate, fill forms, OCR | 1 |
| 4 | Vector editor | Illustrator | Quick design (Express) | Skia, lib2geom | Shapes, pen, booleans, text, SVG open/save, PDF export; templates, resize presets | 2 |
| 5 | Video editor | Premiere Pro | | FFmpeg, our own timeline (ADR-067) | 2 video + 2 audio tracks, cut, trim, crossfade, H.264 export; timeline as OpenTimelineIO | 2 |
| 6 | Audio editor | Audition | | FFmpeg, libsndfile, RNNoise | Record, multitrack, fades, gain, noise reduction, loudness normalise; WAV/FLAC/MP3 | 2 |
| 7 | Page layout | InDesign | Story editor (InCopy) | HarfBuzz, FreeType, ICU, Skia PDF | Threaded text frames, styles, image frames, PDF export; text-only editing view | 3 |
| 8 | UI design | Adobe XD | | Vector editor core | Artboards, components, click-through prototype, token export | 3 |
| 9 | Motion and compositing | After Effects | | Skia, FFmpeg | Keyframed layers, text, five effects, render via export queue | 4 |
| 10 | 2D animation | Animate | Performance animation (Character Animator) | Skia, Rhubarb Lip Sync | Frame-by-frame, onion skin, tweens, MP4/GIF; lip sync from audio | 4 |
| 11 | 3D texture paint | Substance 3D Painter | | Filament viewport, our brush engine (ADR-047), glTF | Paint PBR channels on UV mesh, layers, export maps | 5 |
| 12 | Material graph | Substance 3D Designer | | GPU shader graph, MaterialX, OpenImageIO | 20 nodes, 3D preview, export PBR maps | 5 |
| 13 | 3D staging | Dimension | | Cycles, glTF | Place models, materials, HDRI light, camera, render a still | 5 |

Note: candidate engines are mostly C/C++ libraries. Each needs Rust bindings or an out-of-process adapter; the spike for each app confirms which.

Every app's 0.1 also passes: runs headless, edit stack saves as text recipe, commands appear in the palette, engine behind a port that passes conformance tests.

Non-goals for every 0.1: public release, installers and signing, plugin systems, cloud sync, collaboration, Adobe native file import beyond flattened PSD.

## Phases

1. Phase 0a, spikes: Slint, GPUI, iced, thin own toolkit on the same slice; 100 MP wgpu viewport; out-of-process IPC latency; hcl-rs parsing a Packer-style workflow file. Gate: toolkit chosen with numbers.
2. Phase 0b, shell 0.1: everything in "Shell first", plus the viewport colour pipeline: the GPU canvas filters and blends in linear light on the chosen toolkit, whatever surface format the toolkit picks (spike 1 found iced and Slint filtering in gamma space). Gate: stub app passes on all three OSes, and a colour test image matches the source within tolerance.
3. Phase 0c, shell services: asset browser, export queue as workflow runner, font manager, watch-folder triggers, policy checks on export. Gate: a watch folder starts a workflow that exports through a policy.
4. Phase 1, image core: the shared image codec port first (ADR-009), then Raster editor, Photo library and RAW, PDF tool. Gate: a workflow file develops a folder of RAWs, retouches them in the raster editor and exports, headless and from the GUI.
5. Phase 2, vector and time: Vector editor, Video editor, Audio editor. Gate: a timeline app passes the same feel checklist as a canvas app.
6. Phase 3, layout and generative: Page layout, UI design, generative service. Gate: vector and raster files place into a layout and a workflow exports it as PDF.
7. Phase 4, motion: Motion and compositing, 2D animation.
8. Phase 5, 3D: 3D texture paint, Material graph, 3D staging.
9. After the 0.1 round: recheck the licences of the engines that ship (ADR-042), and plan replacements for any engine it rules out before any public release.

### Order of work since 2026-12-31

The phases above group the apps. The work goes in this order:

1. Tyrian test build for people to try (`tyrian` issue #8). Beside it, the engine spikes for Moray, the video editor (`moray` issue #2), and Dragonfish, the photo library and RAW app (`dragonfish` issue #2).
2. The app split: apps run as programs of their own (ADR-062, issues #308 to #312). It starts now, and it is a gate.
3. After the gate: Moray and Dragonfish side by side, ahead of the PDF tool. Dragonfish and Tyrian work towards the Phase 1 gate (issue #20): a workflow develops a folder of RAWs, retouches them and exports.

Gate: Tyrian runs as its own program (#312). It does since 2026-12-31. The gate is open until Rihoj accepts the brush delay on a real graphics card, which has been measured without the window only (`docs/raster-engine.md`). Until then no new app is built, so that none is built twice. Not blocked: engine spikes, engine ports, shared widgets such as the timeline (#24), and work on Tyrian.

Every app's 0.1 gate:
- Uses only shell regions and shared components; passes the feel checklist.
- Open-to-export path works in GUI and headless on all three OSes.
- Edit stack saves and reloads as a text recipe.
- Engine behind a port whose adapter passes conformance tests.

Claude Design runs in parallel with Phase 0a. Shell plumbing (registry, headless, orchestrator, port harness, CI) needs no design. Token structure and region layout are needed before the token loader and dock crate. Shared components wait for component specs. The shell 0.1 gate needs Claude Design's dark tokens, not placeholders.

## Handoff packet per build unit

For each Claude Code build unit:
- Brief: purpose, 0.1 feasibility goal, non-goals.
- Engine port spec for its domain and the adapter target.
- Shell version it builds against.
- Command schema: every command it registers, with parameters.
- Recipe format for its edit stack.
- Design spec for its regions from Claude Design.
- Acceptance checklist: the 0.1 gate items.
- Test files: sample inputs, expected exports, one workflow file that drives it headless.

Order: spikes, shell 0.1, workflow orchestrator v0, port harness, shell services, Tyrian, the app split (a gate, see "Order of work since 2026-12-31"), then the other apps.
