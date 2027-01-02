# Speed limits on a weak machine

**Status: approved by Rihoj on 2026-12-31, untested** ([#384](https://github.com/AbyssinianSystems/hadal/issues/384)). The limits and rules below apply. Untested means that nobody has worked with Hadal on weak hardware to find out whether a limit feels fast enough, and that no integrated graphics has been measured. This holds for every limit here, also where the last number says "met". A limit loses the mark one by one, with a line in "Changes" that says who tried it, on what.

A check that compares a build with the one before it lets small slowdowns add up, each one passing. These limits do not move with the build. They come from what a person notices, not from what Hadal reaches today, so some are over from the start.

## The machine

The owner's laptop: Fedora 45, Ryzen 5 3600, GTX 1660 Ti mobile (NVIDIA driver 620.85.02), 62 GiB of memory, screen at 1920 x 1080 and 144 Hz. It is measured in two ways:

| Way | How | Stands for |
| --- | --- | --- |
| Card | Everything on the machine, engine on the 1660 Ti | A gaming laptop some years old |
| Two cores | `taskset -c 0-3`, engine on the CPU with 4 threads | The processor of a small office laptop, at best: clock, cache, memory and disk are still this machine's |

What it does not stand for: integrated graphics, AMD, Intel or Apple cards, 8 GB of memory, a 60 Hz screen, Windows or macOS. No machine with integrated graphics has been measured. Until one has, nothing here says that Hadal is fast enough on it.

## The limits

The ids are those of the speed table in `scorecard.md`, which has the numbers of other machines. "Over" and "met" are for the last number on this machine.

### Felt on every move

| Id | What | Limit | Card | Two cores |
| --- | --- | --- | --- | --- |
| S1 | Mouse move to the frame that shows the paint: soft 250 px brush, layer 3 of 5, 3840 x 2160 | p99 ≤ 16.7 ms | 7.9, max 20.0, 18 of 4800 moves over (2026-12-31, d2d0254, 16 runs). Met | Not measured |
| S2 | The same without the window | p99 ≤ 8 ms | 6.2 (2026-12-31, 278b0dc, 12 runs), was 3.8: small strokes now run on the CPU, so that fewer come late in the window (#396). Met | Not measured. 4.4 on all 12 threads |
| S20 | S2 with a soft selection over the whole stroke, brush of 500 px | p99 ≤ 8 ms | 8.5 (2027-01-02, 5c23b73, 12 runs: 8.0 to 9.5). **Over** | Not measured |
| S3 | Pan and zoom a 100 MP image, time between frames | p99 < 25 ms | Not measured | Not measured |
| S4 | Slider on layer 2 of 5, 33 MP, engine only | median ≤ 50 ms, shown at 3840 x 2160 on the card and 1920 x 1080 on two cores | 31 (2026-12-24, 99312ec). Met | 16 (2026-12-31, 70a005e). Met. At 3840 x 2160: 63 |
| S5a | 5 layers under a 20 px blur, 3840 x 2160, engine only | median ≤ 50 ms, on the card | 46 (2026-12-24, 99312ec). Met, barely | No limit: 131 |
| S5b | Turning one of 5 layers (cubic), 33 MP, engine only, shown as in S4 | median ≤ 50 ms | 39 (2026-12-24, 99312ec). Met | 66 (2026-12-31, 70a005e). **Over** |
| S7 | Change a layer's opacity in a 24 MP photo, whole command | median ≤ 50 ms | 103. **Over** | 123. **Over** |

### Waited for

Medians of 5 runs, 2026-12-31, 70a005e. They include about 5 ms for sending the command. Load 0.9 to 1.4 before each set.

| Id | What | Limit | Card | Two cores |
| --- | --- | --- | --- | --- |
| S6 | Open a 24 MP PNG | ≤ 1 s | 593 ms. Met | 596 ms. Met |
| S8 | Export it as PNG | ≤ 2 s | 2.21 s. **Over** | 2.22 s. **Over** |
| S9a | Save it as `.tyr` | ≤ 250 ms | 93 ms. Met | 92 ms. Met |
| S9b | Open that `.tyr` | ≤ 1 s | 729 ms. Met | 584 ms. Met |
| S10 | Open a document with 3,000 strokes, 4096 x 4096 | ≤ 1 s | 1.04 s. **Over** | 1.07 s. **Over** |
| S13 | Start Hadal to a window that can be used | ≤ 2 s | Not measured, no command yet | Not measured |
| S14 | Memory with a 24 MP photo and 5 layers, without the card's own | ≤ 2048 MB | 1407 MB. Met | 1593 MB. Met |
| S17 | New 1920 x 1080 canvas, engine running | ≤ 100 ms | 76 ms. Met | 71 ms. Met |
| S18 | New 1920 x 1080 canvas, engine not started | ≤ 500 ms | 480 ms. Met, barely | 102 ms. Met |
| S19 | Place a 24 MP PNG as a layer of a 24 MP photo | ≤ 1 s | 699 ms (9689a32). Met | 697 ms (9689a32). Met |
| S21 | Select an ellipse on a 24 MP photo, or feather it by 50 px, until the outline is there | ≤ 100 ms each | 27 and 37 ms (5c23b73). Met | 50 and 86 ms (5c23b73). Met |

### Why these numbers

- **16.7 ms** is one frame at 60 Hz. **S2** gets half of it, so the window has the other half. With 16.7 for both, S2 could use up the whole frame and still pass.
- **50 ms** is the preview budget of `design-engine-ports.md`, 3.6. That one asks for p99. Here it is the median, because the bench prints a median and a worst.
- **S3** is the line Rihoj approved on 2026-12-20 for the desktop, on a 60 Hz screen.
- **The rest** are Claude's proposals, approved with the others. S6, S8, S9b, S10, S13 and S14 come from the scorecard. S9a is tighter than its 1 s there, which left ten times today's time as room. S17 and S18 are new.
- **S19** came with #348, chosen before it was measured: placing a picture reads and shows as much as opening it (S6). Claude's proposal, not confirmed yet.
- **S20** comes with #349, chosen before it was measured: painting inside a selection gets no more time than painting without one. Claude's proposal, not confirmed yet. On the laptop the same 500 px brush without a selection takes 6.6, so the selection adds about 2 ms to the slowest moves, and 0.4 to a usual one.
- **S21** comes with #349, chosen before it was measured: selecting is one click, and 100 ms is as long as that can take and still feel like an answer. Claude's proposal, not confirmed yet.

## The rules

1. **A new feature brings its own limit.** If a person can feel how fast it is, its pull request adds a row here: what is measured, the limit, a number from this machine and the command. The limit is chosen before the feature is measured.
2. **No limit gets looser without Rihoj's yes.** Looser also means: a row removed, an easier document, a milder statistic, or a faster machine. Rihoj's yes goes in "Changes" below, with the date and the reason. Making a limit tighter needs a yes too, since it binds later work.
3. **A new feature does not take room from an old one.** If it pushes a row over its limit, there are three ways out: make it faster, keep it switched off, or ask Rihoj, with the number before and after and what the feature is worth.
4. **Using up room is said out loud.** A pull request that uses 10% of a limit or more, say 5 ms of 50, says so and updates the number here, also when it still passes.
5. **A row that is over today may not get worse.** It gets an issue. Open: S5b #390, S7 #387, S8 #388, S10 #389, S20 #413.
6. **A number has its date, commit and way of running.** "Not measured" is never read as met.

Nothing here runs in CI or blocks a merge: GitHub's machines have no graphics card and vary too much. Measure the rows a change can affect before it merges, and all of them before Rihoj cuts a release branch.

## How to measure

On the laptop, plugged in, with a load below 1.5 and nothing else running. Build first:

```
cargo build --release -p abyss-hadal-shell -p abyss-hadal-adapter-image
scripts/build-apps --release
cargo build --release -p raster-engine --example layers_bench
```

| Rows | Card | Two cores |
| --- | --- | --- |
| S6 to S10, S14, S17 to S19, S21 | `scripts/measure-limits --runs 5` | `taskset -c 0-3 scripts/measure-limits --device cpu --threads 4 --runs 5` |
| S4, S5a, S5b | `target/release/examples/layers_bench --runs 20 --gpu 0` | `taskset -c 0-3 target/release/examples/layers_bench --runs 20 --threads 4` |
| S1, S2, S20 | `target/release/hadal --bench-paint` | No command that also holds the engine to the CPU yet |
| S3 | `target/release/hadal --bench` | `taskset -c 0-3 target/release/hadal --bench`. The card still draws the window |

S1, S2, S3 and S20 need the screen on and unlocked.

## Second looks

- **After a pause the card is slower than the table says.** It saves power after a few seconds without work, and the first change after that took 266 to 395 ms instead of about 80 (2027-01-02, 24 MP, 3 s of pause, every time). The CPU has no such wait. No row has a pause in it yet (#414).
- **S1 may be flattered by the screen.** Its median of 6.8 to 6.9 ms is one frame at 144 Hz, which the screen was set to on 2026-12-31. If the frame rate sets the time, a 60 Hz screen gives a higher number. Not tested.
- **S8 depends on the picture.** The photo is generated. On the cloud machine an earlier one took 4.3 s and this one 2.3 s, on different commits. A real photo may be slower. The numbers of `measure-limits` do not compare with the older ones in the scorecard.
- **Most waits barely change between 12 threads and 4, or with the card.** So better hardware will not fix the rows that are over. Where the time goes has not been looked into.
- **Moray has no rows.** Its port has numbers from the cloud (`design-video-port.md`), where a jump takes 127 ms at 1080p. The app's first pull request that shows a timeline adds them.

## Changes

| Date | Row | From, to | Why | Approved |
| --- | --- | --- | --- | --- |
| 2026-12-31 | All | First version, untested | #384 | Rihoj, 2026-12-31 |
