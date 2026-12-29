# ADR-001: One Repo per App; Shell and Services Stay in hadal

Status: Approved
Date: 2026-12-19
Owners: Rihoj
Approvers: Rihoj
Amended by: ADR-055 (new names: the app repos), ADR-062 (an app may ship an adapter it builds from hadal's source)

## Context

On 2026-12-18 the suite settled on one git repo at the root (`docs/decisions.md`). Planning now runs through an org-level GitHub Project under AbyssinianSystems, and each product needs its own issues, milestones and CI. One repo for 13 apps plus the shell mixes every app's work in one place.

## Decision

- Each of the 13 apps gets its own private repo under AbyssinianSystems: `cuttle`, `lantern`, `seal`, `ammonite`, `current`, `sonar`, `strata`, `reef`, `drift`, `medusa`, `octo`, `diatom`, `trench`.
- The shell, Tide (workflow engine) and Harbor (asset browser) stay in `AbyssinianSystems/hadal`.
- Engine adapters stay in hadal, even for apps in their own repos. Host and adapters keep building from one workspace, so the 0.1 wire format (Rust types, serde, compact codec, schema-hash preamble; `docs/design-engine-ports.md` 3.10) does not cross a repo line.
- Trigger: the first adapter built outside hadal moves that port's wire format into `AbyssinianSystems/Contracts` as a versioned contract and onto protobuf.
- Supersedes the "one git repo at the root" part of the 2026-12-18 decision in `docs/decisions.md`. The `abyss-hadal-` crate prefix from that decision still holds.

## Consequences

- Each app gets its own issues, CI and release cadence; the shell repo stays focused on shared pieces.
- App repos depend on crates in hadal across repo lines. How they pin them (git dependency by tag or commit, or a registry) is not decided here.
- Cross-repo changes (a shell API change plus the app change that needs it) take one PR per repo and need ordering.
- The shell-first rule is unchanged: no app work starts before the shell 0.1 gate passes, so the app repos stay empty until then.
- Until an adapter leaves hadal, no Contracts domain is needed for engine ports. When one does, the move to protobuf adds a codegen step and a second type system for that port (3.10 tradeoffs).
- Hard rules in `CLAUDE.md` (licence, REUSE, tokens, command registry, ports) apply to every app repo.

## Open Questions

- How app repos pin hadal crates (git tag or commit, or a registry).

## Related

- `docs/decisions.md` (2026-12-18 "one git repo" row, superseded in part)
- `docs/design-engine-ports.md` 3.10
- `AbyssinianSystems/Contracts` (`docs/governance/charter.md`)
- `docs/names.md`
