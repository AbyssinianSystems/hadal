# Releasing

One run of the `release` workflow makes a release (ADR-061). It builds and tests one commit of a release branch, waits for Rihoj's approval, then tags that commit and publishes the files that were tested. Only Rihoj starts it and only Rihoj approves it. Nobody edits versions or tags by hand.

`main` is the next version and is never part of this. It can be ahead, conflicting or red while a release goes out.

## A release

1. **Cut the branch,** `release/X.Y` from `main`, when Rihoj says so. For a patch, see [Patches](#patches). The push runs the tests once on macOS, in the job `early macOS tests (warning only)`. It does not turn the run red, so open the run and look.
2. **Finish the version there.** Fixes are pull requests into `release/X.Y`, squash merged. Each reaches `main` by itself (see [Merging up](#merging-up)).
3. **Release it.** Actions, **release**, Run workflow. Leave "Use workflow from" on `main`, put `release/X.Y` in *branch* and choose the mode `release`.
4. **When the run waits,** everything is built and tested. Its page shows the notes, the work that is not from Rihoj's pull requests and the changes to how releases are built. Download the `release` artifact and try the files on each platform.
5. **Approve it:** **Review deployments**, tick `release`, approve. It is tagged and published at once, and the user guides follow. Rejecting it ends the run with nothing changed. Another release waits as long as this one does, up to 30 days.
6. **Delete `release/X.Y`** once its tag is in `main` and no pull request targets it.

Two more modes change nothing that lasts:

- `dry-run`: the whole run, with the approval and the release app's sign-in, but it tags and publishes nothing.
- `version-only`: prints the next version and its notes, in one short job.

### Patches

Only the newest released version gets patches. 0.3.1 comes from `release/0.3`, created again **from the tag** `v0.3.0`, not from `main`. Delete the old branch first: the version commit is only on the tag, so the workflow refuses the old branch. A patch takes fixes only, because a feature would raise the minor version.

This works while `release/0.4` is open too. The patch then merges up into `release/0.4` first and from there into `main`, and 0.4 cannot be released before it has it.

## Merging up

`merge-up.yml` runs after CI on a release branch and after every release. If the branch or the last tag has something `main` lacks, it puts it on `merge-up/X.Y` and opens a pull request into `main` that merges itself, with a merge commit, when it is green. A release never waits for it. The next one does: a branch without the last tag is refused.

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
- **`release/0.3` comes out as 0.4.0 after 0.3.0:** a `feat` or a breaking change got into a patch branch. Reverting it does not lower the version. Create the branch again from the tag, with only the fixes.

## Testing the Linux archive on a clean computer

CI's runners have the graphics and keyboard libraries Hadal needs, because CI installs them. `scripts/vm-test` finds what they hide. It unpacks a Linux archive in clean virtual machines (Ubuntu 24.04, Debian 13 and Fedora 45) and starts it. Run it by hand on a Linux computer with KVM. It needs QEMU, `ssh` and `genisoimage`, and no root.

```
gh release download v0.2.0 -p '*linux-x86_64.tar.gz'
scripts/vm-test hadal-0.2.0-linux-x86_64.tar.gz              # every machine
scripts/vm-test hadal-0.2.0-linux-x86_64.tar.gz debian-13    # one of them
scripts/vm-test --list                                       # the machines, stages and checks
```

For a release that waits for approval, use the Linux archive in the run's `release` artifact.

Every stage starts from a clean copy: `bare` (as installed: the programs, the example command file and workflow, an image), `x11` (the window on a small desktop), `x11-libs` (the same with the libraries Hadal needs that not every desktop has, such as `libxkbcommon-x11`) and `wayland` (the window under a compositor without a screen). The graphics are Mesa's software driver. The result is a table, and the exit code is 1 when a check failed. Look at the screenshots too, because a check only sees that something was drawn.

Everything is in `~/hadal-vms` (`--dir` or `HADAL_VM_DIR` changes it): logs and screenshots in `results/`, images in `images/` and `prepared/`. The first run downloads and prepares the machines. Delete `prepared/` for newer packages, or the whole folder to start over. To add a distribution with a cloud-init image, add an entry to `MACHINES` in the script.

It does not test an upgrade from the previous version, real graphics hardware, Windows or macOS.

## Setup

The approval, in Settings, Environments. The workflow refuses to run without the reviewer, because GitHub creates a missing environment without one.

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

4. Save its client ID as the repository variable `RELEASE_APP_CLIENT_ID`.
5. Changing the app's permissions later: change them on the app, then accept them on the installation, and only then ask for them in a workflow. The app step fails while it asks for a permission the app does not have.

The label `merge-up` has to exist.

## The parts

- `.github/workflows/release.yml`: the jobs, listed at its top. It calls `ci.yml` for the tests and builds.
- `.github/workflows/merge-up.yml` and `tools/release/merge-up.mjs`: merging up.
- `scripts/release`: the checks and the version commit. `JOBS` in it names every job that must pass before the approval, so change it when a job is added or renamed.
- `scripts/package-release`: the release files (ADR-032).
- `scripts/vm-test`: tests a Linux archive in clean virtual machines, by hand.
- `tools/release`: pins semantic-release, which reads the version and notes from the commit titles. `review.mjs` lists what to look at before approving. `workflows.test.mjs` checks what the workflows must keep doing.

The scripts' tests run on every pull request, in the `conventional commits and branch` check.
