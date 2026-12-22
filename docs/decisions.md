# Decisions

Decisions settled up to 2026-12-18. From 2026-12-19 every decision is a per-file ADR in `adr/` (see `adr/README.md`). This table is frozen: rows change only to mark them superseded by an ADR. Open questions below stay here until an ADR settles them.

## Settled

| Date | Decision | Reason |
| --- | --- | --- |
| 2026-12-13 | Wrap existing open source engines behind ports; replace later with other libraries or home-built engines | Fastest path to working apps while keeping engines swappable |
| 2026-12-13 | 13 apps; 6 Adobe products fold in as workspaces, 4 become shell services | Cuts duplicate engines and app count from 23 |
| 2026-12-13 | Cut Web editor (Dreamweaver) and Structured docs (FrameMaker) | VS Code already beats any 0.1 web editor; structured docs audience too small |
| 2026-12-13 | Shell first; no app starts before the shell 0.1 gate | The shared feel lives in the shell |
| 2026-12-13 | 0.1 is internal feasibility only, not released | Lets licence and packaging wait |
| 2026-12-13 | Licence chosen after the 0.1 round; it decides which engines are replaced (superseded 2026-12-17) | Avoids blocking feasibility on licence analysis |
| 2026-12-13 | Automation and everything-as-code are a core constraint | Owner's priority; every action is a command, every edit stack is text |
| 2026-12-13 | Workflow files use HCL syntax with the suite's own schema; a suite-owned grammar later if HCL limits show up | No parser to invent; parser maps HCL into the suite's own model so a new grammar only needs a new parser |
| 2026-12-13 | Workflow structure follows Packer: source, build (steps like provisioners), post-processor | Owner likes Packer's model; reusable sources, ordered steps, chained outputs |
| 2026-12-13 | Orchestrator written in the apps' language | One language across the codebase |
| 2026-12-13 | Rust for apps, shell, orchestrator, shared crates | Owner's choice; native speed, safety; hcl-rs exists |
| 2026-12-13 | Reusable pieces built as standalone, publishable crates | Fill Rust ecosystem gaps and contribute back |
| 2026-12-13 | UI crates are toolkit-neutral (wgpu drawing, suite input interface) | Keeps a later toolkit switch or own toolkit cheap |
| 2026-12-13 | Thin own toolkit is a Phase 0a candidate, not the plan | Toolkits are mostly text editing, IME, accessibility, platform glue; building one delays apps |
| 2026-12-13 | Claude Design works in parallel with Phase 0a | Spikes and plumbing need no design; tokens and regions needed before the shell 0.1 gate |
| 2026-12-13 | Business goal: keep the project alive and compete with existing tools | Owner's choice; rules out open core and dual licensing |
| 2026-12-13 | Money model when allowed: sponsors and grants, optional paid store builds; fiscal host for funds | Fits a project-sustaining goal without forming a company |
| 2026-12-13 | Contributor terms: DCO, not CLA | No relicensing or commercial licences planned |
| 2026-12-13 | Owner: Rihoj personally under the Abyssinian Systems label; no entity, no funds for now | Abyssinian Systems is not a registered business; owner does not want monetary assets now |
| 2026-12-13 | Repo stays private, no outside contributions, until licence and DCO are in place (superseded 2026-12-20 by BDR-010 in AbyssinianSystems: repo public, contributions still closed) | Avoids IP ambiguity while the licence is deferred |
| 2026-12-13 | Suite name: Hadal | Deep-sea theme, one word, no clash with Abyssinian Systems products; AbyssForge rejected because an existing project uses it |
| 2026-12-13 | Deep-sea working names for apps and services (see names.md) | Owner's preference; consistent identity |
| 2026-12-13 | Adobe file interop, Adobe-style shortcuts and migration guides move into post-0.1 work | Needed to compete; users can't switch with trapped files |
| 2026-12-17 | Licence: GPL-3.0-or-later | Owner's choice; copyleft suits a project-sustaining competitor; most copyleft candidate engines can stay |
| 2026-12-17 | UI toolkit: iced | Canvas runs on iced's own wgpu device with no copy, vsync-off headroom, built-in pane_grid docking, MIT; Slint felt the same in hands-on testing; GPUI cannot host a wgpu canvas on Windows or macOS |
| 2026-12-17 | iced accessibility and wgpu upgrades handled later through an iced fork (ours or an existing AccessKit fork) | iced 0.14 has no AccessKit and is pinned to wgpu 27 |
| 2026-12-17 | Imported code tracked with REUSE: SPDX headers, LICENSES/, PROVENANCE.md, `reuse lint` in CI | Clear provenance for MIT code taken from iced and others |
| 2026-12-17 | Viewport colour pipeline (linear-light filtering) moves into Phase 0b | Spike 1 found iced and Slint filtering in gamma space |
| 2026-12-18 | Suite crates prefixed `abyss-hadal-`; one git repo at the root (repo part superseded 2026-12-19 by [ADR-001](../adr/ADR-001-repo-per-app.md)) | Owner's choice; spike crates' empty nested repos removed |
| 2026-12-18 | In-process engine exceptions allowed only under the `design-engine-ports.md` 3.6 criteria: the class misses its budget out of process after shared memory, coalescing and batching; same port trait with an in-process transport; the crash-isolation loss recorded here | Owner accepted the proposal. Likely first case: live audio monitoring |
| 2026-12-18 | Adapter sandbox for 0.1: enforce granted paths only, scrubbed environment, per-adapter temp dir, memory and process limits; network and out-of-grant folder access declared and logged, not blocked. Per-OS sandboxes later, each with a spike (declared-only clause superseded 2026-12-20 by [ADR-014](../adr/ADR-014-adapter-sandbox.md)) | Owner accepted `design-engine-ports.md` 3.8 |
| 2026-12-18 | Pixel tiles are host-owned in shared memory; adapters write copy-on-write into fresh tiles and committed tiles are mapped read-only in the adapter. The pool needs a budget and disk eviction | Owner accepted `design-engine-ports.md` 3.4: crash safety for painted work over memory cost |
| 2026-12-18 | Wire format for 0.1: Rust types, serde, compact binary codec; every connection opens with magic bytes, protocol version and a build-time schema hash, and a mismatch closes it with a clear error | Owner accepted `design-engine-ports.md` 3.10. Revisit if adapters are ever built outside the repo |
| 2026-12-18 | Viewport pixels in Phase 0b: built-in test images (`doc.new_test`) plus PNG decoding inside the shell core, marked temporary (exit clause superseded 2026-12-20 by [ADR-009](../adr/ADR-009-image-codec-port.md)) | Owner's choice ("both"). File decoding belongs behind an engine port; the PNG path goes when the stub adapter lands |
| 2026-12-18 | Pauses in per-file runs: configurable per pause, `approval = "shared"` (default: one approval continues every file) or `"per_file"` (each file approved on its own; approved files continue and export, the rest wait) | Owner's choice. Shared suits a batch reviewed as a set; per file suits files that need their own sign-off |
| 2026-12-18 | Copyright holder in SPDX headers: Abyssinian Systems; docs (`docs/`, `CLAUDE.md`, `PROVENANCE.md`) under CC-BY-SA-4.0, code stays GPL-3.0-or-later | Owner's choice. The label is not a registered business, so who holds the rights in law is a question for the attorney review |
| 2026-12-19 | `tide build` runs a build with no pause file by file: one document open at a time, each recorded and closed before the next opens. Builds with pauses keep running segment by segment | Owner approved. Peak memory stays flat with batch size; output and state unchanged; log lines group per file |

## Open

- [x] ~~Build capacity: who builds besides Claude Code, hours per week. Sets dates.~~ Dropped 2026-12-20 by Rihoj (#33): one developer, no schedule commitment.
- [x] File formats: own project formats, or open standards (OpenRaster, SVG, OpenTimelineIO, PDF). Settled by `adr/ADR-045-document-history-and-native-formats.md`: own formats, with open standards for import and export.
- [ ] Name checks: domains, registries and trademarks for Hadal and each app name before going public.
- [x] ~~Attorney review of ownership before the repo goes public or any funds arrive.~~ Dropped 2026-12-20 by Rihoj (BDR-010 in AbyssinianSystems).
- [x] Engine licence review under GPL-3.0-or-later: list any GPL-3.0-only or incompatible engines and crates. Settled by `adr/ADR-042-engine-licences.md`.
- [ ] Crate publishing licence: same as the suite, or permissive for reuse.
- [x] Command file and recipe format: one HCL grammar for both, as built in Phase 0b. Settled by `adr/ADR-006-command-file-recipe-grammar.md`; versioning (issue #69) and source paths (archive issue #29) still open.

## Toolkit decision rule

Pick a ready toolkit unless the spike shows we'd build most of the visible UI ourselves and the thin toolkit already handles text editing, IME and accessibility acceptably. Even then, switch after Phase 1.

## Risks

- An engine fails its spike or the licence rules it out: the port keeps the app design unchanged while another is tried.
- A port leaks engine details so a replacement can't slot in: conformance tests catch this.
- Out-of-process engines add latency on live previews: Phase 0a measures it.
- The workflow language grows faster than the apps: v0 scope is fixed in `workflow-language.md`.
- Three OSes triple testing work: shell 0.1 automates builds on all three first.
- hcl-rs expression evaluation is basic: the workflow engine parses with hcl-rs and evaluates step references in its own model; fixes go upstream.
- C/C++ engines need Rust bindings or out-of-process adapters: each app's spike confirms which.
