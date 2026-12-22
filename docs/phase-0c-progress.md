# Phase 0c progress

Shell services (`docs/plan.md`, "Phase 0c"): asset browser, export queue as workflow runner, font manager, watch-folder triggers, policy checks on export. Gate: a watch folder starts a workflow that exports through a policy.

## Export queue (issue #14, ADR-020, 2026-12-20)

Headless half built. The GUI panel and status bar line are a separate issue (Claude Design input needed).

```sh
tide queue add w.tide.hcl -var tint=#ff8800   # queued entry 1
tide queue run                                 # runs pending entries, one at a time, then exits
tide queue list                                # ID STATUS WORKFLOW REASON
tide queue show 1                              # each input and step with its state
tide queue approve 1 review=a.hstb             # waiting -> pending
tide queue cancel 1                            # failed: cancelled
tide queue remove 1
```

- Store: `queue/` in the state folder (`hadal paths`), `-queue DIR` to use another. `queue.toml`, `runs/<id>.toml` (states), `runs/<id>.log` (the `tide build` text output).
- Runner: `tide queue run` exits once nothing is pending; `-watch` keeps waiting for new entries. A waiting entry does not hold up the ones behind it. One runner per queue. `-hadal` and `-timeout` as for `tide build`.
- Shell commands: `queue.add` (`path`, `state`, `vars` as `NAME=VALUE` lines), `queue.approve` (`id`, `pause`, `file`), `queue.cancel`, `queue.remove`.
- States: entries are pending, running, waiting, complete or failed; inputs and rows use all seven (`workflow-language.md`). Cancelled is failed with reason `cancelled`.
- `tide build` output and exit codes are unchanged; it passes no event sink and cannot be cancelled.
- Tests: `crates/abyss-hadal-tide/tests/queue.rs` (real `tide`, `hadal`, stub adapter): order and byte-identical exports, restart after a killed runner, shared and per-file pauses, failure text, cancel mid-request, the shell's commands.

Second looks:
- The restart test kills the runner outright while a build runs (its shell goes too, #116).
- Cancel is polled (200 ms), and the GUI palette path is covered only through the shared registry and command files, not a GUI test.
- Inputs finished in the 2 s before a runner dies rerun (state save interval, #47).

## Cache key reads recipe contents (issue #106, 2026-12-20)

A step's `recipe` file is now hashed by its bytes into each input's key (key format `tide-key-3`), so editing a recipe reruns its inputs. A recipe that cannot be read fails `tide plan` and `tide build`, once per recipe. Existing state reruns every input once because the key format changed.

## Harbor (issue #13, ADR-025, 2026-12-21)

Built: library, `harbor` command line, shell commands, Tide source and a list-style GUI panel. Thumbnails wait for the image codec port (#72).

```sh
harbor find shots -min-rating 4 -tag final     # RATING TAGS PATH; -r, -name, -type, -paths
harbor show shots/a.jpg
harbor rate 5 shots/a.jpg shots/b.jpg
harbor tag final shots/a.jpg                   # harbor untag final shots/a.jpg
```

- Ratings and tags are in an XMP sidecar, `a.jpg.xmp` (or an existing, unambiguous `a.xmp`). Other tools' fields stay as they are.
- Shell commands: `harbor.browse`, `harbor.refresh`, `harbor.filter`, `harbor.rate`, `harbor.tag`, `harbor.untag`. Tide: `source "harbor"` (`workflow-language.md`).
- Panel: a Harbor tab beside History and Layers. Lists the folder, filters it, rates, tags and opens files. A layout saved before the panel existed keeps its arrangement and gains the tab.
- Tests: `crates/abyss-hadal-harbor` (XMP edits, folders, command line), `shell/tests.rs` (commands, stale reads, old layouts), Tide's `plan.rs` (source), the GUI's `harbor_panel_drives_the_commands`.

For Claude Design (nothing on the board covers these; the panel uses existing tokens and the layer-row states):
- The panel's layout, the star control, removable tag chips, and the "sidecar unreadable" row state.

Second looks:
- The panel draws at most 500 rows and says how many it left out; the list is not virtual.
- It does not watch the folder: changes made elsewhere show after Refresh.
- Rating and tagging are not undoable.
- Sidecars were checked against hand-written Adobe-style XMP, not files saved by Lightroom, darktable or digiKam.

## Font manager (issue #15, ADR-024, 2026-12-21)

Headless local library built: `crates/font-library`, two shell commands and `hadal fonts`. No app uses it yet.

```sh
hadal fonts list [--project DIR]              # every face: source, weight, style, width, family, file
hadal fonts show Inter                        # axes, embedding permission, licence, SHA-256
hadal fonts find Inter --weight 600           # the one file for a request; exit 1 if missing
hadal fonts check fonts.toml                  # exit 1 if a listed font is missing or not embeddable
```

- Sources, in lookup order: the project's `fonts/` folder, the user's library (`fonts/` in the state folder, `hadal paths`), the OS.
- Lookup is exact. A missing weight, style or width is an error that lists what the family has.
- Commands: `font.import` (`path`), `font.remove` (`file`, the name in the library).
- Required fonts (`fonts.toml`): `format = 1`, then `[[font]]` with `family` and optional `weight`, `style`, `width`. The file's folder is the project.
- Tests: `crates/font-library/tests/library.rs`, and `fonts_are_imported_found_checked_and_removed` in `crates/abyss-hadal-shell/tests/cli.rs`.

Not built: GUI panel and font picker (needs Claude Design input), online catalogues, an export policy rule on fonts (#17).

Second looks:
- The lookup API is a guess until Ammonite's text uses it (Phase 2).
- Embedding permission is the flag in the font file, not its licence. "Preview and print" counts as embeddable.
- An `oblique` request never uses a variable font's `slnt` axis.
