# ADR-023: The Queue Panel Reads the Store and Never Starts or Probes a Runner

Status: Approved
Date: 2026-12-21
Owners: Rihoj
Approvers: Rihoj

## Context

Issue #115 adds the GUI view of the export queue. ADR-020 left one question to it: does the GUI start a runner when one is needed, or only show the queue? Three smaller choices came with it: how the window follows a store another process changes, how it knows whether a runner is up, and how it knows what a waiting pause accepts. Approving one file does not release a shared pause (the entry goes back in line and waits again), and the run file did not say which kind a pause was.

## Decision

- The GUI only shows the queue. Runs start with `tide queue run`, as before; the shell still does not know Tide (ADR-003, ADR-020). When entries are pending and none is running, the panel says so and names that command.
- A thread reads the store every 500 ms, off the GUI thread, and wakes the window only when something changed. The window's own `queue.*` commands restart the read, so their effect shows at once.
- The panel never checks whether a runner is up. `Queue::runner_up` takes the runner's lock for a moment, and doing that twice a second could make a starting runner believe another one exists.
- Pause rows in `runs/<id>.toml` carry `pause = { name = "BUILD.NAME", per_file = true }`. Approve buttons are built from it: one per waiting pause, plus one per file where the pause takes them.
- Store reads and writes retry for up to half a second when Windows refuses because another process has the file open. A window reading twice a second would otherwise be able to fail a runner's write.
- The panel is part of the default layout, as the third tab beside History and Layers.
- `queue.approve` and `queue.cancel` stay `App` commands, so they do not enter a document's history: they change no document, Undo cannot take them back, and recipes hold edits only.

## Consequences and Tradeoffs

- An entry whose runner died shows `running` until a runner starts or someone cancels it, the same as `tide queue list`.
- A layout saved before this has no Queue panel, so the shell falls back to the default layout with its existing "panels changed" warning. The file is only replaced by the next `layout.save`.
- An older build refuses a run file that names a pause (unknown field). Nothing is released, so the format stays 1.
- Issue #115 asked for approve and cancel to "show in history as `queue.*` commands". They run as those commands and report in the status bar, but the History panel does not list them.

## Open Questions

- Should the shell keep a session-wide log of commands that are not edits? That would meet #115's history wording without touching document history.

## Related

- Issue #115, ADR-020 (queue store), ADR-003 (what the shell links), ADR-012 (work off the GUI thread), ADR-002 (component states).
