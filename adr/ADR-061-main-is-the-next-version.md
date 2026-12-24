# ADR-061: Main Is the Next Version, and a Release Is Finished on a Short-Lived Branch

Status: Draft
Date: 2026-12-24
Owners: Rihoj
Approvers: Rihoj (pending)

## Context

ADR-060 gave each version one branch that takes all the work, and moved `main` only at a release. In the four projects that share these rules (Hadal, Kitban, RustyTavern and AbyssBathyal), one version could hold up the next, `main` and the release branch had to be kept in step by hand, and a release took two runs with a pull request between them. On 2026-12-24 Rihoj approved a simpler flow for all four, starting with RustyTavern.

Constraints that still hold from ADR-060:
- GitHub reads `dependabot.yml`, and workflows started by hand, by issues or by another workflow, from `main` only.
- GitHub sometimes has no free macOS runner and cancels the job after 15 minutes.
- Threads work through Rihoj's GitHub account, so GitHub cannot tell them from Rihoj.

## Decision

Branches:
- `main` is the next version. Work pull requests go into it and are squash merged.
- `release/X.Y` is cut from `main` when Rihoj says so, only to finish that version. What lands in `main` after that ships in the version after. One release branch is out at a time, except that a patch may bring the last one back.
- A fix for the version being finished is a pull request into `release/X.Y`. The release app then opens a pull request that merges the branch up into `main`, with a merge commit. Nothing is cherry-picked, `main` is never merged into a release branch, and neither is rebased.
- Neither version waits for the other. A merge up that conflicts or is red opens an issue labeled `merge-up` and is fixed on its own branch, `merge-up/X.Y`.
- New features may enter a release branch until its final build starts. After that, only blockers.
- Only the newest release gets patches. A patch branch is made again from the last tag, because only the tag holds the version commit.

Checks:
- Linux and Windows run on every pull request and every push to `main` and `release/X.Y`.
- macOS does not run on pull requests. It runs its tests once when a release branch is cut, as a warning, and in the release run, where it is required and starts only after Linux and Windows pass.
- The rule that only `hotfix/` and `release/vX.Y.Z` may enter `main` goes away.

Releases:
- One run makes a release. It puts the version commit on `refs/cut/<run id>`, which is not a branch, builds and tests that commit on every platform, smoke tests the release files and waits. When Rihoj approves, the release app tags that commit and publishes those files. Nothing is rebuilt.
- Only Rihoj starts and approves a release. Only the release app creates `v*` tags.
- The tag is merged up into `main`, which is how `main` gets the version commit. No release branch can be released while it lacks the last tag. `release/X.Y` is deleted once its tag is in `main`.
- The user guides are published from the latest release, not from `main`.

Safety:
- Only Rihoj and the release app may change `main` and `release/X.Y`. Neither skips the required checks.
- `pull_request_target` is banned.

This supersedes ADR-060, and in ADR-039 the clause that publishes the site on each push to `main`. What ADR-060 superseded stays superseded: ADR-034, the per-commit check, manual version bump and "a release adds no commit to `main`" in ADR-026, and the source of the builds in ADR-032. ADR-060's rule on decision records stays: write one only when undoing the decision would be expensive, and wait for Rihoj, unless Rihoj already made that choice in chat or on a card.

## Consequences and Tradeoffs

- Everything on `main` at the cut ships. Unfinished work must be complete or switched off before it merges.
- `main` is not the released code. Visitors see unreleased work; the tag is what shipped.
- A merge up that is left alone gets harder, and blocks the next release.
- With no queue, two pull requests can each pass and still break `main` together. The run after each merge is the only check on the combination.
- A macOS break is found at the cut or in the release run, not in the pull request that caused it.
- Published releases are immutable once that setting is on, so there is no draft to look at after the approval. Files a runner cannot open are tried by hand before it.
- Someone who can change the workflows on `main`, or is signed in as Rihoj, can get past the approval. Rihoj accepted that risk for threads on their own computer.
- `dependabot.yml` no longer names a branch, and board intake (ADR-046) and the workflows on `main` take effect as soon as they merge.
- Keyless sign-in for GitHub Apps is a preview and could change (ADR-040).

## Open Questions

- Whether AbyssinianSystems gets its release app by extending Kitban's or as a new one.
- Moving the release workflows to one repo that all four projects share. Decided in principle; the repo does not exist yet.

## Related

- ADR-060 (superseded), ADR-034, ADR-026, ADR-032, ADR-039 (superseded in part), ADR-040, ADR-046
