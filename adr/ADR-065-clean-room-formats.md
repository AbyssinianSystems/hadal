# ADR-065: Formats Without a Public Spec Are Worked Out Clean-room, With a Record per Format

Status: Approved
Date: 2026-12-31
Owners: Rihoj
Approvers: Rihoj
Extends: ADR-047 (no code from the engines we replace)

## Context

Dragonfish will decode RAW files with rawler, fall back to LibRaw, and get decoders of our own later. Most camera RAW formats have no public spec, so the easy way to write a decoder is to read somebody else's.

ADR-047 forbids that for GEGL, babl and libmypaint. It does not cover file formats, and it does not say what to keep as evidence. Evidence cannot be made afterwards: a decoder written without a record stays unprovable.

rawler and LibRaw are LGPL-2.1, LibRaw with CDDL-1.0 as an alternative. Hadal is GPL-3.0-or-later, so we may use them. The question is whether whoever writes our own decoder may read them.

| Option | For | Against |
| --- | --- | --- |
| Never read their source | Our decoders are ours alone and can be relicensed; same rule as ADR-047 | Slower, and some formats may stay out of reach |
| Read it, and record that we did | Fastest | The decoder counts as based on theirs: it keeps their notices and terms, and we cannot relicense it alone |
| Decide per format | Flexible | Each exception has to be tracked, and threads will ask often |

## Decision

- A format, or part of one, without a published spec is worked out by the procedure in `docs/clean-room.md`: from documents, sample files, and the output of other decoders.
- Nobody writing such a decoder reads the source of another implementation, whatever its licence, GPL and LGPL included.
- Wrapping, shipping and running those decoders stays allowed. Whoever read their source for a format does not write our decoder for it.
- Each format has a record in the repo, next to its decoder: assumptions, plan, sources, findings, the frozen format and the check results. `PROVENANCE.md` lists them.
- Rihoj approves the plan for each format, and decides what happens when a forbidden source was seen.

## Consequences and Tradeoffs

- Our own decoders take longer. Users do not wait for them, because rawler and LibRaw open the files meanwhile.
- The wrapped decoders and our own need different threads.
- The record shows what we did. It cannot prove what a person or a model had seen before. The procedure therefore treats prior knowledge as an assumption that needs its own evidence.
- The rule rests on review. No CI check enforces it.
- No lawyer has reviewed the procedure.

## Open Questions

- None.

## Related

- ADR-042 (engine licences), ADR-047 (own raster engine), ADR-014 (adapter sandbox)
- `docs/clean-room.md`, `docs/clean-room-record.md`, `PROVENANCE.md`
- AbyssinianSystems/dragonfish#2 (RAW engine)
