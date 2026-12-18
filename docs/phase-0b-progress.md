# Phase 0b progress: shell 0.1 on iced

Started 2026-12-18. Code under `crates/` (root Cargo workspace). Unlike the spikes, this is the start of the real crates.

## Run it

- `cargo run -p abyss-hadal-shell --bin hadal`: GUI.
- `cargo run -p abyss-hadal-shell --bin hadal -- run examples/stub/edit.hcl`: headless. Runs a command file with no window and prints one line per command plus each document's state.
- `cargo run -p abyss-hadal-shell --bin hadal -- commands`: lists every command with its id, version, kind, shortcut and parameters.
- GUI flags: `--open FILE`, `--run FILE` (the same command file, run inside the GUI), `--palette QUERY`, `--menu NAME`, `--shot PNG` (in-app screenshot, then exit).
- Environment variables:
  - `HADAL_CONFIG_DIR`: where `layout.toml` lives. The default is the OS config folder plus `Hadal`.
  - `HADAL_TOKENS`: loads a token file from disk instead of the built-in dark set.

## Crates

| Crate | Kind | What it holds |
| --- | --- | --- |
| `design-tokens` | standalone | Typed token structs loaded from TOML. Missing, unknown or malformed tokens are load errors. Has sRGB and linear helpers. |
| `command-registry` | standalone | `CommandSpec` (id, version, kind, typed params, shortcut, menu), `Registry` (validation, defaults, dispatch), `History` (undo and redo through commands), palette filter, `Shortcut` (`Mod` = Ctrl or Cmd) |
| `dock-layout` | standalone | Split tree of tabbed panel groups, with move and select operations, saved as TOML |
| `abyss-hadal-core` | suite | Workspace state, the shell's command set, HCL command files and recipes, `Shell::run` (the single entry point). No UI toolkit dependency. |
| `abyss-hadal-shell` | suite, binary `hadal` | iced GUI and headless front end. The GUI turns every action into an `Invocation` for `Shell::run`. |

Standalone crates import no suite code, and none depends on iced.

## Shell 0.1 items

| Item (`plan.md`, "Shell first") | Status |
| --- | --- |
| Window and docking: regions, dockable panels, document tabs, saved layouts | Built. All seven regions are present. Panels dock through `pane_grid`: drag a group by its tab bar, resize splits. Document tabs sit above the canvas. `layout.save` writes the layout and it is restored on start. Moving a tab between groups works only through the `layout.move_tab` command; there is no drag for it yet. |
| Design system: dark tokens from a text file on every shared component | Partly. Every colour, spacing, radius and type size comes from `assets/tokens/dark.toml`. The token values are still Claude Design v0, which the owner has not reviewed. The gate needs reviewed tokens. Shared components wait for component specs. Inter and JetBrains Mono are not bundled; see below. |
| Command registry: typed schema and version; palette, shortcuts, menus and history read from it | Built. The palette also builds a parameter form from the command's schema. |
| History as code: undo and redo through commands; export a session as a recipe | Built. History keeps one stack per document, and recipes are HCL. `recipe.apply` reloads a recipe, and a test shows export then reload gives the same state. |
| Headless mode: same binary, commands from a file or local IPC | File: built. Local IPC: not started; it comes with the port harness. |
| Workflow orchestrator v0 | Not started |
| Engine port harness, stub adapter, conformance runner | Not started. Waits on the owner decisions in `design-engine-ports.md` section 8. |
| GPU viewport: 100 MP at 60 fps, plus the linear-light colour pipeline | Not started. Next slice. |
| CI on three OSes | Not started. The repo has no remote yet. |

## Formats (proposal, owner to confirm)

Command files and recipes share one HCL grammar (`crates/abyss-hadal-core/src/recipe.rs`):

```hcl
recipe {
  format = 1
  source = "C:\\path\\photo.raw"
}

command "stub.set_tint" {
  version = 1
  color   = "#FF8800"
}
```

- A command file is a list of `command` blocks, run in order. Relative paths resolve against the file's folder.
- A recipe adds the `recipe` header and may hold edit commands only.
- History records each command as validated, with values normalised and defaults filled in. A recipe therefore states every parameter, even if a default changes later.
- `file.open` stores the absolute path, so a recipe names its source the same way from any working folder. Second look: absolute paths make recipes machine-specific. Relative-to-recipe paths may suit sharing better.
- `version` is reserved in a `command` block, so no command can have a parameter named `version`.
- `recipe.apply` validates every command before running any, so a bad recipe changes nothing.
- Layout files are TOML (`dock-layout`). Token files are TOML.

## Verified on Windows (2026-12-18)

- `cargo test --workspace`: 25 tests pass. They cover:
  - tokens 5, registry 6, dock layout 3, core 10, GUI dock bridge 1;
  - validation errors, undo and redo, recipe round trip, refusing non-edit commands in recipes, relative paths, stopping at the first failure, layout save and load, a bad layout file falling back to the default.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean. `cargo fmt --check`: clean.
- `reuse lint`: compliant.
- `hadal run examples/stub/edit.hcl`: runs 5 commands and exports the recipe to `out/stub/`. A second command file applies it to a fresh document with the same state.
- Transitive licences listed in `PROVENANCE.md`: no GPL-3.0-only crate.
- In-app screenshots (iced `window::screenshot`, not desktop capture) show:
  - the document with its properties and history;
  - the palette filtered to `zo`;
  - the Edit menu open.

- Escape closes the palette in one press: a focused text field captures Escape, so navigation keys come through `iced::event::listen_with`. Written from the iced source and not checked by hand.

Not verified by the agent (owner hands-on):
- Clicking, typing and shortcuts in the GUI.
- Pane drag and resize, then save and restore.
- File dialogs.
- How it feels.

WSL2 (Ubuntu, Rust 1.100.1): `cargo test --workspace` passes (25 tests), and `hadal run examples/stub/edit.hcl` completes with `DISPLAY` and `WAYLAND_DISPLAY` unset, so headless mode needs no window system. No macOS run, no bare-metal Linux run, no GUI run on Linux.

## Deviations and second looks

- Tokens added beyond `design-system.md`:
  - `scrim` (#000000A6, dims the window behind the palette);
  - `region.*` sizes: title bar 36, status bar 24 and document tabs 32 are guesses; tool rail 48 is from the doc;
  - `elevation.float` written as tokens.

  Claude Design should confirm or replace them.
- Fonts: the UI uses iced's default sans and mono at the token weights. Bundling Inter and JetBrains Mono (both OFL-1.1) means adding the font files and recording their licence.
- Menus are hand-built: fixed-width buttons with a dropdown overlay. iced 0.14 has no menu bar, and `pick_list` sizes itself to its longest item. Items do not grey out when they cannot run (for example Undo with an empty history); the command fails with a status message instead.
- Active tabs show a full accent outline, not an underline: iced borders cannot draw one side only.
- Pane drag and resize send `layout.set` with the whole layout as TOML on every resize event. It is cheap at this size; revisit if layouts grow.
- On this Windows machine `reuse lint` 6.3 scans git-ignored folders below the root (`spikes/target`, `spikes/toolkit/slice-gpui/target`), though `git` lists them as ignored. The root `target/` is skipped. That is why it counts about 11,600 files. Not root-caused. The example writes its output to the root `out/`, which lint skips. A clean CI checkout has none of these folders.
- The palette stays open across a command that asks for parameters: it closes, then reopens with the form.
- Suite crates use the `abyss-hadal-` prefix, which the owner chose. The standalone crates (`design-tokens`, `command-registry`, `dock-layout`) have neutral names, because they are meant to be publishable. Confirm.
