# ADR-026: Releases Run semantic-release by Hand; Commits and Branches Follow the Conventions

Status: Approved (the "attaches no binaries" clause is superseded by ADR-032, squash merging by ADR-034 and again by ADR-060, which also supersedes the check on each commit, the manual version bump and "commits nothing to `main`")
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

On 2026-12-22 Rihoj asked for releases through semantic-release, started by a workflow dispatch, and for every commit and branch in this repo to follow the conventional formats. Constraints:

- Pull requests are squash merged, and the PR title becomes the commit on `main`. semantic-release reads only those commits.
- `main` accepts changes only through pull requests, so a release job cannot push a commit to it.
- 0.1 is internal feasibility testing: nothing is signed or packaged for the public (`CLAUDE.md`, "Hard rules").
- Without an earlier tag semantic-release calls the first release 1.0.0.
- Issue and PR numbers in commits before the repo went public mean the private archive.

## Decision

Releases:
- `.github/workflows/release.yml` runs on `workflow_dispatch` only, on `main` only. The `dry_run` input shows the next version and notes and releases nothing.
- A release is a `vX.Y.Z` tag and a GitHub release with generated notes. It attaches no binaries, publishes to no registry, commits nothing to `main`, and does not comment on or label issues.
- The first run tags a baseline `v0.0.0` on `a413869`, the last commit that uses archive numbers. The first release is therefore 0.1.0, the version `Cargo.toml` already has.
- Hadal stays on 0.x: a breaking change raises the minor version. Going to 1.0.0 means removing that rule in `release.config.mjs`.
- `Cargo.toml` must already hold the version being released, because `--version` and crash reports come from it. If it does not, the release stops before tagging and names the version to set in a `chore(release):` PR.

Conventions:
- Commits follow Conventional Commits. The types are `feat`, `fix`, `docs`, `style`, `refactor`, `perf`, `test`, `build`, `ci`, `chore` and `revert`.
- Branches follow Conventional Branch 1.1.0. That version allows agent prefixes such as `claude/`, so cloud threads keep their branch names. `dependabot/` is the one addition.
- `.github/workflows/conventions.yml` checks the PR title, the branch name and each non-merge commit in the PR. `scripts/check-conventions` holds the rules, and the `commit-msg` hook and `scripts/preflight` use the same script.

## Consequences and Tradeoffs

- A mistyped PR title gives a wrong version or a missing note, and `main` cannot be rewritten to fix it.
- Every release after 0.1.0 needs a small version PR first. The alternative, a tag whose code reports the previous version, cannot be repaired once published.
- Commits from before this record are not checked. Some of the oldest do not conform.
- The release job needs Node and npm packages in a Rust repo. They are pinned by a lockfile in `tools/release`, install scripts are off, and only that job uses them. The npm plugin semantic-release installs by default is overridden away in `package.json`: this setup never loads it, and it bundles an npm CLI with its own advisories.
- The check blocks merges only once `conventional commits and branch` is a required check in the `main` ruleset.

## Open Questions

- Whether release builds should attach binaries once public packaging starts (ADR-021).

## Related

- ADR-021 (macOS unsigned at the first public alpha)
- `CONTRIBUTING.md`, `release.config.mjs`, `tools/release/`
