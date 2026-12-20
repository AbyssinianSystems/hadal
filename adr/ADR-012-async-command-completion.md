# ADR-012: Engine Work Runs Off the Caller's Thread and Completes as Jobs

Status: Approved
Date: 2026-12-20
Owners: Rihoj
Approvers: Rihoj
Partly superseded by: ADR-016 (a refused edit rolls back in headless runs and is flagged in the GUI); the rest stands.

## Context

Every engine call ran on the thread that ran the command. In the GUI that is iced's update thread: `Shell::run_deferred` synced every engine after every command, and `StubEngine` called `block_on` for each request. Stub deadlines run up to 5 s; a restart waits through backoff, spawn and handshake. The window froze, the OS marked it "not responding", and the user could not tell a hang from a crash (archive issue #74; architecture review finding 3, performance review finding 1, observability review M1).

The only asynchronous path was `defer_loads`, a flag that queued PNG and test-image decoding. It covered decoding only, and GUI and headless ran different code.

Constraints: documents own the truth and engines are rebuildable caches (`design-engine-ports.md` 2.2, ADR-003). Headless runs, command files, recipes and IPC must stay sequential, so a script's next command sees the last one's result.

Options:

| Option | For | Against |
| --- | --- | --- |
| Status line "Waiting for engine" before blocking | Tiny | Window still freezes; the OS still flags it |
| Move the whole shell to a worker thread; GUI renders a copy | Nothing ever blocks the UI | Copies every document per frame or needs shared locking; large change to every read path |
| Engine on its own worker thread; the shell sends it a copy of the desired state and applies the pixels it returns | Matches the desired-state model: a request carries everything the engine needs; one thread per port keeps order; documents change at once | Pixels lag the state by one request; engine failures surface after the command returns in the GUI |

## Decision

- Each `PortEngine` runs on its own long-lived worker thread, started in `Shell::new` and joined when the shell drops. Long-lived on purpose: an adapter spawned from a thread dies with that thread on Linux (`PR_SET_PDEATHSIG`).
- A command changes the documents at once. The slow work that follows comes back as a `Job`: a load (decode, test image) or a request to an engine.
- Engine requests carry a snapshot of the documents (`EngineDoc`: id, source, app, a clone of the app state). The worker calls `sync` on it; pixels and refusals come back in a `Done` and are applied to the real documents on the shell's thread. `EngineDocs` now holds that snapshot instead of borrowing the documents.
- One request per engine at a time. While one runs, later changes wait; when it finishes, one sync of the latest state goes out, so a burst of edits coalesces. A sync goes out only when the snapshot differs from the last one sent, so view, palette and layout commands send nothing.
- `file.export` queues an export with its own snapshot. The worker syncs to that snapshot, then exports, so the file holds the edits made before the export and none after.
- API: `Shell::submit(inv) -> (result, jobs)` for the GUI; `Job::run()` blocks and runs off the UI thread; `Shell::finish(done) -> (status line, next jobs)` applies it. `Shell::run`, `run_text`, `run_file`, recipes, IPC and `--bench` wait on each job in turn, so scripts stay sequential. `run_deferred`, `finish_load`, `Load`, `Loaded` and `defer_loads` are gone.
- A failed request is reported once. The next command retries it even if nothing changed for the engine; finishing a job never retries, so a broken engine cannot loop. A worker that panics reports "engine stopped" for every later request instead of hanging.
- The GUI status bar shows the oldest running job ("Waiting for stub engine", "Exporting out.hstb (stub engine)", "Loading two.png") until it finishes, even after another command replaces the status text.
- Each engine request is timed. Over 50 ms (the slider-drag preview budget, `design-engine-ports.md` 3.6) it logs a warning with port, request kind and duration; otherwise a debug event.

## Consequences

- The window never waits on an engine. A slow, restarting or hung engine shows as a busy status line.
- Pixels lag the document state by up to one request. Commands that read pixels (Fit scale, view commands) see the previous image until the engine answers. A newly opened stub document has no pixels for a moment.
- In the GUI, an engine error (a refused file, a failed sync) arrives after the command returned, in the status bar, not as the command's own error. Headless runs still return it as the command's error.
- History records an edit when the command runs, not when the engine accepts it. A rejected edit stays applied; rollback is issue 75.
- `PortEngine::sync` takes `&mut EngineDocs` without a lifetime; engines read `EngineDoc` instead of `Document`. Engine code changes are mechanical.
- Each request clones every document's app state. App states are small parameter structs; a large app state (a layer tree) will want sharing (`Arc`) or a revision counter instead.

## Open Questions

- Cancel: a running request cannot be cancelled; closing the window waits for it (bounded by the harness deadlines).
- Ordering across ports: each port's requests are ordered; two ports finishing out of order is fine today (no document uses two ports).
- Whether job threads in the GUI (one short-lived thread per job, waiting on the worker's reply) should become a channel subscription instead.

## Related

- Archive issue #74; pairs with issue #42 (rollback) and issue #43 (engine tile path).
- ADR-003 (app seam), ADR-004 (logging), ADR-005 (engine placement).
- `docs/design-engine-ports.md` 2.2 (desired-state sync), 3.6 (latency budgets).
