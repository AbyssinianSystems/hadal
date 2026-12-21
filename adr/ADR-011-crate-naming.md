# ADR-011: Crate and Binary Naming

Status: Approved
Date: 2026-12-20
Owners: Rihoj
Approvers: Rihoj
Supersedes: None. Confirms the `abyss-hadal-` prefix from the 2026-12-18 row in `docs/decisions.md` (kept by ADR-001) and sets the rules around it.

## Context

The 2026-12-18 decision set the `abyss-hadal-` prefix for suite crates, and `CLAUDE.md` says standalone reusable crates get neutral names. Archive issue #32 asks to confirm that before app work starts. Since then, ADR-003 named app crates (`abyss-hadal-<app>`) and ADR-005 named port host crates (`abyss-hadal-port-<name>-host`), but no single record says which crate gets which kind of name, or what a neutral name has to meet.

State on main (a6e4a77), checked 2026-12-20:

- Suite crates: `abyss-hadal-core`, `-shell`, `-tide`, `-log`, `-stub`, `-port-stub`, `-port-stub-conformance`, `-adapter-stub`.
- Standalone crates: `command-registry`, `design-tokens`, `design-components`, `dock-layout`, `gpu-canvas`, `port-harness`. None depends on a suite crate (`design-components` depends on `design-tokens`, which is also standalone).
- Binaries: `hadal` (shell), `tide` (workflow engine), `hadal-adapter-stub` (adapter).
- Every crate is `publish = false` through the workspace.
- crates.io: all six standalone names and `abyss-hadal-core` are unclaimed. Nothing reserves them until a crate is published.

Options for standalone crates:

| Option | For | Against |
| --- | --- | --- |
| Neutral names (current) | Reads as a general Rust crate; fits "fill ecosystem gaps" (`docs/decisions.md`, 2026-12-13) | Generic names can be taken by someone else before we publish |
| Label prefix, for example `abyss-gpu-canvas` | Name space nobody else uses | Ties reusable crates to the label; renaming later breaks users |

## Decision

Suite crates, everything that is part of Hadal and imports or serves the suite:

- `abyss-hadal-<area>` for shell and services in hadal (`abyss-hadal-core`, `abyss-hadal-shell`, `abyss-hadal-tide`, `abyss-hadal-harbor` when built).
- `abyss-hadal-<app>` for each app's library crate, in its app repo (ADR-003), for example `abyss-hadal-cuttle`. The app's short name is the one in `docs/names.md`, lower case.
- Ports, in hadal: `abyss-hadal-port-<name>` (messages, descriptor, host client), `abyss-hadal-port-<name>-conformance` (conformance suite), `abyss-hadal-port-<name>-host` (shared host engine, ADR-005), `abyss-hadal-adapter-<engine>` (adapter crate).
- Rust import names follow Cargo's hyphen to underscore rule (`abyss_hadal_core`). No `[lib] name` overrides.

Binaries:

- The binary a person types is the product name: `hadal` for the suite, `tide` for the workflow engine. Harbor's, if it gets its own, is `harbor`.
- Adapter binaries are `hadal-adapter-<engine>`, so they group together in a process list and on disk. Set with `[[bin]] name`.

Standalone crates, reusable pieces with no suite imports:

- A neutral, descriptive name: no `hadal`, `abyss` or app name in it.
- No dependency on any `abyss-hadal-*` crate. A standalone crate may depend on another standalone crate.
- Check the name on crates.io when the crate is added. If it is taken, pick another neutral name before the first commit; do not fall back to a label prefix.
- Check again before the first publish. Publishing stays off (`publish = false`) until the API has held through one app phase (`CLAUDE.md`, hard rules).

## Consequences

- One rule per kind of crate, so a new crate's name follows from what it is and where it lives.
- Neutral names can be lost before we publish. Accepted: nothing is published before an app phase, and a rename of an unpublished crate is a mechanical change inside our own repos.
- `port-harness` took its runtime resource names from the suite (temp directories, shared memory, sockets, AppContainer profiles). Fixed in #73: each `PortDescriptor` sets `RESOURCE_PREFIX` (at most 8 bytes, checked at compile time; the suite uses `hadal`) and `HostPool::create` takes it as an argument. The `HADAL_SANDBOX` environment variable still carries the suite name.
- App repos must name their crate by this rule; the app repo template (when one exists) should carry it.

## Open Questions

- Crate publishing licence, same as the suite or permissive (`docs/decisions.md`, "Open"). Not changed here.

## Related

- `docs/decisions.md`, rows 2026-12-13 (standalone, publishable crates) and 2026-12-18 (`abyss-hadal-` prefix)
- `adr/ADR-001-repo-per-app.md` (keeps the prefix)
- `adr/ADR-003-app-link-model.md` (app crate names)
- `adr/ADR-005-port-engine-placement.md` (port host crate names)
- `docs/names.md` (app short names)
- archive issue #32
