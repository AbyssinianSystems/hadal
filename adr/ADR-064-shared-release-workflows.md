# ADR-064: Releases Run on the Workflows Shared by the Four Projects

Status: Draft
Date: 2026-12-30
Owners: Rihoj
Approvers: Rihoj
Amends: ADR-061 (where the release steps live, patch branches), ADR-032 (file names, checksums, which job builds), ADR-026 (the changelog)

## Context

ADR-061 left open moving the release workflows to one repo for Hadal, Kitban, RustyTavern and AbyssBathyal. That repo now exists, [release-workflows](https://github.com/AbyssinianSystems/release-workflows), and the other three use it. Hadal still had its own copy of the same steps, so each fix had to be made twice. On 2026-12-30 Rihoj approved a new branch for each patch in all four projects, and moving Hadal over.

## Decision

- `release.yml` and `merge-up.yml` call release-workflows at one full commit. `scripts/release` and `tools/release` go away. The `conventional commits and branch` check fails when two lines name different commits.
- Hadal keeps what only it needs: the full `ci.yml` on the version commit, on all three platforms; the smoke run of each archive on a machine that built nothing; the glibc floor (ADR-041); and publishing the guides (ADR-039).
- The shared build runs `scripts/package.sh` on each platform. That builds and packs the files, so `ci.yml` no longer builds any.
- Files are named `hadal-v<version>-<platform>`, with a `.sha256` file each instead of one `SHA256SUMS`. The release is titled `Hadal v<version>`.
- The version commit also writes the version's section in `CHANGELOG.md`.
- A patch gets its own branch, `release/X.Y.Z`, made from the last tag. No branch is deleted or made again for it.

## Consequences and Tradeoffs

- A fix to the release steps reaches Hadal as a new pinned commit, in a pull request Rihoj merges.
- Hadal's releases depend on a second repo. Whoever can change it cannot change a Hadal release without that pull request.
- No debug symbols are kept. They were CI artifacts for 14 days. The shared build uploads only the archive, so any crash in a release now needs a rebuild of its commit to get file and line.
- A run of `ci.yml` by hand gives no builds. A dry run does, and only Rihoj starts one.
- Links and scripts that expect the old file names or `SHA256SUMS` have to change. Nothing in this repo did.
- A release run takes longer: each build runs `cargo test` as well, on top of `ci.yml`.
- A dry run saves a build cache for each platform, which counts towards the repo's 10 GB.

## Open Questions

- Whether release-workflows should also upload debug symbols.

## Related

- ADR-061, ADR-032, ADR-026, ADR-039, ADR-041
