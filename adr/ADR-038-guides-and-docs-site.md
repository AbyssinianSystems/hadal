# ADR-038: User Guides Are Markdown Whose Steps Run, Built Into a Site With mdBook

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

User guides should have a screenshot at each step and not go stale (issue #164). Step files (ADR-037) take the screenshots. What is left is how a guide's text and its steps share a file, how the text names commands, and what turns the result into a site (issue #162).

| Option for a step's syntax | For | Against |
| --- | --- | --- |
| 1. Options after the code block's language: `hadal-step shot=tinted crop=window` | Short | A second syntax for what a step file already says, with its own quoting rules |
| 2. The code block holds the inside of a step file's `step` | One grammar, one parser, one set of errors | Two or three more lines per step |

| Option for the site | For | Against |
| --- | --- | --- |
| 1. mdBook | One binary, pinned by checksum. Search built in. Reads plain Markdown | Plainer than Starlight, and no step components |
| 2. Astro Starlight (the reference site appears to use it) | Better looking as it comes, step components | A large npm tree to pin and audit in a Rust repo |

## Decision

- One Markdown file per guide in `docs/guide/`, listed in its `SUMMARY.md`. A page that is not listed is an error.
- Option 2 for steps. A `hadal-guide` code block holds a step file's `hadal` and `project` blocks, and is not shown. A `hadal-step` block holds the inside of one `step`: `command` blocks, then at most one `capture`. The step's name is the heading above it.
- On the site a step shows its screenshot, then its commands as a command file, folded. Each guide ends with all its commands in one file that runs, and links to the files it needs.
- In the text, `{{command ID}}`, `{{shortcut ID}}` and `{{menu ID}}` become a command's title (linked to the reference), shortcut and menu path. An unknown id, or a command with no shortcut or menu, is an error. `hadal commands --json` now has each command's `help`, `menu` and `shortcut` for this.
- The command reference, one page per command set, is generated from the same JSON.
- Option 1 for the site. Its colours come from the token file. One theme: dark.
- `abyss-hadal-guide` (binary `hadal-guide`) does all of it except running mdBook, and drives the `hadal` binary, so it links no GUI code. `scripts/build-guides` builds the site into `out/guides/book`.

What stops a guide going stale:

| Can go stale | Guard |
| --- | --- |
| Commands, arguments, versions | A test runs every guide headless on each OS, in the required `test` job |
| Command names, shortcuts and menus in the text | Filled in from the registry by the same test |
| Labels and panels a screenshot points at | The Linux `test` job also takes the screenshots |
| Screenshots | Never committed; made on every build |
| The rest of the text | Nothing. The `gallery` workflow lists the screenshots a pull request changes, which says what to read again |

## Consequences and Tradeoffs

- A guide can only show what commands do. A step in another program (`tide`, a file manager) is text with no screenshot.
- The generator writes plain Markdown with a little HTML, so another site generator would replace `book.toml`, the colours and the end of the script, not the guides.
- On GitHub a guide shows its blocks and `{{...}}` as written. The site is the version to read.
- mdBook publishes no checksums. The pinned ones are of the files as downloaded on 2026-12-22.

## Open Questions

- None. Where the site is published: ADR-039.

## Related

- Issues #162 (this), #163 (publishing), #164 (plan).
- ADR-006 (grammar), ADR-007 (pins), ADR-028 (`hadal commands --json`), ADR-037 (step files).
