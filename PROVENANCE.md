# Provenance

Code copied or adapted from other projects. One entry per import: upstream repo, commit or version, files, licence, and what changed. Dependencies used as crates are listed under "Dependencies", not here.

## Imported code

| Files | Upstream | Commit | Licence there | Changes |
| --- | --- | --- | --- | --- |
| `tools/release/merge-up.mjs`, `review.mjs`, `git.mjs` and their tests, `workflows.test.mjs`; `.github/workflows/merge-up.yml` and parts of `release.yml` | https://github.com/RustyTavern/RustyTavern, `scripts/release/` and `.github/workflows/` | `3e98c34360586701737fff71a5e4ae2f416b121b55f4039e068f84dab8d564c2` | AGPL-3.0-or-later, Copyright (c) 2026 Rihoj | Paths and job names for Hadal, no database migrations, `review.mjs` reads every commit. Here under GPL-3.0-or-later, by the same owner |
| `scripts/vm-test` | https://github.com/RustyTavern/RustyTavern, `scripts/vm-test` | `12f5d5056263473b2b559b69f310b4ed89e5f9a076f1d1d9bfdc87a5b8e96de9` | AGPL-3.0-or-later, Copyright (c) 2026 Rihoj | The virtual machine and image parts, with Hadal's own machines, stages and checks. No kept machines or upgrades. Here under GPL-3.0-or-later, by the same owner |

## Bundled assets

Unmodified files from upstream releases, compiled into `hadal` (`abyss-hadal-shell/src/gui/style.rs`). Licence text in `LICENSES/OFL-1.1.txt`; REUSE annotations in `REUSE.toml`.

| Files | Upstream | Release | Licence | SHA-256 |
| --- | --- | --- | --- | --- |
| `assets/fonts/Inter-Regular.ttf` | https://github.com/rsms/inter, `Inter-4.1.zip`, `extras/ttf/` | v4.1 (zip SHA-256 `9883fdd4a49d4fb66bd8177ba6625ef9a64aa45899767dde3d36aa425756b11e`) | OFL-1.1 | `40d692fce188e4471e2b3cba937be967878f631ad3ebbbdcd587687c7ebe0c82` |
| `assets/fonts/Inter-Medium.ttf` | same | v4.1 | OFL-1.1 | `97ad806f526e41546d46365bb3a393145f75b7b1568913db74549ad8b8dba872` |
| `assets/fonts/Inter-SemiBold.ttf` | same | v4.1 | OFL-1.1 | `78a843fade9d4612a5567302fb595b56976eb5fcebf4fea5a5912d638bafcde3` |
| `assets/fonts/JetBrainsMono-Regular.ttf` | https://github.com/JetBrains/JetBrainsMono, `JetBrainsMono-2.304.zip`, `fonts/ttf/` | v2.304 (zip SHA-256 `6f6376c6ed2960ea8a963cd7387ec9d76e3f629125bc33d1fdcd7eb7012f7bbf`) | OFL-1.1 | `a0bf60ef0f83c5ed4d7a75d45838548b1f6873372dfac88f71804491898d138f` |

OFL-1.1 lets the fonts be bundled with GPL software; the fonts stay under OFL and are not relicensed. Only the weights the token file uses are included (Inter 400, 500, 600; JetBrains Mono 400).

## Formats worked out without a spec

Decoders and encoders we wrote for formats without a public spec, by the procedure in `docs/clean-room.md` (ADR-065). One row per format.

| Format | Record | Freeze (revision, commit) | Compared with |
| --- | --- | --- | --- |
| None yet | | | |

## Tools that write into what we publish

| Tool | Version | Licence | What of it ends up in the output |
| --- | --- | --- | --- |
| mdBook (https://github.com/rust-lang/mdBook) | 0.5.4, pinned by checksum in `scripts/build-guides` | MPL-2.0 | The docs site's page template, CSS and scripts, unmodified, with the fonts and libraries mdBook bundles (Open Sans and Source Code Pro, with their licence files; highlight.js, elasticlunr.js and mark.js). None of it is in this repo. |

## Internal reuse from the Phase 0a spikes

Spike code is the owner's own GPL-3.0-or-later code; listed so the origin is traceable.

| Into | From | Changes |
| --- | --- | --- |
| `crates/command-registry/src/filter.rs` | `spikes/toolkit/cmd-registry/src/lib.rs` (palette subsequence filter) | Generic over the spec type, unchanged scoring |
| `crates/design-tokens` | `spikes/toolkit/tokens` | Typed token structs instead of string lookups; type specs with weight and family |
| `crates/dock-layout` | `spikes/toolkit/slice-iced/src/main.rs` (layout text) | New toolkit-neutral tree model; TOML instead of the spike's ad hoc format |
| `crates/gpu-canvas/src/{pyramid,view,cache,bench,patterns}.rs` | `spikes/toolkit/canvas-core/src/lib.rs` | Split into modules. Mips average in linear light with alpha weighting (the spike averaged sRGB bytes); tiles are premultiplied at upload. Tiles carry a one-pixel gutter. Quads are clipped to the image and use texel UVs. Added image loading from RGBA8 and the colour chart. |
| `crates/gpu-canvas/src/render.rs` | `spikes/toolkit/canvas-render/renderer.rs` | Rewritten around a linear float intermediate and a blit pass that encodes to the target format. The atlas is always sRGB. The wgpu 30/31 cfgs are dropped (wgpu 27 only). The unsafe byte cast is replaced by bytemuck. |
| `crates/abyss-hadal-shell/src/gui/viewport.rs` | `spikes/toolkit/slice-iced/src/main.rs` (`CanvasProgram`) | Input publishes `view.pan` and `view.zoom_at` commands instead of local messages. |
| `crates/abyss-hadal-tide/src/expr.rs` | `spikes/hcl-workflow/src/expr.rs` | Unchanged apart from formatting; `Value::type_name` made public |
| `crates/abyss-hadal-tide/src/{model,parse}.rs` | `spikes/hcl-workflow/src/{model,parse}.rs` | Steps hold `command` blocks (id, version, arguments) or a `recipe`; `policy` blocks refused for v0 |
| `crates/abyss-hadal-tide/src/plan.rs` | `spikes/hcl-workflow/src/plan.rs` | Expanded per input file, with content-hash keys, typed command arguments and path normalisation |

## Shipped engines

C and C++ libraries that an adapter links. `scripts/build-ffmpeg` builds them from unmodified source, with everything optional off unless it is named there. They are in no release yet: the release workflow does not build the video adapter.

| Engine | Source, SHA-256 | Licence of this build | Used by | Build options |
| --- | --- | --- | --- | --- |
| FFmpeg 9.1 (libavformat, libavcodec, libswscale, libswresample, libavutil) | https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz, `1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433` | GPL-2.0-or-later (LGPL-2.1-or-later with parts under the GPL) | `abyss-hadal-adapter-video` | `--enable-gpl --disable-version3 --disable-nonfree --disable-autodetect --disable-network --disable-everything`, then the decoders, demuxers and parsers listed in the script, the encoders `aac` and `libx264`, the muxer `mp4`, the bitstream filters `aac_adtstoasc` and `extract_extradata` |
| x264, commit `b35605ace3ddf7c1a5d67a2eb553f034aef41d55` (stable branch, 2026-12-31) | https://code.videolan.org/videolan/x264, archive `cd71a7515b0e9a012e1ac9b1f8415bebcaf6fc97d4db32286642ac4c0fbe24f9` | GPL-2.0-or-later | the same, through FFmpeg | `--disable-cli --disable-opencl --disable-avs --disable-swscale --disable-lavf --disable-ffms --disable-gpac --disable-lsmash --bit-depth=8 --chroma-format=420` |

`--disable-version3` keeps out FFmpeg's parts and libraries that need version 3 of a licence. None of the above is GPL-3.0-only. `scripts/build-ffmpeg` puts the licence texts beside the libraries, in `share/licences`; a release that holds the adapter has to carry them and offer the source.

## Candidate engines

Licences of the C and C++ engines in `docs/plan.md`, reviewed 2026-12-22 from upstream sources (ADR-042). Those that an adapter is built with are in "Shipped engines" too, with version, licence and build options.

| Engine | Licence | Fits GPL-3.0-or-later | Note |
| --- | --- | --- | --- |
| GEGL | LGPL-3.0-or-later; some filters GPL-3.0-or-later | Yes | Not shipped, no code taken (ADR-047): its output is a test reference. Build with Poppler off: it is GPL-2.0-only or GPL-3.0-only |
| babl | LGPL-3.0-or-later; five extension files GPL-3.0-or-later | Yes | |
| libmypaint | ISC | Yes | Not shipped, no code taken (ADR-047): its output is a test reference |
| FFmpeg | LGPL-2.1-or-later; GPL-2.0-or-later with `--enable-gpl` | Yes | Moray's engine (ADR-067). Never `--enable-nonfree`. Check each external codec. |
| MLT | LGPL-2.1-or-later, with GPL modules | Mostly | Not shipped (ADR-067). Leave out the `xine` module: `yadif.c` and `yadif.h` state no GPL version |
| Lensfun | LGPL; database CC-BY-SA-3.0 | Yes | README says version 3, the public header version 2 or later. The database needs attribution. |
| LibRaw | LGPL-2.1 or CDDL-1.0 | Yes | Use it under the LGPL |
| lib2geom | LGPL-2.1-only or MPL-1.1 | Yes | Use it under the LGPL, whose section 3 allows a newer GPL |
| libsndfile | LGPL-2.1 | Yes | "Or later" not checked |
| FreeType | FreeType License or GPL-2.0-or-later | Yes | |
| Skia, PDFium, OpenColorIO, RNNoise | BSD-style | Yes | Third-party code in Skia and PDFium not reviewed |
| qpdf, Tesseract, Filament, MaterialX, OpenImageIO, Cycles | Apache-2.0 | Yes | |
| HarfBuzz, Rhubarb Lip Sync | MIT-style | Yes | |
| ICU | Unicode-3.0 | Yes | |

## Dependencies

Direct dependencies of the root workspace, with licence. Transitive licences are listed below from `cargo metadata`; `cargo deny check` enforces the licence allow list, advisories and sources in CI (`deny.toml`).

| Crate | Version | Licence | Used by |
| --- | --- | --- | --- |
| abyss-hadal-tyrian | git, pinned | GPL-3.0-or-later | abyss-hadal-shell. Hadal's own raster app, from `AbyssinianSystems/tyrian` (ADR-003), not third-party. |
| serde | 1 | MIT OR Apache-2.0 | all |
| bindgen | 0.73 | BSD-3-Clause | abyss-hadal-adapter-video (build only: declares FFmpeg's functions). Brings in clang-sys (Apache-2.0) and libloading (ISC), and loads the libclang of the machine |
| serde_json | 1 | MIT OR Apache-2.0 | abyss-hadal-core (IPC replies, `hadal commands --json`) |
| toml | 1.2 | MIT OR Apache-2.0 | design-tokens, dock-layout, port-harness (manifests), stub conformance, abyss-hadal-tide (state) |
| thiserror | 2 | MIT OR Apache-2.0 | all |
| hcl-rs | 0.20 | MIT OR Apache-2.0 | abyss-hadal-core (recipes, command files), abyss-hadal-tide (workflow files) |
| roxmltree | 0.21 | MIT OR Apache-2.0 | abyss-hadal-remora (reads XMP sidecars). Already in the tree. |
| globset | 0.4 | Unlicense OR MIT | abyss-hadal-tide (source globs), abyss-hadal-remora (name filters). Use it under MIT. |
| sha2 | 0.11 | MIT OR Apache-2.0 | abyss-hadal-tide (state content hashes), font-library (font file hashes) |
| fontdb | 0.24 | MIT | font-library (OS font folders, names, weight, width, style). A second version next to the 0.23 iced brings. |
| read-fonts | 0.47 | MIT OR Apache-2.0 | font-library (variable axes, embedding permission, licence text). Already in the tree through iced. |
| zip | 9.10 | MIT | abyss-hadal-core (Hadal documents, ADR-056). No default features: stored entries only, so no compression crates. |
| iced | 0.14 | MIT | abyss-hadal-shell. Its `selector` feature brings `iced_selector` (MIT). |
| iced_test | 0.14 | MIT | abyss-hadal-shell, dev-dependency only (headless GUI interaction tests, #62). Brings `nom` (MIT). Not in the shipped binary. |
| dirs | 7 | MIT OR Apache-2.0 | abyss-hadal-log (directory layout); port-harness (Windows: profile folders for the AppContainer relaunch) |
| rfd | 0.18 | MIT | abyss-hadal-shell (file dialogs) |
| png | 0.18 | MIT OR Apache-2.0 | abyss-hadal-shell (`--shot` screenshots, tests); abyss-hadal-adapter-image (PNG); image port conformance and host tests |
| image | 0.25 | MIT OR Apache-2.0 | abyss-hadal-adapter-image (JPEG, TIFF, WebP decoding; ADR-031). Features `jpeg`, `tiff`, `webp` only. |
| image-webp | 0.2 | MIT OR Apache-2.0 | abyss-hadal-adapter-image (WebP encoding). Already in the tree through image. |
| tiff | 0.11 | MIT | abyss-hadal-adapter-image (TIFF tags). Already in the tree through image. |
| moxcms | 0.8 | BSD-3-Clause OR Apache-2.0 | colour-convert (ICC profiles, colour conversion; ADR-043). Already in the tree through image. |
| wgpu | 27 | MIT OR Apache-2.0 | gpu-canvas, colour-widgets, raster-engine and brush-engine (feature `wgpu`), abyss-hadal-shell. Pinned to the major iced 0.14 uses. |
| bytemuck | 1 | Zlib OR Apache-2.0 OR MIT | gpu-canvas, colour-widgets, raster-engine and brush-engine (feature `wgpu`) |
| pollster | 1.0 | Apache-2.0 OR MIT | raster-engine (feature `wgpu`); gpu-canvas and colour-widgets tests |
| tokio | 1 | MIT | port-harness (host supervisor), stub and raster port clients, conformance |
| interprocess | 2 | 0BSD OR Apache-2.0 | port-harness (local sockets: named pipes on Windows, Unix domain sockets elsewhere) |
| postcard | 1 | MIT OR Apache-2.0 | port-harness (wire format) |
| prost | 0.14 | Apache-2.0 | abyss-hadal-app (messages between Hadal and an app, ADR-062). Brings `prost-derive` (Apache-2.0), `anyhow`, `itertools` and `either` (MIT OR Apache-2.0). |
| syn | 2 | MIT OR Apache-2.0 | abyss-hadal-app, dev-dependency only (reads the message types for the version check). Already in the tree. |
| postcard-schema | 0.2 | MIT OR Apache-2.0 | port-harness, abyss-hadal-port-stub, abyss-hadal-port-image, abyss-hadal-port-raster, brush-model (compile-time hash of the message types, #65). Brings `postcard-derive` (MIT OR Apache-2.0). |
| libc | 0.2 | MIT OR Apache-2.0 | port-harness (Unix: shared memory, rlimits, parent-death signal, parent watch, `SCM_RIGHTS` file grants, Landlock and seccomp syscalls, macOS `sandbox_init`); abyss-hadal-adapter-stub (Unix: `SIGSTOP` debug op) |
| windows-sys | 0.101 | MIT OR Apache-2.0 | port-harness (Windows: file mappings, job objects, ToolHelp, parent watch, handle duplication, AppContainer, ACLs). The stub adapter declares `NtSuspendProcess` (ntdll) itself for its hang debug op. |
| tracing | 0.1 | MIT | port-harness, abyss-hadal-shell, abyss-hadal-tide, abyss-hadal-log (diagnostic events, ADR-004). Already in the tree through iced and wgpu. |
| tracing-subscriber | 0.3 | MIT | abyss-hadal-log (stderr and file output, `HADAL_LOG` filter); abyss-hadal-app (what an app's program logs); port-harness tests. Features `std`, `fmt`, `ansi`, `env-filter`, `registry`. |
| tracing-appender | 0.2 | MIT | abyss-hadal-log (daily rolling log file, background writer) |
| tracing-chrome | 0.7 | MIT | abyss-hadal-log (`HADAL_TRACE` timeline files, ADR-030). Brings serde_json (MIT OR Apache-2.0). |
| profiling | 1 | MIT OR Apache-2.0 | abyss-hadal-shell, for its `profile-with-tracing` feature only (wgpu's scopes as spans, ADR-030). Already in the tree through wgpu. |
| tempfile | 3 | MIT OR Apache-2.0 | abyss-hadal-shell tests; atomic-file (random temp names, archive issue #84); port-harness (private adapter temp dirs, archive issue #72). Already in the tree. |
| getrandom | 0.4 | MIT OR Apache-2.0 | port-harness (random port link names, archive issue #72). Already in the tree. |
| widestring | 1 | MIT OR Apache-2.0 | abyss-hadal-core, port-harness (Windows: wide strings for Win32 calls, SDDL and AppContainer names) |

### Transitive licences (root workspace, `cargo metadata`, 2026-12-18)

About 488 packages (rechecked after tide for GPL-3.0 licences and crates with no declared licence: none). Tide added globset, sha2 and their dependencies: MIT, `MIT OR Apache-2.0`, or `Unlicense OR MIT` (`globset`, `aho-corasick`). By declared licence expression:
Logging (2026-12-20, archive issue #87) added tracing-subscriber, tracing-appender and their dependencies: MIT (`matchers`, `nu-ansi-term`, `sharded-slab`) or `MIT OR Apache-2.0` (`time`, `time-core`, `time-macros`, `deranged`, `powerfmt`, `num-conv`, `thread_local`, `lazy_static`, `crossbeam-channel`, `symlink`).
The image codec adapter (2026-12-22, ADR-031) added image, image-webp, tiff and their dependencies: MIT (`fax`), `MIT OR Apache-2.0` (`quick-error`, `weezl`), `MIT OR Apache-2.0 OR Zlib` (`zune-core`, `zune-jpeg`), `BSD-3-Clause OR Apache-2.0` (`moxcms`, `pxfm`), `Unlicense OR MIT` (`byteorder-lite`).
- Permissive, most of the tree: MIT, Apache-2.0, or a choice between them (with Zlib, 0BSD, BSD-2-Clause, BSD-3-Clause or BSL-1.0 as extra options in some).
- Single permissive licences: Zlib (`foldhash`, `slotmap`, `zlib-rs`), BSD-3-Clause (`tiny-skia`, `tiny-skia-path`), BSD-2-Clause (`arrayref`), ISC (`libloading`), BSL-1.0 (`clipboard-win`, `error-code`), CC0-1.0 (`hexf-parse`).
- Unicode-3.0 (ICU data crates), Apache-2.0 alone (14 crates), `Apache-2.0 WITH LLVM-exception` options (`rustix`, `linux-raw-sys`, `wasip2`, `wit-bindgen`).
- Second look:
  - MPL-2.0: `option-ext`, pulled in by `dirs`. File-level copyleft, compatible with GPL-3.0-or-later.
  - `Apache-2.0 OR GPL-2.0-only`: `self_cell`. Use it under Apache-2.0.
  - `MIT OR Apache-2.0 OR LGPL-2.1-or-later`: `r-efi`.

No GPL-3.0-only crate and no crate without a declared licence.
