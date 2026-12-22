# Phase 0b deviations and second looks

Split out of `docs/phase-0b-progress.md` on 2026-12-20. Where shell 0.1 departs from the design docs, and what still needs a second look. Section names in quotes point into `docs/phase-0b-notes.md` unless they say otherwise.

## Deviations and second looks

- Tokens added beyond `design-system.md`:
  - `scrim` (#000000A6, dims the window behind the palette);
  - `region.*` sizes: title bar 36, status bar 24 and document tabs 32 are guesses; tool rail 48 is from the doc;
  - `elevation.float` written as tokens.

  Claude Design should confirm or replace them.
- Fonts: Inter 4.1 (400, 500, 600) and JetBrains Mono 2.304 (400) are bundled in `assets/fonts` and compiled into `hadal` (OFL-1.1, see `PROVENANCE.md`). Inter is the default font. A token weight outside those (none today) would fall back to a synthesised or system face.
- GUI tests (#62, 2026-12-20): a static test scans the GUI source for command ids and fails if one is not registered or is invoked at the wrong version; `iced_test` (dev-dependency) drives the real view headless: menu clicks, a disabled item, the palette filter and pick, and the history panel, asserting on history. Not covered: keyboard shortcuts (they arrive through a subscription, not the view), file dialogs, drags and the canvas.
- Menus are hand-built: fixed-width buttons with a dropdown overlay. iced 0.14 has no menu bar, and `pick_list` sizes itself to its longest item. Items grey out when they cannot run (#8, 2026-12-20): besides `needs_document`, a command can carry a check on the current state (`Registry::register_when`, `AppCommands::register_when`) that sees the context but not the arguments. `Shell::ready` runs both, so menu items, palette rows, history panel buttons and shortcuts follow it, and `Registry::execute` refuses the command with the check's error before its handler runs, so command files, recipes and IPC fail the same way. Checked today: Undo (needs an applied edit on the active document) and Redo (needs an undone one). Not checked: `layout.save` with no layout file configured, because it still runs with an explicit `path` and checks cannot see arguments; it fails with a status message instead.
- Tabs (2026-12-19): the active tab's underline is a separate 2 px bar under the label (iced borders cannot draw one side), and tab bars sit on a 1 px `border.subtle` rule, as on the canvas. Top-level menu buttons are ghost buttons held in their pressed look while open, not tabs.
- Components (2026-12-19, ADR-002), things iced 0.14 cannot draw:
  - Button focus ring: iced buttons take no keyboard focus, so the focus state exists in the table and on the sheet (drawn there as a wrapper) but never in the shell.
  - Field focus glow: text inputs have no shadow, so a focused field shows the accent outline only. The sheet draws the glow as a wrapper.
  - Toggle track: iced makes it twice its height (36 x 18), not the canvas's 32 x 18.
- Components, values filled in where the canvas showed none: select hover (`border.hover`), unchecked checkbox (`surface.3`, `border.strong`), disabled checkbox and toggle (`surface.1`, `border.subtle`, `text.muted`), tab hover (`text.primary`, no fill), menu item hover (`selection.bg`, as the selected option), disabled menu items and palette rows (`text.muted`), checkbox radius `radius.sm` (2 px). Confirmed by the owner and drawn on the canvas board since issue #71 (ADR-018, 2026-12-20). Menu item hover and disabled are states in `design-components` now (`MenuItem`); the shell no longer picks the disabled colour itself.
- Component tokens added in format 2 (`accent.hover`, `control.hover`, `border.hover`, `focus.glow`, `text.inverse-muted`, `[focus]`, `[control]`, `[opacity]`) come from the canvas's component board. The canvas token table lists them since issue #71, along with every other token in `dark.toml` (the format 3 checkerboard tokens and `scrim` are listed as not reviewed yet).
- The tint field in Properties shows the invalid state while its text is not `#RRGGBB` or `#RRGGBBAA`. Command buttons in Properties and History show a tooltip with the command title, shortcut and command id.
- Tab drag drop states (#70, 2026-12-20) are not on the component board: the target tab bar, the tab a drop would replace and the body zone (an edge strip, a quarter of the body, or the middle) fill with `selection.bg`. A semi-transparent overlay or an insertion line would read better; Claude Design should pick one.
- Pane drag and resize send `layout.set` with the whole layout as TOML on every resize event. It is cheap at this size; revisit if layouts grow.
- On this Windows machine `reuse lint` 6.3 scans git-ignored folders below the root (`spikes/target`, `spikes/toolkit/slice-gpui/target`), though `git` lists them as ignored. The root `target/` is skipped. That is why it counts about 11,600 files. Not root-caused. The example writes its output to the root `out/`, which lint skips. A clean CI checkout has none of these folders.
- The palette stays open across a command that asks for parameters: it closes, then reopens with the form.
- Viewport:
  - Image files open through the image codec port since issue #72 (ADR-009, ADR-031, `design-image-port.md`); the core's PNG decoder is gone. The viewport still ignores the file's colour data and assumes sRGB (linear sRGB for float files), because there is no colour pipeline yet.
  - Background work: superseded by ADR-012 (`docs/phase-0b-notes.md`, "Engine calls off the GUI thread"). Loads and engine calls are both jobs now.
  - The viewport (canvas size) is set by the GUI through `Shell::set_viewport`, not through a command: it follows the window and is not a user action. Headless runs use 1280x800, so `view.zoom_in` from Fit and `view.zoom_at` anchors give the same result in a file as in a window of that size.
  - View commands are kind View, so they stay out of history and recipes. A drag sends one `view.pan` per mouse move.
  - Tile uploads run on the render thread inside `prepare`, up to 32 tiles a frame. The worst seen is 10.9 ms of CPU, within a 16.7 ms frame but not by much on a slower machine. Gutters now build across cores (see "Pan and zoom without mip stalls"), and since issue #10 the count drops when upload frames run over 4 ms (see "Upload time budget").
  - Long frame stalls: the first-frames ones were the render thread building every mip for the root tile; fixed (see "Pan and zoom without mip stalls"). Mid-path ones: `hadal --bench` now says per slow frame whether `prepare` explains it; a quiet-machine run decides.
  - `--shot` and `--bench` open a window that takes focus (iced 0.14 has no "open without focus" setting). Capture runs ignore the keyboard, so stray typing cannot change a capture, but the keystrokes are lost to the window.
  - Sampling is bilinear below 100% and nearest at 100% and above (owner request, 2026-12-19; see the viewport notes). Above 100% the pixels stay square.
  - Fit scales the image to fill the canvas with a 5% margin, so small images were enlarged past 100% (the chart showed at 109%). Settled 2026-12-20: Fit stops at 100% (ADR-010, archive issue #31).
  - Transparent pixels show a checkerboard (ADR-015, issue #9): 8 px squares from tokens, anchored at the image's top-left corner, drawn under the tiles in linear light. `gpu-canvas` keeps it off by default, so the colour gate still checks blending over the surround; `checker_behind_transparent_pixels` checks it on.
- Suite crates use the `abyss-hadal-` prefix, which the owner chose. The standalone crates (`design-tokens`, `command-registry`, `dock-layout`) have neutral names, because they are meant to be publishable. Confirm.
