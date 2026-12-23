# ADR-056: A Hadal Document Is a Zip of Its Source and Its Recipe, and Edits Are Journalled in the State Folder

Status: Approved
Date: 2026-12-23
Owners: Rihoj
Approvers: Rihoj

## Context

ADR-045 decided that history is saved only in Hadal's own formats, that a crash journal is always on, and that closing with unsaved edits asks first. It left open the container's layout, file extensions, whether apps share a container, whether a document embeds its source, and how often to store a snapshot. It also asked for a measurement before fixing how often the journal flushes. Issue #67 builds it, so these need answers.

Measured on a cloud container (release build, stub app, 10,000 edits in one document):

| What | Time |
| --- | --- |
| One edit, without a journal | median 1 µs |
| One edit, journalled | median 2 µs, 99th percentile 28 µs, worst 426 µs |
| Recover 10,000 edits | 39 ms |
| Save with 10,000 edits | 28 ms |
| Open with 10,000 edits | 56 ms |

## Decision

**Hadal document**

- One container for every app: a zip archive, stored without compression. The extension says which app owns it, and the app declares it (`App::document_type`). The stub app's is `.hstubdoc`.
- It holds `document.toml` (format, app, source name), `history.hcl` (the applied edits), `redo.hcl` (the undone ones) and `source.<ext>` (the file the edits apply to, byte for byte). The two histories are ordinary recipes, so ADR-006, ADR-007 and ADR-008 cover their grammar, versions and paths.
- The source is embedded. A link to it, for video, waits for the first app that needs one.
- No snapshots. Opening replays the edits, which only sets the document's state. The engine renders the result once.

**Save**

- `file.save_as` writes a Hadal document and the tab goes on as that document. `file.save` writes to it again. Both run off the window's thread and replace the file in one step.
- From the first save, or from opening a Hadal document, engines read Hadal's own copy of the source in a working folder. The original can then change or go.
- If the original changed on disk since it was opened, saving is refused, because the copy would not match what the user sees.

**Crash journal**

- Each document with unsaved edits has a folder in `documents/` in the state folder, with a journal: a first line with the whole history, then one line per command. A line cut short by the crash is dropped.
- A line is handed to the operating system before its command returns, so it survives the end of the process. The flush to disk (`fsync`) runs on another thread right after, so a power cut can lose the last moment of edits. Waiting for it on every edit could cost more than a frame.
- If a journal cannot be written (a full disk), editing goes on and the status bar says so.
- A lock in the folder, which the operating system releases when the process ends, tells a crash from a document open in another window.
- The next start of the window offers the edits. `doc.recover` and `doc.discard_recovery` do the same from anywhere. A recovered document counts as unsaved. If its source changed or its engine does not start, the journal is kept.
- Only the window journals. A headless run does not: its edits come from a command file that can run again, and every killed batch would otherwise be offered in the window. This narrows "every open document" in ADR-045.

**Questions**

- Closing a document or quitting asks only in the window, and only if the edits are not in a Hadal document. Undoing back to what was saved counts as saved.
- Quitting with several asks about each in turn. Cancel keeps all of them open.

These commands are additive: the `hadal` command set goes up one version.

## Consequences and Tradeoffs

- A document is as large as its source plus its history text, and saving writes all of it each time.
- Anyone can unzip a document, read its history and apply `history.hcl` as a recipe.
- The working copy doubles the disk space of a source while its document is open.
- Edits that carry pixels (brush strokes, pasted images) have no place in the container or the journal yet. No command makes them today. The first app that does adds them to both before it ships, under a new container format if older builds would misread it.
- Replay is cheap because edits only set state. An app whose edits compute something in their handler would need snapshots.
- The timings are from a cloud disk that answers an `fsync` in 0.05 ms. Consumer disks are slower, which is why the flush is off the window's thread, but none was measured.

## Open Questions

- Autosave (ADR-045) is not built.
- Whether the container needs a Contracts domain once app repos read each other's documents. Ask before creating one.
- How a document links to a source too large to embed.

## Related

- Issue #67. ADR-045 (what is decided here in detail), ADR-004 (state folder), ADR-012 (jobs), ADR-016 (refused edits).
