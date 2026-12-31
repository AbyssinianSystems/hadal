# ADR-067: Moray Edits With FFmpeg's Libraries and a Timeline of Our Own

Status: Approved
Date: 2026-12-31
Owners: Rihoj
Approvers: Rihoj

## Context

Moray 0.1 needs 2 video and 2 audio tracks, cut, trim, crossfade, synced playback and H.264 export. `docs/plan.md` named MLT and FFmpeg as candidates. MLT is the timeline engine behind Shotcut and Kdenlive, and reads and writes files through FFmpeg.

Both were built from source and ran the same cases on Linux and as a Windows build (`docs/engine-spike.md` in `AbyssinianSystems/moray`). Both got every picture and sound sample of the test timeline right.

| Option | For | Against |
| --- | --- | --- |
| FFmpeg's libraries, our own timeline | At 1080p a jump took 100 ms at p50 and the picture after an edit 93 ms; an error for each damaged frame; one engine to ship | Effects, titles, speed changes and unusual files are ours to handle; tested on generated clips only |
| MLT | Comes with filters and wipes; years of fixes from real projects | 372 ms and 538 ms for the same; damaged files show a wrong picture without an error; FFmpeg ships as well |

## Decision

- Moray's engine is FFmpeg's libraries for files and codecs, with cutting, mixing, crossfades and sync in our own Rust code. MLT does not ship.
- The engine sits behind a port with a conformance suite and runs in an adapter process, like every other engine. MLT or another engine can replace it there.
- FFmpeg is built from source with every optional part named on or off, `--enable-gpl` allowed and `--enable-nonfree` never (ADR-042).
- The spike is evidence, not a start for the engine. Its code stays in `spikes/`.

## Consequences and Tradeoffs

- Everything MLT would have brought after 0.1 is work for us.
- The engine has to get the next clip ready before the playhead reaches it. Without that, playback stalled at cuts in both candidates.
- 100 ms is over the 50 ms preview budget of `docs/design-engine-ports.md` 3.6, and 4K took 367 ms. Scrubbing large files needs small copies of them.
- The spike's author wrote and tuned our side of the comparison. MLT's slow jumps have one cause that could be patched, so the gap could be smaller than measured.
- FFmpeg reads files from anywhere and has a history of security faults, so the sandbox (ADR-014) matters more here than for our own engines.

## Open Questions

- The H.264 encoder. x264 (GPL-2.0-or-later) is suggested for 0.1. Encoders of the system or the graphics card were not tested.
- Footage from real cameras and phones, 10-bit and HDR video, changing frame rates, and a real sound card were not tested.
- Whether ADR-047's rule, comparing outputs and never reading the other engine's source, also covers MLT. The spike read parts of MLT's source to call it and to explain its timings.

## Related

- ADR-001 (adapters live in hadal), ADR-014 (sandbox), ADR-042 (engine licences), ADR-047 (own raster engine)
- `docs/plan.md`, `PROVENANCE.md` "Candidate engines"
- AbyssinianSystems/moray#2 (spike), AbyssinianSystems/moray#3 (port and conformance suite)
