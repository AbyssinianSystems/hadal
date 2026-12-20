# ADR-010: Fit Never Enlarges Past 100%

Status: Approved
Date: 2026-12-20
Owners: Rihoj
Approvers: Rihoj

## Context

Fit (`view.fit`, the zoom every document opens at) scaled the image to fill the canvas with a 5% margin, so an image smaller than the canvas was enlarged past 100%: the 1024x768 colour chart showed at 109% on the owner's window (archive issue #31; `docs/phase-0b-progress.md`, "Second looks").

Above 100% the canvas samples nearest (owner request, 2026-12-19), so pixels stay square. At a fractional enlargement such as 109%, nearest sampling draws some image pixels one screen pixel wider than others, which is the worst case for a small image or pixel art. Image viewers (macOS Preview, Windows Photos) do not enlarge small images to fit by default; editors differ.

## Decision

- Fit is the smaller of the fit-with-margin scale and 100%. Large images still shrink to fit; images that already fit open at 100%, centred.
- The status bar still reads "Fit (N%)", so a capped Fit shows "Fit (100%)".
- Zoom in, wheel zoom and `view.set` are unchanged and can enlarge past 100% as before.
- The cap lives in the shell's document view (`abyss-hadal-core`, `Document::scale`). `gpu_canvas::View::fit_zoom` stays the plain geometric fit, since benches and tests use it as a geometry helper.

## Consequences

- Small images open crisp, at their real size, with surround around them.
- Filling the canvas with a small image takes a zoom step; there is no "Fill" command yet.
- `hadal --bench` and the gpu-canvas benches still use the uncapped fit for their zoom path; their images are larger than the window, so nothing changes there.

## Open Questions

- Whether a separate "Fill window" command is wanted. Not planned; add one if an app needs it.

## Related

- Archive issue #31
- `docs/phase-0b-progress.md`, "Second looks" (Fit) and the viewport notes on sampling
