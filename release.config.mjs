// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later
//
// semantic-release settings (ADR-026). .github/workflows/release.yml runs this by hand only.
// A release is a tag and a GitHub release with notes: no commit to main, no npm.
// The builds it attaches come from scripts/package-release (ADR-032).

import { readFile } from "node:fs/promises";
import path from "node:path";

const preset = "conventionalcommits";

// Binaries take their version from Cargo.toml, so the tagged commit must already carry it.
const cargoVersionMatches = {
  async verifyRelease(_config, { cwd, nextRelease, options, logger }) {
    const manifest = await readFile(path.join(cwd, "Cargo.toml"), "utf8");
    const version = manifest.match(/^\[workspace\.package\][^[]*?^version = "([^"]+)"/m)?.[1];
    if (version === nextRelease.version) return;
    const problem =
      `Cargo.toml [workspace.package] says ${version}, the next release is ${nextRelease.version}. ` +
      `Merge a "chore(release): ${nextRelease.version}" PR that sets it (and Cargo.lock), then run this again.`;
    if (!options.dryRun) throw new Error(problem);
    logger.warn(problem);
  },
};

export default {
  branches: ["main"],
  tagFormat: "v${version}",
  plugins: [
    [
      "@semantic-release/commit-analyzer",
      {
        preset,
        // Stay on 0.x: a breaking change raises the minor version. Remove this rule to allow 1.0.0.
        releaseRules: [{ breaking: true, release: "minor" }],
      },
    ],
    cargoVersionMatches,
    ["@semantic-release/release-notes-generator", { preset }],
    // No comments or labels on the issues and PRs in a release, and no failure issue.
    [
      "@semantic-release/github",
      {
        assets: ["release-assets/*"],
        successCommentCondition: false,
        failCommentCondition: false,
        releasedLabels: false,
      },
    ],
  ],
};
