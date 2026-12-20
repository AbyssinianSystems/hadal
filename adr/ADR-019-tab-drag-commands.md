# ADR-019: Panel Tabs Reorder, Join and Split by Drag Through Three Layout Commands

Status: Approved
Date: 2026-12-20
Owners: Rihoj
Approvers: Rihoj

## Context

Issue #70 asks for panel tabs that move freely: reorder within a tab bar, join another group, and split off into a new group beside any group. Before it, a tab could only join another group (`layout.move_tab`, issue #7), and moving a group's last tab was refused because nothing removed an empty group. Every user action must be a command (CLAUDE.md), and #68 (undock to windows) will change the layout file format, so this work should not.

## Decision

- Three commands, each version 1, each the same call a command file or the palette makes:
  - `layout.reorder_tab` (`panel`, `index`): move a tab to a position in its own group.
  - `layout.move_tab` (`panel`, `group`): join the end of another group (unchanged parameters).
  - `layout.split_tab` (`panel`, `group`, `side`): a new group holding the panel on `left`, `right`, `top` or `bottom` of `group`, splitting that group's space in half. The panel's own group is a valid target while it has other tabs.
- A group that a move or split leaves empty is removed, and its sibling takes the parent split's place. `layout.move_tab` no longer refuses a group's last tab. Group indices can change after any of these commands.
- Drop targets in the GUI: another tab of the same bar reorders; another group's bar, or the middle of its body, joins; an edge strip of a body (a quarter of its width or height) splits. The zones are drawn only during a drag.
- The layout file format stays 1. Splits use the existing tree; #68 owns the move to format 2.

## Consequences and Tradeoffs

- Any arrangement the drags make replays from a command file and saves through `layout.save`.
- A script that names groups by index must account for groups closing. Stable group ids remain a follow-up.
- `layout.move_tab` behaves differently for one input: a last tab that was refused now moves. Scripts that relied on the refusal break; none in the repo do.
- New splits always start at half; the ratio can be dragged afterwards (`layout.set`).
- Drop states use `selection.bg` as a stand-in until the component board has a drop state (`docs/phase-0b-deviations.md`).

## Open Questions

- Whether a drop on a tab of another group should insert at that position rather than at the end.

## Related

- Issues #7, #68, #70.
- ADR-007 (command versions).
