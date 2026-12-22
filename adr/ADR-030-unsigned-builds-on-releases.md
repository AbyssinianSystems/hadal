# ADR-030: Releases Carry the Unsigned CI Builds

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

ADR-026 made a release a tag and notes, because the hard rule in `CLAUDE.md` said nothing in 0.1 is packaged for the public. 0.1.0 went out that way on 2026-12-22, and Rihoj noted that it had no compiled assets. CI already builds Linux, Windows and macOS for every merge and stages them with their licence texts and third-party notices, but those artifacts expire after 14 days.

## Decision

- Every release carries `hadal-<version>-linux-x86_64.tar.gz`, `-windows-x86_64.zip`, `-macos-arm64.tar.gz` and `SHA256SUMS`. This supersedes the "attaches no binaries" clause of ADR-026.
- The archives hold the builds `ci.yml` made and tested for the released commit, not a rebuild. With no successful CI run on `main` for that commit, the release stops before tagging.
- The builds are unsigned and there are no installers. The README in each archive says pre-alpha, unsigned, and not for untrusted files.
- A dry run also fetches and packages the builds, so it shows packaging failures without releasing.

## Consequences and Tradeoffs

- The public can now run Hadal before any app is usable. Windows and macOS warn about unsigned builds.
- The Linux build needs a glibc at least as new as the CI runner's, which leaves out older distributions. The archive's README names the version.
- There is no Intel macOS or Arm Linux or Windows build, because CI has none.
- Debug symbols are not attached. They expire with the CI artifacts, so a crash in an old release can only be resolved by rebuilding its commit.

## Open Questions

- Whether to build Linux on an older image, or ship an AppImage, before the public alpha (ADR-021).

## Related

- ADR-026 (releases), ADR-021 (macOS unsigned at the first public alpha)
- `.github/workflows/release.yml`, `scripts/package-release`
