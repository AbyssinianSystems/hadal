# ADR-033: An Export Reaches Its Path Only After Its Policies Pass

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

Phase 0c needs policy checks on export (`docs/plan.md`), and the plan lists a media policy engine as a reusable crate. Issues #17 and #26 had titles only. `docs/workflow-language.md` had an example of the syntax, and the design system has separate colours for soft and hard policy failures.

`file.export` writes only stub files (`.hstb`) so far. They have a size and no colour space, metadata or fonts.

Rihoj chose on 2026-12-22, from these options:

| Question | Chosen | Not chosen |
| --- | --- | --- |
| What to build now | The engine crate and its use in Tide, together | Checks inside Tide only, with the crate later. Waiting until images can be exported |
| What a broken rule does | Blocks the export; a rule can be marked as a warning | Always blocks |

## Decision

- `policy "NAME"` blocks hold `rule "NAME"` blocks: a `condition` over `output.*`, and optionally `level` (`"error"`, the default, or `"warn"`) and `message`. An `export` lists the policies it must meet: `policy = ["NAME"]`.
- Tide has the shell export to a temporary folder next to the target, reads the file, checks it, and renames it into place. If it breaks an `error` rule the file is dropped, whatever was at the target stays, and the build fails as for any failed export. Every broken rule is reported. A broken `warn` rule goes to the build's log and the file is kept.
- Facts are read from the finished file, not taken from the engine that wrote it. Known facts: `bytes`, `format`, `height`, `width`.
- Checks fail closed. A file Tide cannot read breaks the policy. A condition that cannot be evaluated counts as broken, at its rule's level. An unknown fact, an undeclared policy, an empty list and a policy without rules are errors before anything runs.
- An export's policies are part of the input's cache key, so changing one reruns the inputs it checks and asks for their approvals again (ADR-022). Exports without a policy keep their keys.
- `media-policy` is a standalone crate: the expression model and evaluator (moved from Tide, which uses them for the whole workflow), policies and the check. It reads no files; the caller supplies the facts.

## Consequences and Tradeoffs

- The rules people want most (sRGB, no GPS, embedded fonts, loudness) wait for exports that have such facts. Each new format needs a reader in Tide that reports them, and image files should go through the image codec port, not a second decoder.
- Policies cover a workflow's `export` post-processors. `file.export` from the GUI, a command file or a step's `command` block is not checked.
- A blocked file fails its build, so the inputs after it do not run, as with any failed export.
- A policy that passed is not checked again while its input is cached, so a warning shows once.
- Tide killed during a check leaves a `.tide-policy-*` folder in the export folder.
- Hadal 0.1.0 refuses a workflow with a `policy` block. Workflows without one are unchanged.

## Open Questions

- Conditions cannot use `var.*`, so a limit cannot come from `-var`.
- Whether the GUI's export should offer policies, and where they would be declared.
- Policies shared between workflow files.

## Related

- Issues #17, #26, #18 (0c gate). `docs/workflow-language.md`, "Policies".
- ADR-011 (crate naming), ADR-020 (export queue), ADR-022 (approvals), ADR-024 (font embedding data a later rule can use), ADR-027 (watch folders).
