# ADR-031: The Image Codec Port Uses Rust Crates and Keeps Each File's Pixel Depth

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

ADR-009 put flat image files behind one shared port and left the engine library to the port's spec. Building it (#72) also needed a pixel format for its tiles, which the engine port design leaves to each port. The viewport takes 8-bit sRGB, but the raster and photo apps will edit 16-bit and float files.

Options for the engine:

| Option | For | Against |
| --- | --- | --- |
| Rust crates (`image`, `png`, `image-webp`, `tiff`) | No C code or C toolchain on three OSes; MIT or Apache-2.0; small sandboxed binary | JPEG export is baseline only; CMYK is converted without its profile; fewer TIFF variants |
| libvips | Many formats, CMYK, fast on large files | C library with many dependencies to build, ship and track on three OSes |
| libjpeg-turbo, libtiff, libwebp, libpng, each wrapped | Best coverage per format | Four C builds and `unsafe` bindings of our own |

Options for depth: 8 bit for everything, always 16-bit or float, or the file's own depth.

## Decision

- The first adapter uses the Rust crates. An app that needs more (CMYK, progressive JPEG) can justify another adapter later behind the same port.
- Tiles keep the file's depth: 8 bit, 16 bit or 32-bit float. The host converts to 8 bit only for the viewport.
- CMYK files are refused with a clear message, not converted without their profile.
- An encode that would lose something (depth, alpha, colour data) is refused. The caller converts first.
- The core does not know the port. It takes an `ImageOpener` in its `Config`, which `abyss-hadal-port-image-host` implements. Files an app claims still go to the app.

## Consequences and Tradeoffs

- The core no longer links `png`, and `abyss-hadal-core/src/image_io.rs` is gone, as ADR-009 required.
- `file.open` needs `hadal-adapter-image` next to `hadal`. Without it, image files fail to open with the reason.
- `file.open` also reads JPEG, TIFF and WebP now, and 16-bit PNG rounds to the nearest 8-bit value where it used to truncate.
- Callers handle three depths instead of one.
- Print work with CMYK images waits for another engine or for the colour pipeline.

## Open Questions

- Whether float files without a profile are linear sRGB. The viewport assumes so; the colour pipeline settles it.

## Related

- ADR-005 (host crate), ADR-009 (the shared port), ADR-014 (adapter sandbox)
- `docs/design-image-port.md` (the spec)
- Issue #72
