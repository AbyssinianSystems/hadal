# ADR-046: A Workflow Adds New Issues to the Roadmap Board

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

The "Hadal roadmap" board (organization project `AbyssinianSystems` number 2) only helps if every issue is on it. Rihoj's standing rule is to add missing issues, and so far a session did it by hand with `gh` on Rihoj's own machine. The default `GITHUB_TOKEN` cannot write to an organization project, and a stored personal token would be a long-lived credential. ADR-040 already shows how to avoid one.

## Decision

- `.github/workflows/board-intake.yml` runs on `issues` opened or transferred, and on `workflow_dispatch`. A new issue is added to the board. A manual run adds every open issue that is missing (adding an item twice returns the existing one).
- This amends ADR-040, which kept the App to contents write on `hadal-docs`. The docs App gets a second workload federation policy and one more permission, organization Projects (read and write). Nothing else: the sweep lists issues with the workflow's own `GITHUB_TOKEN`. It signs in as before: repository `AbyssinianSystems/hadal`, workflow file `.github/workflows/board-intake.yml`, branch `main`, events `issues` and `workflow_dispatch`.
- The App's client id is the existing repository variable `DOCS_APP_CLIENT_ID`. There is no secret, and no second App.
- The workflow checks out nothing and runs no project code. The only value taken from the issue is its node id, passed through the environment.
- Phase, Kind and Product stay unset on arrival. The board's own Status default applies. Filling the rest stays a human or session decision.

## Consequences and Tradeoffs

- No long-lived credential, and one App to look after. A policy cannot limit permissions, so a run trusted by either policy could ask for any of the App's permissions: contents write on `hadal-docs`, and now org Projects write. The docs build job still has no `id-token`, so only the two named workflow files can sign in.
- `issues` events run the file as it is on the default branch, so intake starts only once this file reaches `main` at a promotion (ADR-034). The policy therefore names `main`.
- The App must belong to the organization and stay private while it has policies. Workload federation is a preview and can change. The fallback is a fine-grained token stored as a secret.
- Pull requests are not added. They are not on the board today.
- One-off setup (Rihoj, owner of the organization): on the docs App, add the Projects permission (the org owner approves the change), add the second policy, then run the `board intake` workflow once by hand to catch up. No new variable.

## Open Questions

- None.

## Related

- ADR-040 (docs App and workload federation), ADR-034 (release branch).
