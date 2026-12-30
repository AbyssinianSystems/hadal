# Releasing

One run of the `release` workflow makes a release (ADR-061, ADR-064). It builds and tests one commit of a release branch, waits for Rihoj's approval, then tags that commit and publishes the files that were tested. Only Rihoj starts it and only Rihoj approves it. Nobody edits versions or tags by hand.

`main` is the next version and is never part of this. It can be ahead, conflicting or red while a release goes out.

## A release

1. **Cut the branch,** `release/X.Y` from `main`, when Rihoj says so. For a patch, see [Patches](#patches). Once Linux and Windows pass, the push also runs the tests on macOS, in the job `test (macos-latest)`. It does not turn the run red, so open the run and look.
2. **Finish the version there.** Fixes are pull requests into `release/X.Y`, squash merged. Each reaches `main` by itself (see [Merging up](#merging-up)).
3. **Release it.** Actions, **release**, Run workflow. Leave "Use workflow from" on `main`, put the release branch in *branch* and choose the mode `release`.
4. **When the run waits,** everything is built and tested. Its page shows the notes, the work that is not from Rihoj's pull requests and the changes to how releases are built. Download the `release-files-` artifacts and open Hadal's window from each: a runner only runs a command file.
5. **Approve it:** **Review deployments**, tick `release`, approve. It is tagged and published at once, and the user guides follow. Rejecting it ends the run with nothing changed. Another release waits as long as this one does, up to 30 days.
6. **Delete `release/X.Y`** once its tag is in `main` and no pull request targets it.

Two more modes change nothing that lasts:

- `dry-run`: the whole run, with the approval and the release app's sign-in, but it tags and publishes nothing.
- `version-only`: prints the next version and its notes, in one short job.

### Patches

Only the newest released version gets patches, and each patch gets its own branch. 0.3.1 comes from `release/0.3.1`, made **from the tag** `v0.3.0`, not from `main`:

```sh
git push origin 'v0.3.0^{commit}:refs/heads/release/0.3.1'
```

Or open the tag on GitHub, type `release/0.3.1` in the branch menu and create it there. Only Rihoj can, because of the lock on release branches. That branch makes 0.3.1 and nothing else. It takes fixes only: with a feature or a breaking change in it, the version no longer fits and the workflow refuses it. Delete it once `v0.3.1` is in `main`.

This works while `release/0.4` is open too. The patch then merges up into `release/0.4` first and from there into `main`, and 0.4 cannot be released before it has it.

## Merging up

`merge-up.yml` runs after CI on a release branch and after every release. If the branch or the last tag has something `main` lacks, it puts it on `merge-up/X.Y` (a patch branch too) and opens a pull request into `main` that merges itself, with a merge commit, when it is green. A release never waits for it. The next one does: a branch without the last tag is refused.

If the pull request conflicts, is red or cannot merge itself, an issue labeled `merge-up` says what is wrong. It closes when the merge is done. To fix it:

1. Check out `merge-up/X.Y` and merge its target (`main`, or the next release branch) into it.
2. Resolve, and push to `merge-up/X.Y`. Later fixes are added on top; the workflow never overwrites that branch.

Never squash or rebase this pull request, never cherry-pick a fix, and never merge `main` into a release branch.

## When something fails

- **No runner, or a failed download:** re-run the failed jobs of the same run, once the whole run has ended. The commit stays the same.
- **The code is broken:** nothing was tagged. Fix it on `release/X.Y` and start again.
- **`publish` failed:** re-run the failed jobs. Every step can run twice.
- **`guides` failed, or the site is old:** Actions, **docs site**, Run workflow on `main`. It publishes the guides of the latest release.
- **`release/0.4` comes out as 0.3.1:** nothing since 0.3.0 is a `feat` or a breaking change. Release it as a patch, or wait for a feature.
- **`release/0.3.1` comes out as 0.4.0:** a `feat` or a breaking change got into the patch branch. Reverting it does not lower the version. Delete the branch and make it again from the tag, with only the fixes.

## Setup

The approval, in Settings, Environments. A release refuses to start without the reviewer, because GitHub creates a missing environment without one.

1. New environment `release`. Tick **Required reviewers** and add Rihoj. Leave **Prevent self-review** off, because the reviewer also starts the run.
2. Untick **Allow administrators to bypass configured protection rules**.
3. Under **Deployment branches and tags**, allow only the branch `main`.

Whoever can change the workflow on `main`, or is signed in as the reviewer, can get past it.

The release app, in the organization's settings, Developer settings, GitHub Apps:

1. The app is private ("Only on this account"), with the webhook off. Repository permissions: Contents, Pull requests, Issues and Workflows, read and write. No private key.
2. Install it on `AbyssinianSystems/hadal`.
3. Add two workload federation policies, both for the repository `AbyssinianSystems/hadal` and the branch `main`:

   | Workflow | Event |
   | --- | --- |
   | `.github/workflows/release.yml` | `workflow_dispatch` |
   | `.github/workflows/merge-up.yml` | `workflow_run` |

   The policies name these files, not the shared ones they call.
4. Save its client ID as the variable `RELEASE_APP_CLIENT_ID`, of the organization or the repository.
5. Changing the app's permissions later: change them on the app, then accept them on the installation, and only then ask for them in a workflow. The app step fails while it asks for a permission the app does not have.

The label `merge-up` has to exist.

## The parts

The steps are in [release-workflows](https://github.com/AbyssinianSystems/release-workflows), shared with Kitban, RustyTavern and AbyssBathyal. Its README explains them. Here:

- `.github/workflows/release.yml`: the jobs, listed at its top. Besides the shared ones it runs `ci.yml` on the version commit, tries the archives on clean machines and publishes the guides. A job that must pass before the approval goes in the `needs` of `finish`.
- `.github/workflows/merge-up.yml`: merging up.
- `.github/release.json`: the checks a release branch must have passed, the files a release ships, and what to point out before the approval. A renamed CI job must change here too. Always read from `main`.
- `scripts/setup-build.sh`, `scripts/package.sh` and `scripts/check-archive.sh`: what the shared build installs, builds and packs, and how an archive is tried.
- `CHANGELOG.md`: the version commit adds the version's section. What is written under Unreleased goes at its top.

`release.yml`, `merge-up.yml` and `conventions.yml` name the same full commit of release-workflows. The `conventional commits and branch` check fails when they differ. Dependabot moves them together, and that pull request waits for Rihoj.
