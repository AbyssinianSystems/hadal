# Design: video port

Status: built, 2026-12-31 (moray#3). No engine is behind it yet. Decision: ADR-067 (FFmpeg's libraries with our own timeline). Harness, file grants, sandbox and conformance runner: `design-engine-ports.md`. Measurements behind it: `docs/engine-spike.md` in the `moray` repo.

One port turns media files, cut and layered on a timeline, into pictures, sound and exported files. The messages speak of tracks and clips, never in an engine's own terms. Out of scope: effects, titles, colour grading, capture, timeline exchange files (OpenTimelineIO).

| Crate | Holds |
| --- | --- |
| `abyss-hadal-port-video` | Timeline, messages, descriptor, limits, host client (`VideoClient`) |
| `abyss-hadal-port-video-conformance` | The suite any adapter must pass, the test films, a fake adapter (`hadal-video-fake`, tests only) |

## Contract

Port name `video`, version 1.0.0.

| Request | Does |
| --- | --- |
| `OpenSource`, `CloseSource` | Opens a media file from a granted handle, and says what is in it. A file in use cannot be closed |
| `SetTimeline`, `Close` | Creates a timeline or replaces it whole, and drops it |
| `RenderFrame` | Draws one frame as 8-bit RGBA, whole, into pool slots. Level 0 to 4 is 1/1 to 1/16 of the size |
| `RenderSound` | Mixes a run of samples: stereo `f32`, left and right in turn, not clamped |
| `Export` | Writes an MP4 file into a granted handle, with progress in frames |
| `Debug` | Tests only |

- The host owns the timeline. Every edit sends all of it, and the adapter works out what changed. Clip ids stay the same through edits, so it can keep what it has ready.
- A refused request changes nothing.
- Files cross as handles. The adapter opens no path.
- Scrubbing: of the pictures still waiting for one timeline only the newest is drawn. The others end as `Cancelled`.
- An export brings its own timeline, so it runs beside playback and edits do not reach it. An adapter that exports needs at least two workers.
- After a crash the client opens the files and sends the timelines again. Pictures and sound are then asked for again; opening a file and an export are not, and fail.

### Time

- Rates and times are fractions (`Rate`, `Time`). 30000/1001 frames a second stays exact.
- A clip has its first frame and length in timeline frames, and its position in the file (`from`) as an exact time.
- A frame shows the picture on screen at the frame's start: the last one that has started, not the nearest.
- Before a file's first picture and after its last there is nothing: lower tracks show, or black. Sound is silent there.
- A frame's sound starts at the first sample at or after the frame's start.

### Tracks and crossfades

- Video tracks stack bottom to top over black. Sound tracks are added up.
- Where two neighbouring clips on a track overlap, they crossfade. Frame `k` of `n` gives the incoming clip the weight `(k + 0.5) / n`. Sound does the same per sample. At most two clips overlap.
- A crossfade mixes the 8-bit values as they are, not in linear light.
- A picture is fitted into the canvas, centred, with its shape kept. Lower tracks show beside it.
- Mono goes to both sides.

### Colour

- The adapter applies the file's matrix and range, and nothing else. It reports the primaries and the transfer function (ITU-T H.273 codes) for the host to act on.
- A file that names no matrix is BT.601 up to 576 rows, and BT.709 above.
- The file's rotation is applied.

### Export

- H.264 pictures and AAC sound in MP4, either one alone or both. `video` and `sound` each give an average bit rate.
- H.264 needs an even width and height. Pictures are tagged BT.709.
- The adapter declares what it can write: `video.export.h264`, `video.export.aac`.
- The client writes into a temp file and replaces the target only on success.
- Windows does not replace a file that is open. Exporting over a file that is a source fails there, after the export has run. On Linux it works, and the source stays the old file until it is closed.

### Limits

| Limit | Value |
| --- | --- |
| Canvas | 4096 x 4096. Files may be larger |
| Tracks of each kind | 64 |
| Clips | 10,000 |
| Frames a second | 240 |
| Sound samples a second | 8,000 to 192,000 |
| End of the timeline | Frame 2^32 |
| Samples in one request | 65,536 |
| Pool | 40 slots of 2 MiB. A 1080p picture takes 4, the largest 32. Calls wait for free slots |

Too many tracks or clips is `ResourceLimit`. Other bad values are `InvalidRequest`. A damaged picture or sound is `EngineError`, never another picture in its place.

## The spike's conditions

What the engine spike asks of the adapter, and where the port stands:

1. **Next clip ready early.** The adapter has the whole timeline, so it can prepare what comes next. The suite does not time it.
2. **Small copies for scrubbing.** They are ordinary files: the app opens one and swaps it into the timeline. Making and choosing them is the app's part. Nothing is built.
3. **Correct seeking.** The suite jumps around in films with B-frames, key pictures 120 apart, uneven spacing and an edit list. Starting AAC a few packets early is not covered, because the films hold PCM sound. The adapter needs its own test for it.
4. **C declarations made at build time**, and 5. **every build option named.** Both are the adapter's.

## Conformance

`tests/conformance.rs` runs 26 checks against the fake adapter, in process and as a program. An engine's crate runs the same suite on itself.

- The 13 films are made in code, byte for byte the same each time, so nothing binary is in the repo. Each picture carries its film's and its own number. The expected result comes from the film's description and the timeline, not from decoding.
- Colours may be off by 4 of 255, or 14 after an export. Points near an edge are skipped, so any scaler passes.
- The fake can be wrong in 32 ways. `tests/faults.rs` checks that the suite notices each one.
- `tests/client.rs` checks what the client promises whatever the adapter does.
- `tests/ffmpeg.rs` checks that FFmpeg sees in the films what their descriptions say. CI has no FFmpeg, so run it by hand after a change to the films: `cargo test -p abyss-hadal-port-video-conformance --test ffmpeg`. Last passed with FFmpeg 6.1.1.

Not covered:

- The suite has not run on a real engine. The first one may show rules that are too strict or missing.
- Speed is not measured.
- The films are H.264 with PCM sound. Other codecs, interlaced video, pixels that are not square, 10-bit and HDR are not tried, and pictures come out in 8 bits.
- More than two sound channels: how they are mixed down is up to the engine.
- There is no choice of graphics device yet (ADR-049).
