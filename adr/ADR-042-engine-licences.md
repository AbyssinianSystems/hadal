# ADR-042: Engines Ship Without GPL-3.0-only Parts

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj
Partly superseded by: ADR-047 (GEGL no longer ships); the licence rules stand.

## Context

Hadal is GPL-3.0-or-later. A GPL-3.0-only part would make the combined work GPLv3-only. `cargo deny` enforces licences for Rust crates, but it does not see the C and C++ engines or the libraries they load. Issue #27 asked which candidate engines fit before the Cuttle spike starts.

Cuttle's engines all fit: GEGL and babl (LGPL-3.0-or-later, with some GPL-3.0-or-later files) and libmypaint (ISC). The one GPL-3.0-only risk found is Poppler. It is an optional GEGL dependency under GPL-2.0-only or GPL-3.0-only, and GEGL's build uses it whenever it is installed.

| Option | For | Against |
| --- | --- | --- |
| Full GEGL, no GPL-3.0-only parts | Keeps every GPL filter; Hadal stays "or later" | We control the GEGL build on three OSes |
| LGPL-only GEGL | Those parts could go into a non-GPL product | Loses the `common-gpl3+` filters, such as colour to alpha and shadows and highlights |
| Allow GPL-3.0-only parts | Least build work | The combined work becomes GPLv3-only |

## Decision

- Engines and everything they load must be usable under GPL-3.0-or-later. No GPL-3.0-only part ships.
- GEGL is used with its GPL-3.0-or-later filters. Poppler is switched off (`-Dpoppler=disabled`).
- An engine build names each optional dependency as on or off. Nothing is left to what the build machine has installed.
- Each C or C++ engine an adapter ships gets a row in `PROVENANCE.md` with its version, licence and enabled options, in the PR that adds it.
- The separate adapter process is not relied on as a licence boundary.

## Consequences and Tradeoffs

- The Cuttle spike can start on GEGL, babl and libmypaint.
- System or prebuilt GEGL packages need checking before use, because they may include Poppler.
- GEGL cannot load PDFs. The PDF tool plans PDFium.
- The rule for C and C++ engines rests on review. No CI check enforces it yet.
- The other apps' candidates have no blocker, but only their main licences were reviewed. Bundled code, models and codecs are checked when each app starts.

## Open Questions

- MLT's `xine` module has two files under the GPL with no version stated. Leave the module out until that is settled for the video editor.

## Related

- ADR-009 and ADR-031 (image codec port and its engine), ADR-014 (adapter sandbox)
- `PROVENANCE.md`, "Candidate engines"
- Issue #27
