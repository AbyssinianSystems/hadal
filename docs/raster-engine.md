# Raster and brush engine: scope and build order

Status: the port (step 2) is built, without brush messages. No engine yet. Decision: `adr/ADR-047-own-raster-engine.md`. Port contract: `design-raster-port.md`.

## What replaces what

GEGL 0.4.72, built with the options in Cuttle's `spikes/engine`, lists 241 operations.

| Group | Count | What happens |
| --- | --- | --- |
| Editor operations | 205 | Built, in the ten batches below |
| File loaders and savers | 18 | Left out: the image codec port owns files |
| Internals | 18 | Left out: they move buffers, convert formats or run other operations |

An operation counts as done when a user can reach the same result, not when a function has the same name. Several GEGL names may become one command with an option: all scaling and rotating is one transform, for example.

## Build order

All of it is Cuttle 0.1.

| Step | Contents |
| --- | --- |
| 1. GPU check | Can the adapter use a GPU inside the sandbox on all three systems? One kernel source or two? |
| 2. Port | Built (Cuttle issue #3): messages, limits, device list and choice, conformance suite; brush messages come with step 4 |
| 3. Layer engine | Tile store, pixel and adjustment layers, groups, masks, opacity, clipping, batch 1, smaller layer copies for zoomed-out views |
| 4. Brush engine | See "Brushes" |
| 5. Selections and filters | Selections, then batches 2 to 10, in order |
| 6. Paint simulation | See "Paint simulation" |

Batch 1 also holds what GEGL lacks or gets wrong: multiply, linear burn, hue, saturation, color, luminosity, overlay and soft light. They follow the W3C formulas, and linear burn is base + source - 1. Batch 3 also holds per-channel curves.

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

The setting belongs to the shell and applies to every app (ADR-049). Cuttle has no control of its own for it. With nothing saved, headless runs use the CPU and the window uses Automatic (ADR-051).

| Setting | Meaning |
| --- | --- |
| Automatic | The fastest GPU that passes a start-up check, else the CPU |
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
