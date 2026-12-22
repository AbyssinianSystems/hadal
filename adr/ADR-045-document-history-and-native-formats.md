# ADR-045: History Is Saved Only in Hadal's Own File Formats

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

Undo history lives in memory. Closing a document or crashing loses it, unless the user exported a recipe first. Issue #67 asks for history that lives with the document and edits that survive a crash. Issue #32 asks whether Hadal has its own file formats or uses open standards.

Where saved history could live:

| Option | For | Against |
| --- | --- | --- |
| Only in Hadal's own formats | One place to look; one file to move, share or delete | An edited PNG saved only as PNG has no history after it closes |
| Also in a sidecar beside foreign files | An edited PNG keeps its history | Gets separated from its file; can be shared by accident with the edits and paths in it |
| Also inside foreign files (PNG text chunks, TIFF tags) | Travels with the file | Leaks edits and paths to whoever receives the file; many tools drop unknown data |

"Foreign" here means any format that is not Hadal's own: PNG, JPEG, PSD, PDF and so on.

Rihoj decided on 2026-12-22: own file formats; history saved only in them, with no sidecars; exports carry no history and no source paths; a prompt to save a copy in our format; and an optional autosave at the user's own cadence into a folder they choose. Points marked "default" below are Claude's and can change without a new record until they are built.

## Decision

**Formats**

- Each app saves documents in a Hadal format of its own. Open standards (OpenRaster, SVG, OpenTimelineIO, PDF) and other tools' formats are for import and export.
- A Hadal document holds its content, its undo history, the command versions that history was written with (ADR-007), and any pixels a command's arguments cannot reproduce, such as brush strokes and pasted images. Reopening it restores undo and redo.

**Save and export**

- Save writes a Hadal document. Export writes a finished file for use elsewhere.
- An export carries no history and no source paths, whatever its format. There is no option to include them.
- Hadal writes no history sidecars.
- `history.export_recipe` stays. A recipe is a file the user asks for by name, not part of an export.

**Prompt to save a copy in our format**

- When a foreign file has edits that are not in a Hadal document, closing it or quitting asks the user to save a copy in our format. The choices are save a copy, close without saving, and cancel.
- Exporting to PNG does not count as saving, so the prompt still appears after an export.
- Saving a copy never changes the original file. The tab then continues as the Hadal document (default).
- Saving a copy is a registry command, like every other action. Headless runs (`hadal run`, `hadal serve`, Tide) never prompt.

**Crash journal**

- Every open document with edits has a journal, foreign files included. It is always on and lives in the Hadal state folder (ADR-004), not beside the file.
- A committed command is written to the journal, with any pixels it needs, before it counts as done. After a crash, the next start offers to recover the document.
- The journal is for recovery, not saved history. It is deleted when the document closes normally, including when the user closes without saving.

**Autosave**

- Off until the user turns it on and picks a folder. The user sets how often it runs.
- Each autosave writes a copy in our format, with history, into that folder. It covers foreign files and Hadal documents alike.
- It never writes to the original file or to the user's own saved document.
- It keeps the newest few copies of each document and deletes older ones. The number is a setting, 3 to start with (default). It deletes only files that autosave wrote.
- It skips a document that has not changed since its last autosave (default).
- An autosave is not a save: the prompt on close still appears (default). Copies stay in the folder after the document closes (default).
- If the folder is missing or full, the status bar says so and editing continues.
- Autosave does not replace the journal. The journal recovers every committed edit after a crash; autosave keeps older versions the user can open.

## Consequences and Tradeoffs

- Someone who edits a PNG and closes without saving a copy loses the history. The prompt is the only guard.
- A Hadal document contains its history, and so do autosave copies. Sharing one shares the edits. The way to share without them is to export.
- An autosave folder inside a synced or shared folder uploads those copies.
- Every app needs its own format before it can save, and old documents must keep opening after a command version changes.
- Hadal documents and autosave copies can be much larger than their source, because they hold pixels as well as commands.
- Writing the journal before each command completes costs disk time. Measure it on brush strokes and slider drags before fixing how often it flushes.
- "No history and no source paths" covers what Hadal adds. Metadata already in a source image, such as GPS, is a separate choice; export policies can check it once Tide can read it (ADR-033).
- Harbor's XMP sidecars hold ratings and tags, not history, so ADR-025 is unchanged.
- Nothing here is built yet. Today `file.export` is the only way to write a document, and `.hstb` holds pixels only.

## Open Questions

- The container's layout (issue #67 suggests a zip), file extensions, and whether apps share one container.
- How often to store a snapshot, so that a long history opens without replaying every step.
- Whether a document embeds its source or links to it. Embedding suits images; video is too large. Links would follow ADR-008.
- Whether a Hadal format needs a Contracts domain once app repos read each other's documents. Ask before creating one.

## Related

- Issues #67 (history and crash journal) and #32 (file formats, settled here).
- ADR-004 (state folder), ADR-006 (recipe grammar), ADR-007 (command versions), ADR-008 (relative paths), ADR-025 (Harbor sidecars), ADR-033 (export policies).
- `docs/design-engine-ports.md`, "Scale and reliability".
