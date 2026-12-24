# ADR-060: Each Release Has One Branch, Work Is Squashed Into It, and a Release Waits for Approval

Status: Superseded by ADR-061
Date: 2026-12-23
Owners: Rihoj
Approvers: Rihoj

## Context

Hadal, Kitban, RustyTavern and AbyssBathyal each had their own branch and release rules. On 2026-12-23 Rihoj approved one playbook for all four. It conflicts with ADR-034 and with parts of ADR-026 and ADR-032. Constraints:

- GitHub does not support a merge queue on a wildcard branch name, so a branch per version cannot have one.
- GitHub reads `dependabot.yml`, and workflows started by hand, by issues or on a schedule, from `main` only.
- GitHub sometimes has no free macOS runner and cancels the job after 15 minutes (ADR-034).
- A release is built from `main` after the promotion today, so a build that fails is found when `main` has already moved.

## Decision

Branches:
- Each version has one branch, `release/X.Y`, cut from `main`. Every work pull request targets it. `release/next` and its merge queue go away.
- Work pull requests are squash merged. The title becomes the commit, sets the next version and is the release note. CI checks the title and the branch name, not each commit message.
- A pull request does not have to be up to date, and pull requests are not stacked. Every pull request gets a new branch.
- `main` takes merge commits only, from two sources: the release workflow's `release/vX.Y.Z` branch, and a direct fix: a new or changed file that only takes effect from `main`. Both wait for Rihoj. The release app then merges `main` into the open release branch.
- Direct fixes use a `hotfix/` branch. A required check refuses a pull request into `main` from any other branch, except the release workflow's `release/vX.Y.Z`, and `release/next` until its last promotion. There are no direct fixes until Hadal has the release app, because the release workflow refuses a branch that lacks commits from `main`. An urgent one needs Rihoj to also allow a one-time merge of `main` into the release branch.
- A patch reuses the `release/X.Y` name, cut again from `main`. Only the newest released version gets patches.

Checks:
- Linux and Windows run on every work pull request and on every push to the release branch, and both are required. Whoever turns the release branch red fixes or reverts it.
- macOS runs on the release commit and on fixes that go straight to `main`, and is required on `main`. It does not run on work pull requests or on pushes to a release branch.

Releases:
- Only Rihoj starts the release workflow. It makes the version commit on `release/vX.Y.Z`, builds and tests that commit on every platform, opens a draft pull request into `main`, and stops.
- On Rihoj's word a second step checks that every job of the first run passed, merges, tags the tested commit and publishes the files the first run built. Nothing is rebuilt.
- One release app may bypass the rules on `release/X.Y`, only to merge `main` in. Nothing may bypass the rules on `main`.

Decision records:
- A new record is needed only when undoing the decision would be expensive. A pull request that adds or supersedes one waits for Rihoj, unless Rihoj already made that choice in chat or on a card.

This supersedes ADR-034. It also supersedes these parts of ADR-026: the check on each commit, the version bump pull request made by hand, and the rule that a release adds no commit to `main`. In ADR-032 it supersedes taking the builds from the `ci.yml` run on `main`. The rest of both records stands, including unsigned builds, 0.x versions and releases started by hand only.

## Consequences and Tradeoffs

- With no queue, two pull requests can each pass and still break the branch together. The run after each merge is the only check on the combination.
- One pull request is one line in the release notes. Its separate commits are lost, so unrelated changes need separate pull requests.
- A macOS break is found only at the release, or by a run started by hand. ADR-034's early warning on each push is gone. Of the last 30 of those runs, 14 never got a runner (reported in the playbook).
- `main` moves only at a release or a direct fix, so the published guides (ADR-039) and board intake (ADR-046) change only then.
- A new release branch needs a small pull request to `main` that points Dependabot at it.
- The check on pull requests into `main` catches mistakes, not intent: any thread can name a branch `hotfix/`. Dependabot security updates open against `main` and fail it, so they are redone on the release branch.
- The approval stop is a rule and a workflow step. Someone who can change the workflow on `main` can remove it.
- The branches change before the release workflow does. Until the release app and the new workflow are in place and a full dry run has passed, Hadal cannot release, so the published guides and board intake on `main` stay as the last promotion left them.

## Open Questions

- Whether GitHub accepts results the release workflow posts for its own commit as the required checks on `main`. The first dry run has to show it.

## Related

- ADR-034 (superseded), ADR-026 and ADR-032 (superseded in part), ADR-021 (macOS unsigned), ADR-039 (docs site), ADR-046 (board intake)
- `.github/workflows/ci.yml`, `.github/workflows/conventions.yml`, `scripts/check-conventions`
