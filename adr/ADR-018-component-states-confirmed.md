# ADR-018: Filled-In Component States Are Confirmed and the Canvas Follows the Table

Status: Approved
Date: 2026-12-20
Owners: Rihoj
Approvers: Rihoj

## Context

ADR-002 put the shared component states in `design-components` and took their values from the Claude Design canvas's "Shared components and states" board. The board did not show every state the shell draws, so some were filled in and flagged for Claude Design to confirm. ADR-002 left open who owns them. The format 2 component tokens came from the board too, but its token table did not list them. Archive issue #113 later added a disabled look for menu items and palette rows in the shell, outside the table. Issue #71 tracks all of this.

Rihoj confirmed the filled-in values (issue #71, 2026-12-20).

## Decision

- These states are settled as built:
  - Select hover: `border.hover` outline.
  - Unchecked checkbox: `surface.3` fill, `border.strong` outline.
  - Disabled checkbox and toggle: `surface.1` fill, `border.subtle` outline, `text.muted` label, mark and knob.
  - Tab hover: `text.primary` label, no fill.
  - Menu item hover: `selection.bg` fill, the same look as the selected option.
  - Disabled menu item and palette row: `text.muted` label, no fill.
  - Checkbox radius: `radius.sm` (2 px).
- Menu item states live in the table like every other component: `menu_item` takes a `MenuItem` state (idle, hover, selected, disabled). The shell's menus and palette take the disabled label colour from it.
- The canvas follows the table, not the other way round, for these states. The board now draws each of them and names its tokens, and the canvas token table lists every token in `assets/tokens/dark.toml`, including the format 2 colours and the `[focus]`, `[control]` and `[opacity]` groups.
- This settles ADR-002's open question on who owns the extrapolated states.

## Consequences and Tradeoffs

- `docs/component-states.md` gains `menu-item.hover` and `menu-item.disabled`; a test pins each confirmed value, so a token or table change that moves one fails.
- A later change to any of these looks is a new decision, made in the table and the canvas together.
- The canvas token table also lists the format 3 checkerboard tokens and `scrim`. Their values are still not reviewed by Claude Design (ADR-015, `docs/design-system.md`); the table marks them so.
- Menu items in the menu bar keep `text.primary` labels when idle (they run commands); the table's idle look, `text.secondary`, is for options in a select list. This was already so and is not changed here.

## Open Questions

- None.

## Related

- ADR-002 (the table), ADR-015 (checkerboard tokens).
- Issue #71; archive issues #27 and #113.
- `docs/component-states.md`, `docs/design-system.md`.
- Claude Design canvas: https://claude.ai/artifact/A7fgWfnXtjte3je6nreoak ("Shared components" and "Tokens: dark" boards)
