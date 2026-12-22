# Contributing

Hadal does not accept outside contributions yet. Pull requests from outside the Abyssinian Systems organization will be closed without review until this file says otherwise. Issues with bug reports are welcome.

## When contributions open

- **Developer Certificate of Origin (DCO).** Every commit must carry a `Signed-off-by:` line certifying the [DCO 1.1](https://developercertificate.org/). Use `git commit -s`. There is no contributor licence agreement (CLA).
- **Licence.** Code you contribute is licensed GPL-3.0-or-later and docs CC-BY-SA-4.0, the same as the rest of the repository.
- **REUSE.** Every new file carries SPDX licence and copyright headers. Code copied from another project is logged in `PROVENANCE.md`. `reuse lint` must pass.
- **Commits.** [Conventional Commits](https://www.conventionalcommits.org/) (`feat(scope):`, `fix(scope):`, `docs(scope):`, `chore(scope):`), for every commit and for the pull request title. Pull requests are rebase merged, so every commit reaches `main` as written: fold fixups in first. Mark a breaking change with `!`.
- **Branches.** [Conventional Branch](https://conventionalbranch.org/) names: `feature/`, `bugfix/`, `hotfix/`, `release/` or `chore/` plus a lowercase, hyphenated description. CI checks both; `scripts/install-hooks` checks them locally.
- **Base branch.** Open pull requests against `release/next`, not `main` ([ADR-034](adr/ADR-034-release-branch-and-merge-queue.md)).
- **Scope.** Read [`docs/plan.md`](docs/plan.md) first: shell work comes before app work, every user action is a registered command, and engines sit behind ports.
