# ADR-066: RAW Files Are Decoded by rawler, Then LibRaw, and Developed by Our Own Code

Status: Approved
Date: 2026-12-31
Owners: Rihoj
Approvers: Rihoj

## Context

Dragonfish 0.1 imports a folder of RAW files, develops exposure, white balance and crop, and exports headless. The plan named LibRaw, Lensfun and OpenColorIO as candidate engines.

Rihoj chose the direction on 2026-12-31: rawler first, LibRaw as the fallback, our own decoders later, and developing with our own code. DNG is supported from the first version. Converting other RAWs to DNG is not in it.

The spike (AbyssinianSystems/dragonfish#2, `docs/raw-spike.md` there) ran rawler 0.8.0 and LibRaw on 56 real files:

- rawler refuses 6 of them: Fujifilm X-T6, Nikon High Efficiency and one Sony a7R II. LibRaw 0.22.3 opens 4 of the 6, and its 202611 snapshot opens all.
- Both can fill one common structure, so the develop step does not know which one read the file.
- They disagree on more than pixels. The white level differs in 30 files, which changes the brightness by up to 30%. rawler's image reports the wrong rotation for turned NEF and RAF files.
- On damaged files rawler refuses, panics, or takes down its process. LibRaw often opens them without a warning.

| Option | For | Against |
| --- | --- | --- |
| rawler only | Rust, no C++ build, mostly faster | New cameras and Nikon High Efficiency files do not open |
| LibRaw only | Opens every test file | C++ on three systems; slower on most files; no JPEG XL DNG without Adobe's SDK |
| rawler, then LibRaw | Each covers the other's gaps | Two engines to ship, and their differences are ours to settle |

## Decision

**Chosen by Rihoj**

- rawler decodes first. LibRaw decodes what rawler cannot. Our own decoders replace them later, by the rules of ADR-065.
- Demosaic, white balance, exposure and colour are our own code. Neither library's develop code is used.
- DNG opens and develops from the first version. There is no conversion to DNG.

**Proposed from the spike, approved by Rihoj on 2026-12-31**

- One RAW port returns sensor data and what is needed to develop it: black and white levels, filter pattern, white balance, colour matrix, crop and rotation. It also says which library read the file. rawler and LibRaw are two adapters behind it, each in its own process with a memory limit.
- The host falls back per file, when the rawler adapter refuses or dies. A short list of cameras and formats goes straight to LibRaw. That list is how a file that rawler opens wrongly is handled.
- When LibRaw opens a file from a camera that rawler knows, the user is told that the file may be damaged.
- White level, black level, crop and colour matrix follow one rule of ours, whichever library read the file. The matrix is picked by its light source, because rawler lists them in random order. Rotation comes from the file's metadata.
- The conformance suite runs both adapters on the same samples and fails on a difference that is not listed.
- The develop step is a standalone crate, `raw-develop`. `raster-engine` works on layers of finished pixels, and sensor data is neither.
- Lensfun and OpenColorIO are not part of Dragonfish 0.1.

## Consequences and Tradeoffs

- LibRaw brings a C++ build on Linux, Windows and macOS. The spike compiles its sources from Cargo with no other build tool.
- LibRaw 0.22.3 does not open Nikon High Efficiency files. That needs 0.23, which was only a snapshot on 2026-12-31.
- Two decoders mean more updates to follow. rawler does not follow semantic versioning, so it is pinned to an exact version.
- rawler's output is not exact for Nikon files, lossless ones included, and for compressed Sony files: it adds noise of a few levels. It cannot be seen, but a file read by the other library is not bit for bit the same.
- rawler is LGPL-2.1, so `deny.toml` needs an exception. LibRaw needs a `PROVENANCE.md` row. Both come with the pull request that adds the adapter.
- Threads that worked on the adapters do not write our own decoders (ADR-065).

## Open Questions

- Which white level is right. Neither library's always is: a Canon R50 file clips at 16383, where rawler says 12735.
- Whether Nikon High Efficiency decoding ships. intoPIX describes the format as patented, and nobody has checked that for us. It stays off until Rihoj decides.
- DNG correction steps (lens shading, lens warp). Phone files carry them and the spike does not apply them.

## Related

- ADR-001 (adapters live in hadal), ADR-011 (crate names), ADR-014 (sandbox), ADR-042 (engine licences), ADR-043 (colour), ADR-047 (own raster engine), ADR-065 (clean-room formats)
- `docs/plan.md`, `docs/design-engine-ports.md`
- AbyssinianSystems/dragonfish#2, #3 and #4
