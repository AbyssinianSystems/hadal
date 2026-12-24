// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later
//
// Adds to the release run's page what Rihoj should look at before approving: work that is not from
// Rihoj's pull requests, and changes to the files that build a release. Green checks do not cover
// these, because a pull request can change its own checks. Adapted from RustyTavern: see PROVENANCE.md.
//
//   node tools/release/review.mjs CHECKOUT   (at the version commit)
import { execFileSync } from "node:child_process";
import { appendFileSync, realpathSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { lastTag } from "./git.mjs";

const OWNER = "Rihoj";
/** What decides how a release is built, tested and published. */
const BUILD_FILES = [".github", "scripts", "tools/release", ".config", "Cargo.toml", "deny.toml", "rust-toolchain.toml", ":(glob)**/build.rs"];

/** `commits` are `{ name, subject }`, `author` gives a pull request's login. */
export function review(commits, files, author) {
  const others = [];
  const direct = new Map();
  for (const { name, subject } of commits) {
    if (/^chore\(release\): \d/.test(subject)) continue;
    const number = subject.match(/\(#(\d+)\)$/)?.[1];
    if (!number) direct.set(name, (direct.get(name) ?? 0) + 1);
    else if (author(number) !== OWNER) others.push(`- ${subject} (by ${author(number)})`);
  }
  // By name only, and the name is whatever the commit says.
  for (const [name, count] of direct) others.push(`- ${count} commit(s) by ${name} that name no pull request`);
  return [
    "## Look at these before approving",
    others.length ? `Not from a pull request ${OWNER}'s account opened:\n\n${others.join("\n")}` : `Every change is from a pull request ${OWNER}'s account opened.`,
    files.length ? `Files that decide how releases are built:\n\n${files.map((file) => `- \`${file}\``).join("\n")}` : "Nothing changed in how releases are built.",
  ].join("\n\n");
}

function main([root]) {
  const run = (command, args) => execFileSync(command, args, { cwd: root, encoding: "utf8", maxBuffer: 64 << 20 }).trim();
  const git = (...args) => run("git", args);
  const lines = (text) => text.split("\n").filter(Boolean);
  const since = lastTag(git);
  const range = since ? `${since}..HEAD` : "HEAD";
  const commits = lines(git("log", "--no-merges", "--format=%an%x09%s", range)).map((line) => {
    const [name, ...subject] = line.split("\t");
    return { name, subject: subject.join("\t") };
  });
  const files = since ? lines(git("diff", "--name-only", since, "HEAD", "--", ...BUILD_FILES)) : [];
  const text = review(commits, files, (number) => run("gh", ["api", `repos/${process.env.GITHUB_REPOSITORY}/pulls/${number}`, "--jq", ".user.login"]));
  console.log(text);
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${text}\n`);
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) main(process.argv.slice(2));
