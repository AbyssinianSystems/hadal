# ADR-009: Image File Decoding Moves to a Shared Image Codec Port; PNG Stays in the Core Until It Lands

Status: Approved
Date: 2026-12-20
Owners: Rihoj
Approvers: Rihoj
Supersedes: `docs/decisions.md` row of 2026-12-18 ("Viewport pixels in Phase 0b"), only its exit clause "the PNG path goes when the stub adapter lands". The rest of that row stands.

## Context

- On 2026-12-18 the owner chose two pixel sources for the Phase 0b viewport: built-in test images (`doc.new_test`) and PNG decoding inside the shell core, marked temporary. The exit was "when the stub adapter lands".
- The stub adapter has landed (port harness, `hadal-adapter-stub`, ADR-003, ADR-005). The PNG path is still in `abyss-hadal-core/src/image_io.rs`, and `file.open` falls back to it when no app claims the file.
- Most apps read or write common image files, not only the raster editor: Cuttle, Strata, Reef, Ammonite (placed images), Medusa, Drift, and Octo, Diatom and Trench (textures). They should share one decoder rather than each carry codec code.
- Hard rule: engines sit behind ports and adapters run out of process (`docs/plan.md`, `docs/design-engine-ports.md`). Decoders are the main way a hostile or broken file reaches the suite; out of process, a decoder crash kills an adapter, not the shell and open work.
- ADR-001 keeps ports and adapters in hadal, and ADR-003 has every app depend on hadal at a pinned revision, so a port in hadal is already shared by every app with no codec code copied between app repos. ADR-005 puts the host side of a port used by more than one app in `abyss-hadal-port-<name>-host`.
- Decoded pixels land in host-owned shared-memory tiles (`docs/decisions.md`, 2026-12-18; `design-engine-ports.md` 3.4), so out of process costs little more than in process.
- Nothing in the automated gate (`crates/abyss-hadal-tide/tests/gate.rs`), CI or `examples/` opens a PNG. Only core unit tests and owner hands-on checks of the viewport use it.
- Tracked as archive issue #30 ("Owner call"). Discussed with the owner in the archive issue #30 thread, 2026-12-20.

Options:

| Option | For | Against |
| --- | --- | --- |
| Decoding in the shell core, shared by every app | One copy; no port work | Every app and the core link every codec; a decoder crash takes down the suite; breaks the engines-behind-ports rule |
| Each app decodes behind its own port | Fits the port rule | Same codecs wrapped many times; colour handling drifts between apps |
| One shared image codec port with one adapter in hadal | One copy, crash isolated, one place for colour handling and conformance | One more port, adapter and host crate to build |

## Decision

- Common image file formats are read and written through one shared **image codec port** (`abyss-hadal-port-image`), with one adapter in hadal and its host side in `abyss-hadal-port-image-host` (ADR-005), used by every app that opens or exports image files and by the shell's `file.open` fallback.
- Scope of the port: decode and encode of flat image files (first PNG, JPEG, TIFF, WebP; later EXR and others) to and from host-owned tiles, with embedded colour data (ICC, gAMA, cHRM) carried to the colour pipeline, not dropped.
- Out of scope: camera RAW (Lantern's RAW port), images inside PDFs (the PDF engine), layered project formats (each app's own port).
- Timing: the image codec port is the first item of Phase 1, before Cuttle's raster port. The 0.1 gate does not need it; the stub port proves the harness.
- Until it lands, PNG decoding stays in `abyss-hadal-core/src/image_io.rs`, bounded:
  - PNG only. No other formats are added to it.
  - `file.open` is its only caller, and only as the fallback when no app declares the file type.
  - No colour management work goes into it. It keeps assuming sRGB and ignoring iCCP, gAMA and cHRM.
- The PR that lands the image codec port removes `image_io.rs` and the core's `png` dependency, and routes the `file.open` fallback through the port.
- The shell's `--shot` PNG encoder (`abyss-hadal-shell`) writes the shell's own screenshots and is not covered by this record.

## Consequences

- No app links a codec library; each asks the image codec port.
- Colour handling for image files lives in one adapter with one conformance suite.
- The core links `png` (MIT OR Apache-2.0, recorded in `PROVENANCE.md`) until the port lands.
- `docs/plan.md` lists the image codec port among the engine ports, and Phase 1 starts with it.
- The port needs its own spec in `docs/design-engine-ports.md` style before it is built; that spec chooses the engine library and records its licence.

## Open Questions

- Which engine library backs the first adapter (for example the `image` crate family, or libvips). Decided in the port spec.

## Related

- `docs/decisions.md`, row of 2026-12-18 (exit clause superseded here)
- `docs/design-engine-ports.md` (3.4 host-owned tiles)
- `docs/plan.md`, "Architecture" and "Phases"
- `docs/phase-0b-progress.md`, "Viewport" and "Second looks"
- `adr/ADR-001-repo-per-app.md`, `adr/ADR-003-app-link-model.md`, `adr/ADR-005-port-engine-placement.md`
- archive issue #30
