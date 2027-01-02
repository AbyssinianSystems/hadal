# Scorecard: how ready Tyrian and Hadal are

Last reviewed 2027-01-02 for selections (Tyrian c95172b), the rest on 2026-12-31 at `main` 0dd451d (Tyrian a13f7df). What it answers: who can do real work with this today, what stops the others, and how fast it is. What is built is in `phase-0b-progress.md` and `phase-0c-progress.md`; this page starts from the user.

**Nobody can replace their current tool with it yet.** The nearest is somebody who paints with a mouse. No release has Tyrian in it: the newest, v0.2.0 of 2026-12-22, is older than Tyrian's place in the suite.

## How to read it

- Each kind of user has a list of jobs. A job counts 1 if it works, ½ if part of it does, 0 if not. The score is the share of jobs.
- "Works" needs evidence: a test, a measured run or a command in `hadal commands`.
- **Estimates:** which jobs are on a list, that they all weigh the same, and every "Real work today?" are judgement. No outside user has checked them. The score says how much is there, not how good it is, and one missing job can stop somebody at 75%.
- Read "Real work today?" before the score.
- A pen is not scored. On Windows pressure, tilt and rotation reach the brush as a beta (#385), but only a simulated pen has been tried, never a real one. Linux and macOS have no pen input. For somebody who paints with a pen, the painter's score does not hold.

| Kind of user | Real work today? | Score | What stops them first |
| --- | --- | --- | --- |
| Tyrian: painter, with a mouse | Partly: a painting from a blank canvas to a PNG | 79% (9½ of 12) | Cannot move what is painted by hand |
| Tyrian: photo retoucher | No | 63% (7½ of 12) | No tone or colour adjustments |
| Tyrian: compositor or designer | No | 58% (7 of 12) | No type, shadows or PSD files. Layers move by numbers only |
| Tyrian: automation | No | 69% (5½ of 8) | Tide refuses Tyrian |
| Hadal: somebody who installs it | No | 50% (6 of 12) | No build with an app in it |
| Hadal: pipeline author | No: stub files only | 75% (7½ of 10) | Workflows reach no real app |
| Hadal: builder of the next app | Partly: an app without a timeline or node graph | 70% (7 of 10) | No timeline |

## Tyrian

Main evidence: the test build ([tyrian#8](https://github.com/AbyssinianSystems/tyrian/issues/8)), run on 2026-12-31 on the desktop (see "Machines") at edb22a4.

- Everything on its list passed, and no bug was filed.
- 121 app tests passed. In a scripted run 254 of 255 checks passed. The other expected pigment mixing to change a grey mask, which it should not.
- With a real mouse in the window: paint, erase, add and reorder a layer, paint a mask, save, close, reopen. The PNG was the same, byte for byte, before and after reopening.
- Not done by hand: delete, hide, blend mode, opacity, and most of the Brush panel. Tests cover those. Not tried: a pen, another PC.

"Tests" below are `tests/app.rs` and `tests/saving.rs` in the `tyrian` repo, `crates/abyss-hadal-shell/tests/tyrian.rs`, and the raster port's conformance suite.

### Painter, with a mouse

| Job | Now | Evidence |
| --- | --- | --- |
| Start a blank canvas, 8 or 16 bit | Yes | Tests, test build |
| Paint and erase with every brush setting | Yes | Tests, test build |
| Smudge, and mix colours as pigment | Yes | Tests, test build |
| Add, group, reorder, hide, blend and clip layers | Yes | Tests, test build |
| Duplicate, merge and flatten layers | Yes | Buttons and commands. The tests compare the picture before and after. A layer that mixes with what is below merges only along with that |
| Lock a layer, or only its transparency | Yes | Buttons and commands. Tests |
| Work on several layers at once | Part | Select with Ctrl or Cmd and Shift, then move, delete, group, hide or merge. Opacity, blend mode and locks go one by one. Tests |
| Paint on masks | Yes | Tests, test build |
| Undo and redo everything | Yes | Tests, test build |
| Save, reopen, and lose no stroke in a crash | Yes | Tests, one of which kills Hadal while it paints |
| Have the paint keep up with the hand | Part | S1: about 1 of 300 moves took longer than 16.7 ms on the laptop. The desktop's window has not been measured |
| Keep a set of brushes and switch between them | Part | `brush.use` takes a brush as text. The window has no control for it |
| Pick up a colour from the canvas | No | No such command |
| Select, move or transform what is painted | Part | Commands move, scale, turn and flip a whole layer, by numbers. Tests. No handles for the mouse, no paint on a layer that is scaled or turned (#344), and what is selected cannot be moved by itself (#351) |
| Crop or resize the canvas | Yes | A drag with the crop tool, or commands by numbers. Tests |

### Photo retoucher

| Job | Now | Evidence |
| --- | --- | --- |
| Open a PNG, JPEG, TIFF or WebP | Yes | Tests, test build |
| Hide parts of a layer with a painted mask | Yes | Tests, test build |
| Paint corrections on a blended layer | Yes | Tests, test build |
| Undo, save and reopen | Yes | Tests, test build |
| See the photo's true colours | Part | Profiles are read and shown as sRGB. Wide-gamut screens wait for 0.2 (#180) |
| Export for delivery | Yes | PNG, JPEG, TIFF and WebP, with the document's colour profile. What a format cannot hold is converted and said, or refused. Tests |
| Work on a 24 MP photo without waiting | Part | S6 to S9 |
| Adjust tone and colour | No | The engine has levels and slope, offset, power. No command reaches them |
| Select an area | Yes | Rectangle, ellipse, freehand and polygon, with the mouse or by command. Add, subtract, intersect, invert, feather, grow and shrink. Tests. Not by colour (#352) |
| Clone or heal | No | No such command |
| Crop, straighten or resize | Part | A drag with the crop tool. Straighten and resize are commands, by numbers, and the layers that were there take no paint after those two (#344). Tests |
| Sharpen, blur or reduce noise | No | The engine has a box blur. No command reaches it |

### Compositor or designer

| Job | Now | Evidence |
| --- | --- | --- |
| Open a picture as a layer of a new document | Yes | Tests, test build |
| Group, blend and fade layers | Yes | Tests, test build. All blend modes have a name and a test |
| Mask and clip layers | Yes | Tests, test build |
| Duplicate, merge, lock and select several layers | Yes | As for the painter |
| Undo, save and reopen | Yes | Tests, test build |
| Fill with colours, gradients and shapes | Part | One flat colour per fill layer |
| Export for the web | Part | PNG, JPEG and WebP with a quality, at the document's size. Tests |
| Place a second picture in a document | Yes | A command, or a file dropped on the canvas (not on Wayland). The document keeps a copy. It lands in the middle, at its own size. Tests |
| Move, scale or turn a layer | Part | Commands, by numbers. Tests. No handles for the mouse (#344) |
| Cut out a subject | Part | A lasso drawn by hand, or a painted mask, and one turns into the other. Nothing finds the edge or the colour (#352). Tests |
| Set type | No | No such command |
| Add shadows and glows | No | Not built |
| Exchange files with Photoshop | No | Not built |

### Automation

| Job | Now | Evidence |
| --- | --- | --- |
| Run every edit without a window | Yes | Tests, test build |
| Find a bad file before anything runs | Yes | `hadal check`, tried on Tyrian's commands |
| Keep old files working | Yes | Command sets have versions (ADR-035). Tyrian's 1 and 2 run unchanged; no real upgrade step has been needed yet |
| Get the same pixels as in the window | Yes | Tests |
| Read and write the usual formats | Yes | PNG, JPEG, TIFF and WebP, both ways. Tests |
| Run over a folder with Tide | No | Tried: "unknown app `tyrian`" (#337) |
| Resize, convert or adjust in a batch | Part | Crop, resize and convert between formats as commands in a file. Tests. No adjustments, and no folders (#337) |
| Check an export against a policy | No | Policies read stub files only |

## Hadal

### Somebody who installs it

| Job | Now | Evidence |
| --- | --- | --- |
| Find a command: menus, palette, shortcuts | Yes | Tests, owner check 2026-12-20 |
| Arrange panels and keep the layout | Yes | Tests, owner check 2026-12-20 |
| Lose nothing in a crash | Yes | Tests kill the process. One test of the offer to recover is flaky (#303) |
| Pan and zoom a huge image smoothly | Yes | S3 |
| Choose the graphics card or the processor | Yes | Tests (ADR-049) |
| Download a build | Part | v0.2.0 has archives for three systems, without an app |
| Learn it from a guide | Part | Two guides, both about the shell. None about Tyrian |
| Install it, signed | No | No installer, nothing signed (ADR-032) |
| Get updates | No | Not decided (#316) |
| Change a shortcut | No | No such command or setting |
| Use a screen reader | No | iced 0.14 has no accessibility support. By keyboard alone the palette reaches the commands, but buttons take no focus |
| Use a second window or screen | No | Not built (#68, #313) |

### Pipeline author

| Job | Now | Evidence |
| --- | --- | --- |
| Describe a batch as text and see the plan first | Yes | `tide` tests `plan.rs` |
| Run only what changed | Yes | `plan.rs` |
| Stop for an approval | Yes | `gate.rs` |
| Queue work and carry on after a crash | Yes | `queue.rs`. Two of its tests are flaky on Windows (#319, #334) |
| Start on new files in a folder | Yes | `queue.rs`, the 0c gate |
| Pick files by rating or tag | Yes | `plan.rs`, source `remora` |
| Drive Hadal from another program | Yes | `hadal serve`, JSON replies (ADR-028) |
| Refuse an export that breaks a rule | Part | Size, bytes and format, of stub files |
| Use a real app in a step | No | `KNOWN_APPS` in Tide is the stub (#337) |
| Make one output from several inputs | No | #36 |

### Builder of the next app

| Job | Now | Evidence |
| --- | --- | --- |
| Run an engine behind a port, in its own process | Yes | Three ports do |
| Prove an engine right with a conformance suite | Yes | Three suites |
| Get palette, forms, recipes and headless runs from typed commands | Yes | Tyrian does |
| Get saving, undo and crash recovery from the shell | Yes | Tyrian does |
| Use a shared canvas and colour controls | Yes | Tyrian does |
| Run the app as its own program | Yes | Tyrian, Moray and the stub do (ADR-062, #312) |
| Describe panels without changing the shell | Yes | Tyrian's Layers and the stub's Properties do (#309). Three places: Properties, Layers, Canvas |
| Use a timeline | No | #24. Moray lists its clips in the Layers panel until then, and has no playback |
| Use a node graph | No | #25 |
| Offer the app in workflows | No | Tide's list of apps is fixed in its code (#337) |

## Gaps, ranked

By how many kinds of user a gap stops, then by how early in their work. The order is a judgement. There are no hours: nothing here has been estimated.

### Tyrian

| # | Gap | Stops | Issue |
| --- | --- | --- | --- |
| T1 | Move, scale and turn layers with the mouse, and paint on them after. The commands are there | Painter, compositor | #344 |
| T2 | Move, copy and paste what is selected, and select by colour. Areas can be selected | Painter, retoucher, compositor | #351, #352 |
| T4 | Adjust tone and colour, as layers. The engine has the first few | Retoucher, automation | #190 |
| T6 | Tyrian in Tide workflows, policies included | Automation, and the Phase 1 gate (#20) | #337 |
| T8 | Clone and heal brushes. #197 has the engine part of cloning only | Retoucher | No issue |
| T9 | Slow PNG export (S8) and slow layer edits on large photos (S7) | Retoucher | No issue |
| T10 | Sharpen, blur, reduce noise | Retoucher | #191 |
| T11 | Type | Compositor | No issue |
| T12 | Colour picker on the canvas, and a brush library | Painter, a detour each time | No issue |
| T13 | Gradients, shadows and glows | Compositor | #195, #193 |
| T14 | PSD files | Compositor | #34 |

Not ranked: pen pressure and tilt, a beta on Windows since #385. It leaves beta when somebody has painted with a real pen.

### Hadal

| # | Gap | Stops | Issue |
| --- | --- | --- | --- |
| H2 | Workflows with a real app and real files | Pipeline author | #337 |
| H3 | A release with an app in it, then a way to install and update it | Anybody outside the project | #316, #317 |
| H4 | Accessibility | Everybody who needs it, completely | #35 |
| H5 | A guide to Tyrian | Anybody new | No issue |
| H6 | The timeline widget | Moray | #24 |
| H7 | One output from several inputs | Pipeline author | #36 |
| H8 | Second windows | Anybody with two screens | #68, #313 |
| H9 | Shortcuts that can be changed | A detour | No issue |
| H10 | Flaky tests around recovery and the queue. The cause is not known, so a fault in Hadal is not ruled out | Trust in "loses nothing" | #303, #319, #334 |
| H11 | Autosave | Few: the crash journal covers most of it | #216 |

## Speed

Status: **met**, **over**, **unclear** (measured, but not enough to say), or **not measured**. A target in *italics* is Claude's proposal, not yet confirmed. "Limit" means that the target is in `speed-limits.md` (approved, untested), with the numbers on the weak machine. The numbers and statuses here are from the machines named in each row.

The other targets are from `design-engine-ports.md` (3.6).

| Id | What | Target | Last number | Where and when | Status |
| --- | --- | --- | --- | --- | --- |
| S1 | Mouse move to the frame that shows the paint: soft 250 px brush, 5 layers, 3840 x 2160 | [Limit](speed-limits.md) | p50 7.0, p95 7.1, p99 7.9, max 20.0 ms. 18 of 4800 moves over | Laptop, 2026-12-31, d2d0254, 16 runs of `hadal --bench-paint` | Met at p99, single moves over |
| S2 | The same without the window | [Limit](speed-limits.md) | p50 3.1, p95 5.3, p99 6.2 ms | Laptop, device Automatic, 2026-12-31, 278b0dc | Met |
| S3 | Pan and zoom, 100 MP | [Limit](speed-limits.md) | p99 17.7 to 21.3 ms, six runs. Two hitches, of 62 and 417 ms | Desktop, 2026-12-19, archive PR #12, `hadal --bench` | Met, but see #145 |
| S4 | Slider preview, engine only: 5 layers, 33 MP, shown at 3840 x 2160 | [Limit](speed-limits.md) | Desktop 10 (CPU), 21 (GPU). Laptop 23 (CPU), 31 (GPU). Medians | 2026-12-23 and 2026-12-24, `layers_bench` | Met |
| S5 | The same bench, hard cases at 3840 x 2160 | [Limit](speed-limits.md) | 20 px blur over 5 layers: desktop 120 (CPU), 28 (GPU); laptop 84 (CPU), 46 (GPU). Turned layer: laptop 97 (CPU), 39 (GPU). Medians | As S4 | Over on the CPU |
| S6 | Open a 24 MP JPEG or PNG | [Limit](speed-limits.md) | 310 and 331 ms (12 MP JPEG: 159) | Cloud, 2026-12-31, 0dd451d, 5 runs | Met |
| S7 | Change a layer's opacity in a photo, whole command | [Limit](speed-limits.md) | 24 MP: 85 to 92 ms. 12 MP: 47 | Cloud, as S6 | Over at 24 MP |
| S8 | Export a 24 MP photo as PNG | [Limit](speed-limits.md) | 4.3 s (12 MP: 2.3) | Cloud, 2026-12-31, 0dd451d, 3 runs | Over |
| S9 | Save as `.tyr`, then open it, 24 MP | [Limit](speed-limits.md) | Save 15 ms (65 from a PNG), open 304 to 340 ms | Cloud, as S6 | Met |
| S10 | Open a document with 3,000 strokes, 4096 x 4096 | [Limit](speed-limits.md) | 0.7 s. Painting them again would take 9.9 s | Cloud, before 2026-12-30, ADR-063 | Met |
| S11 | First canvas after start | *≤ 50 ms* | 5 ms once the engine is warm. Warming up took 3.1 s, and a canvas opened earlier waits for the rest | Desktop, 2026-12-30, one run (#297) | Unclear |
| S12 | Small message to an engine and back | p99 < 1 ms | 0.31 and 0.32 ms | Desktop, 2026-12-22, e0b9372, debug build | Met |
| S13 | Start Hadal to a window that can be used | [Limit](speed-limits.md) | | | Not measured |
| S14 | Memory with a 24 MP photo and 5 layers | [Limit](speed-limits.md) | 1407 to 1612 MB | Laptop, 2026-12-31, 70a005e, 5 runs each on the card and the CPU | Met |
| S15 | Batch export | Within 10% of in-process | | Needs a real batch (#337) | Not measured |
| S16 | Engine restart, document back | < 2 s | | Tests check the pixels, not the time | Not measured |

How S6 to S9 were measured: `hadal serve` with the engine on the CPU, its default without a window, and one `hadal send` per command, timed from outside. That adds about 5 ms. Numbers are medians, in a 1280 x 800 view. The photos are generated (waves and noise), so real ones will compress differently. The one-minute load was 0.25 to 0.42 on 4 processors before and after the runs.

### Second looks

- **S7 does not fit S4.** The engine alone shows a 33 MP document at 1920 x 1080 in 12 ms on the same kind of cloud machine, but one opacity change in Hadal took 85 ms or more at 24 MP. Nobody has looked for the reason.
- **S8 depends on the picture.** The same export of one flat colour took 0.5 s, so most of the time is probably compression. Not profiled.
- **S1 is one laptop.** The log named the graphics card for the engine in all 16 runs, and never says what draws the window.
- No number here is from an AMD, Intel or Apple graphics card, and none of Tyrian's is from macOS.

### Machines

| Name | What it is |
| --- | --- |
| Desktop | The owner's: Windows 11, Core Ultra 7 265F (20 cores), RTX 5060 Ti |
| Laptop | Fedora 45, Ryzen 5 3600 (12 threads), GTX 1660 Ti mobile, NVIDIA driver 620.85.02. Background load was 2.4 to 5.2 in S4 and S5, and not noted in S1 and S2 |
| Cloud | Linux container, 4 virtual CPUs of a shared 2.3 GHz Xeon, no graphics card. Another machine of the same kind can differ by 20% |

## Keeping it honest

- When a pull request closes a gap or changes a job's answer, change its row, the score and the date at the top in that pull request.
- Give each number its date, commit, machine and number of runs. Do not measure on a loaded machine. If you had to, write the load beside the number.
- Do not raise a job to "yes" because the engine can do it. A user has to reach it.
- Mark what is guessed. Replace a guess when somebody outside the project has tried it.
- A kind of user is added when an app for them exists.

The shape comes from [photocraft](https://github.com/storytold/photocraft)'s roadmap, gaps and scorecard pages. The text and the numbers are our own.
