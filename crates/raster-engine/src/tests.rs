// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Whole documents made at random. Whether the numbers are the right ones is for the raster port's
//! conformance suite, which compares them with a reference; here every way to the same picture has to
//! give the same numbers.

use super::*;
use crate::simd::PLAIN;

/// Repeatable random numbers (xorshift64*).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, n: u32) -> u32 {
        ((self.next() >> 32) as u32) % n
    }

    pub fn unit(&mut self) -> f32 {
        self.below(1001) as f32 / 1000.0
    }

    fn one_in(&mut self, n: u32) -> bool {
        self.below(n) == 0
    }

    pub fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len() as u32) as usize]
    }

    fn offset(&mut self) -> [i32; 2] {
        if self.one_in(2) { [0, 0] } else { [self.below(500) as i32 - 250, self.below(500) as i32 - 250] }
    }

    /// Scaled, turned, slanted and at times in perspective.
    pub fn transform(&mut self) -> Transform {
        let sampling = self.pick(&[Sampling::Nearest, Sampling::Linear, Sampling::Cubic]);
        let size = self.pick(&[0.03, 0.3, 0.5, 0.9, 1.0, 2.0, 7.0]);
        let mut near = |v: f64| f64::from(self.unit()) * v - v / 2.0;
        let (sin, cos) = (near(6.0)).sin_cos();
        let (sx, sy, slant) = (size * (1.0 + near(0.6)), size * (1.0 + near(0.6)), near(1.0));
        let (x, y, far) = (300.0 + near(300.0), 190.0 + near(200.0), near(0.004));
        let last = if self.one_in(3) { [far / size, 0.3 * far / size, 1.0] } else { [0.0, 0.0, 1.0] };
        Transform { matrix: [[cos * sx, slant * cos - sin * sy, x], [sin * sx, slant * sin + cos * sy, y], last], sampling }
    }

    fn maybe_transform(&mut self) -> Option<Transform> {
        self.one_in(3).then(|| self.transform())
    }

    fn pixels(&mut self) -> Content {
        let transform = self.maybe_transform();
        let repeat = self.one_in(6).then(|| [self.pick(&[1, 7, 100, 256, 300]), self.pick(&[3, 64, 411])]);
        Content::Pixels { offset: self.offset(), transform, repeat }
    }

    fn band(&mut self) -> Band {
        let mut v = [self.unit(), self.unit(), self.unit(), self.unit()];
        v.sort_by(f32::total_cmp);
        Band { rise: [v[0], v[1]], fall: [v[2], v[3]] }
    }

    fn op(&mut self) -> Op {
        match self.below(6) {
            0 => Op::Invert,
            1 => {
                Op::Levels { in_black: 0.1, in_white: 0.9, gamma: 0.3 + 2.0 * self.unit(), out_black: self.unit(), out_white: self.unit() }
            }
            2 => Op::SlopeOffsetPower { slope: [1.1, 0.9, 1.0], offset: [0.1, 0.0, -0.1], power: [1.0, 0.8, 1.7] },
            3 => Op::ClampAlpha { low: 0.2, high: 0.8 },
            _ => Op::BoxBlur { radius: self.below(40) },
        }
    }

    /// `own`: may look at the layer itself.
    fn mask(&mut self, own: bool) -> Vec<MaskStep> {
        let steps = if self.one_in(2) { 0 } else { 1 + self.below(3) };
        (0..steps)
            .map(|id| {
                let of = if own && self.one_in(2) { Input::Own } else { Input::Below };
                let source = match self.below(6) {
                    0 | 1 => MaskSource::Painted { id, offset: self.offset(), transform: self.maybe_transform(), outside: self.unit() },
                    2 => MaskSource::Brightness { of, band: self.band() },
                    3 => MaskSource::Hue { of, center: self.unit(), width: self.unit(), softness: self.unit() },
                    4 => MaskSource::Detail { of, radius: self.below(20), band: self.band() },
                    _ => match self.op() {
                        Op::ClampAlpha { .. } => return MaskStep::Filter(Op::Invert),
                        op => return MaskStep::Filter(op),
                    },
                };
                let combine = self.pick(&[Combine::Intersect, Combine::Add, Combine::Subtract, Combine::Exclude]);
                MaskStep::Shape { source, invert: self.one_in(2), combine }
            })
            .collect()
    }

    fn layer(&mut self, id: &mut u64, depth: u32, clipped: bool) -> Layer {
        *id += 1;
        let own_id = *id;
        let content = match self.below(9) {
            0 => Content::Fill([self.unit(), self.unit(), self.unit(), self.unit()]),
            1..=3 => Content::Adjustment(self.op()),
            4 | 5 if depth > 0 => Content::Group {
                isolated: clipped || self.one_in(2),
                layers: (0..1 + self.below(3)).map(|_| self.layer(id, depth - 1, false)).collect(),
            },
            _ => self.pixels(),
        };
        let through = matches!(content, Content::Group { isolated: false, .. });
        let plain = clipped || through || matches!(content, Content::Adjustment(_));
        let blend = if through { BlendMode::Normal } else { self.pick(&MODES) };
        let ranges = if through || !self.one_in(4) { 0 } else { 2 };
        let of = [Input::Below, Input::Own];
        Layer {
            id: own_id,
            composite: if plain || blend == BlendMode::Dissolve || self.one_in(2) { Composite::Over } else { self.pick(&OPERATORS) },
            blend_if: of[..ranges].iter().map(|&of| BlendRange { of, channel: self.pick(&CHANNELS), band: self.band() }).collect(),
            opacity: if self.one_in(8) { 0.0 } else { self.unit() },
            visible: !self.one_in(8),
            mask: self.mask(!through),
            mask_enabled: !self.one_in(6),
            clipped: if plain || !self.one_in(3) { vec![] } else { (0..2).map(|_| self.layer(id, depth.min(1), true)).collect() },
            content,
            blend,
        }
    }

    fn layers(&mut self, id: &mut u64) -> Vec<Layer> {
        (0..2 + self.below(4)).map(|_| self.layer(id, 2, false)).collect()
    }

    /// Smooth on whole blocks, and random in between.
    pub fn tile(&mut self, id: PlaneId, depth: Depth) -> Vec<u8> {
        let mut out = Vec::with_capacity(id.tile_bytes(depth));
        while out.len() < id.tile_bytes(depth) {
            let (from, over) = (self.below(200), 1 + self.below(55));
            let noisy = self.one_in(2);
            for i in 0..64 {
                let v = (from + if noisy { self.below(over) } else { i * over / 64 }) as f32 / 255.0;
                match depth {
                    Depth::U8 => out.push((v * 255.0) as u8),
                    Depth::U16 => out.extend(((v * 65535.0) as u16).to_ne_bytes()),
                    // Some colours past 1.
                    Depth::F32 => out.extend((v * 1.3).to_ne_bytes()),
                }
            }
        }
        out
    }

    /// Writes some tiles of every plane that has none.
    fn paint(&mut self, doc: &mut Document) {
        let mut empty: Vec<PlaneId> = doc.planes.iter().filter(|(_, p)| p.len() == 0).map(|(id, _)| *id).collect();
        empty.sort_unstable_by_key(|id| match *id {
            PlaneId::Pixels(l) => (l, u32::MAX),
            PlaneId::Mask(l, m) => (l, m),
        });
        for id in empty {
            for _ in 0..4 {
                let at = (self.below(4) as i32 - 1, self.below(3) as i32 - 1);
                doc.write_tile(id, at, Some(&self.tile(id, doc.depth)));
            }
        }
    }
}

pub const MODES: [BlendMode; 27] = [
    BlendMode::Normal,
    BlendMode::Multiply,
    BlendMode::Screen,
    BlendMode::Overlay,
    BlendMode::Darken,
    BlendMode::Lighten,
    BlendMode::ColorDodge,
    BlendMode::ColorBurn,
    BlendMode::HardLight,
    BlendMode::SoftLight,
    BlendMode::Difference,
    BlendMode::Exclusion,
    BlendMode::Hue,
    BlendMode::Saturation,
    BlendMode::Color,
    BlendMode::Luminosity,
    BlendMode::LinearDodge,
    BlendMode::LinearBurn,
    BlendMode::Subtract,
    BlendMode::Divide,
    BlendMode::Dissolve,
    BlendMode::DarkerColor,
    BlendMode::LighterColor,
    BlendMode::VividLight,
    BlendMode::LinearLight,
    BlendMode::PinLight,
    BlendMode::HardMix,
];

pub const OPERATORS: [Composite; 11] = [
    Composite::Over,
    Composite::Behind,
    Composite::Copy,
    Composite::In,
    Composite::BelowIn,
    Composite::Out,
    Composite::BelowOut,
    Composite::Atop,
    Composite::BelowAtop,
    Composite::Xor,
    Composite::Lighter,
];

pub const CHANNELS: [Channel; 4] = [Channel::Brightness, Channel::Red, Channel::Green, Channel::Blue];

/// Tiles cut at the right and bottom, by an odd number of pixels.
const SIZE: (u32, u32) = (601, 387);
pub const CACHE: usize = 1 << 30;

/// Every tile at `level`, put together as rows of the canvas.
pub fn tiles(doc: &Document, level: u8) -> Vec<u8> {
    tiles_by(doc, level, Document::render_tile)
}

pub fn tiles_by(doc: &Document, level: u8, render: impl Fn(&Document, u8, (u32, u32), &mut [u8]) -> Result<(), Lost>) -> Vec<u8> {
    let (canvas, bytes) = (doc.canvas(level), 4 * doc.depth.sample_bytes());
    let mut out = vec![0; canvas.area() * bytes];
    let mut tile = vec![0; PlaneId::Pixels(0).tile_bytes(doc.depth)];
    for at in canvas.tiles() {
        render(doc, level, at, &mut tile).unwrap();
        let whole = Rect::of_tile(at);
        let rect = whole.and(canvas);
        for y in rect.y0..rect.y1 {
            let from = (y - whole.y0) as usize * TILE as usize * bytes;
            let to = (y as usize * canvas.width() + rect.x0 as usize) * bytes;
            out[to..to + rect.width() * bytes].copy_from_slice(&tile[from..from + rect.width() * bytes]);
        }
    }
    out
}

fn cache(doc: &Document) -> &Cache<Cpu> {
    match &doc.engine {
        Engine::Cpu(cache) => cache,
        #[cfg(feature = "wgpu")]
        Engine::Gpu(..) => panic!("this document is on a GPU"),
    }
}

/// The canvas at `level` without tiles, as [`tiles`] gives it.
fn one_pass(doc: &Document, level: u8) -> Vec<u8> {
    let done = render::one_pass(doc, &Cpu, cache(doc), level);
    let mut out = vec![0; done.rect.area() * 4 * doc.depth.sample_bytes()];
    cpu::encode_pixels(doc.depth, done.channels.each_ref().map(|c| &c[..]), &mut out);
    out
}

/// The first pixel two pictures differ in, and both values.
fn differ<'a>(doc: &Document, level: u8, a: &'a [u8], b: &'a [u8]) -> Option<(u32, u32, &'a [u8], &'a [u8])> {
    let (width, bytes) = (doc.canvas(level).width(), 4 * doc.depth.sample_bytes());
    let mut both = a.chunks_exact(bytes).zip(b.chunks_exact(bytes)).enumerate();
    both.find(|(_, (a, b))| a != b).map(|(i, (a, b))| ((i % width) as u32, (i / width) as u32, a, b))
}

fn same(what: &str, doc: &Document, level: u8, a: &[u8], b: &[u8]) {
    if let Some(at) = differ(doc, level, a, b) {
        panic!("{what}: level {level} of {:?} differs at {at:?}\n{:#?}", doc.depth, doc.layers);
    }
}

pub fn random(seed: u64) -> (Rng, u64, Document) {
    let mut rng = Rng::new(seed);
    let depth = rng.pick(&[Depth::U8, Depth::U16, Depth::F32]);
    let (mut doc, mut last) = (Document::new(SIZE, depth, CACHE), 0);
    let layers = rng.layers(&mut last);
    doc.set_layers(layers, &(1..=last).collect::<Vec<_>>());
    rng.paint(&mut doc);
    (rng, last, doc)
}

/// Runs `test` with many seeds, on every core.
pub fn seeds(count: u64, test: impl Fn(u64) + Sync) {
    let next = std::sync::atomic::AtomicU64::new(1);
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(1, |n| n.get()) {
            s.spawn(|| {
                loop {
                    let seed = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if seed > count {
                        return;
                    }
                    test(seed);
                }
            });
        }
    });
}

#[test]
fn tiles_equal_one_pass_over_the_canvas() {
    seeds(70, |seed| {
        let (_, _, doc) = random(seed);
        for level in 0..3 {
            same(&format!("seed {seed}"), &doc, level, &tiles(&doc, level), &one_pass(&doc, level));
        }
    });
}

#[test]
fn a_processor_without_avx2_gives_the_same() {
    seeds(30, |seed| {
        let (_, _, doc) = random(seed);
        let wide = tiles(&doc, 0);
        PLAIN.set(true);
        let plain = one_pass(&doc, 0);
        PLAIN.set(false);
        same(&format!("seed {seed}"), &doc, 0, &wide, &plain);
    });
}

/// The same document with nothing kept.
fn afresh(doc: &Document) -> Document {
    fill(doc, Document::new(doc.size, doc.depth, CACHE))
}

/// Copies the layers and tiles of `doc` to an empty document.
pub fn fill(doc: &Document, mut out: Document) -> Document {
    out.set_layers(doc.layers.clone(), &[]);
    for (id, plane) in &doc.planes {
        plane.tiles().for_each(|(at, tile)| {
            out.write_tile(*id, at, Some(tile));
        });
    }
    out
}

/// The canvas pixels at `level` that show any of `rects`.
fn shows(rects: &[Rect], level: u8, x: u32, y: u32) -> bool {
    let pixel = Rect::new(x << level, y << level, (x + 1) << level, (y + 1) << level);
    rects.iter().any(|r| !r.and(pixel).is_empty())
}

#[test]
fn edits_change_what_they_say_and_nothing_old_stays() {
    seeds(70, |seed| {
        let (mut rng, mut last, mut doc) = random(seed);
        let mut before: Vec<Vec<u8>> = (0..3).map(|level| tiles(&doc, level)).collect();
        for step in 0..6 {
            let (what, dirty) = edit(&mut rng, &mut last, &mut doc);
            let new = afresh(&doc);
            for level in 0..3 {
                let now = tiles(&doc, level);
                let what = format!("seed {seed}, step {step}, {what}");
                same(&format!("{what}, against a new document"), &doc, level, &now, &tiles(&new, level));
                let (old, width, bytes) = (&before[level as usize], doc.canvas(level).width(), 4 * doc.depth.sample_bytes());
                for (i, (a, b)) in old.chunks_exact(bytes).zip(now.chunks_exact(bytes)).enumerate() {
                    let (x, y) = ((i % width) as u32, (i / width) as u32);
                    assert!(
                        a == b || shows(&dirty, level, x, y),
                        "{what}: level {level} changed at {x}, {y}, outside {dirty:?}\n{:#?}",
                        doc.layers
                    );
                }
                before[level as usize] = now;
            }
        }
    });
}

/// A random edit, and the pixels the document says it can have changed.
pub fn edit(rng: &mut Rng, last: &mut u64, doc: &mut Document) -> (String, Vec<Rect>) {
    let mut ids: Vec<PlaneId> = model::planes(&doc.layers).into_iter().map(|(id, _)| id).collect();
    if !ids.is_empty() && rng.one_in(2) {
        let id = ids.swap_remove(rng.below(ids.len() as u32) as usize);
        let at = (rng.below(4) as i32 - 1, rng.below(3) as i32 - 1);
        let tile = (!rng.one_in(4)).then(|| rng.tile(id, doc.depth));
        return (format!("a tile of {id:?} at {at:?}"), doc.write_tile(id, at, tile.as_deref()).into_iter().collect());
    }
    let mut layers = doc.layers.clone();
    let at = rng.below(layers.len() as u32) as usize;
    let id = layers[at].id;
    let (what, touched) = match rng.below(6) {
        0 if layers.len() > 1 => {
            layers.remove(at);
            ("removed", vec![id])
        }
        1 => {
            let first = *last + 1;
            layers.insert(at, rng.layer(last, 1, false));
            ("new below", (first..=*last).collect())
        }
        2 => {
            let layer = layers.remove(at);
            layers.insert(rng.below(layers.len() as u32 + 1) as usize, layer);
            ("moved", vec![id])
        }
        3 => {
            let layer = &mut layers[at];
            layer.visible = !layer.visible;
            ("shown or hidden", vec![id])
        }
        4 => {
            let layer = &mut layers[at];
            match &mut layer.content {
                Content::Pixels { offset, .. } if rng.one_in(2) => *offset = rng.offset(),
                content @ Content::Pixels { .. } => *content = rng.pixels(),
                Content::Adjustment(op) => *op = rng.op(),
                _ => layer.opacity = rng.unit(),
            }
            ("changed", vec![id])
        }
        _ => {
            layers[at].mask = rng.mask(!matches!(layers[at].content, Content::Group { isolated: false, .. }));
            ("new mask", vec![id])
        }
    };
    let dirty = doc.set_layers(layers, &touched);
    (format!("layer {id} {what}"), dirty)
}

#[test]
fn a_small_cache_only_costs_time() {
    seeds(30, |seed| {
        let (_, _, mut doc) = random(seed);
        let want: Vec<_> = (0..3).map(|level| tiles(&doc, level)).collect();
        for limit in [3 << 20, 0] {
            doc.set_cache_bytes(limit);
            for level in 0..3 {
                same(&format!("seed {seed}, {limit} bytes"), &doc, level, &want[level as usize], &tiles(&doc, level));
                assert!(cache(&doc).bytes() <= limit, "seed {seed}: kept {} of {limit} bytes", cache(&doc).bytes());
            }
        }
        assert_eq!(cache(&doc).bytes(), 0);
    });
}

pub fn layer(id: u64, content: Content) -> Layer {
    Layer {
        id,
        content,
        blend: BlendMode::Normal,
        composite: Composite::Over,
        blend_if: vec![],
        opacity: 1.0,
        visible: true,
        mask: vec![],
        mask_enabled: true,
        clipped: vec![],
    }
}

#[test]
fn an_edit_keeps_what_it_does_not_reach() {
    let mut doc = Document::new((1024, 256), Depth::U8, CACHE);
    let pixels = |id| layer(id, Content::pixels([0, 0]));
    let mut layers = vec![pixels(1), layer(2, Content::Adjustment(Op::BoxBlur { radius: 10 })), pixels(3)];
    doc.set_layers(layers.clone(), &[]);
    let tile = vec![200; PlaneId::Pixels(1).tile_bytes(Depth::U8)];
    for id in [1, 3] {
        for x in 0..4 {
            doc.write_tile(PlaneId::Pixels(id), (x, 0), Some(&tile));
        }
    }
    let below = |doc: &Document| cache(doc).count(|k| matches!(k, Key::Below { .. }));
    let views = |doc: &Document| cache(doc).count(|k| matches!(k, Key::View { .. }));
    tiles(&doc, 0);
    assert_eq!((below(&doc), views(&doc)), (4, 0));

    // Painting over the blur leaves what is under it.
    assert_eq!(doc.write_tile(PlaneId::Pixels(3), (1, 0), Some(&tile)), Some(Rect::new(256, 0, 512, 256)));
    assert_eq!(below(&doc), 4);
    // Painting under it takes that tile, and those the blur can carry it to: 10 pixels, or one
    // whole pixel of a preview at 1/16.
    assert_eq!(doc.write_tile(PlaneId::Pixels(1), (0, 0), Some(&tile)), Some(Rect::new(0, 0, 272, 256)));
    assert_eq!(below(&doc), 2);

    // A slider leaves the smaller copies of the layers, and what is under the blur.
    tiles(&doc, 1);
    assert_eq!((below(&doc), views(&doc)), (4, 4));
    layers[2].opacity = 0.5;
    assert_eq!(doc.set_layers(layers.clone(), &[3]), [Rect::new(0, 0, 1024, 256)]);
    assert_eq!((below(&doc), views(&doc)), (4, 4));
    // Another radius does not change what is under it, another opacity of the lowest layer does.
    layers[1].content = Content::Adjustment(Op::BoxBlur { radius: 5 });
    doc.set_layers(layers.clone(), &[2]);
    assert_eq!(below(&doc), 4);
    layers[0].opacity = 0.5;
    doc.set_layers(layers.clone(), &[1]);
    assert_eq!(below(&doc), 0);
    // They go with their layer.
    layers.pop();
    doc.set_layers(layers, &[3]);
    assert_eq!(views(&doc), 2);
}

/// Also in groups, and clipped to others.
fn find(layers: &mut [Layer], id: u64) -> Option<&mut Layer> {
    layers.iter_mut().find_map(|layer| {
        if layer.id == id {
            return Some(layer);
        }
        let Layer { clipped, content, .. } = layer;
        let inside = if let Content::Group { layers, .. } = content { find(layers, id) } else { None };
        inside.or_else(|| find(clipped, id))
    })
}

#[test]
fn changing_one_layer_again_and_again_shows_every_change() {
    let kept = std::sync::atomic::AtomicUsize::new(0);
    seeds(60, |seed| {
        let (mut rng, last, mut doc) = random(seed);
        // Mostly the same layer, and sometimes a tile painted on it or another edit in between.
        for round in 0..3 {
            let id = 1 + u64::from(rng.below(last as u32));
            for step in 0..4 {
                let level = rng.below(2) as u8;
                tiles(&doc, level);
                let mut layers = doc.layers.clone();
                find(&mut layers, id).expect("no layer went away").opacity = 0.1 + 0.2 * step as f32;
                let plane = PlaneId::Pixels(id);
                if doc.has_plane(plane) && rng.one_in(3) {
                    doc.write_tile(plane, (0, 0), Some(&rng.tile(plane, doc.depth)));
                } else {
                    doc.set_layers(layers, &[id]);
                }
                if rng.one_in(6) {
                    let mut layers = doc.layers.clone();
                    let other = rng.below(layers.len() as u32) as usize;
                    layers[other].opacity = rng.unit();
                    let other = layers[other].id;
                    doc.set_layers(layers, &[other]);
                }
                kept.fetch_add(doc.program.kept().len(), std::sync::atomic::Ordering::Relaxed);
                let what = format!("seed {seed}, layer {id}, round {round}, step {step}");
                same(&what, &doc, level, &tiles(&doc, level), &tiles(&afresh(&doc), level));
            }
        }
    });
    assert!(kept.into_inner() > 50, "hardly any document kept what is below a layer");
}

#[test]
fn only_repeated_changes_keep_what_is_below() {
    let mut doc = Document::new((256, 256), Depth::U8, CACHE);
    let mut layers: Vec<Layer> = (1..=5).map(|id| layer(id, Content::pixels([0, 0]))).collect();
    let tile = vec![200; PlaneId::Pixels(1).tile_bytes(Depth::U8)];
    doc.set_layers(layers.clone(), &[]);
    // Opening a document writes many tiles to a layer, but nobody looks in between.
    for _ in 0..2 {
        for id in 1..=5 {
            doc.write_tile(PlaneId::Pixels(id), (0, 0), Some(&tile));
        }
    }
    let mut below = |doc: &mut Document, id: u64| {
        layers[id as usize - 1].opacity *= 0.9;
        doc.set_layers(layers.clone(), &[id]);
        tiles(doc, 0);
        cache(doc).count(|k| matches!(k, Key::Below { .. }))
    };
    tiles(&doc, 0);
    // The first change, the second, and more.
    assert_eq!([4, 4, 4].map(|id| below(&mut doc, id)), [0, 1, 1]);
    // Another layer: what was kept goes.
    assert_eq!([5, 5].map(|id| below(&mut doc, id)), [0, 1]);
    // One layer under it is no work to save.
    assert_eq!([2, 2, 2].map(|id| below(&mut doc, id)), [0, 0, 0]);
    // A brush stroke is as good as a slider.
    let mut paint = |id| {
        doc.write_tile(PlaneId::Pixels(id), (0, 0), Some(&tile));
        tiles(&doc, 0);
        cache(&doc).count(|k| matches!(k, Key::Below { .. }))
    };
    assert_eq!([4, 4, 4].map(&mut paint), [0, 1, 1]);
}

#[test]
fn burning_black_into_white_leaves_it_white() {
    let mut doc = Document::new((256, 1), Depth::U8, CACHE);
    let tile = |px: fn(u8) -> [u8; 4]| (0..256 * 256).flat_map(|i| px((i % 256) as u8)).collect::<Vec<u8>>();
    for blend in [BlendMode::ColorBurn, BlendMode::VividLight] {
        let pixels = |id| layer(id, Content::pixels([0, 0]));
        // Clipped, so that all that shows is the blend.
        let base = Layer { clipped: vec![Layer { blend, ..pixels(2) }], ..pixels(1) };
        doc.set_layers(vec![base], &[]);
        doc.write_tile(PlaneId::Pixels(1), (0, 0), Some(&tile(|alpha| [255, 255, 255, alpha])));
        doc.write_tile(PlaneId::Pixels(2), (0, 0), Some(&tile(|_| [0, 0, 0, 255])));
        for (alpha, px) in tiles(&doc, 0).as_chunks::<4>().0[..256].iter().enumerate().skip(1) {
            assert_eq!(*px, [255, 255, 255, alpha as u8], "{blend:?}");
        }
    }
}

#[test]
fn previews_of_an_opaque_picture_are_opaque_up_to_the_edge() {
    for size in [(257, 3), (300, 511), (1, 1)] {
        let mut doc = Document::new(size, Depth::U8, CACHE);
        doc.set_layers(vec![layer(1, Content::pixels([0, 0]))], &[]);
        let tile = vec![255; PlaneId::Pixels(1).tile_bytes(Depth::U8)];
        for at in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            doc.write_tile(PlaneId::Pixels(1), at, Some(&tile));
        }
        for level in 0..10 {
            assert!(tiles(&doc, level).iter().all(|v| *v == 255), "{size:?} at level {level}");
        }
        let mut last = vec![7; tile.len()];
        doc.render_tile(1, (0, 0), &mut last).unwrap();
        assert_eq!(last[last.len() - 4..], [0; 4], "past the edge of {size:?}");
    }
}
