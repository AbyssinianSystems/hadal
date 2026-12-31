# Design: the interface between Hadal and an app

Status: version 1.1, built 2026-12-31 (#310; 1.1 adds the kinds of file an app exports and an export's options, #346; 1.2 adds picking several rows of a list, #347). No app uses it yet: the stub is the first (#311), then Tyrian (#312). Decision: ADR-062. Contract: `hadal-app-interface` in `AbyssinianSystems/Contracts`, as a draft.

An app that is a program of its own exchanges messages with Hadal over a local connection. The messages carry everything that crosses `abyss_hadal_app::Link`, so Hadal cannot tell such an app from one that is linked in.

| Part | Where |
| --- | --- |
| The messages, as Rust types. The source | `crates/abyss-hadal-app/src/wire/messages.rs` |
| The same as a `.proto` file, and the record of every field there has been | `crates/abyss-hadal-app/interface/v1.proto` |
| Hadal's end: `wire::connect` gives a `Link` | `src/wire/host.rs` |
| The app's end: `wire::serve` puts a `Link` behind a connection | `src/wire/serve.rs` |
| What to do about a part the other side left out | `src/wire/convert.rs` |

What each message means is written at its type.

## Connection

- A frame is the message's length (4 bytes, lowest first) and the message as protobuf. At most 64 MiB.
- The app says hello with the version it speaks. Hadal answers with a welcome or a refusal that names both versions. After a welcome the app sends its manifest.
- Hadal numbers its requests and an answer carries the number back. Several can be under way. Requests to one engine are answered in order.
- Pixels, thumbnails and what an engine wants saved go through shared memory only. Hadal makes it: 300 slots of 256 KiB, two pictures of a 4K canvas. The app fills free slots and lists them in the message that is about them. Hadal copies them out and gives them back, also if it does not know the message.
- An edited picture comes as the tiles that changed. A stroke under the pointer comes as the points since the last time. A thumbnail comes once, until it changes. One that is larger than a slot is left out.
- What Hadal asks all the time comes with each state: which commands cannot run and why, and what a stroke would paint on. Drawing a menu sends nothing.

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

- Reading and writing image files through Hadal (`Images`), and fonts, have no messages yet. Tyrian needs the first (#312).
- Pausing a tab has a message. Hadal does not send it and an app does nothing with it yet.
- There are no time limits. An app that hangs is part of #311, and so are the sockets, starting the program, and passing the shared memory to it on macOS, where it has no name.
- A side ends the connection by dropping what it writes to. A socket split into two clones does not close that way and needs a real shutdown, or the app stays behind after Hadal quits (#311).
- `Link::open` cannot fail. If the app is gone, Hadal gets an empty document and logs why. The user should hear it (#311).
- What is wrong with a manifest by itself is refused with a sentence. A clash with Hadal or another app (id, shortcut, file type, port) still stops Hadal at start, as for a linked app. For a program it should not (#311).
- The other direction of trust: Hadal checks what an app sends and does not panic on it, but does not limit how much memory an app makes it use.
