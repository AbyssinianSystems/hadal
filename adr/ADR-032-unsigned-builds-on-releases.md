# ADR-032: Releases Carry the Unsigned CI Builds

Status: Approved (taking the builds from the CI run on `main` is superseded by ADR-060, the file names, `SHA256SUMS` and building in `ci.yml` by ADR-064)
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

ADR-026 made a release a tag and notes, because the hard rule in `CLAUDE.md` said nothing in 0.1 is packaged for the public. 0.1.0 went out that way on 2026-12-22, and Rihoj then chose to attach unsigned builds, to 0.1.0 as well. CI already builds Linux, Windows and macOS for every merge and stages them with their licence texts and third-party notices, but those artifacts expire after 14 days.

## Decision

- Every release carries `hadal-<version>-linux-x86_64.tar.gz`, `-windows-x86_64.zip`, `-macos-arm64.tar.gz` and `SHA256SUMS`. This supersedes the "attaches no binaries" clause of ADR-026.
- The archives hold the builds `ci.yml` made and tested for the released commit, not a rebuild. With no successful CI run on `main` for that commit, the release stops before tagging.
- The builds are unsigned and there are no installers. The README in each archive says pre-alpha, unsigned, and not for untrusted files.
- The workflow's `attach_to` input adds the builds to a release that lacks them, while their CI artifacts still exist. It is for 0.1.0 and for a release whose upload failed, and it never replaces a file.
- A dry run also fetches and packages the builds, so it shows packaging failures without releasing.

## Consequences and Tradeoffs

- The public can now run Hadal before any app is usable. Windows and macOS warn about unsigned builds.
- The Linux build needs a glibc at least as new as the CI runner's, which leaves out older distributions. The archive's README names the version.  ADR-041 pins the runner and sets the floor.
- There is no Intel macOS or Arm Linux or Windows build, because CI has none.
- Debug symbols are not attached. They expire with the CI artifacts, so a crash in an old release can only be resolved by rebuilding its commit.

## Open Questions

- Whether to build Linux on an older image, or ship an AppImage, before the public alpha (ADR-021).

## Related

- ADR-026 (releases), ADR-021 (macOS unsigned at the first public alpha)
- `.github/workflows/release.yml`, `scripts/package-release`
