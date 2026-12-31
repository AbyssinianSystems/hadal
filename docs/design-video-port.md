# Design: video port

Status: built, 2026-12-31 (moray#3), with an adapter on FFmpeg behind it (#370). Moray uses it, a program from its own repository (`apps.toml`). No release holds either yet. Decision: ADR-067 (FFmpeg's libraries with our own timeline). Harness, file grants, sandbox and conformance runner: `design-engine-ports.md`. Measurements behind it: `docs/engine-spike.md` in the `moray` repo.

One port turns media files, cut and layered on a timeline, into pictures, sound and exported files. The messages speak of tracks and clips, never in an engine's own terms. Out of scope: effects, titles, colour grading, capture, timeline exchange files (OpenTimelineIO).

| Crate | Holds |
| --- | --- |
| `abyss-hadal-port-video` | Timeline, messages, descriptor, limits, host client (`VideoClient`) |
| `abyss-hadal-port-video-conformance` | The suite any adapter must pass, the test films, a fake adapter (`hadal-video-fake`, tests only) |
| `abyss-hadal-adapter-video` | The adapter on FFmpeg's libraries (`hadal-adapter-video`) |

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

## The adapter

FFmpeg 9.1 reads and writes files and codecs. What is on the timeline, how it is mixed and when it is made ready is our own code.

- **Building it.** `scripts/build-ffmpeg` builds FFmpeg and x264 from source with every option named (`PROVENANCE.md`, "Shipped engines"), in one to two minutes. Without that the workspace still builds and tests, and `hadal-adapter-video` is a program that says it has no engine. `HADAL_REQUIRE_FFMPEG=1` makes that an error. CI sets it on Linux and Windows. Rust's view of FFmpeg's functions is made from its headers during the build.
- **Files.** MP4 and MOV, Matroska and WebM, MPEG-TS, AVI, MP3, AAC, WAV, FLAC and Ogg. H.264, HEVC, MPEG-2, MPEG-4 part 2, Motion JPEG, ProRes, DNxHD, VP8 and VP9. AAC, MP3, AC-3, E-AC-3, Opus, Vorbis, FLAC, ALAC and PCM. Not AV1: FFmpeg's own decoder needs a graphics card.
- **Next clip ready early.** With each picture and each piece of sound, a thread of its own gets the clips ready that start in the next 2 seconds, at most 6 cuts.
- **Many clips.** Decoders have a limit, not clips: those for pictures share about 3 GiB, which is 32 films of 1920 x 1080 or 8 of 3840 x 2160 in 8-bit 4:2:0, and 3 of 3840 x 2160 in 10-bit 4:2:2. There are 64 for sound. The one unused for longest goes first. When a timeline is closed or changed, work for the old one stops and leaves nothing open.
- **Sound after a jump** starts 0.3 s early for compressed sound, and what comes out before the wanted moment is dropped. Files whose time stamps are coarser than a sample (Matroska) are placed by the size of their pieces.
- **Damage.** At the first sign of it the group is decoded again one picture at a time, and everything from the damaged picture to the next key picture is an error. H.264 in MP4 has no checksums, so a few changed bytes can decode to a picture that is wrong and looks valid: of 40 files with 1 to 16 changed bytes each, 13 showed at least one wrong picture without an error. No picture that was missing went unnoticed. From the second key picture after the damage on, H.264 is decoded on all cores again. Other codecs stay on one until the next jump.
- **Files that stop.** A read that fails, or a file that is shorter than when it was opened, is an error in previews and exports, never black or silence. The decoder is then thrown away, so the file works again once it can be read. A copy that was not finished does not open (MP4 and MOV with their index at the end) or gives errors from where it stops (MP4 and MOV otherwise, Matroska, WebM, FLAC, MP3). MPEG-TS, AVI, WAV, Ogg and AAC do not say that something is missing: such a file opens with the length it has.
- **Export.** The H.264 encoder is a list in `export.rs` plus the build script. x264 (`veryfast`) is first; ADR-067 leaves the choice open. A key picture comes every 2 seconds. AAC has no 192 or 176.4 kHz, so such timelines are exported at 48 kHz, as is any other rate it lacks. At most two exports run at once.

### Speed

`cargo bench -p abyss-hadal-adapter-video -- FILE`, 2026-12-31, adapter as its own process, 4 virtual cores in the cloud, no graphics card. The files are test pictures with noise, H.264 with B-frames and a key picture every 2 seconds: 1080p at 19 Mbit/s, 4K at 52 Mbit/s.

| | 1080p | 4K |
| --- | --- | --- |
| Jump (p50 / p99) | 127 / 231 ms | 444 / 725 ms |
| The picture after an edit | 210 ms | 526 ms |
| Pictures late in playback: 30 a second, a cut each second, asked 3 pictures ahead | 0 of 300 | 13 of 300, at half size |
| The first picture after a cut (p50 / worst) | 17 / 18 ms | 26 / 46 ms, at half size |
| Export, x264 | 33 frames a second | 10 frames a second |

Jumps are over the 50 ms budget for previews (`design-engine-ports.md`, 3.6). Small copies for scrubbing are the way out of that. They are ordinary files: the app opens one and swaps it into the timeline. Making and choosing them is the app's part, and not built.

### Not covered

- No file from a real camera or phone was tried. The tests use films of the suite, files this adapter exports, and four small ones from FFmpeg's own test pictures (`tests/files`). By hand, with FFmpeg 6.1.1, 200 jumps each in 14 kinds of file gave what playback gives.
- H.264 with intra refresh (some live streams): plays from the start, but a jump gives an error, because no picture in it is a fresh start.
- H.264 whose groups lean on one another, as MPEG-TS from cameras and broadcasts often has, is decoded on one core after a jump.
- AVI does not say when pictures show. With B-frames they come one (MPEG-4) or two (H.264) frames late against the sound. The first frames are then black, and the last pictures do not show.
- Pictures come out in 8 bits, HDR is not converted, and interlaced video is shown as it is stored.
- A file that was copied from Matroska to MP4 keeps time stamps in whole milliseconds. At 29.97 frames a second some pictures then show twice, as the rule for time says.
- Decoding and encoding on a graphics card, macOS, and Windows outside CI.

## Conformance

`tests/conformance.rs` runs 26 checks against the fake adapter, in process and as a program. An engine's crate runs the same suite on itself.

- The 13 films are made in code, byte for byte the same each time, so nothing binary is in the repo. Each picture carries its film's and its own number. The expected result comes from the film's description and the timeline, not from decoding.
- Colours may be off by 4 of 255, or 14 after an export. Points near an edge are skipped, so any scaler passes. An edge counts in every clip that plays there, also in one that is covered: the first real scaler showed that colour bleeds over such an edge too.
- The fake can be wrong in 32 ways. `tests/faults.rs` checks that the suite notices each one.
- `tests/client.rs` checks what the client promises whatever the adapter does.
- `tests/ffmpeg.rs` checks that FFmpeg sees in the films what their descriptions say. CI has no FFmpeg, so run it by hand after a change to the films: `cargo test -p abyss-hadal-port-video-conformance --test ffmpeg`. Last passed with FFmpeg 6.1.1.

Not covered:

- Speed is not measured by the suite. For the adapter see above.
- The films are H.264 with PCM sound. Other codecs, interlaced video, pixels that are not square, 10-bit and HDR are not tried, and pictures come out in 8 bits.
- More than two sound channels: how they are mixed down is up to the engine.
- There is no choice of graphics device yet (ADR-049).
