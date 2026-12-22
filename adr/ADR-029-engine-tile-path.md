# ADR-029: Engine Tiles Are Canvas-Sized, Cross in a Small Pool, and Edits Report What They Changed

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

Every edit of an engine document rendered the whole image again, one 64 px tile per round trip, copied it into one buffer, and gave the canvas a new image, which dropped every GPU tile (issue #43). An 8 MP edit took 324 ms against the 50 ms preview budget (`docs/design-engine-ports.md`, 3.6).

There was also a size limit nobody chose. The shared pool kept every tile of every open document and had 4,096 slots, so all open documents together could hold 16.7 MP. On Windows each 16 KB tile took a 64 KB slot. The stub accepts files up to 33.5 MP.

The stub port is the template for the real ones, so tile size, pipelining and what an edit reports are decided here.

Options for the pool:

| Option | For | Against |
| --- | --- | --- |
| 1. Size it from the open documents, or grow it | Rendered tiles stay in shared memory, as design 3.4 drew it | The pool is created before any document is open; growing means several regions and a protocol for them; the adapter maps every slot it touches, against its memory limit; pixels are held in the pool and again in the pyramid |
| 2. Use it for transport only: copy a finished tile into host memory, free the slot | Fixed 4 MiB whatever is open; one host copy of the pixels; the adapter cannot reach pixels the host has accepted | An engine that needs its earlier output back must be lent it again |

Options for more than one tile per round trip:

| Option | For | Against |
| --- | --- | --- |
| A. Several `RenderTile` calls in flight | No new message; each tile keeps its own deadline, error and retry | One small message per tile |
| B. One batched request | Fewest messages | One deadline and one failure for the batch; needs partial replies; a batch occupies one worker unless the adapter splits it |

## Decision

- Engine tiles are 256 px, the same as `gpu_canvas::TILE`. A build-time assertion in the stub app holds them equal. A rendered tile goes into the document's pyramid whole.
- The pool is transport (option 2). The host seals a finished tile, copies it into its own memory and releases the slot. The stub's pool is 16 slots.
- The host keeps two `RenderTile` calls in flight per adapter worker (option A; workers are `max_concurrency` from the handshake). After a failure it waits for the calls still in flight before it reports, so no slot is reused while a request names it.
- An edit's reply lists the rects it can change (`Reply::Applied { dirty }`). The host renders only the tiles under them. The adapter works the rects out from the delta, never by comparing with the state it holds: a retry after a restart finds the delta already restored, and "nothing changed" would leave old pixels on screen. If the call fails, every tile counts as dirty.
- A render is all or nothing for the document: on an error its tiles stay marked and the next sync renders them again.
- An edit keeps the image id. The engine hands the shell a snapshot of its pyramid with the changed tiles swapped in (`EngineDocs::edit_pixels`). Each tile records the generation of its last write, so the canvas finds what to upload from the pyramid (`CanvasRenderer::invalidate_changed`), also when several edits land between two frames.
- On Linux an adapter with a memory limit starts with `MALLOC_ARENA_MAX=2`. `RLIMIT_AS` counts reserved address space, and glibc reserves 64 MB per thread, which used up most of the stub's 512 MB before it read a file.

## Consequences and Tradeoffs

- Document size is no longer tied to the pool. A 33 MP stub file opens, edits and exports with the shipped manifest; before, 30 MP failed to open and an 8 MP export killed the adapter.
- An 8 MP edit takes 16 ms, a 33 MP one 61 ms (cloud box, 4 cores, out of process). 33 MP is still over the 50 ms budget. Numbers are in `docs/phase-0b-notes.md`, "Engine tile path".
- Both stub edits change every pixel, so the stub always renders all its tiles. Partial edits are covered by a test adapter that reports a small rect.
- An adapter that reports too small a rect leaves old pixels on screen. The conformance cases keep a host-side image across edits, so such an adapter fails them.
- The wire messages change. The schema hash makes an old adapter binary refuse to connect; host and adapter ship together, so the port stays 1.0.0.
- `AdapterPool::views` keeps its lock. With 16 slots every view is mapped after the first few tiles, and the lock then covers one hash lookup per 256 px tile. `HostPool`'s lock is held while a tile is copied out, by the one task that also allocates, so nothing waits on it.

## Open Questions

- A raster engine that paints on its earlier output needs those tiles back as read leases. Whether the host lends them again per request or keeps a working set in the pool is for the raster port.
- Visible tiles are not rendered first. For edits over the budget that would help more than raw speed.

## Related

- Issue #43. Issues #39 and #40 (stale tiles redraw, post-edit tiles build off the render thread).
- `docs/design-engine-ports.md`, 3.4, 3.5 and 3.13. ADR-012 (engine work as jobs), ADR-014 (adapter sandbox), ADR-016 (refused edits).
