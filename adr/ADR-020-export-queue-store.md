# ADR-020: The Export Queue Is a Plain-Text Store in the State Folder, Run by Its Own Process

Status: Approved
Date: 2026-12-20
Owners: Rihoj
Approvers: Rihoj

## Context

Phase 0c needs the export queue: "export queue as workflow runner" (`docs/plan.md`). Tide v0 runs one workflow per `tide build` call; nothing lines up runs, keeps going after the calling terminal, or lets anyone else read a run's status, approve its pause or cancel it (issue #14). Watch-folder triggers (#16) and the 0c gate (#18) need somewhere to submit a run.

Rihoj answered the scope questions in #14 on 2026-12-20:

- File > Export stays a direct command (`file.export`); the queue takes workflow files only.
- The runner is its own process, `tide queue run`; it keeps going if the GUI closes.
- The GUI panel is a separate issue (it needs Claude Design input). This record covers the headless half.
- A cancelled entry shows as `failed` with the reason `cancelled`; no eighth state and no new token.

Open was how the shell, the CLI and the runner share one queue. Options:

| Option | For | Against |
| --- | --- | --- |
| Store file only: everyone reads and writes one locked file; the runner polls it | No daemon protocol; works with no runner up; plain text, diffable; the shell does not link Tide | Polling (a cancel lands within 200 ms, not at once); two locks to get right |
| Runner owns the queue behind a socket; shell and CLI talk to it | Push, not poll | Nothing works while no runner is up; a second wire protocol to version; the store is still needed for restart |
| Runner thread inside `hadal` | Simplest | Ties runs to the window; `hadal` links Tide (rejected in #14) |

## Decision

- The queue lives in the Hadal state folder, `queue/` (`abyss_hadal_log::Paths::queue_dir`, shown by `hadal paths`). Code in `abyss_hadal_core::queue`, so the shell and Tide share it without the shell linking Tide.
- `queue.toml` holds the entries in run order: id (never reused), workflow (absolute), state file, `-var` values, status, reason, queued approvals, cancel flag. Every change takes `queue.lock`, reads, changes and writes back through `atomic-file`. Readers take no lock.
- `runner.lock` is held for the runner's whole life. One runner per queue; a dead runner frees it whatever killed it.
- `runs/<id>.toml` holds each input and each row (steps, pauses, post-processors) with one of the seven workflow states. Only the runner writes it, at most every 250 ms while a build runs. `runs/<id>.log` holds the build's text output as `tide build` prints it.
- The runner runs pending entries in id order, one at a time, through the same `apply::build` as `tide build`, which now reports state changes to an event sink. An entry ends `complete`, `waiting` (the runner moves on) or `failed` with `tide build`'s error text.
- Approve records `PAUSE` or `PAUSE=FILE` on the entry and puts a waiting entry back to `pending`; the next run passes it as `-approve`. Cancel sets a flag the runner sees within 200 ms; the build kills its shell even mid-request and ends `failed: cancelled`. With no runner up, cancel marks the entry at once.
- An entry left `running` by a dead runner runs again on the next start; Tide's state skips the inputs that finished.
- Commands: `queue.add`, `queue.approve`, `queue.cancel`, `queue.remove` in the shell's registry (palette, menus, command files, IPC); `tide queue add|list|show|approve|cancel|remove|run` on the CLI. Both change the same store.

## Consequences and Tradeoffs

- The queue works with no runner up: adding, approving and cancelling never wait on a process.
- Polling costs one small file read every 200 ms per running entry, and up to a second of idle delay with `-watch`. Fine for a local, serial queue; revisit if triggers need instant starts.
- `queue.toml` is rewritten whole on every change. Fine for hundreds of entries; a long-lived queue will want a `prune` of finished entries.
- Inputs finished in the last 2 s before a runner dies rerun (the state file's save interval, issue #47).
- Killing the runner leaves its `hadal serve` running; that predates the queue and is issue #116.
- Store formats are versioned (`format = 1`) and refuse other versions rather than guess.

## Open Questions

- Should finished entries expire, or stay until removed?
- Does the GUI start a runner when one is needed, or only show the queue? Belongs to the panel issue.

## Related

- Issue #14 (scope and Rihoj's answers), #16 (watch folders), #18 (0c gate), #106 (recipe contents in the cache key, fixed alongside), #116 (orphaned shell).
- `docs/workflow-language.md` ("Workflow states"), `docs/phase-0c-progress.md` ("Export queue").
- ADR-001 (Tide stays in hadal), ADR-003 (the shell links apps, not Tide), ADR-004 (state folder layout).
