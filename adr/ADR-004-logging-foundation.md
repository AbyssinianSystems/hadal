# ADR-004: Logging Through tracing, One Directory Layout, Adapter Output in the Host Log

Status: Approved
Date: 2026-12-20
Owners: Rihoj
Approvers: Rihoj
Partly superseded by: ADR-013 (stderr's default filter lets `hadal serve`'s stop line through); the rest stands.

## Context

Before this record, about 50 bare `eprintln!` calls were all of Hadal's diagnostics: no level, time, component or process id, and nothing persisted (archive issue #87; observability review, H1 and L1). Adapter processes inherited the host's stdout and stderr, so adapter output and panics interleaved with the host's own, untagged. In the GUI the status bar was the only channel, and the next command overwrote it. `RUST_LOG` was passed to adapters, but nothing read it. The only defined path was the layout file under the OS config folder.

Once real engines sit behind adapters, a user report needs a file to attach. Constraints from `CLAUDE.md`: standalone crates stay toolkit-neutral and make no output choices for the suite; every dependency's licence is recorded.

## Decision

- Libraries emit `tracing` events and nothing else. Only binaries install a subscriber.
- A suite crate, `abyss-hadal-log`, holds the subscriber setup and the directory layout. `hadal` and `tide` call `abyss_hadal_log::init` once at the top of `main`.
- Outputs:
  - A log file per binary, `<state>/logs/<app>.YYYY-MM-DD.log`, rolled daily, newest 14 kept (`tracing-appender`, background writer). Each line starts with `pid=N`, then UTC time, level and component.
  - stderr: level, component and message, no time.
- Filter: `HADAL_LOG`, else `RUST_LOG`, in `EnvFilter` syntax, for both outputs. Unset: the file takes Hadal's own crates at info and everything else at warn; stderr takes warn. A bad value falls back to the defaults with a warning.
- Panics are logged with a backtrace (file only; the standard message still prints on stderr).
- Adapter stdout and stderr are piped, and each line is forwarded as an info event with target `port_harness::adapter` and fields `adapter` (label), `pid` and `stream`. Adapters keep writing plain lines; they install no subscriber.
- Command output and usage text stay plain stdout and stderr (`hadal run`, `hadal send`, `tide` results). `hadal serve` writes only its "listening on" line to stdout; everything after goes to the log. Each served request is logged with its number, outcome and duration.
- Directory layout, defined once in `abyss_hadal_log::Paths`, printed by `hadal paths`:

| Root | Default | Override | Holds |
| --- | --- | --- | --- |
| config | OS config folder + `Hadal` | `HADAL_CONFIG_DIR` | `layout.toml` |
| state | XDG state folder on Linux, else OS local data folder, + `Hadal` | `HADAL_STATE_DIR` | `logs/`, `crashes/` |
| cache | OS cache folder + `Hadal` | `HADAL_CACHE_DIR` | `adapters/` (adapter scratch) |

- Dependencies: `tracing` 0.1, `tracing-subscriber` 0.3 (features `std`, `fmt`, `ansi`, `env-filter`, `registry`), `tracing-appender` 0.2. All MIT; recorded in `PROVENANCE.md`.

## Consequences

- A user report can attach one file, and adapter panics land in it tagged with the adapter and pid.
- Adapter output no longer reaches the terminal by default (it is info level). `HADAL_LOG=info` shows it.
- Several processes of one binary on one day append to the same file; the `pid=` prefix tells them apart. Lines from two processes could interleave mid-line only if a single write is split, which the background writer does not do for normal-sized lines.
- Command errors shown in the GUI status bar are also logged at warn, so they outlast the next command.
- The pipe forwarders are tokio tasks on the supervisor's runtime. If that runtime stopped while an adapter kept writing, the adapter would block on a full pipe; today the adapter is killed with its supervisor, so this cannot happen.
- Defined but not used yet: `crashes/` (no crash reports beyond the panic log line) and `cache/adapters/` (adapters still get a folder under the OS temp dir).
- `log` crate records from iced and wgpu are not bridged (no `tracing-log`), as before; GPU driver warnings stay invisible.

## Open Questions

- macOS convention puts logs in `~/Library/Logs`; this layout uses `~/Library/Application Support/Hadal/logs`. Move it?
- Bridge `log` records from wgpu and iced (`tracing-log`), and at what default level?
- A Log panel in the GUI fed by the same events, and a `hadal diagnostics` bundle (logs plus paths plus versions) for reports.
- Move adapter scratch folders under `cache/adapters/` and write crash reports to `crashes/`.

## Related

- Archive issue #87 (this record); archive issue #81 (serve diagnosability, per-request log done here).
- Observability review: https://claude.ai/artifact/HhiP73NeQjYJ75nF3aG5fV, H1 and L1.
- `docs/design-engine-ports.md` (adapter sandbox and supervisor).
