# ADR-016: A Refused Edit Rolls Back in Scripts and Stays, Flagged, in the GUI

Status: Approved
Date: 2026-12-20
Owners: Rihoj
Approvers: Rihoj
Supersedes: ADR-012, one clause only: "A rejected edit stays applied". The rest of ADR-012 stands.

## Context

History records an edit when the command runs; the engine hears about it afterwards, off the caller's thread (ADR-012). If the engine then refuses the sync, the command reported an error but the document and its history kept the edit: the canvas showed old pixels, History showed the edit, and a Tide step failed against a `hadal serve` whose document had already changed. `recipe.apply` checked every command before running any, but a failure part way (a handler error, or the engine refusing the result) left the recipe half applied (issue #42, architecture review finding 4).

A failed sync has two common causes, and they pull in opposite directions:

- The engine rejects the input (a value out of its range). The edit is wrong and should not stand.
- The adapter crashed or timed out and is restarting. The edit is fine; undoing it loses work.

Options:

| Option | For | Against |
| --- | --- | --- |
| Roll back everywhere | One rule; document and engine never disagree | In the GUI a crashed adapter throws away the user's last edit, and the undo arrives after the command returned, under their hands |
| Keep everywhere, flag the document | Never loses work | A script cannot look at a flag and decide; a failed Tide step leaves changed state behind |
| Roll back in scripts, flag in the GUI | Each caller gets what it can act on | Two behaviours for one failure |

Rihoj chose the third (decision on issue #42, 2026-12-20).

## Decision

- Headless paths (`Shell::run`: command files, `hadal run`, IPC and so Tide, `--run`) take the refused change back. When an engine a document's app uses refuses the sync, everything the command did to that document's history is reversed (an edit is undone and leaves no entry, and the redo list it cleared comes back; an undo is run again; a redo is undone), then the engine is sent the state it last accepted. The command's error ends in `; rolled back`. If that second sync fails too (a dead engine), the error says the engine is still out of sync.
- A command file still stops at the first failure and keeps the commands before it; only the refused command is taken back.
- `recipe.apply` is all or nothing on every path. If one of its edits fails, the edits before it are undone before the command returns (GUI included: nothing has reached the engine yet). If the engine refuses the result in a headless run, the whole recipe rolls back as one command.
- The GUI path (`Shell::submit`) keeps the edit. The document reads as out of sync (`Shell::out_of_sync`) while an engine its app uses has refused its last sync: its tab says so and the status bar holds a note. The next command of any kind retries the engine (ADR-012); Undo takes the edit back like any other.
- `History` keeps a journal since the last mark (`mark`, `changed`, `rollback`); the shell marks at the start of each top-level command.

## Consequences and Tradeoffs

- A failed headless command changes nothing, so a Tide step can be retried against the same server.
- Out of sync is per engine, not per document: the engine API reports one result for a sync of every document, so every document of that app is flagged until the engine accepts a sync.
- With a dead engine, every headless edit to that app's documents is rolled back and fails. Edits to other apps' documents are not rolled back, though the command still reports the dead engine's error.
- In the GUI a document can sit out of sync: pixels and exports are behind its history until the user undoes or the engine recovers. An export while out of sync fails with the sync's error (ADR-012), so nothing stale is written.
- The tab mark and status note are stand-ins, not on the component board; Claude Design should give the state a proper treatment.
- The GUI flag is checked through `Shell::out_of_sync` in core tests; no GUI test drives a failing engine yet (the GUI links the stub app only).

## Open Questions

- Should the GUI offer the rollback as an action ("Discard change") instead of relying on Undo?
- Should an engine report which document it refused, so only that one is flagged?

## Related

- ADR-012 (async command completion); this record replaces its "a rejected edit stays applied" clause.
- Issue #42 (was archive issue #75); architecture review finding 4.
