# Releasing

A release takes two runs of the `release` workflow, with a stop between them (ADR-060). The first builds and tests one commit. The second merges that commit, tags it and drafts the release with the files that were tested. Only Rihoj starts a run. Nobody edits versions or tags by hand.

## A release

1. Actions, **release**, Run workflow, on `main`. Mode `dry-run`, branch `release/X.Y`. Read the version and the notes in the run's summary.
2. Run it again with mode `release`. If the branch is behind `main`, the release app merges `main` into it first. The run ends with a draft pull request, `chore(release): X.Y.Z`.
3. Add a `Closes #N` line to that pull request for each issue in the release.
4. Run it with mode `publish` and the first run's ID, the number in its address. After its checks it waits: choose **Review deployments**, tick `release` and approve.
5. Check that the listed issues are closed. A merge by an app may not close them.
6. Check the files on each platform, then publish the draft release.
7. Cut the next `release/X.Y` from `main`. In a `hotfix/` pull request into `main`, point `.github/dependabot.yml` at it. Delete the old branch once nothing on it is missing from `main` or the next branch.

A patch uses the same `release/X.Y` name, cut again from `main`, and takes fixes only. The files of a first run are kept for 90 days.

`publish` also takes the ID of a dry run. It makes the checks, waits for the approval and stops there.

## When something fails

- **No runner, or a failed download:** re-run the failed jobs of the same run. The commit and the run ID stay the same.
- **The code is broken:** nothing was merged or tagged. Fix it on `release/X.Y` and start again. The new run replaces the old branch and its pull request.
- **The version does not belong to the branch**, such as 0.3.1 or 0.4.0 where the branch says otherwise: the run stops. Rihoj decides what to do.
- **`publish` failed after the merge:** re-run its failed jobs. Do not start a new release; it refuses while a merged version has no tag.

Never push to `release/vX.Y.Z` and never merge its pull request by hand: the second run stops if the commit is not the one that was tested.

## After a fix that went straight to `main`

Run the workflow with mode `merge-main` and the release branch. If `main` conflicts with it, nothing is pushed. Then:

1. Make a branch from the release branch, merge `main` into it and open a pull request into the release branch. Leave auto-merge off, and hold other merges into that branch.
2. When it is green, run `merge-main` again with its number in `pull_request`. The app pushes that commit as it is. A squash would leave the branch still behind.

The app cannot push if `main` and the release branch both changed the same workflow file. Use the same two steps then, and if GitHub still refuses, ask Rihoj.

## Setup

The approval, in Settings, Environments:

1. New environment `release`. Tick **Required reviewers** and add Rihoj. Leave **Prevent self-review** off, because the reviewer also starts the run.
2. Untick **Allow administrators to bypass configured protection rules**.
3. Under **Deployment branches and tags**, allow only the branch `main`.

`publish` refuses to run without the reviewer. It is a stop for this workflow only: whoever can change the workflow on `main`, or is signed in as the reviewer, can get past it.

The release app, in the organization's settings, Developer settings, GitHub Apps:

1. New app, only for this account, webhook off. Repository permissions: Contents and Pull requests, read and write. Nothing else.
2. Do not make a private key. Install it on `AbyssinianSystems/hadal` only.
3. Add a workload federation policy: repository `AbyssinianSystems/hadal`, workflow `.github/workflows/release.yml`, branch `main`, event `workflow_dispatch`.
4. Save its client ID as the repository variable `RELEASE_APP_CLIENT_ID`.
5. In the ruleset on `release/[0-9]*`, add the app to the bypass list with **Always allow**. "For pull requests only" is not enough, because the app pushes. Never add it to the ruleset on `main`.

## The parts

- `.github/workflows/release.yml`: the jobs, listed at its top. It calls `ci.yml` for the tests and builds.
- `scripts/release`: the checks, the version commit and the merge of `main`. Its self-test runs on every pull request. `JOBS` in it names every job a first run must have passed, so change it when a job is added or renamed.
- `scripts/package-release`: the release files (ADR-032).
- `tools/release`: pins semantic-release, which reads the version and notes from the commit titles.
- The first run posts the platform test results on the version commit as commit statuses, because `ci.yml` does not repeat them on the release pull request.
