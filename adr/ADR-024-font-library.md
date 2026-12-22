# ADR-024: Fonts Come from One Exact-Match Index, Read in Process

Status: Approved
Date: 2026-12-21
Owners: Rihoj
Approvers: Rihoj

## Context

Phase 0c needs a font manager (`docs/plan.md`; replaces Adobe Fonts in `docs/names.md`). Issue #15 had a title only. On 2026-12-21 Rihoj picked the scope "Local library, headless": index, lookup, import and remove, and a CLI over OS, user and project fonts, parsed in process, with no GUI and no downloads.

Workflows run on more than one machine, and each OS ships different fonts. The usual font matching picks the nearest face when the asked one is absent, so one workflow can export different results on two machines with no error.

Options for where font files are parsed:

| Option | For | Against |
| --- | --- | --- |
| In process, Rust parsers | Small; no port, adapter or host crate; works with no adapter present | An exception to engines-behind-ports; a parser panic is the shell's panic |
| Font port with its own adapter | Follows ADR-009's reasoning; a crash stays in the adapter | Much more to build, for metadata only |

Options for the parser:

| Option | For | Against |
| --- | --- | --- |
| fontdb 0.24 (MIT), plus read-fonts 0.47 (MIT OR Apache-2.0) | Pure Rust; fontdb knows the OS font folders; read-fonts is in the tree already | Two parsers; a second fontdb next to iced's 0.23 |
| fontique 0.14 (Apache-2.0 OR MIT) | Uses the OS font APIs, so it sees what the OS sees | Native bindings per OS, fontconfig's C library on Linux |

## Decision

- A standalone crate, `font-library`, holds the index, the lookup, the library folder and the required-font check. The core's `font.*` commands and `hadal fonts` use it.
- **Order:** the project's `fonts/` folder, then the user's library, then the OS. Within one source a static face wins over a variable one, then the first file by path.
- **Exact lookup.** Family (ignoring case), weight, style and width must all match, or be inside a variable font's axis ranges; the result then carries the axis positions. Anything else is an error that lists what the family has.
- **The library is a folder**, `fonts/` in the Hadal state folder. No index file: the folder is the record. Import copies a file under its own name and refuses a different file under a taken name. Remove deletes the copy. OS and project fonts are never changed.
- **Commands** `font.import` and `font.remove` change the library. Reading is `hadal fonts list|show|find|check`.
- **Embedding** is read from the font's OS/2 `fsType`. `check` fails for restricted, bitmap-only and undeclared fonts.
- **In process.** This crate reads metadata only (names, OS/2, axes). Shaping and drawing text stay behind the text port, out of process.
- **fontdb plus read-fonts.** fontdb finds and names faces; read-fonts reads what fontdb does not expose.

## Consequences and Tradeoffs

- A missing font stops a script instead of changing its output. People will see errors where other tools substitute.
- A hostile font file is parsed in the shell's process. A parser bug there could take the shell down. Malformed files in the project and library folders are skipped and reported; malformed OS fonts are skipped silently.
- fontdb scans known folders, so a font that an OS or font tool activates from elsewhere is not seen.
- Every scan reads the folders again. There is no cache to go stale; a GUI picker may need one.
- The library sits in the state folder because ADR-004 defines no data folder. Someone who clears the state folder loses their imported copies.

## Open Questions

- Should a required-font list pin a file by its SHA-256, so two versions of one font cannot pass for each other?
- Does the text port take a font as a file and face index, or as bytes? Settled with Ammonite's text (Phase 2).

## Related

- Issue #15 (scope), #17 (export policy, which can use the embedding data), #18 (0c gate, does not need this).
- ADR-009 (image decoding out of process, the rule this departs from), ADR-011 (crate naming), ADR-004 (folders), ADR-020 (the other store in the state folder).
