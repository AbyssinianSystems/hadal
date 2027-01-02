# Design: the interface between Hadal and an app

Status: version 1.6, built 2027-01-01 (#310; 1.1 adds the kinds of file an app exports and an export's options, #346; 1.2 adds the ping and the manifest file, #311; 1.3 adds picking several rows of a list, #347; 1.4 adds image files, #312; 1.5 adds files that a document keeps and the command that places one, #348; 1.6 adds selections, #349). The stub app and Tyrian use it. Decision: ADR-062. Contract: `hadal-app-interface` in `AbyssinianSystems/Contracts`, as a draft.

An app that is a program of its own exchanges messages with Hadal over a local connection. The messages carry everything that crosses `abyss_hadal_app::Link`, so Hadal cannot tell such an app from one that is linked in.

| Part | Where |
| --- | --- |
| The messages, as Rust types. The source | `crates/abyss-hadal-app/src/wire/messages.rs` |
| The same as a `.proto` file, and the record of every field there has been | `crates/abyss-hadal-app/interface/v1.proto` |
| Hadal's end: `wire::connect` gives a `Link` | `src/wire/host.rs` |
| The app's end: `wire::serve` puts a `Link` behind a connection | `src/wire/serve.rs` |
| Image files over the connection, both ends | `src/wire/images.rs` |
| What to do about a part the other side left out | `src/wire/convert.rs` |
| An app's program: its `main`, its manifest, how Hadal finds, starts and restarts it | `src/program/` |
| The socket and the process | `crates/port-harness/src/program.rs` |
| What a program has to do, as tests from outside | `crates/abyss-hadal-app-conformance` |

What each message means is written at its type.

## Connection

- A frame is the message's length (4 bytes, lowest first) and the message as protobuf. At most 64 MiB.
- The app says hello with the version it speaks. Hadal answers with a welcome or a refusal that names both versions. After a welcome the app sends its manifest.
- Hadal numbers its requests and an answer carries the number back. Several can be under way. Requests to one engine are answered in order.
- Pixels, thumbnails and what an engine wants saved go through shared memory only. Hadal makes it: 300 slots of 256 KiB, two pictures of a 4K canvas. The app fills free slots and lists them in the message that is about them. Hadal copies them out and gives them back, also if it does not know the message.
- An edited picture comes as the tiles that changed. A stroke under the pointer comes as the points since the last time. A thumbnail comes once, until it changes. One that is larger than a slot is left out.
- What Hadal asks all the time comes with each state: which commands cannot run and why, and what a stroke would paint on. Drawing a menu sends nothing.

- Either side ends the connection by closing it. Hadal asks the app to stop first, and the app's engines finish their work.

### Image files

An app reads and writes no image file itself. It asks Hadal, whose image engine does the work, while Hadal waits for the app to answer something else, such as a command that opens a picture.

- **Read.** The app names the file. Hadal answers with its size and format, then the tiles in shared memory of their own: 64 more slots, so that the pictures of documents cannot use them up. The app gives each slot back when it has read it. The app can also ask for the size alone.
- **Write.** The app names the file and the options. Hadal asks for a number of tiles, at most 16 ahead of what it has written, and the app sends them in the slots it uses for pictures. Hadal writes the file whole or not at all.
- **End.** Every request ends with one message: done, or why not. If the app stops, Hadal gives up what it was doing for it and leaves no part of a file behind. If the next tile does not come within 60 s, the write fails.
- **Time.** The 5 s for an answer do not run while Hadal itself is looking up a size for the app.
- A Hadal older than 1.4 cannot do this. The app gets an error that says to update Hadal.

### Files a document keeps

A path parameter of an edit can say that the document keeps the file (`Param.kept`). Hadal copies the file into the document before the app sees the command, and the command names the copy, so saving, crash recovery and an exported recipe bring it along. The copy is named by its contents. What the file was called goes in the text parameter that `kept` names, if that is empty.

An app can name one such command for files that are dropped on its documents (`Manifest.place`). It needs only `path`. A Hadal older than 1.5 ignores both: the command then gets the file's own path, and a dropped file does nothing.

### Selections

An app whose documents have a selection names four commands in its manifest (`Manifest.selects`): one each for a rectangle, an ellipse and a lasso, and one that drops the selection. Hadal's selection tools run them when a shape is finished, with the corners in the document's pixels and the word `replace`, `add`, `subtract` or `intersect`. Hadal checks that they are edits that need nothing else. If one is not, the app counts as one without a selection, with a warning. The decision: ADR-069.

With the pictures of a sync, the app sends where the selection ends (`Outline`): closed loops along the edges of pixels, which Hadal draws over the document. It sends one only if it changed, and one without loops when there is nothing to draw. Hadal keeps at most 262,144 corners of it and leaves out the smallest loops.

A Hadal older than 1.6 ignores both. The commands are still in its menus.

## An app's program

An app is one program, `hadal-app-NAME`, whose `main` is `abyss_hadal_app::program::main`. Hadal looks for them in its own folder, or in `HADAL_APP_DIR`. Apps from other repositories are built from the commits in `apps.toml`, by `scripts/build-apps`. Such an app brings its engine's adapter along, under a name of its own (`tyrian-adapter-raster`), because it may be built from another revision of Hadal than the one it runs with.

| Call | What it does |
| --- | --- |
| `hadal-app-NAME --version` | Prints the build and ends |
| `hadal-app-NAME --manifest FILE` | Writes the manifest and ends |
| `hadal-app-NAME --connect SOCKET` | Runs for the Hadal that opened the socket |

- **Manifest.** `hadal-app-NAME.hadal-app` is next to the program: a protobuf `AppFile`, which holds the app's hello and manifest. The program writes it from its own code, as a step of the build. Hadal reads it at start and runs no program for that. If it is missing or older than the program, Hadal has the program write it.
- **Start.** The first thing that needs the app starts it: opening a document, asking for an engine's version. The socket takes no process but the one Hadal started. What the program says it has must be what the file said, otherwise Hadal refuses it until Hadal is started again.
- **End.** The program ends when Hadal does, however Hadal ends, and its engines end with it: by a parent-death signal on Linux, a job object on Windows, and watching the parent on macOS.
- **No sandbox.** The program runs with the user's rights (ADR-062). Its engines are sandboxed as before.
- **Log.** What it writes to stderr goes to Hadal's log, at the level the line starts with.
- **Clashes.** An app that wants an id, shortcut, file type or port that is taken is left out, with a warning. Programs are taken in the order of their names. An app that a test links in comes before them.

## When a program stops working

Hadal keeps how each document came to be: its file and the commands and strokes since. It gives a new process the same steps, so the states are the same and undo works.

| What happens | What Hadal does |
| --- | --- |
| It ends while it runs a command | Starts it again and runs the command once more. If that fails too: an error, and the document is as it was |
| It does not answer for 5 s | Ends it. An error, and the document is as it was. The next use starts it again |
| It cannot start, or takes longer than 10 s to say what it is | An error, and the document is as it was. Undo still goes back, but the panels show the later state until the program is there again. The next tries wait 0.1 s and 0.2 s, and 60 s from the third failure on, as the engines' restart policy has it. Until then every use gets the error at once |
| It starts, but is not what its manifest said | An error, until Hadal is started again. It is not started again before that |
| It ends or hangs while an engine works | Starts it again and repeats the request, at most twice. Hadal asks every 2 s whether it is still there |
| It ends while nothing happens | The status bar shows its engines as down. The next use starts it again |
| It ends twice on the same document while that is brought back, or refuses a step | Gives that document up and says so. Its picture stays, the other documents work, and Undo tries again without the last edit |

After a restart Hadal says once that the edits are back. The window waits while a program answers or starts, so one that hangs can hold it for these times. An engine that hangs inside a living app is bounded by the app's own supervisor.

To check a program, give `abyss_hadal_app_conformance::Subject` the program, a document and some edits, in a test of the app's own repository.

## Version rules

The interface has a version of its own, `wire::VERSION`, apart from Hadal's.

- Hadal works with an app of the same major version or the one before. It refuses any other. There is only version 1 now, so code for two at once does not exist yet.
- Within a major version, only add: fields, message kinds, enum values. Raise the minor version with each addition.
- Never change, rename or remove anything, and never use a number again. That needs a new major version, with messages and a `.proto` file of its own.
- Hello, welcome and refused, with the shared memory in them, stay the same in every major version.
- Either side skips what it does not know. A new field that is missing reads as 0, empty or false. Where that would not mean "as before", make it `optional`. A request that the app does not know is answered with a failure.
- Do not add a new kind of answer to a request that exists: an older Hadal waits for the one it knows. New parts before that answer are fine: Hadal skips an unknown message and goes on waiting.

`tests/interface.rs` compares the messages with the record and fails on a change the rules forbid, so CI does too. After an addition, bring the record up to date:

```sh
HADAL_UPDATE_INTERFACE=1 cargo test -p abyss-hadal-app --test interface
```

It refuses to write a forbidden change. The same file goes to `AbyssinianSystems/Contracts` (`contracts/hadal-app-interface/v1/spec.proto`) in a pull request linked with the one here.

`tests/wire.rs` runs an app and Hadal at the two ends of a connection that removes fields and message kinds, or adds unknown ones, and expects everything else to work.

## Left open

- Fonts have no messages yet.
- Pausing a tab has a message. Hadal does not send it and an app does nothing with it yet.
- Hadal keeps every stroke of a document's history a second time, to give it to a new process.
- On macOS shared memory has no name, so it is passed to the program as a file descriptor. That is built and not tried: CI runs macOS only for a release.
- The other direction of trust: Hadal checks what an app sends and does not panic on it, but does not limit how much memory an app makes it use.
