# ADR-040: The Docs App Trusts the Workflow's Identity, Not a Stored Key

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

ADR-039 publishes the guides to `hadal-docs` with a GitHub App whose private key is stored as a secret. Rihoj asked for GitHub workload identity instead. Since 2026-12-18 a GitHub App can have a workload federation policy, in public preview: a workflow signs in with its OpenID Connect (OIDC) token, and no key is stored.

## Decision

- The App has one workload federation policy: repository `AbyssinianSystems/hadal`, workflow file `.github/workflows/docs-site.yml`, branch `main`, events `push` and `workflow_dispatch`.
- Only the publish job has `id-token: write`. The build job, which runs code from this repo, cannot sign in as the App.
- The App's client id is the repository variable `DOCS_APP_CLIENT_ID`. There is no secret, and no `docs-site` environment: the policy already limits the branch.
- This supersedes the private key and the environment in ADR-039. The rest of ADR-039 stands.

## Consequences and Tradeoffs

- No long-lived credential to leak or rotate.
- `git push` still needs a token. GitHub exchanges the workflow's identity for an installation token limited to `hadal-docs`, and the job revokes it when it ends.
- The App must belong to the organization and stay private. It cannot be made public or transferred while it has a policy.
- A policy cannot limit permissions: a trusted run can ask for anything the App has. The App therefore has only `contents: write`, on `hadal-docs` only.
- Renaming the workflow file, or publishing from another branch or event, needs a policy change first.
- The feature is a preview and can change. The fallback is ADR-039's private key.

## Open Questions

- None.

## Related

- ADR-039 (docs site repo), issue #163.
- GitHub Docs: [creating a workload federation policy](https://docs.github.com/en/apps/creating-github-apps/registering-a-github-app/creating-a-workload-federation-policy-for-a-github-app).
