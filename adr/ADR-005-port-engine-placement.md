# ADR-005: A Port's Host-Side Engine Lives Outside the Port Crate

Status: Approved
Date: 2026-12-20
Owners: Rihoj
Approvers: Rihoj
Supersedes: ADR-003, one clause only: "Each port crate supplies the desired-state sync and export for its port". The rest of ADR-003 stands.

## Context

ADR-003 put each port's `PortEngine` (desired-state sync and export, `design-engine-ports.md` 2.1, 2.2) in the port crate. Implementing it (archive PR #128, archive issue #123) showed why that does not work as written:

- A `PortEngine` reads documents and sets pixels, so it depends on `abyss-hadal-core`.
- The port crate (`abyss-hadal-port-stub`: messages, descriptor, host client) is also a dependency of the adapter binary (`hadal-adapter-stub`) and its conformance suite.
- So the adapter would link the core. A Cargo feature (`host`) does not fix it: in a workspace build, Cargo unifies features across every package built together, so `cargo build --workspace`, or the gate's `-p abyss-hadal-shell -p abyss-hadal-adapter-stub`, turns the feature on for the adapter too.
- The core in an adapter is dead weight, and it pulls the suite's types into code meant to run in an isolated process.

archive PR #128 shipped the stub's engine in the stub app crate (`abyss-hadal-stub/src/engine.rs`) and flagged it as a deviation.

Options:

| Option | For | Against |
| --- | --- | --- |
| Port crate, behind a feature | Matches ADR-003's wording | Feature unification links the core into the adapter in workspace builds |
| Port crate, no feature | One crate per port | The adapter always links the core |
| In the app crate that uses the port | No extra crate; fine while one app uses the port | A second app on the same port would copy it, or depend on the first app |
| Host crate per port, `abyss-hadal-port-<name>-host` | Shareable by every app on the port; the adapter never sees it | One more crate per port |

## Decision

- A port's `PortEngine` never lives in the port crate. The port crate keeps the wire messages, the descriptor and the host client, and never depends on `abyss-hadal-core`.
- While exactly one app uses a port, its `PortEngine` lives in that app's crate. The stub's stays in `abyss-hadal-stub`.
- When a second app uses a port, its `PortEngine` moves to a host crate, `abyss-hadal-port-<name>-host`, in hadal, next to the port crate. Both apps depend on it. The move goes in the PR that adds the second app's use of the port.
- Host crates stay in hadal with the ports and adapters (ADR-001), so the host half and the adapter still build from one revision and the wire format does not cross a repo line (ADR-003).
- An app in its own repo can only own a port's engine if it is that port's only user. Otherwise it depends on the host crate, by the same pinned hadal revision as the rest.

## Consequences

- Adapter binaries never link the core.
- The first shared port costs a crate move: the engine type moves and app imports change, but behaviour does not.
- An app repo that owns an engine has host-side port code outside hadal, built against the port crate at the pinned revision. That is the same build arrangement ADR-003 already accepts for the app, so the wire format still comes from one hadal revision.
- Which app "owns" a port's engine is visible from the dependency graph: the app crate or the host crate.

## Open Questions

- None.

## Related

- `adr/ADR-003-app-link-model.md` (supersedes its engine clause)
- `adr/ADR-001-repo-per-app.md` (ports and adapters stay in hadal)
- `docs/design-engine-ports.md` 2.1, 2.2
- `docs/phase-0b-progress.md`, "App seam"
- archive PR #128, archive issue #123
