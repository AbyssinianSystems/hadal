# Provenance

Code copied or adapted from other projects. One entry per import: upstream repo, commit or version, files, licence, and what changed. Dependencies used as crates are listed under "Dependencies", not here.

## Imported code

None yet.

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

## Dependencies

Direct dependencies of the root workspace, with licence. Transitive licences are listed below from `cargo metadata`; `cargo deny` should enforce them in CI (not set up yet).

| Crate | Version | Licence | Used by |
| --- | --- | --- | --- |
| serde | 1 | MIT OR Apache-2.0 | all |
| toml | 0.9 | MIT OR Apache-2.0 | design-tokens, dock-layout, port-harness (manifests), stub conformance |
| thiserror | 2 | MIT OR Apache-2.0 | all |
| hcl-rs | 0.20 | MIT OR Apache-2.0 | abyss-hadal-core (recipes, command files) |
| iced | 0.14 | MIT | abyss-hadal-shell |
| dirs | 6 | MIT OR Apache-2.0 | abyss-hadal-shell |
| rfd | 0.15 | MIT | abyss-hadal-shell (file dialogs) |
| png | 0.18 | MIT OR Apache-2.0 | abyss-hadal-shell (`--shot` screenshots); abyss-hadal-core (TEMPORARY PNG decoding, see `image_io.rs`) |
| wgpu | 27 | MIT OR Apache-2.0 | gpu-canvas (feature `wgpu`), abyss-hadal-shell. Pinned to the major iced 0.14 uses. |
| bytemuck | 1 | Zlib OR Apache-2.0 OR MIT | gpu-canvas (feature `wgpu`) |
| pollster | 0.4 | Apache-2.0 OR MIT | gpu-canvas tests only |
| tokio | 1 | MIT | port-harness (host supervisor), stub port client, conformance |
| interprocess | 2 | 0BSD OR Apache-2.0 | port-harness (local sockets: named pipes on Windows, Unix domain sockets elsewhere) |
| postcard | 1 | MIT OR Apache-2.0 | port-harness (wire format) |
| libc | 0.2 | MIT OR Apache-2.0 | port-harness (Unix: shared memory, rlimits, parent-death signal, parent watch); abyss-hadal-adapter-stub (Unix: `SIGSTOP` debug op) |
| windows-sys | 0.61 | MIT OR Apache-2.0 | port-harness (Windows: file mappings, job objects, ToolHelp, parent watch). The stub adapter declares `NtSuspendProcess` (ntdll) itself for its hang debug op. |

### Transitive licences (root workspace, `cargo metadata`, 2026-12-18)

About 475 packages (rechecked after the port harness for GPL-3.0 licences and crates with no declared licence: none). By declared licence expression:
- Permissive, most of the tree: MIT, Apache-2.0, or a choice between them (with Zlib, 0BSD, BSD-2-Clause, BSD-3-Clause or BSL-1.0 as extra options in some).
- Single permissive licences: Zlib (`foldhash`, `slotmap`, `zlib-rs`), BSD-3-Clause (`tiny-skia`, `tiny-skia-path`), BSD-2-Clause (`arrayref`), ISC (`libloading`), BSL-1.0 (`clipboard-win`, `error-code`), CC0-1.0 (`hexf-parse`).
- Unicode-3.0 (ICU data crates), Apache-2.0 alone (14 crates), `Apache-2.0 WITH LLVM-exception` options (`rustix`, `linux-raw-sys`, `wasip2`, `wit-bindgen`).
- Second look:
  - MPL-2.0: `option-ext`, pulled in by `dirs`. File-level copyleft, compatible with GPL-3.0-or-later.
  - `Apache-2.0 OR GPL-2.0-only`: `self_cell`. Use it under Apache-2.0.
  - `MIT OR Apache-2.0 OR LGPL-2.1-or-later`: `r-efi`.

No GPL-3.0-only crate and no crate without a declared licence.
