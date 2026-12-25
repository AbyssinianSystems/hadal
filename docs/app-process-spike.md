# Apps as programs of their own: results

Measured 2026-12-25 for issue #276 with `spikes/app-process`. It is a throwaway test and settles no design. The decision that replaces ADR-003 comes after it.

The test starts Tyrian's real app crate as its own program, with the real raster engine as a third program behind it. Hadal sends it pointer moves over a local socket. The app answers with the tiles that changed, through shared memory. "Inside hadal" runs the same code on a thread in hadal, as today.

## Does it work?

| Question | Answer |
| --- | --- |
| Is painting still fast enough? | Yes. A brush move takes 0.4 ms (Windows) to 0.8 ms (Linux) longer (p99), inside the 3 ms that `design-engine-ports.md` 3.6 allows. One run on an overloaded machine went over it |
| Does one app's crash leave the others alone? | Yes, on both systems. Hadal noticed within one update of the window and kept the last picture |
| Can an app built against older messages still work? | Yes with protobuf, and with JSON or MessagePack under two extra rules. Not with postcard, which the engines use |
| What gets slower? | Changes to the whole canvas at once: typically 5 ms (Windows) to 11 ms (Linux) longer at 3840 x 2160 |

## Pointer move to new picture

Milliseconds from a pointer move until hadal holds the new tiles, on GitHub's build machines (4 threads). 5 rounds each way, in turns, at 120 moves a second.

| System | Drag | Inside hadal, p50 / p95 / p99 | Own program, p50 / p95 / p99 | Longer by |
| --- | --- | --- | --- | --- |
| Windows | Brush | 0.71 / 1.10 / 1.65 | 0.75 / 1.22 / 2.03 | +0.05 / +0.12 / +0.39 |
| Windows, every core busy | Brush | 0.81 / 1.25 / 1.83 | 0.93 / 1.53 / 2.39 | +0.12 / +0.28 / +0.56 |
| Linux | Brush | 1.49 / 2.47 / 2.87 | 1.71 / 2.80 / 3.65 | +0.22 / +0.32 / +0.78 |
| Linux, every core busy | Brush | 3.99 / 7.98 / 10.97 | 4.70 / 8.90 / 10.88 | +0.71 / +0.92 / -0.09 |
| Windows | Layer opacity | 21.85 / 25.06 / 29.25 | 27.22 / 35.88 / 40.78 | +5.38 / +10.83 / +11.53 |
| Windows, every core busy | Layer opacity | 27.87 / 48.39 / 56.27 | 30.99 / 56.48 / 68.65 | +3.13 / +8.09 / +12.38 |
| Linux | Layer opacity | 33.72 / 40.72 / 43.93 | 44.75 / 47.16 / 51.43 | +11.03 / +6.44 / +7.49 |
| Linux, every core busy | Layer opacity | 68.41 / 89.36 / 99.39 | 85.92 / 104.79 / 109.69 | +17.51 / +15.43 / +10.30 |

600 brush moves and 150 opacity moves each way per row, so p99 rests on a few moves. Runs differ: other Linux runs, one of them on a slower cloud machine, gave +0.09 to +0.46 ms (brush, p50) and +14 to +19 ms (opacity, p50). The worst p99 for the brush was +3.45 ms, over the budget, on the cloud machine with every core busy.

- "Brush" is a 60 px stroke on the third of five layers. Tyrian does not paint yet (#266), so the test makes the raster port calls it will make. "Layer opacity" is Tyrian's own `tyrian.set_layer_opacity` command, and changes all 135 tiles.
- Drawing comes on top and is the same code either way. On Linux with software drawing it adds about 14 ms to a brush move and 47 ms to an opacity move, and the difference between the two ways stays the same size. On Windows the software driver needs about 740 ms for a brush move, so the table is without drawing on both.
- For the opacity drag, copying 135 tiles (34 MB) out of the shared memory took 3.6 ms on Windows and 6.0 ms on Linux. More than half of that copy is asking the system for fresh memory (measured on the cloud machine), which reusing buffers would save. The app copying them in is part of the rest, not measured apart.
- An app's program says hello 1 to 9 ms after its start (up to 0.1 s with every core busy). Its first picture comes about as soon as inside hadal, 0.4 to 0.7 s on an idle machine, because the engine takes most of that.

## Two apps in one window, one killed

Tyrian and the stub app (app 0) side by side in one iced window, each in its own program. After 4 seconds the test kills Tyrian's program, and the stub app has 4 more seconds to work.

| | Windows | Linux |
| --- | --- | --- |
| Hadal noticed after | 13 ms | 23 ms |
| Tyrian's pictures before / after | 16 / 0 | 54 / 0 |
| Stub app's pictures before / after | 17 / 24 | 206 / 250 |
| Longest time the window stood still after the kill | 831 ms, one frame of the software driver (810 ms before) | 31 ms |

- The dead app's engines ended with it. The other way round, killing hadal ended both apps and their engines (checked by hand on Linux).
- While both worked, the apps competed for the processor: the stub app once waited 0.4 s on Linux while Tyrian redrew its whole canvas. That ended with Tyrian. Separate programs do not share out the processor.
- A killed app leaves its working folder behind, as a crash of hadal does today. Something has to offer what is in it again.

## Messages from another version

What happens when one side was built before a change:

| Change | postcard | JSON | MessagePack, with names | protobuf |
| --- | --- | --- | --- | --- |
| New field, either side older | refused | works | works | works |
| New kind of message, old side reads | refused | refused | refused | skipped |
| Number made wider, 32 to 64 bits | works | works | works | works |
| Field renamed | works | **wrong values, no error** | **wrong values, no error** | works |

Then for real: a Tyrian program built without three fields and one kind of message, under a hadal that has them.

| Format | Result |
| --- | --- |
| postcard | Does not start: hadal cannot read its hello |
| JSON, MessagePack | Works, 11 of 11 pictures, because the test skips a message it cannot read |
| protobuf | Works, 11 of 11 pictures |

- The table shows postcard without its guard. `port-harness` compares a hash of all message types first, so it refuses even the changes marked "works".
- JSON and MessagePack need two rules: never rename a field, and skip unknown messages. Skipping also hides damaged ones. Protobuf numbers its fields, so it needs one rule: never reuse a number.
- The format costs next to nothing: 0.2 to 0.9 µs for a pointer move, 3 to 26 µs for a picture of 135 tiles. Protobuf takes 0.2 and 7 to 9 µs.
- The Rust types can stay the source for protobuf (`prost` derives it from them). ADR-001 already names protobuf for messages that cross a repo line.

## What to settle in the decision

- **What an app's program contains.** Here each app has its own copy of `abyss-hadal-core` (commands, history, saving) and of the engine clients, 11 MB on Linux without debug data. A fix in that code reaches an app only when the app is built again. "One patch, one release" holds only for what stays in hadal.
- **Who draws panels.** The test moves the canvas only. An app's panels have to be described in messages, or drawn by the app and sent as pictures.
- **Fewer copies.** The app gets tiles from its engine and copies them on to hadal. The engine could write to memory shared with hadal directly.

## Not tested

- A real graphics card, and the time from a real mouse to a real screen
- Panels, keyboard focus, menus and dragging tabs between windows
- An app that hangs instead of dying
- A sandbox around the app. The engines keep theirs
- Memory use, and more than two apps
- macOS

## Run it

```text
cd spikes/app-process
cargo build --release
target/release/app-process bench [--load] [--no-draw]
target/release/app-process formats
target/release/app-process window [--shots DIR]
```

`window` is for trying by hand: move the pointer over an app to use it, and press Kill to end its program. With `--shots` it runs the test above by itself.
