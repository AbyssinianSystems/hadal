# ADR-008: Recipes Name Files Relative to the Recipe

Status: Approved
Date: 2026-12-20
Owners: Rihoj
Approvers: Rihoj

## Context

`history.export_recipe` wrote the document's source as the absolute path `file.open` stored (`source = "C:\\Users\\...\\photo.png"`), and any path parameter in an edit as the session had it. A recipe was tied to one machine and one folder layout, so it could not be shared, committed next to its inputs, or moved with a project (archive issue #29).

Reading was already relative: `recipe.apply` and command files resolve relative path parameters against the file's own folder.

Options:

| Option | For | Against |
| --- | --- | --- |
| Absolute (as before) | Exact; opens from any working folder | Machine-specific; breaks on move, on another machine, between Windows and Unix |
| Relative to the working folder | Short | Depends on where the command ran; reading already uses the recipe's folder, so the two would disagree |
| Relative to the recipe's folder | Matches how reading resolves; recipe and files move together | Breaks if the recipe moves without its files; no relative form across Windows drives |
| Named roots (`${project}/in/a.png`) | Survives either moving | Needs a root registry and a way to set it; nothing defines a project root yet |

## Decision

- Files Hadal writes that name other files (recipes now; command files and workflows when Hadal writes them) write each path relative to that file's own folder.
- Separators are `/` on every OS. Rust accepts `/` on Windows, so one recipe reads the same on all three targets.
- Where no relative form exists (the file and the target share no root, such as two Windows drives), the absolute native path is written.
- `file.open` still stores the absolute path in the session. Only what goes to disk changes.
- Reading is unchanged: relative paths resolve against the file's folder; absolute paths are used as written. Recipes written before this change still apply.
- No format bump. A recipe's `format` stays 1, because the grammar and the reading rule are the same.
- Helpers live in `abyss-hadal-core::paths` (`normalize`, `relative`, `portable`); Tide uses the same `normalize` and `relative`.

## Consequences

- A recipe exported next to its inputs, or in a sibling folder, keeps working after the tree is moved, copied to another machine or committed to git.
- Moving the recipe alone, without its inputs, now breaks it where an absolute path would not. Export into the folder you intend to keep it in.
- On Unix every path shares the root, so a recipe far from its source gets a long `../../..` chain. That is still correct, and still machine-specific in practice; named roots would fix it if it matters.
- Comparison is lexical: no symlinks resolved, and Windows drive letters compare case-sensitively (`C:` vs `c:` falls back to absolute). Second look if it shows up.
- The `source` header stays informational. `recipe.apply` runs on the active document and does not open `source`.

## Open Questions

- Named roots for projects (Tide variables or a project file), once a project concept exists.
- Whether `recipe.apply` should check `source` against the active document.

## Related

- ADR-006 (archive PR #133): one HCL grammar for command files and recipes
- `docs/phase-0b-progress.md`, "Formats"
- `docs/workflow-language.md`
- archive issue #29
