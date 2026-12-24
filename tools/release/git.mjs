// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later
//
// What merge-up.mjs and review.mjs both ask git. `git` runs it with the given arguments.

/** Whether commit `a` is in `b`. */
export const isAncestor = (git, a, b) => {
  try {
    git("merge-base", "--is-ancestor", a, b);
    return true;
  } catch (error) {
    if (error.status !== 1) throw error;
    return false;
  }
};

/** The newest release tag, or undefined before the first one. */
export const lastTag = (git) => git("tag", "--list", "v*", "--sort=-v:refname").split("\n")[0] || undefined;
