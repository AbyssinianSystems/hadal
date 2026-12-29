# ADR-063: A Document Holds the Images Its Brushes Name, and the Tiles Its Strokes Painted

Status: Approved
Date: 2026-12-29
Owners: Rihoj
Approvers: Rihoj
Amends: ADR-056 (the container, the working folder)

## Context

ADR-056 left edits that carry pixels out of the document container and the crash journal, for the first app that has them. That is Tyrian, with brush strokes (issue #269). ADR-059 stores a stroke as points, settings and a seed, so a history already has every stroke as text. Two things are missing:

- **Brush images.** A stroke names its tip and grain by path. A saved document that names files elsewhere loses them when it moves, or when they change.
- **Painted tiles.** Painting takes time, and a stroke can come out a step different on another device or with a later engine. ADR-059 says a cache of tiles has to cover that.

Measured on a cloud container (release build, CPU, 4 cores), for 3,000 strokes of 40 points on one layer of 4096 x 4096 pixels at 8 bits:

| What | Time |
| --- | --- |
| Open, with the tiles in the document | 0.7 s |
| Paint the strokes again | 9.9 s |
| Save | 0.2 s, for a file of 10 MB |
| First undo after opening | 15 ms |

What else could cover the tiles:

| Option | For | Against |
| --- | --- | --- |
| Tiles as a cache in the document (chosen) | Opens fast, with the same pixels everywhere. The strokes stay the truth | The file is larger |
| No tiles, paint again | Small files, nothing to build | Opening takes as long as painting, and pixels can change with the device or the build |
| Tiles only, strokes dropped | Fast | No undo, and against ADR-045 and ADR-059 |

## Decision

**Container format 2**

- `files/<hash>.<ext>` holds each image that a stroke's brush names, once, named by the SHA-256 of its bytes. The histories name it like this. A name that is not in the archive is refused, and so is one of any other form.
- `kept/<port>` holds what the engine of that port wants back on opening. The shell does not read it. It is a cache: if it is missing, damaged or from another version, the document opens and the engine works it out from the edits.
- `kept` entries are compressed (deflate, fastest level). The rest stays uncompressed, as in ADR-056.
- A document without either is still written as format 1, which older builds open. An older build refuses format 2 by its number, and from now on the message says that a newer Hadal wrote the file and to update.

**Brush images are copied when the stroke is made**

- The copy goes in the document's working folder, and the stroke names the copy. A picture that changes or goes later changes no stroke, and undo, saving and crash recovery all find it.
- This is for brushes only. A file that a command's own path parameter names stays a link, as ADR-056 has it.
- `history.export_recipe` writes such images to a folder beside the recipe, `<recipe>-files`, so the recipe works on another computer. Relative image names in a `brush.stroke` in a command file are now relative to that file, like every other path (ADR-008).

**Engines keep what they like**

- `PortEngine::keep` returns it on saving, and `EngineDoc::kept` is where the engine finds it. Neither knows about pixels.
- Tyrian keeps the tiles of each painted layer and mask, where they differ from the opened image. Each set of tiles says which strokes it belongs to, by a digest, so a history that someone changed by hand is painted again.
- It also keeps up to 64 MiB of tiles from earlier in the history, each about twice as far back as the one before. Undoing a number of strokes right after opening paints no more strokes than that number.

**Crash journal**

- Its format does not change. The brush images are in the same folder, on disk before the stroke's line is written.
- Recovery takes the tiles from the document the edits belong to. Strokes since the last save are painted again. For a document that was never saved that is all of them.

## Consequences and Tradeoffs

- A painted document is larger by its painted tiles. A layer painted edge to edge at 4096 x 4096 is 67 MB before compression at 8 bits, twice that at 16.
- Every save writes all tiles, as it writes the whole source.
- If a layer was deleted, its tiles are not in the document. Undoing the deletion after opening paints its strokes again.
- Past 64 MiB of earlier tiles, a long undo right after opening can paint more strokes than it takes away.
- Recovery reads the tiles on the window's thread, as it does the journal.
- Recipes with brush images come with a folder. Before, they named the user's own files.
- The cached tiles are in the byte order of the machine. All targets are little-endian.

## Open Questions

- Placing a second picture in a document: no command does that yet. The one that does decides between a copy in `files/` and a link.
- Autosave (ADR-045) will write the tiles each time. Whether that is too much depends on its cadence.

## Related

- Issue #269. ADR-008 (paths), ADR-045 (history in our own formats), ADR-056 (container and journal), ADR-059 (strokes as points and settings).
