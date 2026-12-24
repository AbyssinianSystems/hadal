# ADR-034: Work Merges Through a Queue Into release/next; macOS Gates Only main

Status: Superseded by ADR-060
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

GitHub sometimes has no free macOS runner and cancels the job after 15 minutes (runs 50949089508 and 50949496975 on 2026-12-22). macOS was a required check on every pull request, so each cancellation stopped a finished change. On 2026-12-22 Rihoj asked for a release branch that macOS does not gate, a merge queue into it, no squashing, and stacked pull requests. Constraints:

- semantic-release reads the commits on `main` (ADR-026), so they must arrive there one by one.
- A merge queue cannot target a branch name pattern, so the branch needs a fixed name.
- If `main` received rewritten copies of the branch's commits, by squash or rebase, the two would diverge at every release.

## Decision

- `release/next` is permanent. Every pull request targets it, or the branch below in a stack. Dependabot targets it too.
- A merge queue rebase merges into it. Required checks: REUSE, cargo-deny, fmt and clippy, tests on Linux and Windows, and the conventions check.
- Each push to `release/next` runs the macOS tests. They block nothing. A run in progress is left to finish, and only the newest waiting push runs after it.
- `release/next` reaches `main` through one pull request, merged with a merge commit. It requires the checks above plus macOS. The unsigned builds run on `main` only.
- Nothing else merges into `main`, hotfixes included. `scripts/check-conventions --base` enforces it. This keeps `main` free of changes that `release/next` lacks, so nothing has to be merged back.
- Dependent work uses GitHub stacked pull requests, which the queue takes as a group.

This supersedes the squash merging that ADR-026 describes. The rest of ADR-026 stands.

## Consequences and Tradeoffs

- Every commit in a pull request reaches `main` and the release notes, not one per pull request. A leftover "fix review comments" commit becomes a patch note, so authors fold fixups in first. The check can see a commit's format, not whether it is worth keeping.
- A pull request's title no longer sets the version. Its commits do.
- Checks run twice for each change, on the pull request and in the queue. The queue run tests the combination that lands.
- A macOS break can sit on `release/next` behind later work, and is then harder to trace. The push run is the only early warning, and someone has to look at it.
- A missing macOS runner can still delay a release. Re-run the failed job on the release pull request.
- Issues close when the commit that says `Closes #N` reaches `main`, not when the pull request merges. GitHub ignores closing words in a pull request whose base is not the default branch.
- A version bump (`chore(release):`, ADR-026) goes through `release/next` as well.
- `main` lags the work. Anyone reading the repository's front page sees the last promoted state.

## Open Questions

- None.

## Related

- ADR-026 (releases and conventions), ADR-032 (builds on releases)
- `.github/workflows/ci.yml`, `.github/workflows/conventions.yml`, `scripts/check-conventions`
