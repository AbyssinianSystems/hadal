# ADR-041: Linux Binaries Are Built on ubuntu-24.04, With glibc 2.39 as the Floor

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

ADR-032 accepted that the Linux build needs a glibc at least as new as the CI runner's. The build ran on `ubuntu-latest`, which moved to an image with glibc 2.43. v0.1.0 and v0.2.0 `hadal` then failed on Ubuntu 24.04 (glibc 2.39) with `GLIBC_2.43 not found`, for six libm functions. Issue #165.

## Decision

- The Linux `build` job runs on `ubuntu-24.04`, not `ubuntu-latest`. The minimum glibc is 2.39, the version of Ubuntu 24.04.
- The job fails if any shipped Linux binary needs a newer glibc symbol version than `GLIBC_FLOOR` (2.39 in `ci.yml`), so a runner or toolchain change cannot raise it unnoticed.
- The job already runs each binary's `--version` on the build image, which is the oldest supported one.
- Raising the floor needs a new ADR that supersedes this one.

## Consequences and Tradeoffs

- Ubuntu 24.04, Debian 13, Fedora 40 and newer run the binaries. Ubuntu 22.04 and Debian 12 do not. A lower floor needs an older runner image (`ubuntu-22.04`, glibc 2.35), picked when someone asks for it.
- The artifact name `hadal-0.1-Linux-<commit>` is unchanged, so `scripts/package-release` and `release.yml` need no change. The README line it writes ("needs glibc N or newer") now reads 2.39 or lower.
- GitHub retires old runner images. When `ubuntu-24.04` goes, the floor rises by this ADR's rule.
- Linux tests still run on `ubuntu-latest`. They test behaviour, not the floor, and renaming that job needs a ruleset update.
- Supersedes the glibc clause of ADR-032.

## Open Questions

- None.

## Related

- ADR-032, issue #165.
