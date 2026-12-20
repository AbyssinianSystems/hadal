# ADR-006: Command Files and Recipes Share One HCL Grammar

Status: Approved
Date: 2026-12-20
Owners: Rihoj
Approvers: Rihoj
Supersedes: None. Settles the open question "Command file and recipe format" in `docs/decisions.md`.

## Context

Phase 0b built two plain-text formats on one parser (`crates/abyss-hadal-core/src/recipe.rs`):

- Command files: what `hadal run`, `hadal send` and Tide feed the shell.
- Recipes: an app's edit stack, saved by `history.export_recipe` and replayed by `recipe.apply`.

The shape was recorded as a proposal in `docs/phase-0b-progress.md`, "Formats", and left open for the owner (archive issue #28). Recipes are the suite's save format for edits (CLAUDE.md, hard rules), so the grammar needs a record before apps write files people keep.

Earlier decisions this builds on (`docs/decisions.md`): workflow files use HCL with the suite's own schema (2026-12-13), and the parser maps HCL into the suite's own model so a later grammar only needs a new parser.

Options:

| Option | For | Against |
| --- | --- | --- |
| One HCL grammar for both (as built) | One parser, one writer; a command file of edits is already a recipe body; same syntax as Tide workflows | A recipe and a command file look alike, so the header is the only thing that tells them apart |
| Two grammars (HCL command files, a data format such as TOML or JSON for recipes) | Recipes could be machine-only data | Two parsers and writers; recipes stop being readable as the commands they replay; breaks "recipes become modules" in `workflow-language.md` |
| One grammar in a data format (TOML or JSON) | Simple serde round trip | Diverges from Tide's HCL workflows; repeated tables read badly for ordered command lists |

## Decision

One HCL grammar for command files and recipes, as built in Phase 0b:

- A command file is a list of `command "<id>"` blocks, run in order. The label is the command id.
- A recipe is a command file with one `recipe` header block (`format`, optional `source`) and edit commands only. `recipe.apply` refuses a recipe with non-edit commands.
- `format` is an integer. A reader rejects a format it does not know, with the format it reads in the message. The format number goes up on any change an older reader would misread.
- Command arguments are literal bool, number or string attributes. No expressions, no functions, no nested blocks. Anything else is an error.
- Unknown top-level attributes or block types are errors. The parser reports every malformed block in one pass, not just the first.
- History records each command as validated, with values normalised and defaults filled in, so a written recipe states every parameter.
- `recipe.apply` validates every command before running any, so a bad recipe changes nothing.
- Nothing past `recipe.rs` sees HCL types: it maps into `command_registry::Invocation`, per the 2026-12-13 decision.
- Tide workflow files keep their own schema (`docs/workflow-language.md`) on the same HCL syntax. They reference recipes by file and emit command files through the same writer (`encode_commands`).

Not decided here, each with its own issue and record:

- Where command versions live: per `command` block today (`version = N`, a reserved argument name). Issue #69 proposes one header per namespace.
- How a recipe names its source: absolute path today. Issue 29.
- Document and project file formats (own formats or open standards): still open in `docs/decisions.md`.

## Consequences

- One parser and one writer to test and keep stable; recipe round trip tests cover both formats.
- A later change to the header or versioning (issue #69) is a format bump under this record, not a new grammar.
- Command arguments are flat. A command that needs structured input (a curve, a mask, a gradient) needs a new argument type or a format bump; that is a later ADR.
- Literal-only arguments keep recipes reproducible: no evaluation step sits between the file and the registry.
- HCL ties these files to hcl-rs. The parser boundary in `recipe.rs` limits the cost of moving to a suite-owned grammar later.
- Layout and token files stay TOML; they are settings, not command streams.

## Open Questions

- None for the grammar itself. Versioning (issue #69) and source paths (archive issue #29) amend it through their own records.

## Related

- `docs/decisions.md`: "Workflow files use HCL syntax" (2026-12-13); open question "Command file and recipe format" (settled by this record)
- `docs/phase-0b-progress.md`, "Formats"
- `docs/workflow-language.md`
- `crates/abyss-hadal-core/src/recipe.rs`
- Issues archive #28, archive #29, #69
