# Clean-room format work

How we write a decoder or encoder for a file format that has no public spec, so that the code is ours and the repo alone can show it. The decision is ADR-065. Copy `docs/clean-room-record.md` to start a record.

Modelled on the [craft-libs procedure](https://github.com/storytold/craft-libs/blob/ac4075a2807b5e75998f11f5c2aa2c1b8a579bfc/docs/clean-room.md) (MIT or Apache-2.0), rewritten for Hadal.

## When it applies

- To a format, or a part of one, that no published spec covers. Most camera RAW formats are like this.
- Not to a part that a spec covers, such as DNG. Write that from the spec, and name the spec and its version in the crate's documentation.
- Not to an engine or crate we wrap or copy. That is a dependency or an import, and `PROVENANCE.md` covers it.

Check first whether a crate or engine with a fitting licence already does the job. Clean-room work is slow.

## Sources

| Allowed | Condition |
| --- | --- |
| Published specs, standards, papers | Log the version |
| Prose documentation about the format, such as a wiki page or a list of tags | Prose only. Close the page if it shows code |
| Sample files | CC0, made by us, or used with the owner's permission. Log which |
| Another decoder, run as a program | Unmodified, through its command line or our own adapter. We look at its output only. Log every run |

| Forbidden | |
| --- | --- |
| Source code of any other implementation of the format, whatever its licence | Includes comments, tests, patches, mirrors, and excerpts in forums or AI answers |
| Vendor SDKs, and anything taken out of a vendor's program | Includes colour profiles, presets and tables |
| Disassembling or decompiling a program | |
| Sample files with a non-commercial or unclear licence | |

GPL and LGPL decoders count as forbidden source even though Hadal is GPL. We may ship them, run them and compare with them.

If part of a format is encrypted or locked, stop and ask Rihoj before working on it.

## Who may do the work

- Whoever has read an implementation's source for a format does not write our decoder for it. A thread that wraps rawler or LibRaw may read their source, so our decoder for those formats goes to a different thread.
- A thread working on a decoder does not fetch, search or open the forbidden sources, and does not ask another thread what they say.
- Claude may have seen public decoders in training, and nobody can rule that out. So what Claude "knows" about a format is an assumption, never a source. Each fact needs an experiment or a document of its own.

## Steps

The record lives next to the code, in `clean-room/<format>/` of the crate that holds the decoder. Commit after each step, so that the history shows the order. The pull request is squash merged, so its number goes in the record: the commits stay readable there.

1. **Assumptions.** Before opening any source, write down what you believe about the format. Mark everything unverified. Never edit this file again.
2. **Plan.** List the sources, the sample files, the reference decoder and its version, and what the first version will read. Rihoj approves the plan before the work goes on.
3. **Source log.** Log each page opened, search run and program run, in order, with what was taken from it. Include the ones that gave nothing.
4. **Findings.** Write down each fact with the experiment or document that shows it. When a fact turns out wrong, strike it and add the correction below.
5. **Freeze.** Put the whole format in one file, with its tables as data files. Record the commit. Write the decoder from this file only.
6. **Check.** Compare every sample with the reference decoder, and list every result, failures included. Keep some samples out of steps 3 and 4 and use them only here.
7. **Reopen when needed.** If a check fails, do not adjust the code until it passes. Go back to step 4, say what was wrong, and freeze again under a new revision.

Generate tables in Rust code from the data files with a committed script. Do not type or edit them by hand.

## The decoder itself

The usual rules apply: it sits behind a port, runs in the adapter process, and passes the port's conformance suite. Files come from strangers, so also:

- No panic on any input. Check every offset and length that comes from the file, and cap memory and recursion.
- Tests that need no sample files, including damaged and hostile input.
- A test that stores a hash of the decoded output for each sample. It skips when the sample is not there.

## Sample files

- Never commit a sample. List it with its URL, licence and SHA-256. For a private file, list only a label, its size and its SHA-256.
- Photos carry serial numbers, names and places. Keep those out of the record, logs and test output.

## When a forbidden source was seen

1. Stop work on that part.
2. Log what was seen, where, and which facts it touches.
3. Tell Rihoj, who picks one: someone else works that part out again, we treat it as derived from that source under its licence with a `PROVENANCE.md` entry, or we drop it.

Do not carry on and mention it later.

## Before merging

- The record is complete, and each fact in the frozen file has a source.
- Somebody who did not write the decoder has checked the record against the code.
- `PROVENANCE.md`, "Formats worked out without a spec", has a row for the format.
