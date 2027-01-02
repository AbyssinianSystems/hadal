# Architecture Decision Records

Hadal's decisions, one file each, following the Abyssinian Systems ADR/BDR practice (`AbyssinianSystems/AbyssinianSystems` README, "BDR Rules" and "Decision Hygiene"), laid out like Bastion and AbyssLedger (`adr/ADR-XXX-short-title.md`). Business decisions for the whole label go to BDRs in that repo; cross-repo interfaces go to `AbyssinianSystems/Contracts`.

Rules:
- File name: `ADR-XXX-short-title.md`, `XXX` zero-padded and sequential. Never renumber.
- Status: `Draft`, `Approved`, `Superseded`, `Deprecated`.
- Each record has: status, decision date, owners and approvers, context, decision, consequences and tradeoffs, open questions, related records.
- A superseded record names the record that replaces it, and the replacement names what it supersedes.
- Write an ADR only when undoing the decision would be expensive (ADR-061). Otherwise say in the pull request that it settles nothing new. Decisions settled before 2026-12-19 stay as rows in `docs/decisions.md`; that table is frozen except for marking a row superseded and pointing to the ADR that replaced it. Open questions stay in `docs/decisions.md`, "Open", until settled by an ADR.

| ADR | Title | Status |
| --- | --- | --- |
| [ADR-001](ADR-001-repo-per-app.md) | One repo per app; shell and services stay in hadal | Approved |
| [ADR-002](ADR-002-component-state-table.md) | Shared component states as a toolkit-neutral table from tokens | Approved (open question on extrapolated states settled by ADR-018) |
| [ADR-003](ADR-003-app-link-model.md) | Apps link into one suite binary through an app trait | Superseded by ADR-062 |
| [ADR-004](ADR-004-logging-foundation.md) | Logging through tracing, one directory layout, adapter output in the host log | Approved (stderr default superseded by ADR-013) |
| [ADR-005](ADR-005-port-engine-placement.md) | A port's host-side engine lives outside the port crate | Approved |
| [ADR-006](ADR-006-command-file-recipe-grammar.md) | Command files and recipes share one HCL grammar | Approved |
| [ADR-007](ADR-007-provider-style-command-versions.md) | Command versions are pinned once per command set, provider style | Approved (built 2026-12-22; which header Tide sends amended by ADR-035) |
| [ADR-008](ADR-008-recipe-paths-relative.md) | Recipes name files relative to the recipe | Approved |
| [ADR-009](ADR-009-image-codec-port.md) | Image file decoding moves to a shared image codec port; PNG stays in the core until it lands | Approved (landed 2026-12-22, engine choice in ADR-031) |
| [ADR-010](ADR-010-fit-caps-at-actual-size.md) | Fit never enlarges past 100% | Approved |
| [ADR-011](ADR-011-crate-naming.md) | Crate and binary naming | Approved |
| [ADR-012](ADR-012-async-command-completion.md) | Engine work runs off the caller's thread and completes as jobs | Approved |
| [ADR-013](ADR-013-serve-stop-line-on-stderr.md) | hadal serve says why it stopped, on stderr by default | Approved |
| [ADR-014](ADR-014-adapter-sandbox.md) | Adapters run in an OS sandbox and get user files as granted handles | Approved |
| [ADR-015](ADR-015-canvas-checkerboard.md) | Checkerboard behind transparent pixels, from tokens | Approved |
| [ADR-016](ADR-016-refused-edits.md) | A refused edit rolls back in scripts and stays, flagged, in the GUI | Approved |
| [ADR-017](ADR-017-stale-replies-host-side.md) | Stale replies are dropped by the host, not checked against adapters | Approved |
| [ADR-018](ADR-018-component-states-confirmed.md) | Filled-in component states are confirmed and the canvas follows the table | Approved |
| [ADR-019](ADR-019-tab-drag-commands.md) | Panel tabs reorder, join and split by drag through three layout commands | Approved |
| [ADR-020](ADR-020-export-queue-store.md) | The export queue is a plain-text store in the state folder, run by its own process | Approved |
| [ADR-021](ADR-021-macos-unsigned-at-first-alpha.md) | macOS ships unsigned at the first public alpha | Approved |
| [ADR-022](ADR-022-approvals-bound-to-content.md) | A pause approval covers the content it was given for | Approved |
| [ADR-023](ADR-023-queue-panel-reads-the-store.md) | The Queue panel reads the store and never starts or probes a runner | Approved |
| [ADR-024](ADR-024-font-library.md) | Fonts come from one exact-match index, read in process | Approved |
| [ADR-025](ADR-025-harbor-sidecars-no-index.md) | Harbor reads folders live and keeps ratings and tags in XMP sidecars | Approved |
| [ADR-026](ADR-026-releases-and-conventions.md) | Releases run semantic-release by hand; commits and branches follow the conventions | Approved (no-binaries clause superseded by ADR-032; commit check, version bump and merging by ADR-060) |
| [ADR-027](ADR-027-watch-folders.md) | The queue runner watches folders and runs each batch on its own | Approved |
| [ADR-028](ADR-028-serve-handshake-and-engine-keys.md) | hadal serve opens with a versioned handshake, answers in JSON, and its build is in Tide's cache key | Approved (protocol version, result fields and key format amended by ADR-035) |
| [ADR-029](ADR-029-engine-tile-path.md) | Engine tiles are canvas-sized, cross in a small pool, and edits report what they changed | Approved (open question on earlier output settled by ADR-048) |
| [ADR-030](ADR-030-frame-watchdog.md) | The frame watchdog is always on and times wgpu through its own profiling scopes | Approved |
| [ADR-031](ADR-031-image-codec-engine.md) | The image codec port uses Rust crates and keeps each file's pixel depth | Approved (open question on untagged float files settled by ADR-043) |
| [ADR-032](ADR-032-unsigned-builds-on-releases.md) | Releases carry the unsigned CI builds | Approved (where the builds come from superseded by ADR-060) |
| [ADR-033](ADR-033-export-policies.md) | An export reaches its path only after its policies pass | Approved |
| [ADR-034](ADR-034-release-branch-and-merge-queue.md) | Work merges through a queue into release/next; macOS gates only the merge into main | Superseded by ADR-060 |
| [ADR-035](ADR-035-tide-pins-its-own-commands.md) | Tide pins the commands it writes itself, and results carry no version | Approved |
| [ADR-036](ADR-036-shared-cpu-pool.md) | One CPU pool with strict priorities, and one port runtime | Approved |
| [ADR-037](ADR-037-step-files.md) | Step files drive screenshots, and what only a screenshot needs is not a command | Approved |
| [ADR-038](ADR-038-guides-and-docs-site.md) | User guides are Markdown whose steps run, built into a site with mdBook | Approved |
| [ADR-039](ADR-039-docs-site-repo.md) | The docs site is published from its own repo, hadal-docs, by a GitHub App | Approved (private key and environment superseded by ADR-040; publishing from `main` by ADR-061) |
| [ADR-040](ADR-040-docs-app-workload-federation.md) | The docs App trusts the workflow's identity instead of a stored key | Approved |
| [ADR-041](ADR-041-linux-glibc-floor.md) | Linux binaries are built on ubuntu-24.04 and CI enforces glibc 2.39 as the floor | Approved |
| [ADR-042](ADR-042-engine-licences.md) | Engines ship without GPL-3.0-only parts | Approved (shipping GEGL superseded by ADR-047) |
| [ADR-043](ADR-043-colour-pipeline-scope.md) | Cuttle 0.1 honours a file's colour profile; wide-gamut display is 0.2 | Approved (open question on HDR PNGs settled by ADR-053) |
| [ADR-044](ADR-044-colour-widgets.md) | Colour widgets are plain state that returns shapes, and always know their colour space | Approved |
| [ADR-045](ADR-045-document-history-and-native-formats.md) | History is saved only in Hadal's own file formats | Approved (container and journal settled by ADR-056; paths in timeline files allowed by ADR-070; autosave not built) |
| [ADR-046](ADR-046-board-intake-workflow.md) | A workflow adds new issues to the roadmap board, signing in by workload identity | Approved |
| [ADR-047](ADR-047-own-raster-engine.md) | Cuttle runs on our own raster and brush engine, on CPU and GPU | Approved (open question on the headless default settled by ADR-051) |
| [ADR-048](ADR-048-raster-port-contract.md) | The raster port carries layers, and the host keeps the pixels | Approved |
| [ADR-049](ADR-049-device-choice-in-the-shell.md) | The GPU or CPU choice is one setting in the shell | Approved |
| [ADR-050](ADR-050-gpu-in-the-sandbox.md) | Adapters declare GPU use, and kernels are written twice, in WGSL and Rust | Approved (kernels clause amended by ADR-054) |
| [ADR-051](ADR-051-settings-file-and-device-scope.md) | Settings live in one file, and a workflow's device lasts for its run | Approved |
| [ADR-052](ADR-052-layer-engine-on-the-cpu.md) | The layer engine renders tile by tile on the CPU, with the same pixels on every processor | Approved (open questions settled by ADR-054 and ADR-057) |
| [ADR-053](ADR-053-hdr-png-clipped.md) | HDR PNGs open clipped to sRGB in 0.1 | Approved |
| [ADR-054](ADR-054-one-text-for-pixel-formulas.md) | Pixel formulas are written once for CPU and GPU, other kernels twice, behind one interface | Approved |
| [ADR-055](ADR-055-new-app-names.md) | Ten apps and the asset browser get new names | Approved |
| [ADR-056](ADR-056-document-container-and-crash-journal.md) | A Hadal document is a zip of its source and its recipe, and edits are journalled in the state folder | Approved (edits that carry pixels settled by ADR-063) |
| [ADR-057](ADR-057-keep-what-is-below-a-changing-layer.md) | The layer engine keeps what is below a layer that keeps changing | Approved |
| [ADR-058](ADR-058-transforms-belong-to-the-layer.md) | A transform is part of a layer's place, not a filter | Approved |
| [ADR-059](ADR-059-brush-engine.md) | Strokes are stored as points and settings, and painted by our own brush engine | Approved |
| [ADR-060](ADR-060-one-branch-per-release.md) | Each release has one branch, work is squashed into it, and a release waits for approval | Superseded by ADR-061 |
| [ADR-061](ADR-061-main-is-the-next-version.md) | Main is the next version, and a release is finished on a short-lived branch | Approved |
| [ADR-062](ADR-062-apps-are-programs.md) | Apps are programs of their own that Hadal starts and draws for | Approved |
| [ADR-063](ADR-063-documents-hold-brush-images-and-painted-tiles.md) | A document holds the images its brushes name, and the tiles its strokes painted | Approved |
| [ADR-065](ADR-065-clean-room-formats.md) | Formats without a public spec are worked out clean-room, with a record per format | Approved |
| [ADR-066](ADR-066-raw-decoding-and-developing.md) | RAW files are decoded by rawler, then LibRaw, and developed by our own code | Approved |
| [ADR-067](ADR-067-video-engine.md) | Moray edits with FFmpeg's libraries and a timeline of our own | Approved |
| [ADR-068](ADR-068-placed-pictures-are-copies.md) | A picture placed in a document is a copy | Approved |
| [ADR-069](ADR-069-selections.md) | A selection is part of the document, and the engine holds it as pixels | Approved |
| [ADR-070](ADR-070-paths-in-timeline-files.md) | Exported timeline files name their media with full paths | Approved |
