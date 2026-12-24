// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later
//
// What the release workflows must keep doing, whatever else changes in them. Adapted from
// RustyTavern: see PROVENANCE.md.
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

const folder = new URL("../../.github/workflows/", import.meta.url);
const read = (name) => readFileSync(new URL(name, folder), "utf8");
/** The jobs of a workflow as text, by name. */
const jobs = (name) => {
  const parts = read(name).split(/^jobs:$/m)[1].split(/^  ([\w-]+):$/m);
  return Object.fromEntries(parts.slice(1).flatMap((part, i, all) => (i % 2 ? [] : [[part, all[i + 1]]])));
};
const needs = (job) => (job.match(/^    needs: \[?([^\]\n]*)\]?$/m)?.[1] ?? "").split(", ").filter(Boolean);
const steps = (job) => job.split(/^      - /m).slice(1);

test("nothing is tagged or published without the approval", () => {
  const all = jobs("release.yml");
  assert.match(all.approve, /^    environment: release$/m);
  assert.deepEqual(needs(all.approve), ["ready"]);
  assert.match(all.ready, /scripts\/release check-run "\$GITHUB_RUN_ID"/);
  assert.ok(needs(all.publish).includes("approve"));
  assert.ok(needs(all.guides).includes("publish"));
  // A status function in `if` would run the job without the approval.
  for (const name of ["ready", "approve", "publish", "guides"]) assert.doesNotMatch(all[name], /^    if:.*(always|cancelled|failure)\(/m, name);
  // The app's token, which is what can tag, exists only after it.
  for (const [name, job] of Object.entries(all)) if (name !== "publish") assert.doesNotMatch(job, /create-github-app-token|id-token/, name);
});

test("a dry run changes nothing", () => {
  const changing = steps(jobs("release.yml").publish).filter((step) => /git\/refs|gh release/.test(step));
  assert.equal(changing.length, 2);
  for (const step of changing) assert.match(step, /^        if: inputs\.mode == 'release'$/m);
  assert.match(jobs("release.yml").guides, /^    if: inputs\.mode == 'release'$/m);
});

test("only Rihoj can start a release or re-run its last step", () => {
  const all = jobs("release.yml");
  assert.match(steps(all.cut)[0], /triggering_actor[^]*== Rihoj/);
  assert.match(steps(all.publish)[0], /triggering_actor[^]*== Rihoj/);
});

test("the tested commit is kept until publish has passed, so that failed jobs can be re-run", () => {
  const { cleanup } = jobs("release.yml");
  assert.deepEqual(needs(cleanup), ["publish"]);
  assert.doesNotMatch(cleanup, /^    if:/m);
});

test("macOS is built and tested last in a release", () => {
  const all = jobs("ci.yml");
  const first = Object.keys(all).filter((name) => !/macos/.test(name)).sort();
  for (const name of first) assert.doesNotMatch(all[name], /macos-latest/, name);
  for (const name of ["test-macos", "build-macos"]) assert.deepEqual(needs(all[name]).sort(), first, name);
});

test("no workflow runs with this repository's rights on behalf of a pull request", () => {
  for (const name of readdirSync(folder)) assert.doesNotMatch(read(name), /^\s*(-\s*)?["']?pull_request_target\b/m, name);
});

test("merging up ignores forks and never runs a branch's code", () => {
  const text = read("merge-up.yml");
  assert.match(text, /workflow_run\.head_repository\.full_name == github\.repository/);
  // A name from the event is text a contributor can choose.
  assert.doesNotMatch(text.split(/^    steps:$/m)[1], /github\.event\./);
  assert.match(text, /persist-credentials: false/);
});

test("the release app's token can tag and merge commits that change workflow files", () => {
  for (const name of ["release.yml", "merge-up.yml"]) assert.match(read(name), /^          permission-workflows: write$/m, name);
});
