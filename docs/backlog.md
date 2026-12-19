# Backlog

Work that is agreed but not scheduled. Each item says when to come back to it. Record an item as an ADR in `adr/` once it is settled, or into a phase plan once it is scheduled.

## Workflows

- **Dependencies across files in multi-file workflows.** Tide v0 builds each input on its own: one SHA-256 key per input, no edges between inputs or between builds. Complex workflows (one output built from several inputs, a build that consumes another build's output, shared assets) need a dependency model and a rework of the state key. Come back when the first real app workflow needs more than one input per output. Raised 2026-12-19.
- **Explicit step order in recipes.** Recipes rely on block order (HCL keeps it, `recipe.apply` replays top to bottom). No step numbers for now. Revisit with the dependency work above if recipes start being merged or edited by hand. Raised 2026-12-19.

## History

- **Collapsing cancelling steps.** History and recipes record every step as run, so `invert, invert` stays two steps that cancel out. Investigate folding or pruning steps that cancel (and whether that belongs in history, in recipe export, or in neither). Comes after layers, since layers change what "cancels" means. Raised 2026-12-19.

## Canvas

- **Rare long frames outside the renderer.** `hadal --bench` on the RTX box still shows the occasional hitch where `prepare` was quick: 62 and 417 ms in five runs on 2026-12-19 (frame 280, `prepare` 0.7 ms), like the 250 to 417 ms mid-path stalls before. The cause is GPU work, iced, present, the compositor or the OS; nothing records which. Next step: timestamp iced's present (or wgpu's `get_current_texture` and `present`) in the bench, and try a run with vsync off or in exclusive fullscreen to rule out the compositor. Come back if a hands-on check feels the hitch, or before calling the viewport done on macOS. Raised 2026-12-19.
- **Upload CPU per frame on slow machines.** After the mip fix, the slowest renderer frames on a cold pan are the 32-tile upload frames (gutter, premultiply, `write_texture`). Gutters are now built across cores; `pan_bench --budget N` measures a lower per-frame budget against detail lag. Come back if the RTX or macOS `pan_bench` run shows upload frames over half the frame budget; options are a time-based budget or gutters built ahead on a worker. Raised 2026-12-19.
