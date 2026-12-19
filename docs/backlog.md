# Backlog

Work that is agreed but not scheduled. Each item says when to come back to it. Record an item as an ADR in `adr/` once it is settled, or into a phase plan once it is scheduled.

## Workflows

- **Dependencies across files in multi-file workflows.** Tide v0 builds each input on its own: one SHA-256 key per input, no edges between inputs or between builds. Complex workflows (one output built from several inputs, a build that consumes another build's output, shared assets) need a dependency model and a rework of the state key. Come back when the first real app workflow needs more than one input per output. Raised 2026-12-19.
- **Explicit step order in recipes.** Recipes rely on block order (HCL keeps it, `recipe.apply` replays top to bottom). No step numbers for now. Revisit with the dependency work above if recipes start being merged or edited by hand. Raised 2026-12-19.

## History

- **Collapsing cancelling steps.** History and recipes record every step as run, so `invert, invert` stays two steps that cancel out. Investigate folding or pruning steps that cancel (and whether that belongs in history, in recipe export, or in neither). Comes after layers, since layers change what "cancels" means. Raised 2026-12-19.

## Canvas

- **Redraw while tiles are stale.** `CanvasRenderer` now rebuilds edited mips in the background and reports `FrameInfo::stale` until they upload; tiles over the upload budget and deferred tiles report the same way. The shell does not request a redraw on these counts, so a still window would keep showing old pixels until the next event. Come back when the first app edits pixels through the shell (nothing does yet). Raised 2026-12-19 (issue 4).
- **New tiles after an edit still rebuild on the calling thread.** Only resident tiles go to the background, because a fresh slot has nothing old to draw. Panning at Fit right after a large edit can stall. Fix with a pending slot state that draws the nearest resident ancestor. Come back if the GUI shows it. Raised 2026-12-19 (issue 4).
