# ADR-035: Tide Pins the Commands It Writes Itself, and Results Carry No Version

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj
Amends: ADR-007 (which header Tide sends) and ADR-028 (protocol version, result fields, key format). The rest of both stands.

## Context

Building ADR-007 (issues #69 and #44) raised two points it does not settle or gets wrong.

- ADR-007 says Tide sends the workflow's header with every command file it sends to `hadal serve`. Tide also sends commands nobody wrote in the workflow: `file.open`, `doc.select`, `file.export`, `file.close`, `app.quit`, and `recipe.apply` for a step's `recipe`. They are in the set `hadal`, in the form that set had when Tide was built. Under the workflow's header, a workflow that uses only `stub` commands would have to pin `hadal` for commands it does not show, and one that pins an older `hadal` would send Tide's current commands through upgrade steps meant for old ones.
- Each result from `hadal serve` has the command's `version` (ADR-028). Commands no longer have one.

## Decision

- Tide sends each request under the pins its commands were written for: a step's `command` blocks under the workflow's, its own commands under the version of `hadal` it was built with. A step with `command` blocks and a `recipe` is two requests.
- A workflow pins only the sets its `command` blocks use.
- `version` leaves the results, and `hadal run` prints `ok   file.export: ...`. `hadal commands --json` gives each command its set, and lists the sets with their current and oldest readable versions.
- The `hadal serve` protocol goes to 2, so that a client from before the header is refused at the handshake, naming both builds, and not at its first command.
- Tide's key format goes to `tide-key-5`, with the pins in the key.

## Consequences and Tradeoffs

- Changing a pin reruns the workflow's inputs even if no step between the two versions touches its commands.
- `hadal check` no longer sees the `recipe.apply` Tide adds. Tide and the shell must speak one protocol version, but may be different builds of it, so a mistake there shows when the step runs.
- `-timeout` limits each request, so a step with commands and a recipe can take up to twice as long before Tide gives up.
- Scripts that read `v1` in `hadal run` output need a change. None is known outside this repo.

## Open Questions

- None.

## Related

- `adr/ADR-007-provider-style-command-versions.md`, `adr/ADR-028-serve-handshake-and-engine-keys.md`
- Issues #69 and #44
- `crates/abyss-hadal-tide/src/plan.rs` (`StepPlan::requests`), `crates/abyss-hadal-core/src/recipe.rs` (`shell_pins`)
