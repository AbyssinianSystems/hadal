# ADR-002: Shared Component States as a Toolkit-Neutral Table from Tokens

Status: Approved
Date: 2026-12-19
Owners: Rihoj
Approvers: Rihoj

## Context

The shell 0.1 gate needs "dark tokens from a text file on every shared component" (`docs/plan.md`, "Shell first"). Before this record, the shell's iced styles (`gui/style.rs`) picked token colours per widget by hand, and only buttons, tabs and text inputs existed. `docs/design-system.md` lists the shared components and the states each must draw. The Claude Design canvas's "Shared components and states" board gives their values, and it uses some colours and sizes the token file did not have: primary and secondary hover, the focus ring and field glow, the tooltip's secondary text, control sizes and the hidden-layer opacity.

Two constraints shape where component styling lives:
- Reusable pieces are standalone, toolkit-neutral crates (`CLAUDE.md`). iced is the toolkit today, and it may be swapped or forked later.
- No hard-coded colours or sizes in app code; everything comes from the token file.

## Decision

- A new standalone crate, `design-components`, holds the component state table: one function per shared component (button, workflow step, number field, layer row, colour picker, select, menu item, raised panel, toggle, checkbox, tab, tooltip), taking the tokens and a state and returning plain values (sRGB colours, pixels, opacity). It depends only on `design-tokens` and has no toolkit dependency.
- Every colour it returns is a colour token. A test checks this, checks that every state `design-system.md` requires is present, checks that button states are distinct, and checks WCAG AA (4.5:1) text contrast for enabled states.
- `docs/component-states.md` is generated from the table (`cargo run -p design-components --example catalogue`), with token names and contrast ratios, for token review. A test fails when the committed file is stale.
- The token file moves to format 2 and gains the component tokens from the canvas: colours `accent.hover`, `control.hover`, `border.hover`, `focus.glow`, `text.inverse-muted`; `[focus]` ring and glow sizes; `[control]` sizes; `[opacity] hidden`. Format 1 files are refused with a clear error, as before.
- The shell's `gui/style.rs` only maps the table to iced styles. Every widget the shell draws (buttons, menu buttons and items, tabs, text fields, raised panels, tooltips) and the iced widgets it does not use yet (pick list, toggler, checkbox) take their look from it.
- `hadal --components` draws every component in every state, laid out like the canvas board, for review. `HADAL_TOKENS=FILE` loads another token file into it.

## Consequences

- A token change shows up in the shell, the component sheet and `docs/component-states.md` from one file, and the contrast test flags a value that drops below AA.
- A second toolkit (a home-built wgpu toolkit, or an iced fork) reuses the same table; only the mapping layer is rewritten.
- The table holds looks, not behaviour or widgets. The widgets are still iced's, in the shell crate. Toolkit-neutral widgets that draw through wgpu remain later work.
- Things iced 0.14 cannot draw are recorded as deviations in `docs/phase-0b-progress.md`: the button focus ring (iced buttons take no keyboard focus), the field focus glow (text inputs have no shadow), the 32 px toggle track (iced makes it twice its height, 36 px).
- Some states the canvas does not show are filled in here and flagged for Claude Design: select hover, unchecked and disabled checkbox, disabled toggle, tab hover, menu item hover in menus. The canvas's checkbox radius (3 px) is not on the radius scale; `radius.sm` (2 px) is used.
- Token values stay Claude Design v0 until the owner's token review, which is still a gate item.

## Open Questions

- Should the component sheet become a command (`view.components`) instead of a start flag, once there is a help or developer menu?
- Who owns the extrapolated states above: Claude Design confirms them, or they move into the canvas.

## Related

- `docs/design-system.md`
- `docs/component-states.md`
- `docs/phase-0b-progress.md`, "Shell 0.1 items" and "Deviations and second looks"
- Claude Design canvas: https://claude.ai/artifact/A7fgWfnXtjte3je6nreoak ("Shared components and states" board)
