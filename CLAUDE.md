# CLAUDE.md

Context for Claude Code working in this repo. Read this first, then the files under `docs/`.

## What this project is

**Hadal**: a suite of 13 native creative apps that replace Adobe Creative Cloud tools. They share one shell, one dark theme, one interaction model and one automation language, so moving between apps feels like moving between rooms in one house. Each app wraps an existing open source engine behind a port, so the engine can be swapped for another library or a home-built one later.

Owner: Rihoj (James, RB), personally, under the Abyssinian Systems label (not a registered business). The repo is public (BDR-010 in AbyssinianSystems); outside contributions stay closed until Rihoj opens them, then need DCO sign-off (`CONTRIBUTING.md`). App repos stay private until `hadal` depends on them.

Names (working, pending trademark checks): suite Hadal; apps Cuttle (raster), Lantern (photo/RAW), Seal (PDF), Ammonite (vector), Current (video), Sonar (audio), Strata (layout), Reef (UI design), Drift (motion), Medusa (2D animation), Octo (3D texture), Diatom (material graph), Trench (3D staging); services Harbor (asset browser) and Tide (workflow engine, `tide plan` / `tide build`). Do not use "AbyssForge": it is a separate existing project.

Status: Phase 0a spikes run on Windows and WSL2 (results in `docs/phase-0a-results.md`); macOS and bare-metal Linux runs dropped on 2026-12-20, since the toolkit is already chosen. Toolkit chosen: iced. Licence: GPL-3.0-or-later. Phase 0b (shell 0.1 on iced) in progress: first slice built (tokens, command registry, history and recipes, headless command files, iced window with regions, docking, palette, menus) the GPU viewport slice (`gpu-canvas`, linear-light colour gate), the engine port harness (`port-harness`, stub port, adapter and conformance), stub documents through the out-of-process engine with `file.export`, headless local IPC (`hadal serve` / `hadal send`), workflow orchestrator v0 (`tide`), the app seam from ADR-003 (`App` trait in core, stub as app 0 in `abyss-hadal-stub`, one command dispatch path) and CI on Linux, Windows and macOS (green); progress in `docs/phase-0b-progress.md`.

## Where things are

- `docs/plan.md`: the full plan: constraints, architecture, roster, phases, gates.
- `adr/`: Architecture Decision Records, one file per decision (`ADR-XXX-short-title.md`), per the Abyssinian Systems ADR/BDR practice. Every new decision gets one; rules in `adr/README.md`.
- `docs/decisions.md`: decisions settled before 2026-12-19 (frozen table, rows only marked superseded) and the open questions list.
- `docs/workflow-language.md`: the automation and as-code design, HCL workflow syntax, state model.
- `docs/design-system.md`: dark tokens, window regions, shared component states.
- `docs/names.md`: the single list of product names, why each was chosen, and trademark check status.
- `docs/research.md`: Adobe tools vs open source counterparts, pros and cons summary.
- `docs/phase-0b-progress.md`: shell 0.1 status per gate item, how to run `hadal`, formats, deviations.
- Issue and PR numbers: plain `#N` (or `issue #N`) is this repo. `archive issue #N` / `archive PR #N` is the private `AbyssinianSystems/hadal-archive`, which holds every PR and closed issue from before the repo went public on 2026-12-20 (open issues were copied here; map in the archive's "Moved to" comments).
- `docs/phase-0c-progress.md`: Phase 0c (shell services) status: export queue.
- `docs/backlog.md`: agreed work that is not scheduled yet, with when to come back to each item.
- `crates/`: the real crates (root workspace). Suite crates are `abyss-hadal-*`; standalone reusable crates have neutral names (rules in `adr/ADR-011-crate-naming.md`). `spikes/` is Phase 0a throwaway code with its own workspace.
- `docs/design-engine-ports.md`: proposed engine port and out-of-process IPC design (harness, transport, lifecycle, latency budgets, conformance). Not settled until accepted and spike 2 confirms the numbers.

Source artifacts (claude.ai, owner only):
- Plan doc: https://claude.ai/artifact/5dYBjuGfdAUF5ZHkXfmPBu
- Design canvas (tokens, shell regions, components): https://claude.ai/artifact/A7fgWfnXtjte3je6nreoak
- Research sheet (Adobe vs open source, pros and cons): https://claude.ai/artifact/6aiBmj753s4F9BfCAd2yZz

The docs in this repo are the source of truth once work starts here. Update them when a decision changes: write a new ADR (superseding the old record where one exists) rather than editing a settled decision.

Org repos (Abyssinian Systems, private):
- `AbyssinianSystems/AbyssinianSystems`: org-level product catalog and Business Decision Records (BDRs). Hadal lives in `products/hadal.md`, `services/` (one file per app and shell service), `governance/product-service-ownership-matrix.md` and `bdr/BDR-007-hadal-native-creative-suite.md`. BDRs are `bdr/BDR-XXX-short-title.md`, sequential, never renumbered; new records start `Draft` and only Rihoj sets `Approved`. Conventional commits.
- `AbyssinianSystems/Contracts`: contracts-first records for cross-system interfaces (spec, metadata, changelog, compatibility matrix, migration guide per version). Hadal has no domain today.

## Hard rules

- Rust for everything: apps, shell, orchestrator, shared crates.
- Shell first. No app work until the shell 0.1 gate passes (`docs/plan.md`, "Shell first").
- 0.1 is internal feasibility testing. Nothing is released, signed or packaged for the public.
- Apps never call engine libraries directly. Every engine sits behind a port with a conformance test suite. Adapters run out of process by default.
- Every user action is a typed, versioned command in the command registry. The GUI and workflow files drive the same commands. No GUI-only features.
- Every app's edit stack saves and reloads as a plain-text recipe.
- Reusable pieces are standalone crates with no suite imports, toolkit-neutral (draw through wgpu, take input through the suite's own input interface). Nothing is published until the API has held through one app phase.
- Dark theme first. All colours, spacing, type and radius come from the token file. No hard-coded colours in app code.
- Licence: Hadal's own code is GPL-3.0-or-later; docs are CC-BY-SA-4.0. SPDX copyright text is `2026 Abyssinian Systems`. Record each dependency's and engine's licence as you add it. A GPL-3.0-only dependency makes the combined work GPLv3-only; flag any before adding.
- Provenance: follow REUSE. Every file carries SPDX licence and copyright headers, licence texts live in `LICENSES/`, and any code copied from another project (for example from iced) is logged in `PROVENANCE.md` with upstream repo, commit, files, licence and changes. `reuse lint` runs in CI.
- UI toolkit: iced. Accessibility (AccessKit) and wgpu upgrades come later through an iced fork, ours or an existing AccessKit fork, under GPL-3.0-or-later.
- Targets: macOS, Windows, Linux. CI builds all three on every merge (unsigned).
- Org sync: when a product name, app roster, repo layout or product-level posture changes here (`docs/names.md`, `docs/decisions.md`), open a matching PR in `AbyssinianSystems/AbyssinianSystems` (product doc, service entry, matrix row, BDR if the decision is org-level). Mark unconfirmed items `Unverified`. Hadal names intentionally break the `Abyss<Name>` pattern.
- Contracts: any interface that crosses repository or product boundaries (for example the shell-to-app wire protocol once apps move to their own repos) needs an entry in `AbyssinianContracts` `docs/governance/product-scope-catalog.md` and a domain under `contracts/` before it is relied on. Ask before creating one.

## Current next step

Phase 0b, shell 0.1 on iced (`docs/plan.md`, "Shell first"). All buildable 0.1 items are built; the automated gate test (`crates/abyss-hadal-tide/tests/gate.rs`) passes on Windows and WSL2. CI is green on Linux, Windows and macOS (`AbyssinianSystems/hadal`). Both owner gate checks passed on 2026-12-20: the token review and the GUI hands-on check (after the fixes for archive issues #113, #114 and #115). Inter and JetBrains Mono are bundled; pause approval is configurable (shared by default, or per file). Status per item in `docs/phase-0b-progress.md`, "0.1 gate".

Nothing is open from Phase 0a. The macOS and bare-metal Linux runs of spikes 1 and 2 were dropped by Rihoj on 2026-12-20: iced is already chosen, and CI runs the real crates on all three OSes. The dirty-tile upload measurement is done on Windows and macOS (`docs/phase-0b-progress.md`, "Dirty-tile invalidation").

Claude Design is working in parallel on token structure, window regions and component specs (see `docs/design-system.md`). Component states follow the canvas's "Shared components and states" board through `design-components` (ADR-002); states the board does not show are flagged in `docs/phase-0b-progress.md`.
