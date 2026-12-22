# Backlog

Work that is agreed but not scheduled. Each item says when to come back to it. Record an item as an ADR in `adr/` once it is settled, or into a phase plan once it is scheduled.

## Workflows

- **Dependencies across files in multi-file workflows.** Tide v0 builds each input on its own: one SHA-256 key per input, no edges between inputs or between builds. Complex workflows (one output built from several inputs, a build that consumes another build's output, shared assets) need a dependency model and a rework of the state key. Come back when the first real app workflow needs more than one input per output. Raised 2026-12-19.
- **Explicit step order in recipes.** Recipes rely on block order (HCL keeps it, `recipe.apply` replays top to bottom). No step numbers for now. Revisit with the dependency work above if recipes start being merged or edited by hand. Raised 2026-12-19.

## History

- **Collapsing cancelling steps.** History and recipes record every step as run, so `invert, invert` stays two steps that cancel out. Investigate folding or pruning steps that cancel (and whether that belongs in history, in recipe export, or in neither). Comes after layers, since layers change what "cancels" means. Raised 2026-12-19.

## Canvas

- **Rare long frames outside the renderer.** `hadal --bench` on the RTX box showed the occasional hitch where `prepare` was quick: 62 and 417 ms in five runs on 2026-12-19 (frame 280, `prepare` 0.7 ms), like the 250 to 417 ms mid-path stalls before, and 180 ms at frame 3 on 2026-12-20. The cause is still unknown, but every frame is now split by phase, acquire and present included, in the bench and in normal use (issue #54, ADR-027). Next step: an RTX `--bench` run with this build and `HADAL_TRACE` set, with PresentMon alongside for the compositor's side. If the time is in acquire or present, try vsync off or exclusive fullscreen to rule out the compositor. Come back when a `long frame` line turns up in a log, or before calling the viewport done on macOS. Raised 2026-12-19.
- **Upload CPU per frame on slow machines.** Partly done (issue #10, 2026-12-20): the renderer lowers the tiles it uploads per frame when upload frames run over 4 ms of CPU (`UploadBudget`, `docs/phase-0b-notes.md`, "Upload time budget"). Left: the first slow frame is not cut short, only the ones after it, and the 4 ms target is fixed, not taken from the display's refresh rate. Come back if an RTX or macOS `pan_bench` run still shows upload frames over half the frame budget after the first one; the option left is gutters built ahead on a worker, plus the cheaper uploads in issue #49. Raised 2026-12-19.

## Engine ports

- **Stopping work superseded by a newer revision.** The host drops the reply to a stale revision, but the adapter keeps running the request to the end unless the host cancels it (ADR-017, issue #89). Having the runtime flag such requests needs a rule for which ones may be stopped (per-request opt-in, or previews only by lane), because an export of an older revision must not be cancelled by a later edit. If it lands, add a conformance case that checks the older call ends early. Come back with the first real engine, when a superseded preview costs real time. Raised 2026-12-20.
