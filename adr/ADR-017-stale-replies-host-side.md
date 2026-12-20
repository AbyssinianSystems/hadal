# ADR-017: Stale Replies Are Dropped by the Host, Not Checked Against Adapters

Status: Approved
Date: 2026-12-20
Owners: Rihoj
Approvers: Rihoj

## Context

Every request carries `(document, revision)`, and the design says the app drops stale replies (`docs/design-engine-ports.md`, 2.1). The same design listed "stale revision dropped" among the protocol conformance cases every adapter must pass (3.9).

The broken-adapter work (issue #61) showed that case could not fail for any adapter built on the harness (issue #89):

- The supervisor turns a reply into `Cancelled` when a newer revision of the same document has been sent, whatever the adapter did.
- The adapter runtime does not stop a running request when a newer revision arrives. Only `Cancel` and coalescing of queued requests do that.
- An adapter that ignores cancellation entirely still passed. The case tested the host.

Options:

| Option | For | Against |
| --- | --- | --- |
| 1. Host-only: take the case off the adapter list, keep the supervisor's own test | Matches what the design already says; no behaviour change | An adapter keeps computing a result nobody will use until it finishes or is cancelled |
| 2. The runtime flags a running request superseded by a newer revision, and the case checks the older call ends early | Saves engine time on superseded previews | A legitimate long request at an older revision (an export of revision 1) would be cancelled by an edit at revision 2; needs a per-request opt-in or a lane rule |

Rihoj chose option 1 for 0.1 (issue #89, 2026-12-20).

## Decision

- Dropping the reply to a stale revision is the host's responsibility. Adapters are not required to notice a newer revision.
- "Stale revision dropped" is removed from the shared conformance cases. The behaviour is covered by the supervisor test `stale_reply_is_dropped_as_cancelled` in `port-harness`.
- `RequestCtx::cancelled` is true after the host's `Cancel` or a broken link, and its doc says so. A newer revision does not set it.
- A caller that wants superseded work to stop sends `Cancel` for it, or gives the request a coalesce key so queued copies are replaced.

## Consequences and Tradeoffs

- The shared conformance list has four protocol cases, not five. Every remaining case except the runtime-answered unknown frame is shown able to fail (`abyss-hadal-port-stub-conformance/tests/broken.rs`).
- A slow request at an old revision runs to the end unless the host cancels it. With the stub this costs nothing that matters; with a real engine it can hold a lane.
- Nothing changes on the wire or in adapter behaviour, so no adapter needs a rebuild.

## Open Questions

- Should the runtime stop running requests superseded by a newer revision (option 2), and if so by per-request opt-in or by lane? Parked in `docs/backlog.md`, "Engine ports", until the first real engine.

## Related

- Issue #89 (the finding), issue #61 (broken adapters).
- `docs/design-engine-ports.md`, 2.1 and 3.9.
