# ADR-028: hadal serve Opens With a Versioned Handshake, Answers in JSON, and Its Build Is in Tide's Cache Key

Status: Approved
Date: 2026-12-22
Owners: Rihoj
Approvers: Rihoj

## Context

`hadal serve` took command text and answered log lines, with no version anywhere (issue #46). Tide finds `hadal` on its own (`-hadal`, `HADAL_BIN`, next to `tide`), so the two can come from different builds and would misread each other. A caller could not get a document id, the bytes exported or the engine's version without parsing prose. And Tide's cache key left out what does the work: a new hadal or a swapped engine kept old outputs as cached, although `docs/design-engine-ports.md` section 1 promises equal output only for the same adapter and engine version.

Who speaks first:

| Option | For | Against |
| --- | --- | --- |
| Client first | Both older mixes fail at once: an old server answers the hello with a parse error, an old client's commands are refused | One round trip per connection |
| Server first | Client sees the version before sending anything | A new client waits for ever on an old server |

Where the engine version comes from:

| Option | For | Against |
| --- | --- | --- |
| Start the adapter and read its handshake | The adapter's own word, engine included | `tide plan` starts an adapter |
| Declare versions in the adapter manifest | Nothing to start | A second place to keep right; wrong when an engine library is swapped under the adapter |
| Hash the adapter binary | Catches local rebuilds | Misses engine libraries it loads; differs per OS, so a project moved to another OS reruns |

## Decision

- Each connection opens with one message each way, client first: `hadal-ipc <version> <build id>`. The version is 1. Different versions end the connection, with an error naming both builds. Different builds of one version may talk.
- The build id is `<version>+<commit>`, `0.1.0+dev` for local builds. It names no OS.
- A client that sends no hello is answered `error` and the reason, the old reply form, and dropped.
- A response is one line of JSON: `ok`, one result per command that ran (`command`, `version`, `ok`, `message`, the active `doc`, and `exported` with `path`, `bytes`, `port`, `engine`), and `error`. Readers ignore fields they do not know, so adding one does not change the version. Requests stay command-file text.
- `hadal commands --json` prints the build, the apps with their file types and ports, and every command with its parameters. `--engines` also starts each engine and adds its version, or why it has none.
- Tide's key (format `tide-key-4`) includes the hadal build id and the version of each engine an input uses: those of the apps its steps name and of the app that opens its file type.
- `tide build` refuses a shell whose build is not the one the plan was made with.
- `tide validate` keeps using `hadal check` for commands (issue #101).

## Consequences and Tradeoffs

- Upgrading hadal reruns every input, and asks again for every pause approval, since approvals hold only for the same key (ADR-022). That is coarse: most commits do not change output. Safe over fast, until engines carry the pixels and the build id can be dropped from the key.
- Existing state reruns once, because the key format changed.
- Every local build is `0.1.0+dev`, so rebuilding hadal or an adapter locally does not rerun anything. Delete the state file to force it.
- `tide plan` and `tide build` start one more short `hadal` process, and it starts the adapters.
- The queue runner asks the same once files land in a watch folder (ADR-027), never on an idle look. If the shell cannot be asked, the files are queued anyway and their run fails with the reason.
- An engine that cannot start does not fail the plan: its version reads as unknown and the build reports the engine's own error.
- `hadal send` prints what it did before.
- `serde_json` (MIT OR Apache-2.0) is a new direct dependency of the core.
- Both ends live in this repo, so this is not a Contracts domain. It becomes one if a client outside this repo relies on it.

## Open Questions

- An adapter swapped between the plan and the build, with the same hadal, is not noticed. ADR-022 notes the same gap for input files.

## Related

- Issue #46; build identity from issue #51. `crates/abyss-hadal-core/src/ipc.rs`, `reply.rs`, `schema.rs`.
- ADR-013 (serve's stop line), ADR-022 (approvals bound to the key), ADR-003 (Tide links no app).
