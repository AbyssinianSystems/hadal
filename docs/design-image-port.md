# Design: image codec port

Status: built, 2026-12-22 (#72). Decisions: ADR-009 (one shared port), ADR-031 (engine library, pixel depth, CMYK). Harness, tiles, sandbox and conformance runner: `design-engine-ports.md`.

One port reads and writes flat image files for every app and for the shell's `file.open`. Out of scope: camera RAW, images inside PDFs, layered project formats, colour conversion.

| Crate | Holds |
| --- | --- |
| `abyss-hadal-port-image` | Messages, descriptor, limits, host client (`ImageClient`) |
| `abyss-hadal-adapter-image` | The engine; binary `hadal-adapter-image` |
| `abyss-hadal-port-image-conformance` | The suite any adapter for this port must pass |
| `abyss-hadal-port-image-host` | `ImageHost`: opens files for the viewport (`open`), or with their own depth and colours for an app that edits them (`read`), and writes them (`write`) (ADR-005) |

## Contract

- Port name `image`, version 1.0.0. Requests: `Open`, `Probe` (what `Open` says of a file, without decoding it; the host answers it also while another image loads), `ReadTile`, `Close`; `BeginEncode`, `WriteTile`, `FinishEncode`, `AbortEncode`; `Debug` (tests only).
- Files cross as granted handles. The adapter opens no path and its sandbox has no filesystem rights (ADR-014).
- Format is detected from content, not from the name.
- Tiles are 256 x 256 RGBA with straight alpha, at the file's depth (`U8`, `U16`, `F32`), native byte order, transparent outside the image. Grey repeats into RGB; missing alpha is opaque. `ImageInfo::channels` says what the file had.
- EXIF orientation is applied: size and tiles are upright. `ImageInfo::orientation` keeps the file's value.
- The first frame or page is read.
- Nothing is replayed after a restart: open images and encodes are gone, and the caller starts over.

### Colour

- `Colour` carries the file's data unchanged: ICC profile, and PNG's sRGB intent, gAMA, cHRM and cICP.
- The adapter converts no colour. `ImageHost` does, to the viewport's 8-bit sRGB, through the standalone crate `colour-convert` (ADR-043, #172). Colours outside sRGB are clipped on screen only; `ImageInfo::colour` keeps the file's data.
- The first usable colour data wins, in the PNG order: cICP, ICC, sRGB, gAMA with cHRM. cHRM without gAMA is ignored.
- Colour data that cannot be used is skipped, and the status line says why and what was used instead. This covers broken profiles, profiles for another kind of image, and cICP with reserved codes or narrow-range levels.
- With none, integer samples are sRGB and float ones are linear light with sRGB primaries.
- A grey image may have a grey or an RGB profile.
- An HDR PNG (cICP with PQ or HLG) opens with everything above SDR white (203 nits, ITU-R BT.2408) clipped, and the status line says so (ADR-053).
- Profiles with a colour table use their relative colorimetric table, or the perceptual one if they have no other. There is no black point compensation.

### Encoding

The adapter never drops or converts. A spec the format cannot hold is refused at `BeginEncode`, and the caller converts first. For colour data that only a PNG holds, `colour_convert::profile_of` makes an ICC profile that means the same, so the pixels need no change.

| Format | Depth | Channels | Colour data |
| --- | --- | --- | --- |
| PNG | 8, 16 | all | all |
| JPEG (baseline, quality 1 to 100) | 8 | grey, RGB | ICC |
| TIFF (uncompressed) | 8, 16, float | RGB, RGBA; grey at 8 and 16 | ICC |
| WebP (lossless, or lossy with quality 0 to 100) | 8 | all | ICC |

- WebP has no grey: grey images are stored as RGB and read back as RGB or RGBA.
- A plain sRGB intent is accepted for every format: outside PNG it is written as an untagged file.
- The client encodes into a temp file and replaces the target only on success.

### Limits

| Limit | Value | Over it |
| --- | --- | --- |
| Pixels in one image | 2^27 (about 134 MP) | `ResourceLimit`, from the header, before allocating |
| Pixel memory over all open images and encodes | 1 GiB | `ResourceLimit` |
| Input file | 1 GiB | `ResourceLimit` |
| ICC profile | 4 MiB | `ResourceLimit` |

A broken file is `EngineError`; a valid file the engine cannot handle is `Unsupported`.

## Engine

Rust crates, no C code (ADR-031):

| Crate | Licence | Used for |
| --- | --- | --- |
| `png` 0.18 | MIT OR Apache-2.0 | PNG both ways. Used directly: `image` hides gAMA, cHRM and cICP |
| `image` 0.25 | MIT OR Apache-2.0 | JPEG and TIFF both ways, WebP decoding |
| `image-webp` 0.2 | MIT OR Apache-2.0 | WebP encoding. Used directly: `image` offers lossless only |
| `tiff` 0.11 | MIT | TIFF tags: CMYK, premultiplied alpha, ICC profile |

Not supported by this engine, and refused:
- CMYK JPEG and TIFF. `image` would convert them with a formula that ignores the embedded profile.
- TIFF with palette, YCbCr or float grey samples.

Workarounds in the adapter, to drop when upstream changes:
- `image` 0.25 caps TIFF tags at the size of the pixels, so a small TIFF loses its ICC profile with no error. The adapter reads the profile itself.
- `png` 0.18 writes no cICP and rewrites gAMA and cHRM next to sRGB. The adapter writes those chunks itself.

## Measured

2026-12-22, 4-core cloud box, release build, `hadal run` from process start to exit with adapter spawn included. 10,000 x 10,000 RGB, synthetic gradient (compresses far better than a photo).

| File | Time |
| --- | --- |
| PNG, 2.8 MB | 0.8 s |
| JPEG quality 90, 5.6 MB | 1.0 s |

Colour conversion, 2026-12-23, 4-core cloud box, release build, `ImageHost::open` with the adapter in process. 10,000 x 10,000 8-bit RGB TIFF, noise. Range of four runs:

| Profile | Time |
| --- | --- |
| None | 0.53 to 0.68 s |
| sRGB (found to need no conversion) | 0.58 to 0.71 s |
| Adobe RGB (matrix) | 0.73 to 0.95 s |
| Table | 0.79 to 0.94 s |

Accuracy, against the colour maths done in 64-bit float: within 1 level of 255 for matrix profiles and PNG chunks, 3 for PQ. A 2 x 2 x 2 table profile was up to 11 off in the dark; Little CMS 2.19 was up to 10 off on the same file.

## Not done

- EXR, and formats beyond the four. Adding one is an additive port version.
- EXIF, XMP and resolution are not carried.
- Files are decoded whole, not row by row: an image is held once in the adapter and once in the host while it opens.
- `hadal commands --json --engines` and Tide's cache key leave this adapter's version out (ADR-028). An app that reads or writes image files adds it to its own engine's version (`ImageHost::version`).
