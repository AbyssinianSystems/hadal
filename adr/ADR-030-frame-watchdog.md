# ADR-030: The Frame Watchdog Is Always On and Times wgpu Through Its Own Profiling Scopes

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

Rare frames of 62 to 417 ms were seen on the RTX box with a quick `prepare`, and nothing recorded what else the frame did (issue #54). Frame timing existed only under `--bench`, so a hitch in normal use or on another machine left no trace.

- iced 0.14 calls `get_current_texture` and `present` inside its own code. The shell cannot time them directly, and the iced fork comes later (`CLAUDE.md`, "Hard rules").
- iced redraws on demand, so the time between two frames is mostly idle time. A threshold on it would report every pause.
- wgpu-core wraps both calls in `profiling::scope!`, which does nothing unless a feature of the `profiling` crate is on.

## Decision

- **Source of present timing.** The shell turns on `profiling`'s `profile-with-tracing` feature, so wgpu's scopes become `tracing` spans. A layer in `abyss-hadal-log` (`SpanProbe`) times two of them, `Surface::get_current_texture` and `Surface::present`. Every other scope stays off at its call site.
- **What a frame is.** It starts at the first thing that made it necessary (a message handled, a view built, or the previous frame if that one asked for another) and ends when its present returns. Its phases are update, view, wait, draw, acquire, render and present, and they add up to its length.
- **Without focus, waiting does not count.** A minimised or covered window may not be asked to redraw until it is shown.
- **Report.** A frame of 100 ms or more is one info line in the log file: every phase, the longest `prepare`, uploads, the last command and focus. At most 5 lines per 10 s; the next line says how many were left out.
- **Buffer.** The last 1,024 frames are kept in memory. The command `app.save_frame_times` writes them as CSV. It refuses with no window.
- **Timeline.** `HADAL_TRACE=FILE` writes a Chrome trace of a GUI run (`tracing-chrome`): the shell's spans, all of wgpu's scopes and log events. Off by default. Subcommands ignore it, so a `hadal serve` started by Tide cannot overwrite the file.
- The logic lives in `abyss-hadal-core` (`frames.rs`) with no toolkit or GPU dependency; every time is passed in.

## Consequences and Tradeoffs

- Cost when on: under 1 us for each of the two timed spans, about 2 ns for each scope left off (cloud box, release).
- It depends on wgpu-core's scope names. A test reads the wgpu-core source being built and fails if either name is gone.
- `profiling` must stay the version wgpu uses, or the feature applies to a different copy.
- "Render" is one number: pipeline creation, text, encoding and submit are not split. `HADAL_TRACE` splits them.
- GPU execution time is not measured. A GPU that falls behind shows as a long acquire or present in a later frame.
- A stall before the first message of a frame is not seen, because nothing on the UI thread has run yet.
- Frames drawn without wgpu (iced's software fallback) are not recorded.
- `tracing-chrome` turns on `tracing-subscriber`'s `tracing-log` feature. The log setup installs its subscriber without `try_init`, so iced's and wgpu's `log` records stay unbridged, as ADR-004 leaves them.
- A trace is large: 35 MB for a 20 s bench run.

## Alternatives

- Patch or fork iced to time its present: exact, but starts the fork early for two timestamps.
- iced's own `debug` feature: has the same spans, but sends them over a socket to a separate viewer.
- Tracy instead of a Chrome trace: a better viewer, but adds a C++ client and a listening socket. A file is easier to attach to a report.

## Open Questions

- What the RTX hitches are. That needs a `--bench` run there with this build, and PresentMon for the compositor's side.
- Whether 100 ms is the right threshold. It was the issue's example, not a measured choice.

## Related

- Issue #54; ADR-004 (logging).
- `docs/phase-0b-notes.md`, "Frame watchdog and present timing".
