// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later
//
// Brings release branches and the last tag to main (.github/workflows/merge-up.yml, ADR-061). Adapted
// from RustyTavern: see PROVENANCE.md.
//
//   node tools/release/merge-up.mjs
//
// For each version that has something its target lacks, there is one branch,
// merge-up/<version>, with one pull request that merges itself with a merge
// commit when it is green. The target is main, or the next release branch if
// one is open: then the fix has to be in that release too.
//
// Conflicts are resolved by pushing to merge-up/<version>, so this script only
// ever adds to that branch. It never pushes to main or to a release branch.
import { execFileSync } from "node:child_process";
import { realpathSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { isAncestor, lastTag } from "./git.mjs";

const lines = (text) => text.split("\n").filter(Boolean);
const order = (a, b) => a.localeCompare(b, "en", { numeric: true });
const minor = (tag) => tag.match(/^v(\d+\.\d+)\./)?.[1];

/**
 * What is missing where, oldest version first: `{ version, target, missing }`,
 * the last two as refs. Versions before the last released one are left out,
 * because they get no more fixes.
 */
export function plan(git) {
  const tag = lastTag(git);
  const released = tag && minor(tag);
  const branches = lines(git("for-each-ref", "--format=%(refname:lstrip=3)", "refs/remotes/origin/release/"))
    .map((name) => name.match(/^release\/(\d+\.\d+)$/)?.[1])
    .filter((version) => version && (!released || order(version, released) >= 0));
  return [...new Set([...branches, ...(released ? [released] : [])])].sort(order).flatMap((version) => {
    const next = branches.filter((other) => order(other, version) > 0).sort(order)[0];
    const target = next ? `release/${next}` : "main";
    const sources = [
      ...(version === released ? [`refs/tags/${tag}`] : []),
      ...(branches.includes(version) ? [`refs/remotes/origin/release/${version}`] : []),
    ];
    const missing = sources.filter((source) => !isAncestor(git, source, `origin/${target}`));
    return missing.length ? [{ version, target, missing }] : [];
  });
}

/** The commit merge-up/<version> should be at, or undefined and the files that stopped it. Leaves the checkout there. */
export function combine(git, { version, missing }) {
  const branch = `refs/remotes/origin/merge-up/${version}`;
  const exists = lines(git("for-each-ref", "--format=%(refname)", branch)).length > 0;
  git("checkout", "-q", "--detach", exists ? branch : missing[0]);
  for (const source of missing) {
    if (isAncestor(git, source, "HEAD")) continue;
    const name = source.replace(/^refs\/(remotes\/origin|tags)\//, "");
    try {
      git("merge", "-q", "--no-ff", "-m", `chore: merge ${name} into merge-up/${version}`, source);
    } catch (error) {
      const files = lines(git("diff", "--name-only", "--diff-filter=U"));
      if (!files.length) throw error;
      git("merge", "--abort");
      return { name, files };
    }
  }
  const sha = git("rev-parse", "HEAD");
  return { sha, moved: !exists || sha !== git("rev-parse", branch) };
}

/** Files that conflict when `sha` is merged into `target`. */
export function conflicts(git, target, sha) {
  try {
    git("merge-tree", "--write-tree", "--name-only", "--no-messages", target, sha);
    return [];
  } catch (error) {
    if (error.status !== 1) throw error;
    // The first line is the tree.
    return [...new Set(lines(String(error.stdout)).slice(1))];
  }
}

/** The issues a pull request's text closes. Only the numbers: other people can write that text. */
export const closes = (text) =>
  [...(text ?? "").matchAll(/\b(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?):?\s+#(\d+)\b/gi)].map(([, number]) => Number(number));

/** Checks of the pull request's commit that failed. */
export const failed = (checks) => checks.filter((c) => ["failure", "timed_out", "action_required"].includes(c.conclusion)).map((c) => c.name);

const title = (version) => `Merging ${version} up is stuck`;

function main() {
  const { env } = process;
  const repo = env.GITHUB_REPOSITORY;
  const options = { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], maxBuffer: 64 << 20 };
  const git = (...args) => execFileSync("git", args, options).trim();
  const gh = (token, ...args) => execFileSync("gh", args, { ...options, env: { ...env, GH_TOKEN: token } }).trim();
  const get = (path) => JSON.parse(gh(env.GH_TOKEN, "api", `repos/${repo}/${path}`));
  const send = (token, method, path, body) =>
    JSON.parse(execFileSync("gh", ["api", "-X", method, `repos/${repo}/${path}`, "--input", "-"], {
      ...options, stdio: ["pipe", "pipe", "pipe"], input: JSON.stringify(body), env: { ...env, GH_TOKEN: token },
    }) || "null");

  /** Pushes, opens or updates the pull request and turns on auto-merge. Returns what a person has to do, if anything. */
  function mergeUp(item) {
    const { version, target } = item;
    const head = `merge-up/${version}`;
    const made = combine(git, item);
    if (!made.sha) return [`${made.name} conflicts with \`${head}\` in ${made.files.join(", ")}. Merge it into \`${head}\` and resolve it there.`];
    if (made.moved) git("push", "-q", env.PUSH_URL, `${made.sha}:refs/heads/${head}`);

    // Fixes were squash merged into the release branch, so each has its pull request's number.
    const numbers = lines(git("log", "--no-merges", "--format=%s", `origin/${target}..${made.sha}`)).flatMap((s) => s.match(/\(#(\d+)\)$/)?.[1] ?? []);
    const issues = [...new Set(numbers.flatMap((number) => closes(get(`pulls/${number}`).body)))].sort((a, b) => a - b);
    const text = [
      `Brings what is on ${item.missing.map((ref) => `\`${ref.replace(/^refs\/(remotes\/origin|tags)\//, "")}\``).join(" and ")} to \`${target}\`. The release does not wait for this.`,
      `**Merge it with a merge commit, never a squash.** To resolve a conflict or a failure, merge \`${target}\` into \`${head}\`, fix it and push there. Do not merge \`${target}\` into the release branch.`,
      ...(issues.length ? [issues.map((number) => `Closes #${number}`).join("\n")] : []),
    ].join("\n\n");
    let [pr] = get(`pulls?state=open&base=${target}&head=${repo.split("/")[0]}:${head}`);
    if (!pr) pr = send(env.APP_TOKEN, "POST", "pulls", { title: `chore: merge ${version} into ${target}`, head, base: target, body: text });
    else if (pr.body !== text) send(env.APP_TOKEN, "PATCH", `pulls/${pr.number}`, { body: text });
    console.log(`${version} into ${target}: ${pr.html_url}`);

    const todo = [];
    if (!pr.auto_merge) {
      try {
        gh(env.APP_TOKEN, "pr", "merge", String(pr.number), "--repo", repo, "--auto", "--merge");
      } catch (error) {
        console.log(String(error.stderr));
        todo.push(`Auto-merge could not be turned on for #${pr.number}. Turn it on with a merge commit, or merge it when it is green.`);
      }
    }
    const files = conflicts(git, `origin/${target}`, made.sha);
    if (files.length) todo.push(`#${pr.number} conflicts with \`${target}\` in ${files.join(", ")}.`);
    const red = failed(get(`commits/${made.sha}/check-runs?per_page=100`).check_runs);
    if (red.length) todo.push(`#${pr.number} has failed checks: ${red.join(", ")}.`);
    return todo;
  }

  const items = plan(git);
  const open = get("issues?state=open&labels=merge-up&per_page=100").filter((issue) => !issue.pull_request);
  let broken = false;
  for (const item of items) {
    let todo;
    try {
      todo = mergeUp(item);
    } catch (error) {
      // Not error.message, which repeats the command and the token in it.
      console.log(`::error::Merging ${item.version} up failed. ${String(error.stderr ?? error.stack)}`);
      broken = true;
      todo = [`The workflow itself failed: ${env.GITHUB_SERVER_URL}/${repo}/actions/runs/${env.GITHUB_RUN_ID}`];
    }
    if (!todo.length) continue;
    const body = `${todo.map((line) => `- ${line}`).join("\n")}\n\nThe fix belongs on \`merge-up/${item.version}\`: merge \`${item.target}\` into it, resolve and push. The next release cannot be made before this is merged. This issue closes by itself then.`;
    const issue = open.find((other) => other.title === title(item.version));
    for (const line of todo) console.log(`::warning::${line}`);
    if (!issue) {
      send(env.GH_TOKEN, "POST", "issues", { title: title(item.version), body, labels: ["merge-up"] });
    } else if (issue.body !== body) {
      send(env.GH_TOKEN, "PATCH", `issues/${issue.number}`, { body });
      send(env.GH_TOKEN, "POST", `issues/${issue.number}/comments`, { body: todo.join("\n") });
    }
  }
  const waiting = new Set(items.map((item) => title(item.version)));
  for (const issue of open) {
    if (/^Merging \d+\.\d+ up is stuck$/.test(issue.title) && !waiting.has(issue.title)) {
      send(env.GH_TOKEN, "PATCH", `issues/${issue.number}`, { state: "closed", state_reason: "completed" });
    }
  }
  if (!items.length) console.log("Everything released, and every release branch, is where it has to be.");
  if (broken) process.exit(1);
}

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) main();
