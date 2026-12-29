# ADR-062: Apps Are Programs of Their Own That Hadal Starts and Draws For

Status: Approved
Date: 2026-12-29
Owners: Rihoj
Approvers: Rihoj
Supersedes: ADR-003
Amends: ADR-001 (when a port's messages move to Contracts)

## Context

ADR-003 links every app into one `hadal` program. Rihoj reviewed that on 2026-12-25 and does not want what comes with it: all apps releasing together, and one app's crash taking down the window. What Rihoj wants instead:

- Hadal Suite is installed first and offers the apps to download. Without apps it is the installer, launcher, asset browser, export queue and shared settings.
- A fix to Hadal is one release, not one per app. Package size comes second.
- Each app has its own window and icon, and any app can dock into another app's window as a tab.
- An app says which Hadal versions it needs. If two apps have none in common, both versions are installed side by side, or the user is told the apps do not work together. A patch never changes the interface.

Options:

| Option | For | Against |
| --- | --- | --- |
| Apps are programs that Hadal starts and exchanges messages with, as it does with engines | One patch, one release; an app's crash ends only its tabs; small downloads | A versioned message format; panels have to cross it; an extra hop on every action |
| Apps are shared libraries that Hadal loads | No hop | Rust has no stable binary interface, so a C interface with hand-written `unsafe`; a crash takes the window |
| Each app is a program with the shell inside | No protocol between shell and app | A shell fix is a release per app, about 13 MB each time; no app can dock into another |
| One linked program (ADR-003) | Built; the compiler checks both sides | Shared releases and shared crashes |

The first was tested with Tyrian on Windows and Linux (issue #276, `docs/app-process-spike.md`). A brush move took 0.4 to 0.8 ms longer at p99, inside the 3 ms of `design-engine-ports.md` 3.6. A change to the whole canvas at 4K took 5 to 11 ms longer at p50. With one app killed, the other carried on in the same window. Protobuf coped with an app built against older messages; postcard, which the engines use, refused it.

## Decision

**Who holds what**

| | Hadal | An app's program |
| --- | --- | --- |
| Holds | Windows, docking, tokens, the canvas and its pixels, the command registry, history, recipes, saving, the crash journal, settings, the export queue | Its document state, the handlers of its own commands, its engines' host side |
| Draws | Everything | Nothing |

- What two or more apps need belongs to Hadal and is reached by message: reading and writing image files, fonts, the brush in hand. An app never carries a copy of it.
- An app links one small crate from hadal, which holds the messages and the loop around them. It does not link `abyss-hadal-core`.
- An engine that only one app uses ships with that app. The adapter's source stays in hadal (ADR-001). The app's build makes the adapter from the same hadal revision it links the port from, so the two always match and that port keeps its compact format.

**Documents**

- Hadal owns a document's history as commands, as it does today. The app owns the state those commands produce. Undo and redo are messages.
- Each document has one owner. Another app that changes it sends the owner commands. That leaves room for a live link between apps later. At first a link updates on save, and the tab not in use is paused.

**Panels**

- An app describes its panels as data: which controls, their values, and the command each one runs. Hadal draws them with the shared components. An app sends no pictures of controls and no colours.
- A control Hadal does not have yet is added to Hadal first. An area the app paints itself waits for the first app that needs one, such as a timeline.

**Messages**

- Protobuf, with the Rust types as the source (`prost`), over the local sockets and shared memory the engines already use. Pixels go through shared memory only.
- The interface has a version of its own. A patch release of Hadal never changes it. A feature release only adds: new fields are optional, and either side skips what it does not know. Removing or changing something needs a new major version. A field number is never reused.
- Hadal supports the current and the previous major version.
- The interface crosses repositories, so it is a domain in `AbyssinianSystems/Contracts` before a released app relies on it (BDR-014).

**Starting an app**

- Each app is installed with a manifest: id, version, the Hadal versions it needs, its commands, file types and engines. The app's build writes it from the code. Hadal lists commands and picks the app for a file from the manifests, and starts a program only when it is used. So only Tyrian's window pays for warming up Tyrian's engine.
- Each window is a `hadal` process of its own, started by the app's icon. Docking an app means that window starts the app's program. This gives each app its own icon on macOS, where the Dock shows one per process, lets two Hadal versions run side by side, and keeps a crash of Hadal itself to one window.
- `hadal run`, `hadal serve` and Tide start the same programs. There is no second way to run an app.

**When things go wrong**

- An app's program that dies or stops answering ends its own tabs' work and nothing else. The tab keeps the last picture and says what happened. Hadal starts the program again under the engines' restart policy and replays the document's commands.
- An app's program ends when its Hadal does, and its engines end with it.
- A file or workflow that needs a missing app names the app and offers to install it. If the user declines, a workflow step is skipped only when the next step can read the file as it is. With nobody to ask, the workflow stops.

**What carries over from ADR-003**

- An app's command ids carry its own prefix, and the shell owns the groups without one.
- One dispatch path for every command, and no GUI-only features. An app cannot reach UI state.
- An app repo pins hadal by git `rev`, with the URL spelled `https://github.com/AbyssinianSystems/hadal`.

Until an app has moved, it stays linked as ADR-003 says. Tyrian is the only one.

## Consequences and Tradeoffs

- A fix to undo, saving, panels or docking is one Hadal release. A fix to the small app crate, `port-harness` or a port's host side still means a release of each app that carries it.
- `abyss-hadal-core` has to be split, and `DocState` can no longer be read by the shell. The Layers and Properties panels name app types today and have to become descriptions.
- A new kind of control means a Hadal release before the app that uses it.
- hadal no longer depends on app repos, so the two-way git dependency and the `[patch]` table go. An app repo builds and releases a program, which `tyrian` is not set up for.
- The compiler no longer checks an app against the shell. A conformance suite for the interface takes its place, run by hadal and by each app repo.
- Every window has its own GPU device and tile cache, so several windows cost more memory than one process would. Not measured.
- A tab with unsaved edits cannot simply be dragged to another app's window, since that is another process. It would have to be closed there and reopened here from its journal.
- Whole-canvas changes get slower, as measured. Letting the engine write straight into memory shared with Hadal would save a copy.
- Shipping an app's program under the GPL means offering its source, so its repo is public before its first release.

## Open Questions

- How apps are released, downloaded, checked and updated. Builds are unsigned (ADR-032), so Hadal needs another way to know a download is genuine before it runs it. This gets a record of its own before any app can be installed from the Suite. Settled for it: updates are automatic by default with a setting, never while the app is open or a workflow runs, and the last version is kept.
- Whether app programs run in a sandbox. Their engines do (ADR-014). At first the programs do not.
- Not tested: a real graphics card, memory with several apps, an app that hangs, macOS, and building an adapter from an app repo.

## Related

- Issues #305 (this record), #276 (the test); `docs/app-process-spike.md`
- ADR-001 (repo per app), ADR-003 (superseded), ADR-005 (a port's host side), ADR-007 (command versions), ADR-014 (sandbox), ADR-028 (`hadal serve`), ADR-056 (documents and journal)
- `docs/design-engine-ports.md` 2, 3.2, 3.6, 3.10
- `AbyssinianSystems/AbyssinianSystems` `bdr/BDR-014-hadal-apps-are-programs.md`
