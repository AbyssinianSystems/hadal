# Phase 0c progress

Shell services (`docs/plan.md`, "Phase 0c"): asset browser, export queue as workflow runner, font manager, watch-folder triggers, policy checks on export. Gate: a watch folder starts a workflow that exports through a policy.

## Gate (issue #18, 2026-12-22)

Met, for stub files. The plan names no owner check for this gate.

- Test: `gate_0c_a_watch_folder_starts_a_workflow_that_exports_through_a_policy` in `crates/abyss-hadal-tide/tests/queue.rs`, with real `tide`, `hadal` and stub adapter processes. A file that breaks the policy exports nothing and the next one still runs. The export is compared with the CPU reference renderer.
- It runs `examples/workflows/watch.tide.hcl` as shipped. The steps to try it by hand are at the top of that file.
- Linux and Windows run it on every pull request; macOS runs it when a release branch is cut and in every release (ADR-061).

Second looks:
- The gate covers the queue, watch folders and policies. It uses neither Remora nor the font library.
- The gate test is headless. In the GUI, a watch is registered from the palette (`queue.watch`) and its runs show in the Queue panel, but the runner is started from a terminal.

## Export queue (issue #14, ADR-020, 2026-12-20)

Headless half built; the GUI view of it is below ("Queue panel").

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
- An approval goes to one run, then leaves the entry; the build keeps it in the Tide state, bound to the inputs' content (ADR-022).
- States: entries are pending, running, waiting, complete or failed; inputs and rows use all seven (`workflow-language.md`). Cancelled is failed with reason `cancelled`.
- `tide build` output and exit codes are unchanged; it passes no event sink and cannot be cancelled.
- Tests: `crates/abyss-hadal-tide/tests/queue.rs` (real `tide`, `hadal`, stub adapter): order and byte-identical exports, restart after a killed runner, shared and per-file pauses, failure text, cancel mid-request, the shell's commands, the same over IPC (`hadal send`), and a running entry that outlives the shell that queued it.

Second looks:
- The restart test kills the runner outright while a build runs (its shell goes too, #116).
- Cancel is polled (200 ms), and the GUI palette path is covered only through the shared registry and command files, not a GUI test.
- Inputs finished in the 2 s before a runner dies rerun (state save interval, #47).

## Queue panel (issue #115, ADR-023, 2026-12-21)

Built. The Queue tab (beside History and Layers) lists the entries; the picked one shows its inputs and steps with the workflow step indicator. The status bar shows the running entry.

- Code: `crates/abyss-hadal-shell/src/gui/queue.rs`. It reads the same store as `tide queue list`, every 500 ms on its own thread.
- Approve sends `queue.approve` (one button per waiting pause, plus one per file at a per-file pause); Cancel sends `queue.cancel`. The GUI does not start a runner: `tide queue run` does.
- With nothing picked, the panel follows the running entry, else the first waiting one, else the last.
- Past 200 inputs in a build it draws the failed, waiting and running ones first and says how many are left out.
- Tests: `gui/queue.rs` drives the real view headless (states, cancel, shared and per-file approval, errors, the reader thread).

Confirmed by the owner on 2026-12-24 (#171), with the reason cut to one line. Still to be drawn on the design board:
- Entry row: `row` states (default, hover, selected) with a status dot, id, file name, the state word and one line of the reason, cut at the row's edge. The detail below the list has the whole reason. No thumbnail, and taller than `control.row-height` when it has a reason.
- `running (cancelling)`: a cancel the runner has not acted on yet. No dot of its own.
- Step rows: the step indicator indented under its input, state word on the right, a small secondary Approve button at a per-file pause.
- Status bar cell: status dot, then `ID FILE: STATE`.
- Empty queue and "Pending entries start when..." notes in `text.muted`; an unreadable store in `status.error`.

Second looks:
- Approve and cancel do not appear in the History panel, although #115 asked for it: history holds a document's edits (ADR-023).
- The entry list does not scroll to the shown entry; in a long queue the running one can be below the fold (its detail and the status bar still show it).
- A saved `layout.toml` from before this falls back to the default layout, with a warning.

## Cache key reads recipe contents (issue #106, 2026-12-20)

A step's `recipe` file is now hashed by its bytes into each input's key (key format `tide-key-3`), so editing a recipe reruns its inputs. A recipe that cannot be read fails `tide plan` and `tide build`, once per recipe. Existing state reruns every input once because the key format changed.

## Serve handshake and engine versions in the cache key (issue #46, ADR-028, 2026-12-22)

- `hadal serve` and its clients open with `hadal-ipc 1 <build id>` (now 2, ADR-035); responses are JSON, one result per command.
- `hadal commands --json [--engines]` describes a build for other programs.
- Tide's key format is `tide-key-4` (now 5): another hadal build, or another version of an engine an input uses, reruns it. Existing state reruns every input once and its pauses ask again.

Second looks:
- Any new hadal commit reruns everything, even one that cannot change output.
- Local builds are all `<version>+dev`, so a local rebuild reruns nothing. Delete the state file to force it.

## GPU or CPU setting (issue #203, ADR-049, ADR-051, 2026-12-23)

- Edit > Settings (`Mod+,`, `settings.open`): Automatic, each GPU and each CPU the engines list, and a thread limit for the CPU. Below it, what each engine runs on. Engines with no choice of device (the image codec port) say they ignore it.
- `device.use` chooses for the run, or for good with `save = true`; `device.list` prints the ids. The saved choice is in `settings.toml`.
- The status bar names the devices in use, and each engine that is not on the chosen one, with the reason.
- The stub port has devices too, with a pretend GPU for tests. `crates/abyss-hadal-stub/tests/two_ports.rs` runs it and the raster port's fake engine under one setting, headless and as the window does.

Not on the design board, for Claude Design to confirm or replace: the whole settings page (a palette-style panel with list rows) and the status bar cells.

Second looks:
- The layer engine (#188) runs on a GPU, tested on an RTX 5060 Ti in Windows, on software ones and on the virtual one of the macOS CI machine. The other engine with devices is a fake.
- Opening the page starts every engine that has devices, to ask for its list.
- The CPU row shows a processor's threads, but the stub engine does not use the limit: it renders on one thread.

## Remora (issue #13, ADR-025, 2026-12-21)

Built: library, `remora` command line, shell commands, Tide source and a list-style GUI panel. Thumbnails are not built; the image codec port they waited for is (#72).

```sh
remora find shots -min-rating 4 -tag final     # RATING TAGS PATH; -r, -name, -type, -paths
remora show shots/a.jpg
remora rate 5 shots/a.jpg shots/b.jpg
remora tag final shots/a.jpg                   # remora untag final shots/a.jpg
```

- Ratings and tags are in an XMP sidecar, `a.jpg.xmp` (or an existing, unambiguous `a.xmp`). Other tools' fields stay as they are.
- Shell commands: `remora.browse`, `remora.refresh`, `remora.filter`, `remora.rate`, `remora.tag`, `remora.untag`. Tide: `source "remora"` (`workflow-language.md`).
- Panel: a Remora tab beside History, Layers and Queue. Lists the folder, filters it, rates, tags and opens files. A layout saved before the panel existed keeps its arrangement and gains the tab.
- Tests: `crates/abyss-hadal-remora` (XMP edits, folders), `crates/abyss-hadal-remora-cli` (command line), `shell/tests.rs` (commands, stale reads, old layouts), Tide's `plan.rs` (source), the GUI's `remora_panel_drives_the_commands`.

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

Not built: GUI panel and font picker (needs Claude Design input), online catalogues, an export policy rule on fonts (needs an export that embeds fonts, ADR-033).

Second looks:
- The lookup API is a guess until Ammonite's text uses it (Phase 2).
- Embedding permission is the flag in the font file, not its licence. "Preview and print" counts as embeddable.
- An `oblique` request never uses a variable font's `slnt` axis.

## Watch folders (issue #16, ADR-027, 2026-12-22)

Built, headless: a `source "watch"` in a workflow, registered with the queue, starts runs for the files that land.

```sh
tide queue watch w.tide.hcl -var tint=#ff8800  # watch 1
tide queue run -watch                          # looks at the folders and runs the queue
tide queue watches                             # ID WORKFLOW, and what is wrong with a watch
tide queue unwatch 1                           # runs already queued stay
```

- Shell commands: `queue.watch` (`path`, `state`, `vars`), `queue.unwatch` (`id`).
- A file counts after 2 s without a change. Each batch is its own entry and lists its files (`tide queue show`), so an approval covers those files only. A watch approves nothing.
- Code: `crates/abyss-hadal-tide/src/watch.rs` (the look), `crates/abyss-hadal-core/src/queue/watch.rs` (the store).
- Tests: `watch.rs` (settling, once per change, batches during a review, cached files, broken workflows), `tests/plan.rs` (source, export loop, partial plans), `tests/queue.rs` (real `tide` and `hadal`: two batches, each approved on its own).

Not built: a GUI list of watches (their entries show in the Queue panel), subfolders, asset-tag triggers.

Second looks:
- A file in a waiting run that is overwritten before the approval is processed is approved as overwritten (ADR-022's open gap).
- Two workflows that export into each other's watch folders loop.
- The 2 s settle time and one look a second are Claude's picks, not measured on a slow or network copy.

## Policy checks on export (issues #17 and #26, ADR-033, 2026-12-22)

Built: `policy` blocks in workflow files, checked before an `export` reaches its path (`workflow-language.md`, "Policies"). Rules on size, bytes and format, for stub files.

- Code: `crates/media-policy` (expressions, rules, the check), `crates/abyss-hadal-tide/src/output.rs` (reads the facts), `export` in `apply.rs`.
- Tests: `crates/media-policy/tests/policy.rs`; Tide's `tests/plan.rs` (mistakes, cache key), `tests/gate.rs` (blocked, warned, passed) and `tests/queue.rs` (the 0c gate).

Not built: colour space, metadata, font and loudness rules (no export has them yet), checks on `file.export` outside a workflow, a warning state in the Queue panel (warnings are in the run's log).

Second looks:
- A step can still call `file.export` itself and skip the policy.
- One blocked file stops its build, so the files after it wait for the next run.

## Command set versions and upgrades (issues #69 and #44, ADR-007, ADR-035, 2026-12-22)

Built: one version per command set, pinned once in a `hadal` header by command files, recipes and Tide workflows, and an upgrade chain that brings older files to the current version as they are read.

- Code: `crates/command-registry/src/set.rs` (sets, pins, upgrade steps), `abyss-hadal-core/src/recipe.rs` (the header), `App::commands_version` and `AppCommands::upgrade` in `abyss-hadal-core/src/app.rs`. The changelogs are `docs/commands/hadal.md` and `docs/commands/stub.md`.
- Both sets are at version 1, so no real upgrade step exists yet. Tests use made-up sets: the chain in `command-registry/src/tests.rs`, an old recipe through a whole shell in `abyss-hadal-core/src/shell/tests.rs`.
- Files from before this do not load. The error says where the version goes.
- Recipe `format` is 2, the `hadal serve` protocol is 2, and Tide's key format is `tide-key-5`: existing state reruns every input once and its pauses ask again.

Second looks:
- Nothing detects a changed command that should have bumped its set. That is on review, with the rules in ADR-007.
- A file pinned at an old version may use a command added later: only the ids and arguments after the upgrade are checked.
- A step's `recipe` file is still not checked until it is applied, its pins included.

## Document history (issue #67, ADR-045, ADR-056, 2026-12-23)

Built: documents save with their undo history, unsaved edits survive a crash, and the window asks before edits are lost.

- Code: `History::restore`, `position` and `changes` in `command-registry`; `saved.rs` (the container), `journal.rs` (working folders, journals) and `saving.rs` (the commands) in `abyss-hadal-core`; `gui/unsaved.rs` in the shell.
- Commands: `file.save`, `file.save_as`, `doc.recover`, `doc.discard_recovery`. `file.open` opens Hadal documents. An app opts in with `App::document_type`.
- Tests: `crates/abyss-hadal-stub/tests/saving.rs` kills a process with unsaved edits and recovers every one, and saves, closes and reopens a document with undo and redo intact. `gui/unsaved.rs` clicks through both questions. A journal cut at any byte still reads.
- Tried by hand in the real window on Linux (Xvfb): the window's close button asks, and a start after `kill -9` offers the edits.

Second looks:
- Autosave (ADR-045) is not built.
- Painted documents (ADR-063, issue #269): the container and the working folder hold brush images, and tiles that an engine keeps. `crates/abyss-hadal-core/tests/documents.rs` tests both with an engine of its own. Tyrian saves `.tyrian` documents this way: `crates/abyss-hadal-shell/tests/tyrian.rs` kills a Hadal that is painting and gets every stroke back.
- The native file dialog of Save as was not driven by a test, and nothing was tried by hand on Windows or macOS.
- Only documents of an app with `document_type` can be saved. That is the stub for now, since images open as shell documents that no app edits.
