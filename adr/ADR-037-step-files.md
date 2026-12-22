# ADR-037: Step Files Drive Screenshots, and What Only a Screenshot Needs Is Not a Command

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

User guides need a screenshot after each step, made by the app so they cannot go stale (issue #164). `hadal --run FILE --shot PNG` takes one picture, after the whole file (issue #161). It also saves a picture and exits 0 when a command failed, and the Properties panel shows the build machine's path.

Two things a guide shows have no command: an open menu, and text typed in the palette. The rule is "no GUI-only features".

| Option for menus and palette text | For | Against |
| --- | --- | --- |
| 1. Commands, such as `menu.open` | One mechanism | Opening a menu changes nothing a workflow could use, and each one is a command to version and keep (ADR-007) |
| 2. Options of the screenshot | Nothing new in the registry | A second kind of thing in the file |

| Option for finding a control | For | Against |
| --- | --- | --- |
| 1. Coordinates in the file | No code | Wrong after any layout change, with no error |
| 2. iced's widget selectors, in the running window | The same lookup the GUI tests use. A label that is gone fails the run | Labels in the file follow the UI's wording |

## Decision

- A step file is HCL: the `hadal` header (ADR-007), an optional `project { files = [...] }`, and `step "<name>"` blocks. A step holds `command` blocks (ADR-006 grammar, unchanged) and at most one `capture "<file name>"`, last.
- `hadal --steps FILE --out DIR` runs it in the window and writes `DIR/<file name>.png` for each capture.
- Option 2 for both. A capture takes `crop` (`window`, `menu`, `palette` or a panel id), `outline` (a label as shown), and `menu` or `palette` (open for that picture only). What a user does to a document, a file or the layout stays a command.
- With a menu or the palette open, `outline` looks only there. A label that matches nothing, or more than one thing, is an error.
- Commands run as in a headless run: each waits for its work, and a refused edit is rolled back (ADR-016). The first failure ends the run, exits 1 and names the step. Bad pins, commands, menus and regions are refused before the window opens.
- Every run works in `/tmp/hadal-guide` (the temp folder on Windows), emptied first and removed after, with its own config, state and cache. The path is fixed so that pictures of it are the same each time, so runs on one machine take turns.
- The window is 1600x1000 at scale 2 on any display. A window that cannot reach that size is an error.

## Consequences and Tradeoffs

- The guide generator (issue #162) can emit step files and needs no picture code of its own.
- Renaming a button breaks the guides that outline it. That is the intent.
- The outline goes round the smallest box that holds the label. For a menu item or palette row that is the row's text, a little narrower than its highlight.
- On Windows the temp folder's path holds the user name, so published pictures should come from Linux.
- Uses iced's `selector` feature, which the component gallery (issue #160) already turned on.

## Open Questions

- Hover and drag states cannot be captured.
- The palette's text field is drawn without focus, as in `--shot`, so a blinking caret cannot change a picture.

## Related

- Issues #161 (this), #162 (guide format), #164 (plan).
- ADR-006 (grammar), ADR-007 (pins), ADR-012 (jobs), ADR-016 (refused edits).
