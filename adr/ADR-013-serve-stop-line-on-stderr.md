# ADR-013: hadal serve Says Why It Stopped, on stderr by Default

Status: Approved
Date: 2026-12-20
Owners: Rihoj
Approvers: Rihoj
Supersedes: ADR-004, one clause only: "Unset: ... stderr takes warn". The rest of ADR-004 stands.

## Context

ADR-004 sends `hadal serve`'s request and lifecycle lines to the log file at info, and keeps stderr at warn by default so command-line output stays readable. In practice `app.quit` sent from another terminal (`hadal send`) stopped a running `hadal serve` with nothing printed on the server side (archive issue #81, Rihoj's comment from manual testing of archive PR #112). The stop line existed only in the log file, which a person watching the terminal does not see.

The issue asked for the line on stderr, not stdout (Tide drops serve's stdout after the "listening on" line), naming what stopped the server and which process sent it. The client's pid comes from the socket: `peer_creds()` on Windows and Linux; on macOS `interprocess` reports none, so `LOCAL_PEERPID` is read directly.

Options:

| Option | For | Against |
| --- | --- | --- |
| Log the stop line at warn | No filter change | A requested stop is not a warning; it would count as one in any log review |
| stderr default `info` for `hadal serve` only | Requests visible too | One line per request on stderr; Tide's terminal gets them for every step |
| A dedicated target, `hadal::serve_stop`, let through stderr's default filter at info | One line, only when the server stops; everything else unchanged | One named exception in the default filter |
| Plain `eprintln!` beside the log event | Simple | Bypasses the filter, so `HADAL_LOG` cannot silence it; back to untagged output |

## Decision

- stderr's default filter (no `HADAL_LOG` or `RUST_LOG`) is `warn,hadal::serve_stop=info`.
- `hadal serve` logs one event with target `hadal::serve_stop` when it stops: `stopping: app.quit from pid N`, with the request number. It also goes to the log file.
- Every request line in the log file carries `client=pid N`. Refused connections, rejected (over-long or malformed) requests and failed writes stay at warn and name the client's pid.
- When the platform reports no pid, lines say "an unknown pid".
- `HADAL_LOG` or `RUST_LOG` still replaces both default filters; set, they decide whether the stop line shows.

## Consequences and Tradeoffs

- A server stopped by `app.quit` always says so in its terminal and names the sender.
- `tide build` inherits serve's stderr, so each build prints one `stopping: app.quit from pid <tide's pid>` line after its results. Harmless, slightly noisy.
- A pid is a hint, not an identity: it can be reused after the client exits. The same-user check (archive PR #112) is still the access control.
- Not covered: a server killed by a signal or Ctrl+C logs nothing (no handler).

## Open Questions

- Should Tide pipe serve's stderr into its own log (as the port harness does for adapters) instead of passing it through? That would also cover archive issue #81's stdout-drain point.
- Log a signal or Ctrl+C stop too?

## Related

- ADR-004 (logging foundation); this record replaces its stderr default only.
- Archive issue #81 (serve diagnosability) and Rihoj's comment on it; archive PR #112 (same-user check); archive PR #127 (logging, per-request timing).
