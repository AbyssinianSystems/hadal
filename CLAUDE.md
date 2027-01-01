# CLAUDE.md

Context for Claude Code working in this repo. Read this first. Then read only what the task touches: the issue, the crates it names, and the doc sections and ADRs they point to. Do not read `docs/` or `adr/` end to end.

## What this project is

**Hadal**: a suite of 13 native creative apps that replace Adobe Creative Cloud tools. They share one shell, one dark theme, one interaction model and one automation language, so moving between apps feels like moving between rooms in one house. Each app wraps an existing open source engine behind a port, so the engine can be swapped for another library or a home-built one later.

Owner: Rihoj (James, RB), personally, under the Abyssinian Systems label (not a registered business). The repo is public (BDR-010 in AbyssinianSystems); outside contributions stay closed until Rihoj opens them, then need DCO sign-off (`CONTRIBUTING.md`). `tyrian` is public too (BDR-011); the other app repos stay private until `hadal` depends on them.

Names (chosen 2026-12-22, ADR-055, which lists the old names; the app repos have the new names since 2026-12-23): suite Hadal; apps Tyrian (raster), Dragonfish (photo/RAW), Wrasse (PDF), Ammonite (vector), Moray (video), Humpback (audio), Baleen (layout), Cerata (UI design), Velella (motion), Salp (2D animation), Pteropod (3D texture), Diatom (material graph), Trench (3D staging); services Remora (asset browser) and Tide (workflow engine, `tide plan` / `tide build`). Do not use "AbyssForge": it is a separate existing project.

Status: Phase 0a (toolkit spikes) is closed: iced chosen, results in `docs/phase-0a-results.md`. Licence: GPL-3.0-or-later. Phase 0b (shell 0.1 on iced) is built and its gate has passed; what exists and its status per item is in `docs/phase-0b-progress.md`. The Phase 0c (shell services) gate test passes; what is built and what is left is in `docs/phase-0c-progress.md`.

## Where things are

Docs, by question:
- What are we building, in what order, and what are the gates? `docs/plan.md`
- What is built and its status? `docs/phase-0b-progress.md` (short status file). Dated notes and measurements: `docs/phase-0b-notes.md` (long: open one section, add new work as a new dated section). Departures from design: `docs/phase-0b-deviations.md`. Phase 0c (shell services, export queue): `docs/phase-0c-progress.md`.
- How ready is it, for whom, and what is missing? `docs/scorecard.md` (jobs per kind of user, ranked gaps, speed). Update its row when a change closes a gap.
- How fast must it be? `docs/speed-limits.md` (fixed limits on a weak machine, approved but untested. A feature adds its own, and none is loosened without Rihoj's yes).
- Why was it decided? `adr/` (one file per decision, rules and when to write one in `adr/README.md`). Pre-2026-12-19 decisions: `docs/decisions.md` (frozen table, plus the open questions).
- Automation and workflow files: `docs/workflow-language.md`. Command set versions, one line per bump: `docs/commands/`. Engine ports and IPC (proposed): `docs/design-engine-ports.md`. Image codec port: `docs/design-image-port.md`. Raster port: `docs/design-raster-port.md`. Video port: `docs/design-video-port.md`. Messages between Hadal and an app, and their version rules: `docs/design-app-interface.md`. Raster engine scope and build order: `docs/raster-engine.md`.
- Tokens, window regions, component states: `docs/design-system.md`, `docs/component-states.md`.
- User guides: `docs/guide/` (Markdown whose steps run in Hadal, ADR-038). `scripts/build-guides` builds the site. `docs-site.yml` publishes the latest release's guides to `AbyssinianSystems/hadal-docs`, which is generated: never edit it there (ADR-039).
- Writing a decoder for a format without a public spec: `docs/clean-room.md` first, before opening any source (ADR-065).
- Names and trademark checks: `docs/names.md`. Adobe vs open source: `docs/research.md`. Agreed but unscheduled work: `docs/backlog.md`.
- Issue and PR numbers: plain `#N` is this repo. `archive issue #N` / `archive PR #N` is the private `AbyssinianSystems/hadal-archive` (everything before the repo went public on 2026-12-20).

Crates (`crates/`, root workspace; suite crates are `abyss-hadal-*`, reusable ones have neutral names, `adr/ADR-011-crate-naming.md`). `spikes/` is throwaway Phase 0a code with its own workspace.
- Shell: `abyss-hadal-shell` (iced GUI or headless runner), `abyss-hadal-core` (documents, commands, recipes, saving; no UI toolkit), `abyss-hadal-app` (what an app is built on: its messages, handlers and document states, and how Hadal runs it as a program; never depends on the core), `abyss-hadal-log` (directories, logging), `abyss-hadal-tide` (workflow orchestrator, gate test), `abyss-hadal-remora` (asset browser library: folder scans, XMP sidecars), `abyss-hadal-remora-cli` (its binary, `remora`), `abyss-hadal-guide` (user guides and command reference into a docs site).
- Apps as programs: `abyss-hadal-app-conformance` (checks an app's program from outside; binary `app-probe`, an app that fails when told).
- Apps from other repositories: `apps.toml` pins each to a commit, and `scripts/build-apps` builds them into `target/` next to `hadal`. Run it before the shell's tests. No crate here depends on an app or names one. To ship a change in Tyrian, merge it there, then move its `rev` in `apps.toml`. To try one first: `scripts/build-apps --from tyrian=../tyrian`. Moray works the same way, and needs `scripts/build-ffmpeg` first or it has no engine; `released = false` keeps it out of releases.
- Stub app and port: `abyss-hadal-stub` (app 0; binary `hadal-app-stub`, which Hadal starts), `abyss-hadal-port-stub`, `abyss-hadal-port-stub-conformance`, `abyss-hadal-adapter-stub` (out-of-process fake engine).
- Image codec port (PNG, JPEG, TIFF, WebP): `abyss-hadal-port-image`, `abyss-hadal-adapter-image` (binary `hadal-adapter-image`), `abyss-hadal-port-image-conformance`, `abyss-hadal-port-image-host` (what the shell and apps use).
- Raster port (layers, masks, blend modes, strokes): `abyss-hadal-port-raster`, `abyss-hadal-port-raster-conformance` (suite, reference compositor, fake adapter), `abyss-hadal-adapter-raster` (our engines, `raster-engine` and `brush-engine`, on CPU and GPU; binary `hadal-adapter-raster`).
- Video port (timeline, pictures, sound, export): `abyss-hadal-port-video`, `abyss-hadal-port-video-conformance` (suite, test films, fake adapter), `abyss-hadal-adapter-video` (FFmpeg's libraries with our own timeline; binary `hadal-adapter-video`; empty until `scripts/build-ffmpeg` has run).
- Reusable: `brush-engine` (paints strokes on tiles), `brush-model` (brushes and strokes as data, text and commands), `colour-convert`, `colour-widgets`, `command-registry`, `cpu-pool`, `design-tokens`, `design-components`, `dock-layout`, `gpu-canvas` (the picture, and dashed lines over it), `port-harness`, `atomic-file`, `font-library`, `media-policy`, `pen-input` (pen pressure and tilt from the system, beside iced), `raster-engine`.

Source artifacts (claude.ai, owner only):
- Plan doc: https://claude.ai/artifact/5dYBjuGfdAUF5ZHkXfmPBu
- Design canvas (tokens, shell regions, components): https://claude.ai/artifact/A7fgWfnXtjte3je6nreoak
- Research sheet (Adobe vs open source, pros and cons): https://claude.ai/artifact/6aiBmj753s4F9BfCAd2yZz

The docs in this repo are the source of truth once work starts here. Update them when a decision changes: write a new ADR (superseding the old record where one exists) rather than editing a settled decision.

Org repos (Abyssinian Systems, private):
- `AbyssinianSystems/AbyssinianSystems`: org-level product catalog and Business Decision Records (BDRs). Hadal lives in `products/hadal.md`, `services/` (one file per app and shell service), `governance/product-service-ownership-matrix.md` and `bdr/BDR-007-hadal-native-creative-suite.md`. BDRs are `bdr/BDR-XXX-short-title.md`, sequential, never renumbered; new records start `Draft` and only Rihoj sets `Approved`. Conventional commits.
- `AbyssinianSystems/Contracts`: contracts-first records for cross-system interfaces (spec, metadata, changelog, compatibility matrix, migration guide per version). Hadal has no domain today.

## Working on an issue

The flow and why: ADR-061.

- Branch from `main` and open the pull request against `main`. A fix for the version being finished branches from `release/X.Y` and targets that instead.
- Use a new branch for every work pull request, and don't reuse a name after its pull request merges. If your session was assigned one branch, create another `claude/` branch for the next pull request. This is permission to create and push another branch for the next pull request. It overrides a standing git instruction to restart the same branch.
- Before pushing, run `scripts/preflight`: fmt, clippy and tests for the crates changed since `main` (or the release branch) and the crates that depend on them (`--workspace` to force all). `scripts/install-hooks` makes it a pre-push hook (opt-in). CI runs the whole workspace, so do not repeat that locally.
- The pull request title is a conventional commit and the branch a conventional branch (`feature/`, `bugfix/`, `hotfix/`, `chore/`, or an agent prefix such as `claude/`). `scripts/check-conventions` checks both in CI. Pull requests are squash merged: the title becomes the commit, sets the next version and is the release note, so write it for users and mark a breaking change with `!`.
- Everything on `main` ships in the next version. Merge complete changes, or keep them switched off.
- Turn on auto-merge when the pull request opens. From a cloud session: `gh api -X PUT repos/AbyssinianSystems/hadal/pulls/N/ccr/auto_merge -f merge_method=squash`. Only a merge up uses `merge_method=merge`. Leave auto-merge off on a draft, on a pull request Rihoj has to read, and on one that somebody else opened (Dependabot is fine).
- Open as a draft and wait for Rihoj: a change to `release.yml`, `merge-up.yml`, `docs-site.yml`, `scripts/release`, `scripts/package-release` or `tools/release`; and a pull request that adds or supersedes an ADR, unless Rihoj already made that choice in chat or on a card.
- Never force-push. Never rebase `main` or a release branch. A work branch does not have to be up to date. To resolve a conflict, merge the target branch into it.
- After the merge, check CI on that branch for your commit. If it is red, fix or revert it and tell the coordinator.
- After a fix on `release/X.Y`, follow the pull request that merges it up into `main` until it has merged. If it conflicts or is red, fix it on `merge-up/X.Y` (`docs/releasing.md`, "Merging up"). Never merge `main` into a release branch, and never cherry-pick.
- Do not stack pull requests.
- Put "Closes #N" in the pull request text, or "Part of #N" if it doesn't finish the issue. In a pull request into a release branch too: the merge up repeats it.
- macOS does not run on pull requests. Do not add it. Windows tests run on every pull request and are required.
- Never use `pull_request_target`.
- Only Rihoj starts the `release` workflow. Never run it, cut a release branch, tag, approve or create a GitHub release without Rihoj's explicit word. A dry run needs it too. How it works: `docs/releasing.md`.
- Docs: change a status row in `docs/phase-0b-progress.md` only when an item's status changes. A change that settles nothing new needs no ADR; say so in the PR (the PR template has the checklist).

## Hard rules

- Rust for everything: apps, shell, orchestrator, shared crates.
- Lints are set once in the root `Cargo.toml` (`[workspace.lints]`); every crate has `[lints] workspace = true`. `unsafe` is denied: a file that needs it says `#![allow(unsafe_code)]` at its top and gives each block a `// SAFETY:` comment.
- Shell first. No app work until the shell 0.1 gate passes (`docs/plan.md`, "Shell first").
- 0.1 is internal feasibility testing. Nothing is signed and there are no installers. A 0.x release is a tag, notes and the unsigned CI builds, labelled pre-alpha (ADR-026, ADR-032).
- Apps never call engine libraries directly. Every engine sits behind a port with a conformance test suite. Adapters run out of process by default.
- Every user action is a typed, versioned command in the command registry. The GUI and workflow files drive the same commands. No GUI-only features.
- Every app's edit stack saves and reloads as a plain-text recipe.
- Reusable pieces are standalone crates with no suite imports, toolkit-neutral (draw through wgpu, take input through the suite's own input interface). Nothing is published until the API has held through one app phase.
- Dark theme first. All colours, spacing, type and radius come from the token file. No hard-coded colours in app code.
- Licence: Hadal's own code is GPL-3.0-or-later; docs are CC-BY-SA-4.0. SPDX copyright text is `2026 Abyssinian Systems`. Record each dependency's and engine's licence as you add it. A GPL-3.0-only dependency makes the combined work GPLv3-only; flag any before adding.
- Provenance: follow REUSE. Every file carries SPDX licence and copyright headers, licence texts live in `LICENSES/`, and any code copied from another project (for example from iced) is logged in `PROVENANCE.md` with upstream repo, commit, files, licence and changes. `reuse lint` runs in CI.
- UI toolkit: iced. Accessibility (AccessKit) and wgpu upgrades come later through an iced fork, ours or an existing AccessKit fork, under GPL-3.0-or-later.
- Targets: macOS, Windows, Linux. CI tests Linux and Windows on every pull request. A release is built (unsigned) and tested on all three.
- Org sync: when a product name, app roster, repo layout or product-level posture changes here (`docs/names.md`, `docs/decisions.md`), open a matching PR in `AbyssinianSystems/AbyssinianSystems` (product doc, service entry, matrix row, BDR if the decision is org-level). Mark unconfirmed items `Unverified`. Hadal names intentionally break the `Abyss<Name>` pattern.
- Contracts: any interface that crosses repository or product boundaries (for example the shell-to-app wire protocol once apps move to their own repos) needs an entry in `AbyssinianContracts` `docs/governance/product-scope-catalog.md` and a domain under `contracts/` before it is relied on. Ask before creating one.

## Current next step

Phase 0b, shell 0.1 on iced (`docs/plan.md`, "Shell first"). All buildable 0.1 items are built, the automated gate test (`crates/abyss-hadal-tide/tests/gate.rs`) passes, CI is green on Linux, Windows and macOS, and both owner gate checks (token review, GUI hands-on) passed on 2026-12-20. Open work is the GitHub issues; status per item is in `docs/phase-0b-progress.md`.

Claude Design is working in parallel on token structure, window regions and component specs (`docs/design-system.md`). Component states follow the canvas's "Shared components and states" board through `design-components` (ADR-002); states the board does not show are flagged in `docs/phase-0b-deviations.md`.
