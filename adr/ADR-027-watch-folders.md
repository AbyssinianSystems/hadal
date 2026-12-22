# ADR-027: The Queue Runner Watches Folders and Runs Each Batch on Its Own

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

Phase 0c needs watch-folder triggers: a file that lands in a folder starts a workflow (`docs/plan.md`). Issue #16 had a title only. ADR-020 gives a trigger somewhere to submit a run, and ADR-022 leaves a gap that a watch makes likelier: an approval covers what is on disk when it is processed.

Rihoj chose on 2026-12-22, from these options:

| Question | Chosen | Not chosen |
| --- | --- | --- |
| How a watch is set up and run | In the workflow file (`source "watch"`), registered once, run by `tide queue run -watch` | A separate `tide watch FILE` process: a second process to keep up, and nothing survives it |
| Files that land while a run waits for approval | They get a run of their own | Every run covers the whole folder: approving it approves files nobody saw. Holding new files until the run ends: one slow review blocks the rest |

## Decision

- `source "watch"` takes `path` and `glob`, as `folder` does. `tide plan` and `tide build` treat it as a folder.
- `tide queue watch FILE` (`-var`, `-state`) or the shell's `queue.watch` registers a workflow; `tide queue unwatch ID` or `queue.unwatch` stops it; `tide queue watches` lists them with what stops one from working. Store: `watches.toml` and `watches/<id>.toml` in the queue folder, under the queue's lock.
- `tide queue run -watch` looks at the folders between entries, about once a second when idle. Polling, as the queue does (ADR-020): no new dependency, and it works on network folders.
- A file counts once its size and modified time have held for 2 s and it can be opened. It starts a run once per size and modified time, also across runner restarts, however that run ended.
- All files that have landed by one look go into one entry, which lists them (`files`, `watch` in `queue.toml`). The entry plans, runs and approves those files only.
- A file starts nothing if every build has it cached, or if a pending or waiting entry of the same watch already lists it.
- A watch never approves a pause.
- A run over some of the files leaves approvals of the workflow's other files in the state file.
- An export into a folder the workflow watches, under a name its glob matches, is an error in the plan. It would start itself again for ever.

## Consequences and Tradeoffs

- Files that land during a long run are queued after it ends. Runs are serial, so they would not have started sooner.
- Editing the workflow or a recipe starts nothing; only files do. `tide queue add` runs the whole folder.
- A failed, cancelled or removed run is not repeated until its file changes. `tide queue add` reruns it.
- Files from the workflow's other sources (`folder`, `harbor`) are not in a watch's runs.
- A copy that stalls for 2 s and leaves the file readable counts as landed. When the rest arrives the file counts as changed and is picked up again. Writers that can should write elsewhere and rename.
- Builds of Hadal from before this change refuse a `queue.toml` that holds a watch's entry.

## Open Questions

- ADR-022's gap is narrower, not closed: a file already in a waiting run can be overwritten before the approval is processed, and is then approved as overwritten.
- Two workflows that export into each other's watch folders loop. Only a workflow's own folders are checked.
- Subfolders, and an asset tag as a trigger (`docs/workflow-language.md`), are not built.

## Related

- Issue #16, #18 (0c gate). `docs/workflow-language.md`, `docs/phase-0c-progress.md` ("Watch folders").
- ADR-020 (export queue), ADR-022 (approvals), ADR-023 (the panel shows a watch's entries like any other), ADR-025 (`source "harbor"`).
