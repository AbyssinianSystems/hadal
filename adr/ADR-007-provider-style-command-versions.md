# ADR-007: Command Versions Are Pinned Once per Command Set, Provider Style

Status: Approved
Date: 2026-12-20
Owners: Rihoj
Approvers: Rihoj
Amends: ADR-006, command file and recipe grammar (hadal PR 133): its recipe `format` goes to 2. The rest of that record stands.

## Context

Every `command` block in a command file, recipe or Tide workflow carries its own `version = N` (`examples/stub/edit.hcl`, `examples/workflows/stub.tide.hcl`, recipes from `history.export_recipe`). The registry checks an exact match per command (`command-registry`, `Registry::validate`), and `version` is a reserved argument name in a `command` block (`docs/phase-0b-progress.md`, "Formats").

Rihoj (2026-12-20, issue #116): `version = 1` should not appear in every block. Versions are set once, provider style, the way Terraform's `required_providers` and Packer's `required_plugins` pin a provider once and every resource follows it.

Issue #78 adds the other half: once apps release on their own schedule (ADR-001, ADR-003), bumping a command breaks every saved recipe and workflow that uses it, and (once #108 lands) every document that carries its history. Rihoj's note on #78: a bump is a planned change, not a routine edit. What a "bump" means changes with this ADR, so the two are decided together here.

Facts this builds on:
- Command ids are `<namespace>.<verb>`. An app's commands all use its app id as the namespace, and `AppCommands` already enforces the prefix (ADR-003).
- The shell core owns eight namespaces today: `app`, `doc`, `file`, `history`, `layout`, `palette`, `recipe`, `view`. They ship together in `abyss-hadal-core`.
- Recipes, command files and workflows are the save format, and history (#108) will be too.

Options for the unit that carries a version:

| Option | For | Against |
| --- | --- | --- |
| Per command (today) | Finest grain | Repeated on every block; the complaint in #116 |
| Per namespace (`file`, `view`, `stub`) | Readable from the id alone | The shell's eight namespaces would mean up to eight pins for one release unit |
| Per command set owner: `hadal` for the shell core, the app id for each app | One pin per release unit, like one pin per provider; short headers | The id alone does not say which owner a shell namespace belongs to (the registry does) |

Options for a file with no pin for a command set it uses:

| Option | For | Against |
| --- | --- | --- |
| Assume the current version, warn | Easy hand-written files | A recipe silently changes meaning after a bump |
| Reject | Reproducible by default; the error says the exact line to add | One more line in hand-written files |

## Decision

Command sets:
- The unit that carries a version is a command set: the commands one owner registers. The shell core's set is `hadal` (every core namespace). Each app's set is its app id (`stub`, later `cuttle`, `lantern`). `hadal` is reserved and is never an app id.
- A command set has one version, a positive integer. Individual commands have no version of their own: `CommandSpec.version` goes away, and the set's version applies to every command in it.

Header:
- Command files, recipes and Tide workflows pin versions once, in a top-level `hadal` block:

  ```hcl
  hadal {
    required_commands {
      hadal = 1
      stub  = 1
    }
  }

  command "stub.invert" {}

  command "stub.set_tint" {
    color = "#ff8800"
  }
  ```

- A `command` block has no `version` argument and no per-block override. History records every command at the current version of its set, so a recipe never mixes two versions of one set and an override has no use. `version` stays a reserved argument name, so a stray `version = N` is an error that points at the header, not a parameter.
- Pins are exact versions, not ranges. The file is its own lock file: the pin says which schema the arguments were written for.
- A file must pin every command set it uses, and may pin only sets it uses or the build knows. A missing pin is rejected before anything runs. The error names the set, the current version and the line to add. `hadal commands` prints each set's current version and a ready-to-paste header.
- The recipe's own `recipe { format = N, source = ... }` header stays, for the file grammar. Under ADR-006 this is a format bump: recipe `format` goes to 2.
- `history.export_recipe` writes the header once, pinned to the versions that ran, listing only the sets the recipe uses, sorted by name.
- Tide puts the header at the top of the workflow file and sends it with every command file it sends to `hadal serve`.
- Documents that carry their history (#108) store the same header with that history.

Resolving a pin:
- Pin equals the current version: run as written.
- Pin is older: run the set's upgrade chain (below) from the pinned version to the current one, then validate as usual. Validation still runs on every command before any runs (`recipe.apply` today), so a failed upgrade changes nothing.
- Pin is newer than the build, or older than the oldest version the chain reaches: reject the file, naming the set, the pin and the versions this build reads.

Upgrade chain (the #78 half):
- Each command set registers upgrade steps keyed by the version they leave: step `n` turns an invocation written for version `n` into one for `n + 1`. A step is per command: commands it does not name pass through unchanged. A step may rename a command within its own set, rewrite, add or drop arguments, or fail with a message (a command removed with no replacement).
- Upgrades live with the set that owns the commands: the core registers `hadal` steps, each app registers its own through `AppCommands`.
- The chain only runs in memory. A file is never rewritten in place. Exporting a recipe again writes the current versions.

Bumping a version (Rihoj's #78 note):
- Any change that an older build or an older file could see is a bump of the owning set: a new command, a new parameter, a changed parameter, changed behaviour for the same arguments, a renamed or removed command. Changes that leave the schema and behaviour alone (a title, a shortcut, a menu placement) are not.
- Each bump is classed, using the Contracts change classes: additive (new command, new optional parameter with a default: older files still run, no step needed beyond the version number), behaviour-change (same arguments, different result), breaking (needs an upgrade step, or old files stop loading).
- A bump is a planned change. The PR that makes it:
  - states the class and adds a line to the set's command changelog (`docs/commands/<set>.md` for `hadal`, the same path in each app's repo);
  - adds the upgrade step when the class needs one;
  - adds a fixture pinned at the old version and a test that loads it on the new build. Fixtures are never deleted while the chain still reaches their version.
- A breaking change with no upgrade step, or dropping the oldest steps of a chain, needs its own ADR in the repo that owns the set.
- No version is bumped until the upgrade chain exists in code.

Legacy files:
- 0.1 is internal and nothing is released, so there is no compatibility path for per-command `version` attributes. A file with per-block versions and no `hadal` block is rejected with a message that says to move to the header. The implementation PR converts every example, fixture and test file in the repo.

## Consequences

- A command block holds only its arguments. A typical recipe has a three-line header and nothing repeated.
- One release of an app's command set equals one version number, so an app repo bumps one constant, not each command it touched.
- Every bump in a set moves the version for all its commands, even untouched ones. Files pinned at the old version still run through the pass-through steps, so the cost is one version number, not broken files.
- The shell's `file.*`, `view.*` and other core namespaces move together under `hadal`. A change to `view.pan` bumps the version a `file.open`-only file pins. That is the same tradeoff as one provider version covering many resources.
- Reading `file.open` alone does not say which set it belongs to; the registry does, and the missing-pin error names it. `hadal commands` shows the mapping.
- `version` stays reserved in `command` blocks, so no command can have a parameter called `version`.
- The registry API changes: `CommandSpec` loses `version`, `Invocation` loses `version`, the registry gains set versions and upgrade steps. Tide's model and parser change the same way. All in-repo; no Contracts entry, since the App Rust API is not a Contracts domain (BDR-009).
- `docs/phase-0b-progress.md` "Formats" and `docs/workflow-language.md` change in the implementation PR, not here.

## Open Questions

- Whether an upgrade step may move a command to another set (for example a core command that becomes an app's). This ADR says no; revisit when it first happens.
- Whether Tide gets a `tide fmt`-style command that rewrites a file to the current versions through the chain. Not needed for 0.1.

## Related

- Issue #116 (this decision), issue #78 (upgrade chain; Rihoj's note on planning bumps), issue #108 (history stored with the document uses the same header)
- `adr/ADR-006-command-file-recipe-grammar.md`, hadal PR 133 (amended: format bump)
- `adr/ADR-003-app-link-model.md` (app ids are command namespaces; `AppCommands` enforces the prefix)
- `adr/ADR-001-repo-per-app.md` (apps release from their own repos)
- `docs/phase-0b-progress.md`, "Formats"; `docs/workflow-language.md`
- `crates/command-registry/src/lib.rs` (`Registry::validate`), `crates/abyss-hadal-core/src/recipe.rs`, `crates/abyss-hadal-tide/src/parse.rs`
