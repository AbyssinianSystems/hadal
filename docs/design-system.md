# Design system v0 (dark)

From the Claude Design canvas: https://claude.ai/artifact/A7fgWfnXtjte3je6nreoak. Not yet reviewed by Rihoj; names are the contract, values may change.

Look: neutral dark greys, zero-chroma canvas surround, one blue accent, Inter for UI, JetBrains Mono for numbers, command ids and code. Flat surfaces only (no blur, gradients or glows) so it draws cheaply in any toolkit.

## Tokens

### Colour

| Token | Value | Use |
| --- | --- | --- |
| color.bg.app | #121316 | Window background, behind panels |
| color.surface.1 | #1A1C20 | Panels, tool rail, status bar |
| color.surface.2 | #22252A | Raised: menus, popovers, dialogs |
| color.surface.3 | #2B2F35 | Controls, hover rows, inputs |
| color.canvas.surround | #2C2C2C | Around the canvas; zero chroma |
| color.canvas.checker.light | #4A4A4A | Checkerboard behind transparent pixels, lighter square (format 3, ADR-015, needs Claude Design review) |
| color.canvas.checker.dark | #3A3A3A | Checkerboard behind transparent pixels, darker square (format 3, ADR-015, needs Claude Design review) |
| color.selection.bg | #1E3A66 | Selected rows and layers |
| color.text.primary | #E8EAED | Labels, values, headings |
| color.text.secondary | #A4A9B0 | Hints, captions, inactive tabs |
| color.text.muted | #868C94 | Units, metadata; 4.5:1 on surface.1 |
| color.text.on-accent | #0B1220 | Text on filled accent buttons |
| color.border.subtle | #2E3238 | Dividers |
| color.border.strong | #40454D | Control outlines, raised edges |
| color.accent | #5B9BFF | Primary action, focus ring, active tool |
| color.accent.hover | #79AEFF | Primary button hover (component board, format 2) |
| color.accent.pressed | #3F7FE6 | Pressed, dragging |
| color.control.hover | #343941 | Secondary button hover fill (component board, format 2) |
| color.border.hover | #4A5059 | Secondary button and select hover outline (component board, format 2) |
| color.focus.glow | #5B9BFF59 | Glow around a focused field (component board, format 2) |
| color.text.inverse-muted | #4A4F57 | Shortcut and command id in a tooltip (component board, format 2) |
| color.status.ok | #4CC38A | Step complete, policy passed |
| color.status.warn | #F2B84B | Waiting on a person, soft policy fail |
| color.status.error | #F27272 | Step failed, hard policy fail |
| color.status.cached | #9A8CFF | Skipped, inputs unchanged (flagged for review: only non-traffic-light status colour) |
| color.scrim | #000000A6 | Dims the window behind the palette and dialogs (added in Phase 0b, needs Claude Design review) |

### Type

| Token | Spec | Family |
| --- | --- | --- |
| type.display | 28 / 600 | Inter |
| type.title | 17 / 600 | Inter |
| type.heading | 13 / 600 | Inter |
| type.body | 13 / 400 | Inter |
| type.ui | 12 / 500 | Inter |
| type.label | 11 / 500, uppercase | Inter |
| type.mono | 12 / 400 | JetBrains Mono |

### Spacing, radius, elevation

- space.1 to space.8: 2, 4, 8, 12, 16, 24, 32, 48 px
- radius.sm 2, radius.md 4, radius.lg 6, radius.xl 8
- elev.0 flat; elev.1 border (border.strong); elev.2 float (surface.2, border.strong, shadow 0 8px 24px rgba(0,0,0,0.45))
- Focus (format 2): ring 2 px, 2 px outside the control (buttons); glow 2 px of `focus.glow` around a field.
- Control sizes (format 2, from the component board): button 30, field and select 28, layer row 36, tab 30 with a 2 px indicator, toggle 32 x 18 with a 14 knob, checkbox 16, step dot 10, picker swatch 36, SV square 150 x 120, hue strip 14.
- opacity.hidden 0.4: a hidden layer's thumbnail.
- canvas.checker.size 8 px (format 3, ADR-015): checkerboard square, the same on screen at every zoom, anchored at the image's top-left corner.
- Region sizes (added in Phase 0b, guesses pending Claude Design review): title bar 36, status bar 24, document tabs 32; tool rail 48 as above.

The token file is `assets/tokens/dark.toml`; the names here are its keys.

## Window regions

Every app fills the same seven regions. Region names are the contract.

- region.title-bar: name of the app whose document is active ("Hadal" otherwise; the window title says the same), menus, command palette trigger (Ctrl K). Fixed.
- region.document-tabs: open documents.
- region.tool-rail: 48 px, left. Fixed.
- region.canvas: centre, color.canvas.surround; a checkerboard (color.canvas.checker.light and .dark) behind the image's transparent pixels.
- region.properties: right dock, top.
- region.structure: right dock, bottom (layers, pages, outline, export queue). Timeline apps (video, audio, motion, animation) put it at the bottom.
- region.status-bar: zoom, size, colour space, running workflow status. Fixed.

Docking: properties and structure dock right by default; any panel can float, collapse to a tab, or dock bottom.

Command palette: floating (elev.2) over the canvas. Each row shows the command name and its command id (the id is what workflow files call).

## Shared components and required states

- Button: primary, secondary, ghost × default, hover, pressed, focus, disabled.
- Workflow step indicator: pending, planned, running, waiting, complete, cached, failed.
- Number field: default (scrub by dragging the label), focused (accent ring; arrows step 1, Shift 10), invalid (error border and message).
- Layer row: default, hover, selected, hidden.
- Colour picker (compact): SV square, hue strip, swatch, hex field, gamut note. Wheel variant: hue and saturation disc, value strip.
- Graph editor (curves, levels): grid, histogram, curve; handles default and active.
- Select (closed, hover, open), menu item (idle, hover, selected, disabled), toggle (on, off, disabled), checkbox (checked, unchecked, disabled), tabs (active, idle, hover), tooltip (always shows shortcut and command id).

Every state above is resolved from tokens in the `design-components` crate (ADR-002). `docs/component-states.md` lists each one with its token names and text contrast; `hadal --components` draws them all. The states the canvas did not show at first (select hover, unchecked and disabled checkbox, disabled toggle, tab hover, menu item hover and disabled) are confirmed as built and are on the canvas board now (ADR-018).

Still to design: video editor and PDF tool reference screens, history panel, export dialog.

## Feel contract (identical in every app)

- Window anatomy: the regions above; apps fill regions, never invent new ones.
- One token set; no app defines its own colours.
- One input model: same shortcut for the same verb everywhere; modifiers mean the same; mouse, pen, trackpad behave the same on every canvas.
- Command palette in every app.
- Shared components built once and reused.
- One vocabulary (Export, Layer, Clip, Frame); glossary ships with the design system.
- Non-destructive edits by default, visible history, a crash journal that is always on, and optional autosave (ADR-045).
- "Open in" sends the current document to another app and returns the result.
