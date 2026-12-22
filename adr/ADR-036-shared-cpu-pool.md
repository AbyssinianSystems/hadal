# ADR-036: One CPU Pool With Strict Priorities, and One Port Runtime

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

Everything that used more than one core started its own threads (issue #50): tile uploads on every upload frame, each mip level, each pyramid build, the background rebuilder, each file load. Two opens and a rebuild ran about three times as many threads as there are cores, and the frame being drawn competed with all of them. Each engine also started its own tokio runtime.

The background mip worker ran one job at a time to its end. Tiles that came on screen during a job waited for all of it, including the parts that had gone off screen.

Options for the threads:

| Option | For | Against |
| --- | --- | --- |
| 1. rayon, one global pool | Widely used; MIT or Apache-2.0; work stealing | No priorities. A frame's work queues behind a file open, and a frame has to wait for helpers it queued even if no worker ever got to them |
| 2. rayon, with our own scheduler feeding it one unit at a time | Keeps rayon's scoped threads | Borrowed work cannot sit in our queue without the same `unsafe` option 3 needs |
| 3. A small pool of our own | Priorities and cancellation are the core of it, about 200 lines | One `unsafe` lifetime erasure to keep right, in code only we maintain |

## Decision

- Option 3, as the standalone crate `cpu-pool`. `Pool::shared()` has one worker fewer than the cores and lives as long as the process.
- Work is split into short units. A worker always takes its next unit from the most urgent batch: `Frame`, `High` (visible and missing), `Normal` (asked for, such as a file opening), `Low` (nobody asked yet).
- The thread that draws helps with its own `Frame` batch and never waits for a free worker, only for units already started. Other callers wait without computing, so the cap holds.
- A unit never waits for anything outside the pool. Reading tiles from an adapter therefore stays on the load's thread, and only the conversion goes to the pool.
- The renderer still has one background job per image, now split by urgency: visible tiles, then the root, then a ring of one tile around the view. A job that no longer matches what is on screen is cancelled, and the tiles it built are kept.
- All ports share one tokio runtime with two threads (`port_harness::runtime::SharedRuntime`). It exists while any engine runs.
- The shell runs two file loads at once and queues the rest.

## Consequences and Tradeoffs

- However many files open, CPU work uses at most one thread per core.
- A long unit delays a frame that shares its batch, and delays everything if there are many. Units are single tiles today, well under a millisecond in release builds.
- Strict priority can starve `Low` work. That is the intent: it is work nobody asked for.
- The `unsafe` is one transmute and one call, both in `Pool`. The crate's tests also pass under Miri.
- Adapters are separate processes and keep their own threads. Tide's input hashing and the export queue also keep theirs.

## Open Questions

- Priorities are per batch, not tied to a document. If two canvases show images that both miss tiles, the older batch goes first.
- Not measured on a machine with many cores or a real GPU.

## Related

- Issue #50. Issue #45 (tiles cached per image, so a tab switch keeps them). Issue #40 (post-edit tiles build off the render thread).
- ADR-012 (engine work as jobs), ADR-029 (engine tile path), ADR-031 (image codec port).
