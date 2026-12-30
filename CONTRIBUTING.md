# Contributing

Hadal does not accept outside contributions yet. Pull requests from outside the Abyssinian Systems organization will be closed without review until this file says otherwise. Issues with bug reports are welcome.

## When contributions open

- **Developer Certificate of Origin (DCO).** Every commit must carry a `Signed-off-by:` line certifying the [DCO 1.1](https://developercertificate.org/). Use `git commit -s`. There is no contributor licence agreement (CLA).
- **Licence.** Code you contribute is licensed GPL-3.0-or-later and docs CC-BY-SA-4.0, the same as the rest of the repository.
- **REUSE.** Every new file carries SPDX licence and copyright headers. Code copied from another project is logged in `PROVENANCE.md`. `reuse lint` must pass.
- **Commits.** [Conventional Commits](https://www.conventionalcommits.org/) (`feat(scope):`, `fix(scope):`, `docs(scope):`, `chore(scope):`) for the pull request title. Pull requests are squash merged, so the title becomes the commit and the release note. Mark a breaking change with `!`.
- **Branches.** [Conventional Branch](https://conventionalbranch.org/) names: `feature/`, `bugfix/`, `hotfix/` or `chore/` plus a lowercase, hyphenated description. CI checks both.
- **Base branch.** Open pull requests against `main`. Only a fix for a version that is being finished goes to its `release/X.Y` branch, or `release/X.Y.Z` for a patch ([docs/releasing.md](docs/releasing.md)).
- **Scope.** Read [`docs/plan.md`](docs/plan.md) first: shell work comes before app work, every user action is a registered command, and engines sit behind ports.
