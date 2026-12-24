# ADR-039: The Docs Site Is Published From Its Own Repo, hadal-docs

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj
Partly superseded by: ADR-040 (the private key and the `docs-site` environment) and ADR-061 (publishing on each push to `main`); the rest stands.

## Context

`scripts/build-guides` builds the user guides into a site (ADR-038). Issue #163 planned to serve it from this repo's GitHub Pages. On 2026-12-22 Rihoj chose a second repo instead, updated from this repo's workflow with a GitHub App. The guides' steps run in Hadal and its window takes the screenshots, so the sources and the build have to stay here.

| Option for the credential that writes to the second repo | For | Against |
| --- | --- | --- |
| 1. GitHub App, installation token | Limited to one repo and one permission. Each token lasts an hour. Belongs to the organization | An App and a key to set up once |
| 2. Personal access token | Quick | Tied to a person, and expires |
| 3. Deploy key | One repo only | A key that never expires and does not say who used it |

| Option for how the second repo serves the site | For | Against |
| --- | --- | --- |
| 1. Its own workflow deploys the `site/` folder | The App needs only `contents: write` and cannot change the workflow. The repo's README stays off the site | One small workflow there |
| 2. Pages serves a branch directly | No workflow | GitHub documents a condition on who pushed (an admin with a verified email), which an App is not |

## Decision

- The site lives in `AbyssinianSystems/hadal-docs`, public, at `abyssiniansystems.github.io/hadal-docs/`. It holds only generated files, a README and the deploy workflow. Changes to the guides are made here.
- `.github/workflows/docs-site.yml` runs on each push to `main`. `main` moves only at a promotion (ADR-034), so the public guides match released code.
- Option 1 for the credential. The App has `contents: write` on `hadal-docs` and nothing else. Its client id and private key are in the `docs-site` environment of this repo, which only `main` may use.
- The App's key is read in a job of its own that compiles and runs nothing from this repo. That job runs only if the build passed, so a failed build leaves the old site up.
- Option 1 for serving. The push replaces `site/` in `hadal-docs`, and the workflow there deploys it.
- Every page says Hadal is pre-alpha and names the version and commit it was made with. The component gallery is a page of the site.
- The `gallery` workflow builds the same site on pull requests and keeps it as an artifact. It is not a required check.

## Consequences and Tradeoffs

- `hadal-docs` keeps every published version in its history, a few MB each (2.7 MB on 2026-12-22, screenshots included).
- Until the App and the environment exist, the publish job fails on `main`. Nothing else depends on it.
- The first publish waits for the next promotion to `main`.
- A pull request that touches the GUI builds the guides a second time for the artifact.

## Open Questions

- None.

## Related

- Issues #163 (this), #164 (plan).
- ADR-034 (release branch), ADR-037 (step files), ADR-038 (guides). This answers ADR-038's open question.
