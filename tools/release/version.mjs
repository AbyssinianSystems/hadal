// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later
//
// Asks semantic-release for a branch's next version and notes (ADR-026, ADR-060). It runs as a dry
// run and nothing more: left to itself it would tag before anything is built.
// Usage: node tools/release/version.mjs CHECKOUT BRANCH NOTES_FILE
// Prints the version, or nothing if no commit since the last tag makes a release.

import { writeFileSync } from "node:fs";
import semanticRelease from "semantic-release";

const [cwd, branch, notesFile] = process.argv.slice(2);
const preset = "conventionalcommits";

const result = await semanticRelease(
  {
    dryRun: true,
    branches: [branch],
    tagFormat: "v${version}",
    plugins: [
      // Stay on 0.x: a breaking change raises the minor version. Remove the rule to allow 1.0.0.
      ["@semantic-release/commit-analyzer", { preset, releaseRules: [{ breaking: true, release: "minor" }] }],
      ["@semantic-release/release-notes-generator", { preset }],
    ],
  },
  {
    cwd,
    // It takes the branch from the workflow's ref, which is main.
    env: { ...process.env, GITHUB_REF: `refs/heads/${branch}`, GITHUB_REF_NAME: branch },
    // Its log. Only the version goes to stdout.
    stdout: process.stderr,
    stderr: process.stderr,
  },
);

writeFileSync(notesFile, result ? `${result.nextRelease.notes}\n` : "");
if (result) console.log(result.nextRelease.version);
