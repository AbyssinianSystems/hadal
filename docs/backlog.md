# Backlog

Work that is agreed but not scheduled. Each item says when to come back to it. Record an item as an ADR in `adr/` once it is settled, or into a phase plan once it is scheduled.

## Workflows

- **Dependencies across files in multi-file workflows.** Tide v0 builds each input on its own: one SHA-256 key per input, no edges between inputs or between builds. Complex workflows (one output built from several inputs, a build that consumes another build's output, shared assets) need a dependency model and a rework of the state key. Come back when the first real app workflow needs more than one input per output. Raised 2026-12-19.
- **Explicit step order in recipes.** Recipes rely on block order (HCL keeps it, `recipe.apply` replays top to bottom). No step numbers for now. Revisit with the dependency work above if recipes start being merged or edited by hand. Raised 2026-12-19.

## History

- **Collapsing cancelling steps.** History and recipes record every step as run, so `invert, invert` stays two steps that cancel out. Investigate folding or pruning steps that cancel (and whether that belongs in history, in recipe export, or in neither). Comes after layers, since layers change what "cancels" means. Raised 2026-12-19.

## Canvas

- **Long frames when Windows changes its accent colour (#145).** Windows sends every window a burst of theme messages, and the main thread handles them before it can paint: 266 to 395 ms on the RTX box (`docs/phase-0b-notes.md`, "RTX hitch traced"). It is outside Hadal's own code and probably won't be fixed soon. Next step: find out which part of the burst is winit's or iced's to shorten, and take that upstream or into the iced fork. Until then, bench on that box with the automatic accent colour off. Come back if someone feels the hitch in real use, or when the iced fork starts. Raised 2026-12-19, cause traced and confirmed 2026-12-22.
- **Upload CPU per frame on slow machines.** Partly done (issue #10, 2026-12-20): the renderer lowers the tiles it uploads per frame when upload frames run over 4 ms of CPU (`UploadBudget`, `docs/phase-0b-notes.md`, "Upload time budget"). Left: the first slow frame is not cut short, only the ones after it, and the 4 ms target is fixed, not taken from the display's refresh rate. Come back if an RTX or macOS `pan_bench` run still shows upload frames over half the frame budget after the first one (an M4 Max does at 4K: 10 of 4,500 frames at 60 Hz, 285 at 120 Hz, 6 of those over the full budget; notes, "Mac run"); the option left is gutters built ahead on a worker (issue #49 made each upload cheaper). Raised 2026-12-19.

## User guides

- **Two shell guides from #162.** "Arrange panels", and "Save a recipe and run it on a folder with Tide". The first needs only text and `layout.*` steps. The second runs `tide`, which a guide's steps cannot (ADR-038): decide whether to show it as plain text or teach the format a second kind of step. Raised 2026-12-22.

## Engine ports

- **Stopping work superseded by a newer revision.** The host drops the reply to a stale revision, but the adapter keeps running the request to the end unless the host cancels it (ADR-017, issue #89). Having the runtime flag such requests needs a rule for which ones may be stopped (per-request opt-in, or previews only by lane), because an export of an older revision must not be cancelled by a later edit. If it lands, add a conformance case that checks the older call ends early. Come back with the first real engine, when a superseded preview costs real time. Raised 2026-12-20.
