# Raster and brush engine: scope and build order

Status: the port (step 2) is built. The brush engine (step 4) is built for CPU and GPU, and has not run on a graphics card. The layer engine (step 3) runs on the CPU and on the GPU; what is left of issue #188 is under "Left to do". Decision: `adr/ADR-047-own-raster-engine.md`. Port contract: `design-raster-port.md`.

## What replaces what

GEGL 0.4.72, built with the options in the `tyrian` repo's `spikes/engine`, lists 241 operations.

| Group | Count | What happens |
| --- | --- | --- |
| Editor operations | 205 | Built, in the ten batches below |
| File loaders and savers | 18 | Left out: the image codec port owns files |
| Internals | 18 | Left out: they move buffers, convert formats or run other operations |

An operation counts as done when a user can reach the same result, not when a function has the same name. Several GEGL names may become one command with an option: all scaling and rotating is one transform, for example.

## Build order

All of it is Tyrian 0.1.

| Step | Contents |
| --- | --- |
| 1. GPU check | Done, also on NVIDIA cards in Windows and Linux: the GPU works inside the sandbox, and how kernels are written is settled (`gpu-sandbox.md`, ADR-050, ADR-054) |
| 2. Port | Built (`tyrian` issue #3): messages, limits, device list and choice, conformance suite, strokes |
| 3. Layer engine | Built for CPU and GPU, see "The layer engine": tile store, pixel and adjustment layers, groups, masks, opacity, clipping, batch 1, smaller layer copies for zoomed-out views |
| 4. Brush engine | Built for CPU and GPU, see "The brush engine" |
| 5. Selections and filters | Batch 2, selections and fills with one colour are built in the engine and the port. Next: batches 3 to 10, in order |
| 6. Paint simulation | See "Paint simulation" |

Batch 1 also holds what GEGL lacks or gets wrong: multiply, linear burn, hue, saturation, color, luminosity, overlay and soft light. They follow the W3C formulas, and linear burn is base + source - 1. Batch 3 also holds per-channel curves.

## The layer engine

Crate `raster-engine`, whose only dependencies are for the GPU (feature `wgpu`, on by default). `abyss-hadal-adapter-raster` puts it behind the port. Decision: `adr/ADR-052-layer-engine-on-the-cpu.md`.

- A document is a tree of layers and the tiles painted on them. The tree becomes a list of steps, and each 256 px canvas tile runs the list on its own.
- The engine starts no threads, but for selections. The adapter renders as many tiles at once as the user allows.
- Pixels are premultiplied `f32` while it works. The loops run on blocks of 64 pixels, channel by channel, with AVX2 where the processor has it and the same results where it does not.
- An operation that reads past its pixel takes what is below from a cache of whole tiles, so neighbours do not work it out twice.
- What is below a layer that keeps changing is kept too, from the second change in a row (`adr/ADR-057-keep-what-is-below-a-changing-layer.md`).
- Where nothing reads past its pixel, the CPU works through a tile four rows at a time, so the pictures in use fit in the first cache. Each thread uses the memory of finished pictures again.
- Previews use smaller copies of each layer, made when first needed. In 16 bits, a value exactly between two steps goes to the lower one, on the CPU and on every GPU. Copies and cache share a limit: 2 GiB for all documents of an adapter.

### Kernels

Decision: `adr/ADR-054-one-text-for-pixel-formulas.md`.

| Where | What |
| --- | --- |
| `kernels.rs` | The interface: one function per operation |
| `formulas.rs` | Formulas for a single pixel, written once. A macro makes both the Rust and the WGSL |
| `blend.rs` | The table of blend modes and the formula each runs |
| `place.rs` | Which pixels of a transformed layer a block of the canvas is made from. Decided once, for both devices |
| `cpu.rs`, `paint.rs`, `op.rs` | The CPU's loops |
| `gpu/kernels.wgsl`, `gpu/blur.wgsl` | The GPU's loops |
| `compare.rs` | Tests: every operation on both, then random documents on both |

To add an operation:

1. If it needs only its own pixel, write it in `formulas.rs`. Otherwise write it in WGSL and in Rust.
2. Add it to `Kernels`, or to the operations it already runs, on both sides.
3. Add it to `operations` in `compare.rs`, and to the port's conformance suite. The suite is what finds a wrong formula, since both sides share it.

### On the GPU

- The same steps run in the same order as on the CPU. A tile's kernels go to the GPU together, and the finished tile comes back to main memory.
- Written tiles stay in main memory. The GPU keeps copies of those in use, the smaller copies and what lies under blurs, up to 1 GiB for all documents of an adapter. A document that needs more is slower.
- It gives the same pixels tile by tile as in one pass, bit for bit on one device. Against the CPU it keeps the port's tolerances.
- A blur adds up 16 pixels at a time where it can, so a window 1,001 pixels wide takes about 100 reads each way, not 1,001.
- Before use, a GPU has to composite a small document as the CPU does. One that fails is not used.
- Graphics drivers stay loaded from the first device listing until the process ends. NVIDIA's for Linux stops loading after about 20 times in one process (#237). Each listing still asks the system again.
- Anything that goes wrong on the GPU, running out of its memory included, counts as losing it. The host then goes on with the CPU and says so.
- Graphics drivers that only compute on the CPU are not offered to users: here one took 14 times as long as our own CPU code. The tests use them.

### Batch 1

How each operation is reached:

| Operations | Reached through |
| --- | --- |
| Blend modes, `add`, `subtract`, `multiply`, `divide`, `soft-light` | `BlendMode` |
| `src`, `dst`, `src-over`, `dst-over`, `src-in`, `dst-in`, `src-out`, `dst-out`, `src-atop`, `dst-atop`, `xor`, `plus` | `Composite`; `dst` is a hidden layer |
| `clear` | A transparent fill layer with `Composite::Copy` |
| `layer`, `mix`, `opacity` | A layer with offset, opacity and mask |
| `color` | A fill layer |
| `gamma` | Slope, offset, power |
| `alpha-clip` | An operation of that name |
| `crop` | A mask |
| `piecewise-blend` | Layers with masks that follow brightness. By our reading of its name; not compared |
| `weighted-blend` | Not built: no public definition checked yet |

These are port features. Commands for them come with the editor (`tyrian` issue #4). Results are compared with the W3C formulas through the port's reference, not yet with GEGL's reference images.

### Batch 2

Decision: `adr/ADR-058-transforms-belong-to-the-layer.md`. A transform is part of where a pixel layer or a painted mask is, so the painted pixels never change.

| Operations | Reached through |
| --- | --- |
| `translate` | The layer's `offset`. By parts of a pixel: `transform` |
| `scale-ratio`, `scale-size`, `scale-size-keepaspect`, `rotate`, `rotate-on-center`, `reflect`, `shear`, `transform` | `transform`: one matrix, perspective included |
| `tile` | `repeat` |
| `border-align`, `pack`, `reset-origin` | `offset`. The app works it out from the sizes of the layers |

Tyrian's commands for `translate`, `scale-ratio`, `scale-size-keepaspect`, `rotate`, `rotate-on-center` and `reflect` are `tyrian.move_layer_by`, `tyrian.scale_layer`, `tyrian.rotate_layer` and `tyrian.flip_layer` (#340). They take factors and a point to turn around, not a size in pixels or the layer's middle. The others have no command yet (#344).

- Canvas pixels are worked out from the pixels of the layer around them, in blocks that take one job each. Finished tiles are cached, so a slider elsewhere does not transform the layer again.
- Up to half size it reads the layer itself, with a filter as wide as the picture shrinks. Below that it reads smaller copies.
- In perspective, each block of 32 pixels picks its own copy.

Compared with GEGL 0.4.48, output only, on random pixels in linear light. The test `gegl.rs` keeps nine of the results that match; the rest was compared once, on 2026-12-23.

| | Result |
| --- | --- |
| Nearest and Linear: translate, scale, rotate, shear, perspective; tile | The same within 0.0001, edges included |
| Cubic | Differs by up to 0.26. GEGL's softens even a picture that is only mirrored, ours does not |
| Linear, when shrinking to between half and full size, and when slanting | Differs, by 0.38 at most in a scale to 0.7: ours averages, GEGL's does not |
| Nearest, half a pixel exactly between two | We take the later one, GEGL the earlier |
| `rotate-on-center` | The same, but GEGL also moves the result so that it starts at 0, 0 |

`border-align`, `pack` and `reset-origin` were not compared: they only move whole pixels.

Limits:

- A brush cannot paint on a transformed or repeated layer. The transform has to be applied to the pixels first.
- A small pattern repeated up to a horizon looks coarse close to it.
- Squashing one way by more than 8 to 1 softens the other way too.
- A repeated layer shows up to 2^23 pixels from its origin.

Turning one of 5 layers in a 33 MP document takes 164 ms at a 3840 x 2160 view (Linear; Cubic 223) and 46 ms at 1920 x 1080 (Cubic 52), on the machine under "Speed". The budget is 50 ms, so at 4K the CPU is too slow for dragging. Moving a slider afterwards is as fast as without a transform. No graphics card has run this yet.

### Selections

`raster_engine::selection`, built 2027-01-01 (#349). What each step does is in `design-raster-port.md`, "Selections and fills".

- It always runs on the CPU, on as many threads as the user allows. So a selection is the same on every device, and a stroke that is painted again gets the same edge.
- A tile that is selected whole, or not at all, takes no memory and no work.
- On a 24 MP canvas in `U8`, cloud machine, 2 and 4 threads: an ellipse 31 and 17 ms, a lasso with 3,000 corners 34 and 17, a feather of 20 pixels 66 and 34, growing by 10 pixels 35 and 18, by 100 pixels 338 and 171. The largest radius, 500, takes 1.8 and 0.9 s to feather, 5.7 and 3.0 s to grow.

### Speed

`cargo run --release -p raster-engine --example layers_bench`, engine only, 2026-12-23, on a Windows 11 desktop: Core Ultra 7 265F (20 cores), RTX 5060 Ti on Vulkan. Milliseconds after a slider moved on the second layer from the bottom, the worst place for it, over 20 runs:

| Document | CPU, p50 / worst | GPU, p50 / worst |
| --- | --- | --- |
| 5 layers and Levels, 3840 x 2160 | 60 / 61 | 20 / 21 |
| 20 layers and Levels, 3840 x 2160 | 256 / 264 | 37 / 42 |
| 5 layers and Levels, 33 MP, previewed at 3840 x 2160 | 229 / 234 | 21 / 23 |
| The same, previewed at 1920 x 1080 | 56 / 67 | 6 / 7 |
| The same, previewed at 960 x 540 | 13 / 14 | 2 / 3 |
| 5 layers under a 20 px blur, 3840 x 2160 | 136 / 158 | 28 / 30 |
| 5 layers, Levels masked by brightness, 3840 x 2160 | 110 / 112 | 21 / 23 |

- The budget for a preview is 50 ms (`design-engine-ports.md`, 3.6). The GPU keeps it at 4K.
- The first preview of the 33 MP document also makes the smaller copies: 133 ms on the GPU for a 4K view, 439 ms on the CPU.
- Asking for 4 tiles at once is as fast on the GPU as 20. One at a time takes about 1.5 times as long. The whole card's memory use peaked at 2.4 GB, about 1 GB of it in use before the run.
- The CPU column is from before the changes below.

#### After the CPU work

The table's CPU figures led to these changes: buffers used again, four-row strips, fewer copies, and keeping what is below. The pixels are the same. The old and the new build in turn, 12 runs each, median milliseconds for layer 2 from the bottom, the worst place for a slider:

| Document | Desktop, before | Desktop, now | 4 virtual CPUs, before | 4 virtual CPUs, now |
| --- | --- | --- | --- | --- |
| 5 layers and Levels, 3840 x 2160 | 60 | 12 | 61 | 41 |
| 20 layers and Levels, 3840 x 2160 | 251 | 28 | 191 | 124 |
| 5 layers and Levels, 33 MP, previewed at 3840 x 2160 | 157 to 203 | 10 | 69 | 46 |
| The same, previewed at 1920 x 1080 | 43 to 50 | 5 | 17 | 12 |
| 5 layers under a 20 px blur, 3840 x 2160 | 175 | 120 | 179 | 145 |

- The desktop is the one above, with 20 threads. The virtual CPUs are a shared Xeon at 2.3 GHz in Linux.
- For the top pixel layer, the 4K preview takes 7 ms on the desktop and 25 ms on the virtual CPUs.
- The desktop had been slower with 20 threads than with 4 (122 ms for the 4K preview). Now it takes 43 ms with 4 threads and 10 with 20. The likely cause is the memory manager: with one on Linux that hands memory back at once, the old build took 867 ms and the new one 46.
- With 4 threads the 4K preview is just within its 50 ms. A slower or busier machine still misses it, and so do many layers.
- On the desktop the CPU is now faster than the GPU's 21 ms for the 4K preview.

#### On a laptop card in Linux

2026-12-24, commit 99312ec, Fedora 45: Ryzen 5 3600 (12 threads), GTX 1660 Ti mobile with NVIDIA's driver 620.85.02, mains power. The CPU column has the changes above. Median milliseconds for layer 2 from the bottom, the middle of three runs of 20:

| Document | CPU | GPU |
| --- | --- | --- |
| 5 layers and Levels, 3840 x 2160 | 25 | 27 |
| 20 layers and Levels, 3840 x 2160 | 74 | 63 |
| 5 layers and Levels, 33 MP, previewed at 3840 x 2160 | 23 | 31 |
| The same, previewed at 1920 x 1080 | 6 | 8 |
| 5 layers under a 20 px blur, 3840 x 2160 | 84 | 46 |
| One layer turned (cubic), 4K preview | 97 | 39 |

- The CPU is level or faster on small stacks. The card is faster with a blur, a turned layer or 20 layers.
- Both keep the 4K preview within 50 ms, except the CPU with a turned layer.
- Runs were at most 2 ms apart, except two on the card: 30 to 39 ms for the 4K preview and 38 to 41 for the turned layer.
- Background load was 2.4 to 5.2 (one-minute average), so the CPU figures may be a little high.

### Left to do

- Blurs: 5 layers under one take about 120 ms at 4K on 20 cores, hardly less than on 4.
- Find out whether Automatic should prefer the GPU where the CPU is faster. For small strokes it does not ([Small strokes on the CPU](#small-strokes-on-the-cpu)).
- Measure on AMD, Intel and Apple cards.
- Send several tiles to the GPU at once. Now each tile waits for its own answer.
- `weighted-blend`, and comparing with GEGL's reference images.

## Rules for every operation

- It is written from papers, standards and public documentation, never from GEGL, babl or libmypaint source. The code names what it was written from.
- It runs on CPU and GPU, and the GPU matches the CPU within a stated tolerance.
- It gives the same pixels tile by tile as in one pass over the image.
- It states how far it reads beyond a tile. An operation that needs the whole image says so and is not used in a live preview without a smaller copy.
- Random operations take a seed, so a recipe replays the same.
- Alpha and out-of-range values have tests.
- Its output is compared with the reference images at a stated tolerance, or the test says why not.
- It is reachable as a typed command, so the GUI and workflow files get it together.

Exceptions agreed with Rihoj: none.

## Devices

The setting belongs to the shell and applies to every app (ADR-049). Tyrian has no control of its own for it. With nothing saved, headless runs use the CPU and the window uses Automatic (ADR-051).

| Setting | Meaning |
| --- | --- |
| Automatic | The fastest GPU that passes a start-up check, else the CPU. With a GPU, [small strokes run on the CPU](#small-strokes-on-the-cpu) |
| A named GPU | Listed with its name, type (discrete, integrated) and driver |
| CPU | Which processor, on machines with more than one, and how many threads |

Rivals differ here. Photoshop has [no setting for which GPU it uses](https://community.adobe.com/questions-712/how-can-i-change-gpu-1136867), according to its user forum. Affinity has a [Renderer choice](https://vagon.io/gpu-guide/how-to-use-gpu-on-affinity-photo), according to a third-party guide. Blender's Cycles lets the user [choose CPU or GPU and tick the devices](https://docs.blender.org/manual/en/latest/render/cycles/render_settings/).

## Brushes

What a full brush engine needs. The first group matches what libmypaint gave us in the spike; the rest is what Procreate, Krita, Clip Studio Paint and Photoshop have.

- Dabs: size, hardness, opacity, flow, spacing, roundness, angle, scatter, jitter.
- Inputs that drive any setting through a curve: pressure, tilt, barrel rotation, speed, direction, distance, time, random.
- Smudge and colour pickup.
- Tips and grain: image tips, paper texture that stays put or moves with the stroke, a second tip combined with the first.
- Colour that varies per dab and per stroke.
- Wet mix: how much paint is loaded, how it thins, how far it drags colour.
- Pigment-style mixing, so blue and yellow make green. Mixbox is licensed for [non-commercial use](https://bugs.kde.org/show_bug.cgi?id=446759), which does not fit the GPL, so ours is written from the published Kubelka-Munk theory.
- Stroke smoothing, tapers and symmetry.
- Erase and paint-behind modes, and painting on masks.
- A stroke is stored as its input points and settings, and replays the same on the same device.

## The brush engine

Crates `brush-model` (what a brush and a stroke are, their text and their commands) and `brush-engine` (paints them, on `raster-engine`'s GPU or on the CPU). `abyss-hadal-adapter-raster` puts it behind the port. Decision: `adr/ADR-059-brush-engine.md`.

Every item under "Brushes" is a setting or a choice of `Brush`, has a command in the set `brush`, and works on both devices. `crates/brush-model/src/settings.rs` lists the settings with their ranges. What is worth knowing beyond that:

- **Drives:** an input goes through a curve of up to 16 points and multiplies the setting. For angle and the colour shifts it is added.
- **Jitter** is the input `random`, which can drive any setting. `stroke_random` is one number for the whole stroke.
- **Opacity and flow:** a stroke builds up by flow and never covers more than its opacity.
- **Smudge** above 0 paints in the wet: each dab picks up the average colour under it, mixes it with the brush's own paint and works it into the layer. Drag says how long colour stays on the brush, load how soon its own paint runs out, thinning how weak that paint is.
- **Pigment** changes how colours mix, not whether they do. Paint that covers (opacity and flow 1, no smudge) leaves nothing to mix with, so it looks the same with pigment on or off, and the Brush panel says so. It is two-constant Kubelka-Munk mixing over six bands. The spectra of red, green and blue are our own, fitted to published approximations of the CIE curves (Wyman, Sloan and Shirley, 2013).
- **A second tip** that is round, as large as the first and in the same place takes next to nothing away. The Brush panel starts with one that is half as large and strays by half a size.
- **Image tips and grain** are 8-bit grey, up to 1024 pixels each way, with smaller copies for small dabs.
- **Masks** take the paint's brightness. Erasing paints 0, painting behind is refused, and pigment is off.
- **Tapers at the end** show when the stroke ends: it is then painted again.

How it works:

- `path.rs` turns points into dabs on the CPU, in `f64`, for both devices. The result depends on the points in order, not on how many came at once.
- `stroke.rs` says which dabs touch which tiles. `Kernels` has the few functions that touch pixels, with a CPU (`cpu.rs`) and a GPU (`gpu.rs`, `kernels.wgsl`) behind it. Formulas for one pixel are in `formulas.rs`, written once (ADR-054).
- The same stroke gives the same bits on the same device, with any number of threads. The GPU keeps to the CPU's result within one step of 255, two with pigment, and 0.0002 on average (`compare.rs`). Alpha is compared by itself, colours by how much they cover.
- `choices.rs` tests each setting alone against numbers worked out by hand, every input with every setting, and 35 strokes in which every two choices meet at least once where both have an effect. Those strokes must replay bit for bit, stay in range, look as recorded, and match on the GPU. A fault that takes three choices at once can still slip through.
- On Mesa's software GPU, 22 strokes with every feature differed by one step of 255 at most in `U8`, 0.00012 in `U16` and 0.000005 in `F32`.

### Limits

| Limit | Value |
| --- | --- |
| Dabs in a stroke, symmetry included | 2^20 |
| Tiles a stroke touches | 2,048, or what fits the adapter's memory |
| Drives on a brush | 64 |
| Sectors of symmetry | 32, each with a mirrored copy |

A stroke past them ends with `ResourceLimit`, and the layer is as it was before.

### Speed

`cargo run --release -p abyss-hadal-adapter-raster --example brush_bench`, 2026-12-23, on 4 virtual CPUs (shared, so expect some variation). A 250 px brush on the third of five layers, 3840 x 2160, through the port in one process. A frame is what a pen does in 1/60 s: painting, then compositing the changed tiles. The budget is 16.7 ms. Milliseconds, p50 / p95 of 200 frames:

| Brush | 1500 px/s | 6000 px/s |
| --- | --- | --- |
| Hard round | 5.5 / 7.5 | 7.0 / 10.8 |
| Soft round | 5.2 / 7.6 | 6.8 / 9.7 |
| Paper grain | 6.0 / 7.6 | 9.4 / 13.9 |
| Smudge | 4.7 / 6.3 | 6.9 / 10.0 |
| Pigment | 6.8 / 10.2 | 9.3 / 13.5 |
| Pigment in the wet | 6.6 / 8.4 | 12.1 / 16.2 |

- These have a dab every 25 px, the default spacing. With one every 5 px at 6000 px/s, grain and pigment miss the budget: 21 to 23 ms at p50.
- At 6000 px/s single frames took up to 23 ms.
- The app's own upload to the screen comes on top.
- `--gpu 0` measures a graphics card. The software GPU here took 37 to 50 ms.

On the laptop described under [On a laptop card in Linux](#on-a-laptop-card-in-linux), 2026-12-24, p50 / p95, the middle of three runs of 200 frames:

| Brush | CPU, 1500 px/s | GPU, 1500 px/s | CPU, 6000 px/s | GPU, 6000 px/s |
| --- | --- | --- | --- | --- |
| Hard round | 3.1 / 5.1 | 1.8 / 2.7 | 3.5 / 6.4 | 2.3 / 3.9 |
| Soft round | 2.9 / 3.8 | 1.8 / 2.4 | 3.0 / 4.7 | 2.0 / 3.3 |
| Paper grain | 4.2 / 5.8 | 1.8 / 2.4 | 6.2 / 8.5 | 2.0 / 3.4 |
| Smudge | 2.9 / 4.3 | 1.9 / 2.6 | 3.7 / 5.4 | 2.5 / 3.7 |
| Pigment | 3.8 / 4.8 | 1.8 / 2.4 | 4.7 / 6.6 | 2.1 / 3.4 |
| Pigment in the wet | 3.4 / 4.7 | 2.0 / 2.6 | 5.6 / 7.4 | 2.7 / 4.0 |

- The card is faster for every brush. Single frames on it still took up to 20.7 ms, over the budget. The CPU's worst was 12.1 ms.
- On the card the bench crashed on exit in all 6 runs, after printing its results (#238).

`hadal --bench-paint` (release build) measures the same in Hadal, with Tyrian and the adapters in their own processes: a soft 250 px brush at 1500 px/s on layer 3 of 5, 3840 x 2160. 2026-12-25, on the 4 virtual CPUs above, with the engine on the CPU. Milliseconds, p50 / p95 / p99:

| From the pointer's move | Time |
| --- | --- |
| To the new pixels, without the window (100 moves) | 4.6 / 6.4 / 6.9 |
| To the frame that shows them, in the window (300 moves) | 60.8 / 82.9 / 89.3 |

- Without the window it is well within 16.7 ms.
- In the window every move missed it here. This machine has no graphics card, so the window is drawn by the same 4 CPUs, about 50 ms a frame whatever it shows (`hadal --bench` too), and an answer of the engine waits for the frame under way. It says nothing about a computer with a card: see [Small strokes on the CPU](#small-strokes-on-the-cpu).

Splitting the core so that an app keeps its own documents (ADR-062, #308) did not change this. 2026-12-31, on a cloud machine with 4 virtual CPUs, the middle of three runs of each build in turn, p50 / p95 / p99:

| From the pointer's move | Before | After |
| --- | --- | --- |
| To the new pixels, without the window | 2.8 / 3.9 / 4.8 | 2.7 / 3.7 / 4.2 |
| To the frame that shows them, in the window | 45.0 / 53.4 / 57.4 | 44.6 / 54.6 / 56.6 |

Tyrian as a program of its own (#312) adds about half a millisecond, and 1.3 ms at p99. 2026-12-31, on a cloud machine with 4 virtual CPUs, the middle of three runs of each build in turn, p50 / p95 / p99:

| From the pointer's move | Linked in | Own program |
| --- | --- | --- |
| To the new pixels, without the window | 5.4 / 7.5 / 7.8 | 5.9 / 8.0 / 9.1 |
| To the frame that shows them, in the window | 61.6 / 85.0 / 91.4 | 64.0 / 85.6 / 93.9 |
| To the new pixels, without the window, on GitHub's Windows machine | 1.5 / 2.5 / 3.2 | 1.7 / 2.6 / 3.6 |
| The same, on a GTX 1660 Ti (Linux, 12 threads), middle of six runs | 2.0 / 3.0 / 3.7 | 2.7 / 3.9 / 4.4 |
| The same, on that computer's CPU | 2.5 / 3.3 / 3.6 | 3.1 / 3.8 / 4.4 |

Two causes of needless work were then removed: Tyrian converted and copied tiles that the canvas can take as they are (tyrian#34), and on Linux an app gave the memory of its tiles back after every move (#394). The numbers since, with the window on the graphics card, are under [Small strokes on the CPU](#small-strokes-on-the-cpu). Keep the screen unlocked for that bench: behind a locked one, frames waited 6 to 17 s.

#### Small strokes on the CPU

In the window on the GTX 1660 Ti, 3 to 5% of the moves came a frame or more late, with Tyrian linked in or as its own program (#396). With the engine on the card, a move makes a round trip to the card for the paint and one for each tile that is composited, on a card that also draws the window. On the CPU it waits for neither. So with Automatic, a small stroke is painted and composited on the CPU, and everything else stays on the card. A GPU that the user named keeps its strokes.

A stroke is small if all of these hold (`strokes.rs`, `is_small`):

- The brush is at most 500 px, also where pen pressure or another input changes its size, and with a second tip that lightens.
- It paints at most 5,000 dab pixels for each pixel of its length: dabs at each step, times size, divided by spacing, times the copies that symmetry makes. A 250 px brush at the default spacing of 0.1 has 2,500.
- At most 10 layers show, and none of them is a blur, transformed or repeated.
- The computer has at least 8 hardware threads.

It never goes by a timing, so a stroke that is painted again on the same computer takes the same way. Pixels may differ from the card's as they may anyway, by 1/255 (2/255 with pigment).

`hadal --bench-paint` on that laptop (12 threads, 144 Hz screen: 6.9 ms a frame), 2026-12-31, 12 runs of 300 moves of each build in turn, medians, p50 / p95 / p99. Late is over 1.5 times the median:

| From the pointer's move | Linked in, on the card | Own program, on the card | Own program, small strokes on the CPU |
| --- | --- | --- | --- |
| To the new pixels, without the window | 2.1 / 3.0 / 3.7 | 2.2 / 3.2 / 3.8 | 3.1 / 5.3 / 6.2 |
| To the frame that shows them, in the window | 6.8 / 7.1 / 13.5 | 6.9 / 8.8 / 13.5 | 7.0 / 7.1 / 8.0 |
| The engine's part of that | 2.6 / 6.2 / 6.8 | 2.8 / 6.4 / 6.9 | 3.2 / 4.1 / 5.7 |
| Late moves, of 3600 | 156 (4.3%) | 148 (4.1%) | 33 (0.9%) |

- 16 more runs with the limit on dense dabs gave the same: 42 of 4800 moves late (0.9%).
- Alone, the card is faster. It is slow only at 60 moves a second with pauses between, as a hand paints: `brush_bench --moves` takes 5.7 / 11.7 ms on the card and 2.7 / 3.4 on the CPU. It may lower its clock in the pauses; nobody has checked.
- Moves over 16.7 ms stay as rare as they were, 0 to 2 of 300 with any build.
- With a dab every 5 px at 6000 px/s, a 250 px brush takes 20 ms on the CPU with paper grain and 18 with pigment in the wet, and under 5 on the card at p50. The limit of 5,000 keeps such strokes on the card.
- A 500 px brush at 1500 px/s takes 4 to 6 ms on this CPU, 7 to 10 at p95. At 6000 px/s it is 5 to 8, 8 to 11 at p95. No other processor has been measured.

### Left to do

- Measure small strokes on a processor with 8 threads, and on a card other than the GTX 1660 Ti.
- A smudge that drags pixels, not one colour. Dabs that go on while the pen rests, as an airbrush does. Neither is in the list above.
- Compare with libmypaint's reference strokes from the `tyrian` repo's spike, by output only.

## Paint simulation

On top of the brush engine, once it works:

- Water and paint that flow over the paper, pool, dry and can be wetted again.
- Pigment that settles into the paper grain as it dries.
- Bristles that bend, split and carry their own paint.

Paint that keeps moving after the stroke ends is new to the design. The simulation must run in fixed steps, so a recipe replays it without depending on how fast the machine was. Drying is a command, so a workflow file can finish it.

## From other editors

GEGL's list has gaps that rivals fill. Rihoj chose the 0.1 rows on 2026-12-22.

| Feature | Seen in | When |
| --- | --- | --- |
| The rest of Photoshop's blend modes: dissolve, darker and lighter color, vivid, linear and pin light, hard mix | Photoshop, [Krita](https://docs.krita.org/en/reference_manual/blending_modes.html) | 0.1, batch 1 |
| Groups that pass blending through to the layers below | Photoshop, [GIMP 3.2](https://gimp.org/release-notes/gimp-3.2.html) | 0.1, layer engine |
| Every filter as an editable layer, on groups and masks too | Affinity live filters, GIMP 3.2 | 0.1, layer engine |
| Blending limited by brightness range (Blend If) | [Photoshop](https://www.oreilly.com/library/view/photoshop-finishing-touches/0321441664/0321441664_ch11lev1sec1.html), Affinity | 0.1, layer engine |
| Masks that follow brightness, hue or detail, and combined masks | [Affinity](https://www.digitalcameraworld.com/photography/photo-editing/use-live-masks-in-serifs-affinity-photo-editing-software-for-balanced-landscapes) | 0.1, layer engine |
| Liquify as an editable layer | [Affinity](https://petapixel.com/2021/02/04/affinity-photo-launches-version-1-9-bringing-host-of-new-features) | 0.1, batch 7 |
| Linked layers that follow another file | Photoshop, GIMP 3.2 | After 0.1 |
| Shape layers | Photoshop, GIMP 3.2 | After 0.1, with the vector editor |
| Watercolour that flows and dries, bristles that bend | [Rebelle](https://www.escapemotions.com/products/rebelle/manual/8/) | 0.1, step 6 |
| Hold to straighten a drawn shape | [Clip Studio Paint 5](https://alternativeto.net/news/2026/3/clip-studio-paint-5-0-adds-smart-shape-upgraded-performance-improved-blurring-and-3d-tools/) | After 0.1 |

Brush settings above were checked against [Procreate's handbook](https://help.procreate.com/procreate/handbook/brushes/brush-studio-settings), [Krita's manual](https://docs.krita.org/en/reference_manual/brushes/brush_settings/options.html) and [Clip Studio's manual](https://help.clip-studio.com/en-us/manual_en/240_brushes/Blending_tools.htm). Adobe's and Affinity's own help pages could not be opened, so those entries rest on third-party pages and general knowledge.

## Batches

Names without a prefix are `gegl:`. They say which effects to match, not how to write them.

### 1. Layers and compositing (36)

`svg:clear`, `svg:color-burn`, `svg:color-dodge`, `svg:darken`, `svg:difference`, `svg:dst`, `svg:dst-atop`, `svg:dst-in`, `svg:dst-out`, `svg:dst-over`, `svg:exclusion`, `svg:hard-light`, `svg:lighten`, `svg:overlay`, `svg:plus`, `svg:screen`, `svg:src`, `svg:src-atop`, `svg:src-in`, `svg:src-out`, `svg:src-over`, `svg:xor`, `add`, `subtract`, `multiply`, `divide`, `gamma`, `mix`, `opacity`, `soft-light`, `weighted-blend`, `piecewise-blend`, `layer`, `crop`, `color`, `alpha-clip`

### 2. Transforms (13)

`border-align`, `reflect`, `rotate`, `rotate-on-center`, `scale-ratio`, `scale-size`, `scale-size-keepaspect`, `shear`, `transform`, `translate`, `reset-origin`, `tile`, `pack`

### 3. Colour and tone (39)

`absolute`, `brightness-contrast`, `c2g`, `channel-mixer`, `color-enhance`, `color-exchange`, `color-overlay`, `color-rotate`, `color-temperature`, `color-to-alpha`, `color-warp`, `component-extract`, `contrast-curve`, `dither`, `exposure`, `gray`, `hue-chroma`, `invert-gamma`, `invert-linear`, `levels`, `mono-mixer`, `negative-darkroom`, `posterize`, `rgb-clip`, `saturation`, `sepia`, `stretch-contrast`, `stretch-contrast-hsv`, `svg-huerotate`, `svg-luminancetoalpha`, `svg-matrix`, `svg-saturate`, `threshold`, `local-threshold`, `value-invert`, `vibrance`, `shadows-highlights`, `shadows-highlights-correction`, `red-eye-removal`

### 4. Blur, sharpen and noise reduction (24)

`box-blur`, `gaussian-blur`, `gblur-1d`, `gaussian-blur-selective`, `focus-blur`, `lens-blur`, `variable-blur`, `median-blur`, `mean-curvature-blur`, `mblur`, `motion-blur-circular`, `motion-blur-linear`, `motion-blur-zoom`, `wavelet-blur`, `wavelet-blur-1d`, `bilateral-filter`, `domain-transform`, `denoise-dct`, `noise-reduction`, `snn-mean`, `unsharp-mask`, `high-pass`, `convolution-matrix`, `pixelize`

### 5. Edges and enhancement (11)

`antialias`, `deinterlace`, `difference-of-gaussians`, `edge`, `edge-laplace`, `edge-neon`, `edge-sobel`, `image-gradient`, `distance-transform`, `normal-map`, `value-propagate`

### 6. Light and layer styles (11)

`bevel`, `bloom`, `bump-map`, `dropshadow`, `emboss`, `inner-glow`, `lens-flare`, `long-shadow`, `styles`, `supernova`, `vignette`

### 7. Distort and map (21)

`apply-lens`, `displace`, `engrave`, `fractal-trace`, `illusion`, `lens-distortion`, `map-absolute`, `map-relative`, `mirrors`, `panorama-projection`, `polar-coordinates`, `recursive-transform`, `ripple`, `shift`, `spherize`, `stereographic-projection`, `video-degradation`, `warp`, `waves`, `whirl-pinch`, `wind`

### 8. Noise, patterns and gradients (28)

`bayer-matrix`, `cell-noise`, `checkerboard`, `color-assimilation-grid`, `diffraction-patterns`, `fill-path`, `fractal-explorer`, `grid`, `linear-gradient`, `linear-sinusoid`, `maze`, `newsprint`, `noise-cie-lch`, `noise-hsv`, `noise-hurl`, `noise-pick`, `noise-rgb`, `noise-slur`, `noise-solid`, `noise-spread`, `perlin-noise`, `plasma`, `radial-gradient`, `rectangle`, `simplex-noise`, `sinus`, `spiral`, `tile-seamless`

### 9. Artistic (10)

`alien-map`, `cartoon`, `cubism`, `mosaic`, `oilify`, `photocopy`, `softglow`, `texturize-canvas`, `tile-glass`, `tile-paper`

### 10. HDR, segmentation and cloning (12)

`exp-combine`, `fattal02`, `mantiuk06`, `reinhard05`, `stress`, `remap`, `slic`, `waterpixels`, `watershed-transform`, `matting-global`, `seamless-clone`, `seamless-clone-compose`

## Left out

Files: `gif-load`, `jpg-load`, `jpg-save`, `png-load`, `png-save`, `ppm-load`, `ppm-save`, `rgbe-load`, `rgbe-save`, `npy-save`, `magick-load`, `load`, `save`, `gegl-buffer-load`, `gegl-buffer-save`, `open-buffer`, `icc-load`, `icc-save`.

Internals: `buffer-sink`, `buffer-source`, `cache`, `cast-format`, `cast-space`, `clone`, `convert-format`, `convert-space`, `copy-buffer`, `display`, `gegl`, `nop`, `write-buffer`, `lcms-from-profile`, `image-compare`, `unpremultiply`, `json:dropshadow2`, `json:grey2`.

The image codec port reads and writes PNG, JPEG, TIFF and WebP. GIF, PPM, Radiance HDR and NumPy files, which GEGL can handle, are not covered by it.
