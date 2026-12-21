# ADR-021: macOS Ships Unsigned at the First Public Alpha

Status: Approved
Date: 2026-12-21
Owners: Rihoj
Approvers: Rihoj

## Context

Phase 1 is the first time the public installs Hadal. The project has no income and takes no donations, so nothing can be paid for. Signing differs by platform:

| Platform | Free route | Paid route |
| --- | --- | --- |
| Windows | SignPath Foundation free code signing: needs an OSI licence with no commercial dual licence, a fully automated build and an existing release | Own certificate |
| Linux | Flathub and AppImage from CI; no signing needed | None |
| macOS | Unsigned download with instructions to open it, or build from source | Apple Developer Program, about USD 99 a year, covers signing and notarisation. Fee waivers cover nonprofits and schools, not individuals |

Homebrew announced in 5.0 that casks failing Gatekeeper are disabled from 2026-09-01. Whether it enforced that was not confirmed on 2026-12-21, so a Homebrew cask is treated as needing the paid route. The facts come from the launch plan, which cites them.

## Decision

- At the first public alpha (Phase 1 gate), Linux and Windows are the first-class install targets: Flathub, an AppImage, and a Windows build signed through SignPath Foundation once the first CI release exists.
- macOS ships unsigned, or as build from source, with a plain page on how to open an unsigned build and a pre-alpha label. No Homebrew cask.
- This revisits if funds are ever allowed (`docs/plan.md`, "Name, ownership and business"). Signing macOS then needs one ADR superseding this one.
- CI keeps building all three OSes on every merge (CLAUDE.md, "Targets"). Only the public install path changes, not the support target.

## Consequences and Tradeoffs

- macOS users hit Gatekeeper warnings and some will not get past them. That costs reach with Adobe-leaving creatives, many of whom use Macs.
- No recurring cost and no account tied to Rihoj personally.
- Windows signing depends on SignPath's conditions (including the Foundation being the legal publisher) staying as they are.

## Open Questions

- Whether Homebrew enforced the Gatekeeper rule after 2026-09-01.
- Whether a third-party tap is worth running for unsigned macOS builds.

## Related

- `docs/plan.md`, "Phases" (Phase 1 gate)
- `CLAUDE.md`, "Hard rules": 0.1 releases and signing
