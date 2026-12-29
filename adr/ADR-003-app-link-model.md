# ADR-003: Apps Link into One Suite Binary Through an App Trait

Status: Superseded
Date: 2026-12-20
Owners: Rihoj
Approvers: Rihoj
Superseded by: ADR-062. Before that, ADR-005 superseded where a port's desired-state sync and export live.

## Context

ADR-001 gives each app its own repo and keeps the shell, services, ports and adapters in hadal. It leaves open how an app repo reaches the shell, and the 0.1 code has no seam for it (archive issue #77; architecture review 2026-12-19, findings 1, 2, 7 and 11):

- The core is the stub app. `Document` has a `stub: StubState` field, every command (stub ones included) registers in one core function, and `Shell` holds exactly one `Engine` wired to `StubClient`. Core depends on `abyss-hadal-port-stub`.
- Five builtins (`history.undo`, `history.redo`, `history.export_recipe`, `recipe.apply`, `file.export`) register handlers that are never called and run in a second string match in `Shell`, because the handler context is `Workspace` and cannot reach history or the engine. Every app's export would grow that match.
- `Shell.registry`, `Shell.ws` and every `Workspace` field are `pub`, and `Workspace` mixes UI state (`layout`, `palette_open`, `quit_requested`, `viewport`) with documents. Code outside a command can change document state.

So a Cuttle crate in `AbyssinianSystems/cuttle` cannot add its commands, document state or engine without editing `abyss-hadal-core`, which turns every app change into a hadal PR too.

ADR-001 also assumes the wire format "does not cross a repo line" because host and adapters build from one workspace. That holds only if the binary that embeds a port's host half is built in hadal. If an app shipped its own binary, built in its repo against a pinned hadal revision, the host half and the adapter would come from different revisions.

Options for how apps reach the shell:

| Option | For | Against |
| --- | --- | --- |
| One suite binary assembled in hadal; app repos hold library crates | One process, so apps are rooms in one house; cross-app workflows (Phase 1 gate: RAW develop, retouch, export) need no shell-to-shell protocol; one `hadal serve` for Tide; ports and adapters build from one revision | Two-way git dependency between hadal and each app repo; a breaking core change needs ordered PRs in two repos |
| One binary per app, each embedding the shell | Each app builds and ships alone | 13 processes; cross-app work needs a shell-to-shell protocol (a Contracts domain); port host halves built outside hadal trip the ADR-001 protobuf trigger at once |
| Dynamic plugins (shared libraries or WebAssembly) | Apps load without relinking | Rust has no stable ABI, so a C ABI or WebAssembly boundary and a second type system; plugin security and versioning for no 0.1 need |
| App crates back in the hadal workspace | No cross-repo builds | Reverses ADR-001 |

## Decision

Link model:
- One suite binary, `hadal`, built only in the hadal repo. It links every app's library crate. App repos never ship a binary.
- Each app repo holds one library crate, `abyss-hadal-<app>` (for example `abyss-hadal-cuttle`), plus its tests. It depends on hadal crates by git URL at a pinned `rev`.
- hadal depends on each app crate by git URL at a pinned `rev`, recorded in hadal's `Cargo.lock`. The hadal workspace carries `[patch."https://github.com/AbyssinianSystems/hadal"]` pointing every hadal crate an app uses back at its local path, so the suite build has exactly one copy of each crate and the app's own pin applies only to the app repo's CI and local builds.
- Every app repo spells the hadal URL exactly as above. Cargo matches a patch by source URL, so a different spelling (trailing `.git`, SSH) escapes the patch and fails the suite build with two copies of the core types.
- Spiked 2026-12-20 with a local hadal repo and two app repos over `file://` URLs: the patch applies to an app pinned by branch and to one pinned by `rev`, the suite links both with one `abyss-hadal-core` in `Cargo.lock`, and without the patch the build fails with "multiple different versions of crate `abyss_hadal_core`". Not yet run against the private GitHub repos or in CI.

Wire format:
- Port crates (host client, message types) and adapters stay in hadal (ADR-001). The suite binary and the adapters build from one hadal revision, so the wire format still does not cross a repo line.
- App repo tests run engines through the in-process adapter (`design-engine-ports.md` 3.6 testing exception) or through adapters built from the same pinned hadal revision. The schema-hash preamble catches a mismatch.
- The ADR-001 trigger widens by one case: any binary that embeds a port's host half and is built outside hadal moves that port to Contracts and protobuf, the same as an adapter built outside hadal.

App trait in `abyss-hadal-core`:
- An `App` trait is the only way an app reaches the shell. It gives the app's id, registers its commands, names the file types it opens and creates their document state, and names the ports it uses. Exact signatures are settled in the implementing PR; the rules below are not.
- Command ids: an app registers only under its own id prefix (`cuttle.*`). The shell owns the unprefixed groups (`file.`, `view.`, `history.`, `layout.`, `recipe.`, `doc.`). The registry checks this at registration.
- Document state is `Box<dyn DocState>`, an object-safe trait (clone, equality, debug, typed downcast). An app in another repo adds its state type without a hadal edit. A link-time enum was rejected: hadal would have to name every app's state type, and app repos could not test a new type without a hadal PR. The cost is a downcast per command, which is noise at command rate.
- `Document` carries its app id and its `Box<dyn DocState>`. `file.open` picks the app by the file types apps declare.
- `Engine` becomes an engine set keyed by port name. Each port crate supplies the desired-state sync and export for its port (`design-engine-ports.md` 2.1, 2.2). Superseded by ADR-005: the sync never lives in the port crate. Adapters start lazily on first use, as now.
- Proof: the stub moves behind the trait as app 0 (`stub`), in hadal, keeping its command ids (`stub.invert`, `stub.set_tint`, `stub.clear_tint`), so existing workflow files and recipes still run. Core no longer depends on `abyss-hadal-port-stub`. The gate test (`crates/abyss-hadal-tide/tests/gate.rs`) passes unchanged, and a second dummy app in a test registers without editing core.

Handler context:
- One dispatch path. Every command, shell or app, runs through `Registry::execute` with the same context type. `SHELL_BUILTINS` and the string match in `Shell` go.
- The context reaches the document model, the engine set and history (undo, redo, recipe apply and export are ordinary handlers).
- `Workspace` splits into document state and UI state. UI state accessors on the context are `pub(crate)` in `abyss-hadal-core`, so shell commands reach them and app crates, being other crates, cannot.
- `Shell` and document fields become private, with read accessors and one named setter for unrecorded host state (the viewport size). Everything else changes through a command.

Contracts:
- The app API is a Rust crate API used by repos of one product, versioned by git revision and checked by the compiler on every suite build. It is not a wire protocol, so it is not an `AbyssinianSystems/Contracts` domain.
- Revisit when an app is built or shipped outside the hadal suite build, or a non-Rust consumer appears. The boundary then becomes a wire protocol and goes to Contracts first.

## Consequences

- An app change is an app repo PR plus, to ship it, a one-line rev bump in hadal. Shell, port and adapter changes stay hadal PRs.
- A core API change that breaks an app breaks the suite build. Order: app PR on a branch pinned to the hadal PR's commit, then the hadal PR bumps the app's rev to that branch commit, then the app PR repins to hadal `main` after merge. Keep the app API small and prefer additions to changes.
- hadal CI needs read access to the private app repos, and each app repo's CI needs read access to hadal (a token or GitHub App, plus `CARGO_NET_GIT_FETCH_WITH_CLI=true` or a git credential helper). Not set up yet.
- The suite links all apps and their port clients, so link time grows with the roster. Engines stay out of process, so heavy C libraries stay in adapters, not in `hadal`. Cargo features per app can trim local builds if needed.
- Apps cannot touch UI state or bypass commands; the "no GUI-only features" rule is enforced by visibility, not review.
- Until app repos have code, the suite has no git dependencies; each is added when its app phase starts. Shell-first is unchanged: the trait and the stub move are shell work in hadal.
- Developers run an app through the suite binary from a hadal checkout with the app patched to a local path (`[patch]` to `../cuttle`). An app repo may keep a dev-only example that runs the shell with just that app; it is never packaged.

## Open Questions

- CI access between private repos: one org token or a GitHub App, and where the secret lives.
- Whether the dev-only example in an app repo can find adapters built from its pinned hadal revision without a manual build step (Cargo cannot build a dependency's binaries on stable).
- Exact `App`, `DocState` and context signatures, and how undo holds history while the context borrows it; settled in the implementing PR.

## Related

- `adr/ADR-005-port-engine-placement.md` (supersedes the engine clause above)
- `adr/ADR-001-repo-per-app.md` (answers its open question on how app repos pin hadal crates; widens its protobuf trigger)
- `docs/design-engine-ports.md` 2.1, 2.2, 3.6, 3.10, 3.11
- `docs/decisions.md` (2026-12-18 "one git repo" row)
- Archive issue #77; architecture review 2026-12-19, findings 1, 2, 7, 11
- `AbyssinianSystems/AbyssinianSystems` `bdr/BDR-007-hadal-native-creative-suite.md` (open question on a shell-to-app Contracts domain)
