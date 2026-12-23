# ADR-025: Harbor Reads Folders Live and Keeps Ratings and Tags in XMP Sidecars

Status: Approved
Date: 2026-12-21
Owners: Rihoj
Approvers: Rihoj
Amended by: ADR-055 (new names: Harbor is now Remora, `harbor` is now `remora`)

## Context

Phase 0c needs the asset browser (`docs/plan.md`). Issue #13 had no scope, so one was proposed. Rihoj chose on 2026-12-21: a headless browser with ratings and tags in XMP sidecars, plus a list-style GUI panel in the same change, built without Claude Design input and without thumbnails.

Where ratings and tags live:

| Option | For | Against |
| --- | --- | --- |
| XMP sidecar beside each file | Open standard, plain text, moves with the file, other tools can read it | Extra files in the user's folders; two naming habits; other tools' fields must survive an edit |
| One store in the state folder | Folders stay clean; quick to search | Moving a file outside Harbor loses its tags; nothing else can read it |

## Decision

- `abyss-hadal-harbor` holds the library and the `harbor` command line. The shell's `harbor.*` commands and Tide's `source "harbor"` call the same library.
- No index and no database. A folder is read each time it is shown or queried. The panel reads again on `harbor.refresh`; it does not watch the folder.
- Harbor owns two XMP fields: `xmp:Rating` (0 to 5; it reads -1, "rejected", and does not write it) and `dc:subject` (tags, compared ignoring case).
- Edits cut and replace only those fields in the sidecar's text, at byte ranges from the parser (`roxmltree`). The result is read back before it is saved; if it does not match, the edit fails and the file is untouched. A sidecar that does not parse is reported and never overwritten.
- Names: Harbor writes `photo.jpg.xmp`. If that does not exist and `photo.xmp` does, Harbor uses `photo.xmp` in place, but only when no other file in the folder has the same stem. Otherwise it could not tell whose metadata it is.
- Writes are atomic. A new sidecar takes the asset's read and write permissions; an existing one keeps its own.
- `source "harbor"` takes `path`, `glob`, `min_rating` and `tags` (all must be set). An unreadable sidecar is an error when the source asks about ratings or tags, so a file is never dropped silently.
- `harbor.rate`, `harbor.tag` and `harbor.untag` change files, not a document, so they are not in undo history or recipes.

## Consequences and Tradeoffs

- Ratings are not part of Tide's cache key. Changing one changes which files a build picks, not whether a picked file is cached.
- Reading a folder opens every sidecar in it. 20,000 files with 10,000 sidecars took 0.14 to 0.20 s with a warm cache (release build, cloud box). Network drives and cold disks were not measured.
- Two programs changing one sidecar at the same moment: the last write wins. There is no lock file, since it would litter the user's folders.
- A RAW and JPEG pair that shares an Adobe `photo.xmp` shows as unrated in Harbor until each has its own sidecar.
- Tools that keep tags in a second field (Lightroom's `lr:hierarchicalSubject`) keep it unchanged, so a tag removed in Harbor can still show there.
- Some tools read embedded metadata, not sidecars, for JPEG and PNG. Harbor does not read or write embedded XMP.

## Open Questions

- Should a RAW own a shared `photo.xmp`? Lantern's RAW work decides.
- Panel design: needs Claude Design. Thumbnails need the image codec port (ADR-009, #72).

## Related

- Issue #13, #72 (image codec port), #115 (queue panel, also waiting for design), #16 (watch folders).
- `docs/phase-0c-progress.md` ("Harbor"), `docs/workflow-language.md`.
- ADR-001 (Harbor stays in hadal), ADR-009, ADR-011 (crate and binary names).
