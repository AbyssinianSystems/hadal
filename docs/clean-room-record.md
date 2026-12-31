# Clean-room record template

One record per format. Copy each section below into its own file in `clean-room/<format>/` of the crate that holds the decoder, and add SPDX headers. The rules are in `docs/clean-room.md`.

## `README.md`

- Format, and the cameras or programs that write it:
- Parts covered by a published spec (name, version), and parts that are not:
- Who did the work (thread or person), and who reviewed it:
- Has either of them read source code for this format? If so, which:
- Pull requests:
- Current freeze (revision, commit):
- Known gaps:

## `assumptions.md`

Written before any source is opened. Never edited afterwards.

| # | What we believe | Status |
| --- | --- | --- |
| 1 | | Unverified |

## `plan.md`

- What the first version reads, and what it refuses:
- Sources we will use:
- Reference decoder, version, where it comes from, and how it is run:
- Questions for Rihoj:
- Approved by Rihoj (date, link):

## `samples.md`

| Label | Camera or program | URL, or "private" | Licence or permission | Size | SHA-256 | Used for (findings, check) |
| --- | --- | --- | --- | --- | --- | --- |

## `sources.md`

In order. Include searches and runs that gave nothing, and anything forbidden that turned up.

| # | Date and time (UTC) | Page, search or command | What we wanted | What we took |
| --- | --- | --- | --- | --- |

## `findings.md`

| # | Fact | Shown by (source number, or script and output) | Assumption it confirms or refutes |
| --- | --- | --- | --- |

Corrections: strike the old row and add a new one that names it.

## `format.md`

The frozen format, complete enough to write the decoder from this file alone. Tables go next to it as data files. Each statement names its finding.

| Revision | Commit | Why it was reopened, and what changed |
| --- | --- | --- |
| 1 | | First freeze |

## `check.md`

- Freeze revision:
- Reference decoder and version:
- What counts as a match:

| Sample | Result | Difference |
| --- | --- | --- |
