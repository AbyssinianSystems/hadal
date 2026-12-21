# ADR-022: A Pause Approval Covers the Content It Was Given For

Status: Approved
Date: 2026-12-21
Owners: Rihoj
Approvers: Rihoj

## Context

Tide remembered an approval by pause name, or by pause name and input path. It never lapsed: a file added or changed later passed the pause unreviewed (issue #48, security review finding 8). The export queue made it worse by passing every approval an entry had ever been given to each of its runs.

The plan already gives each input a key: the SHA-256 of its bytes, its steps, its recipes' contents and its post-processors.

| Option | For | Against |
| --- | --- | --- |
| Approval per input path and key | Reuses the plan's key; also lapses when the work changes; readable in the state file | One line per input per pause |
| One key per pause, hashed over all inputs | Small | One changed file lapses a per-file pause for every file; cannot say which file changed |
| Input bytes only, not the work | Fewer repeat approvals | An edited recipe or export path passes a review of something else |

## Decision

- An approval is stored per pause, per input path, with the input's key: `[builds.B.approvals.PAUSE]`, `"in/a.hstb" = "<key>"`. It holds only while the plan gives that path that key.
- `-approve NAME` approves every input the plan lists at that moment. A shared pause continues when every input that has to run is approved; if only some are, it names the others and waits. Cached inputs do not run, so they need no approval.
- Each `tide build` drops the approvals that no longer match its plan. Changing a file back does not bring its approval back.
- `tide build` records approvals for every build in the workflow before the first one runs.
- The queue hands an approval to one run, then clears it from the entry.
- State format 3. Formats 1 and 2 still load and keep their finished inputs; their approvals are dropped with a warning, because they do not say what was approved.
- The state file is trusted. Anyone who can write it can approve a pause, or mark work as done.

## Consequences and Tradeoffs

- Any change to the workflow that reaches the key asks for approval again, including changes to steps after the pause and to the export path.
- Builds that share a state file but plan different work (other `-var` values) drop each other's approvals, as they already replace each other's finished inputs.
- A queue runner killed before its build saves the approvals loses them, and the pause asks again.

## Open Questions

- An approval binds to the content at the moment `-approve` is processed, not at the moment the build stopped to wait. A file swapped between the two is approved as swapped; through the queue that gap lasts until the next run. Closing it means recording what was waiting and refusing to approve anything else.
- The key is computed when the plan is made and the shell opens the file later, so a swap during a build is not noticed. The cache has the same gap.

## Related

- Issue #48. `docs/workflow-language.md` ("Pause approvals"), `docs/phase-0b-notes.md` ("Workflow orchestrator v0").
- ADR-008 (relative paths, used by the state file), ADR-020 (export queue).
- `docs/decisions.md`, 2026-12-18: shared and per-file pauses (unchanged).
