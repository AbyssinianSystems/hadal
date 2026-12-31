// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Both sides of [`Kernels`] against each other: each operation alone, then whole random documents.
//!
//! With no GPU the tests record SKIPPED and pass, unless `HADAL_REQUIRE_GPU=1` (CI sets it).

use crate::buffer::Buffer;
use crate::cache::Cache;
use crate::cpu::Cpu;
use crate::gpu::{Gpu, Recorder, adapters};
use crate::kernels::{Kernels, Raw, Shares};
use crate::model::*;
use crate::paint::{Kind, Style};
use crate::place::Job;
use crate::program::How;
use crate::region::{Picture, Px, Rect, Region};
use crate::tests::{CACHE, CHANNELS, MODES, OPERATORS, Rng, edit, fill, layer, random, seeds, tiles};
use crate::{Depth, Document, Engine, Lost, PlaneId, TILE, render};
use std::sync::{Arc, OnceLock};

/// The first GPU, a software one if there is no other.
fn gpu(test: &str) -> Option<&'static Arc<Gpu>> {
    static GPU: OnceLock<Option<(Arc<Gpu>, String)>> = OnceLock::new();
    let found = GPU.get_or_init(|| {
        let adapter = adapters().into_iter().next()?;
        let gpu = Gpu::open(&adapter).unwrap_or_else(|e| panic!("{adapter:?}: {e}"));
        Some((gpu, format!("{} ({:?}, {})", adapter.name, adapter.kind, adapter.driver)))
    });
    match found {
        Some((_, name)) => record(&format!("ran `raster-engine {test}` on {name}")),
        None => {
            record(&format!("SKIPPED `raster-engine {test}`: no GPU; unverified on this machine"));
            assert!(std::env::var("HADAL_REQUIRE_GPU").as_deref() != Ok("1"), "no GPU");
        }
    }
    found.as_ref().map(|(gpu, _)| gpu)
}

/// To stderr, and to the summary of a GitHub Actions job, where a green run shows what it ran on.
fn record(line: &str) {
    use std::io::Write as _;
    eprintln!("{line}");
    if let Some(path) = std::env::var_os("GITHUB_STEP_SUMMARY")
        && let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).open(path)
    {
        let _ = writeln!(f, "- GPU: {line}");
    }
}

/// A side whose pictures the test can write and read.
trait Open: Kernels {
    fn put(&self, rect: Rect, px: &[Px]) -> Self::Picture;
    fn put_mask(&self, rect: Rect, values: &[f32]) -> Self::Mask;
    fn get(&self, picture: &Self::Picture) -> Vec<f32>;
    fn get_mask(&self, mask: &Self::Mask) -> Vec<f32>;
}

impl Open for Cpu {
    fn put(&self, rect: Rect, px: &[Px]) -> Picture {
        Picture { rect, channels: std::array::from_fn(|c| Buffer::copy_of(&px.iter().map(|p| p[c]).collect::<Vec<_>>())) }
    }
    fn put_mask(&self, rect: Rect, values: &[f32]) -> Region {
        Region { rect, px: Buffer::copy_of(values) }
    }
    fn get(&self, picture: &Picture) -> Vec<f32> {
        (0..picture.rect.area()).flat_map(|i| [0, 1, 2, 3].map(|c| picture.channels[c][i])).collect()
    }
    fn get_mask(&self, mask: &Region) -> Vec<f32> {
        mask.px.to_vec()
    }
}

impl Open for Recorder {
    fn put(&self, rect: Rect, px: &[Px]) -> Self::Picture {
        self.upload(rect, bytemuck::cast_slice(px))
    }
    fn put_mask(&self, rect: Rect, values: &[f32]) -> Self::Mask {
        self.upload(rect, bytemuck::cast_slice(values))
    }
    fn get(&self, picture: &Self::Picture) -> Vec<f32> {
        self.download(picture).unwrap()
    }
    fn get_mask(&self, mask: &Self::Mask) -> Vec<f32> {
        self.download(mask).unwrap()
    }
}

/// Neither starts at 0, nor is as wide as a tile.
const RECT: Rect = Rect::new(37, 250, 37 + 83, 250 + 51);
/// What masks and layers that reach further cover.
const WIDE: Rect = Rect::new(20, 241, 150, 310);

struct Inputs {
    below: Vec<Px>,
    own: Vec<Px>,
    mask: Vec<f32>,
    shape: Vec<f32>,
    tile: Vec<u8>,
}

impl Inputs {
    fn new(rng: &mut Rng, depth: Depth) -> Inputs {
        Inputs {
            below: colours(rng, RECT, depth == Depth::F32),
            own: colours(rng, WIDE, depth == Depth::F32),
            mask: (0..WIDE.area()).map(|_| rng.unit()).collect(),
            shape: (0..WIDE.area()).map(|_| rng.unit()).collect(),
            tile: rng.tile(PlaneId::Pixels(1), depth),
        }
    }
}

/// Premultiplied, and often exactly on the numbers where a formula changes its mind.
fn colours(rng: &mut Rng, rect: Rect, float: bool) -> Vec<Px> {
    let mut value = || {
        let any = rng.unit();
        rng.pick(&[0.0, 0.25, 0.5, 1.0, any, any, any])
    };
    let mut pixel = || {
        let (r, g, b, a) = (value(), value(), value(), value());
        let by = if float { a * 1.5 } else { a };
        [r * by, g * by, b * by, a]
    };
    (0..rect.area()).map(|_| pixel()).collect()
}

/// Never for NaN.
fn near(want: f32, got: f32, most: f32) -> bool {
    (want - got).abs() <= most * want.abs().max(1.0)
}

/// Turned and smaller, larger and slanted, and in perspective, with each filter. They read past the
/// picture too.
fn jobs() -> Vec<(f32, Job)> {
    let mut out = vec![];
    for matrix in [
        [[1.4, -1.9, 11.3], [0.8, 1.3, 9.7], [0.0, 0.0, 1.0]],
        [[0.23, 0.1, 40.6], [0.0, 0.31, 30.2], [0.0, 0.0, 1.0]],
        [[1.2, 0.3, 21.3], [0.1, 1.7, 29.7], [0.011, -0.013, 1.0]],
    ] {
        for reach in [0.0, 1.0, 2.0] {
            out.push((reach, Job { rect: RECT, shrink: 0, from: WIDE, matrix, middle: (80, 270), origin: (55, 240), reach }));
        }
    }
    out
}

/// Everything in [`Kernels`], with a name for each result.
fn operations<K: Open>(k: &K, input: &Inputs, depth: Depth) -> Vec<(String, Vec<f32>)> {
    let float = depth == Depth::F32;
    let mut out = vec![];
    let below = || k.put(RECT, &input.below);
    let (own, mask, shape) = (k.put(WIDE, &input.own), k.put_mask(WIDE, &input.mask), k.put_mask(WIDE, &input.shape));

    let mut plain = |what: &str, picture: &K::Picture| out.push((what.to_string(), k.get(picture)));
    plain("filled", &k.filled(RECT, [0.1, 0.2, 0.3, 0.4]));
    plain("duplicate", &k.duplicate(&below()));
    let mut onto = below();
    k.copy(&mut onto, &k.filled(Rect::new(0, 260, 60, 280), [0.4, 0.3, 0.2, 0.9]), (0, 0));
    k.copy(&mut onto, &own, (30, -9));
    plain("copy", &onto);
    let cache = Cache::new(1 << 24);
    let raw = |id, samples| Raw { depth, id, at: (0, 0), origin: (-181, 262), samples };
    k.decode(&cache, &mut onto, raw(PlaneId::Pixels(1), &input.tile));
    plain("decode", &onto);
    let small = Rect::new(19, 125, 61, 151);
    let shares = Shares { across: 0.0, down: 0.2 };
    let from = Rect::new(38, 250, 121, 302);
    let larger = k.put(from, &input.own[..from.area()]);
    k.read(&mut onto, &k.shrink(&larger, small, shares, depth));
    let mut whole = k.filled(small, [0.0; 4]);
    k.read(&mut whole, &k.shrink(&larger, small, shares, depth));
    plain("shrink and read", &whole);
    for op in [
        Op::Invert,
        Op::Levels { in_black: 0.1, in_white: 0.9, gamma: 0.45, out_black: 0.05, out_white: 0.9 },
        Op::Levels { in_black: 0.2, in_white: 0.7, gamma: 1.0, out_black: 1.0, out_white: 0.0 },
        Op::SlopeOffsetPower { slope: [1.1, 0.9, 1.0], offset: [0.1, 0.0, -0.1], power: [1.0, 0.8, 2.2] },
        Op::SlopeOffsetPower { slope: [1.1, 0.9, 1.0], offset: [0.1, 0.0, -0.1], power: [1.0; 3] },
        Op::ClampAlpha { low: 0.2, high: 0.8 },
        Op::BoxBlur { radius: 3 },
        Op::BoxBlur { radius: 45 },
        Op::BoxBlur { radius: 500 },
    ] {
        for level in [0, 1] {
            plain(&format!("{op:?} at level {level}"), &k.run(&op, &own, level, float));
        }
    }

    for (reach, job) in jobs() {
        let mut onto = below();
        k.resample(&mut onto, &own, &job, float);
        plain(&format!("resample, reach {reach}"), &onto);
        let mut kept = k.filled(RECT, [0.0; 4]);
        k.read(&mut kept, &k.keep(onto, depth));
        plain("resample, keep and read", &kept);
    }

    let mut masks = |what: String, mask: &K::Mask| out.push((what, k.get_mask(mask)));
    let mut painted = k.filled_mask(WIDE, 0.3);
    masks("filled mask".into(), &painted);
    k.decode_mask(&cache, &mut painted, raw(PlaneId::Mask(1, 0), &input.tile[..PlaneId::Mask(1, 0).tile_bytes(depth)]));
    masks("decode mask".into(), &painted);
    let mut whole = k.filled_mask(small, 0.0);
    let larger = k.put_mask(from, &input.mask[..from.area()]);
    k.read_mask(&mut whole, &k.shrink_mask(&larger, small, shares, depth));
    masks("shrink and read mask".into(), &whole);
    for (reach, job) in jobs() {
        let mut onto = k.filled_mask(RECT, 0.0);
        k.resample_mask(&mut onto, &mask, &job, 0.3);
        masks(format!("resample mask, reach {reach}"), &onto);
        let mut kept = k.filled_mask(RECT, 0.0);
        k.read_mask(&mut kept, &k.keep_mask(onto));
        masks("resample, keep and read mask".into(), &kept);
    }
    for op in [
        Op::Invert,
        Op::Levels { in_black: 0.1, in_white: 0.9, gamma: 2.0, out_black: 0.05, out_white: 0.9 },
        Op::SlopeOffsetPower { slope: [1.5, 0.0, 0.0], offset: [-0.2, 0.0, 0.0], power: [0.7, 1.0, 1.0] },
        Op::BoxBlur { radius: 21 },
    ] {
        masks(format!("mask {op:?}"), &k.run_on_mask(&op, &mask, 0));
    }
    let band = Band { rise: [0.2, 0.4], fall: [0.6, 0.6] };
    masks("brightness".into(), &k.brightness(&own, RECT, band));
    masks("hue".into(), &k.hue(&own, RECT, 0.9, 0.3, 0.2));
    masks("hue, sharp".into(), &k.hue(&own, RECT, 0.21, 0.31, 0.0));
    masks("detail".into(), &k.detail(&own, RECT, 9, 0, Band { rise: [0.05, 0.1], fall: [1.0, 1.0] }));
    for combine in [Combine::Intersect, Combine::Add, Combine::Subtract, Combine::Exclude] {
        for invert in [false, true] {
            let mut mask = k.put_mask(WIDE, &input.mask);
            k.combine(&mut mask, &shape, combine, invert);
            masks(format!("{combine:?}, invert {invert}"), &mask);
        }
    }

    let how = |blend, composite| How { id: 0x1_2345_6789, blend, composite, opacity: 0.7, blend_if: vec![], mask: vec![] };
    let mut join = |what: String, kind, how: &How, full_size| {
        for masked in [false, true] {
            let mut onto = below();
            k.join(&Style { kind, how, float, full_size }, &mut onto, &own, masked.then_some(&mask));
            out.push((format!("{what}, masked {masked}"), k.get(&onto)));
        }
    };
    for blend in MODES {
        for kind in [Kind::Layer, Kind::Adjustment, Kind::ClippedLayer, Kind::ClippedAdjustment] {
            join(format!("{kind:?} {blend:?}"), kind, &how(blend, Composite::Over), true);
        }
    }
    join("a small layer that dissolves".into(), Kind::Layer, &how(BlendMode::Dissolve, Composite::Over), false);
    join("leave".into(), Kind::Leave, &how(BlendMode::Normal, Composite::Over), true);
    for composite in OPERATORS {
        join(format!("{composite:?}"), Kind::Layer, &how(BlendMode::Multiply, composite), true);
    }
    for channel in CHANNELS {
        for kind in [Kind::Layer, Kind::ClippedLayer] {
            let blend_if = [Input::Own, Input::Below].map(|of| BlendRange { of, channel, band }).to_vec();
            join(format!("{kind:?} if {channel:?}"), kind, &How { blend_if, ..how(BlendMode::Screen, Composite::Over) }, true);
        }
    }
    out
}

#[test]
fn every_operation_gives_the_same_on_both() {
    let Some(gpu) = gpu("every_operation_gives_the_same_on_both") else { return };
    let mut rng = Rng::new(7);
    let mut wrong = vec![];
    for depth in [Depth::U8, Depth::U16, Depth::F32] {
        let input = Inputs::new(&mut rng, depth);
        let (cpu, gpu) = (operations(&Cpu, &input, depth), operations(&Recorder::new(gpu), &input, depth));
        for ((what, want), (_, got)) in cpu.iter().zip(&gpu) {
            assert_eq!(want.len(), got.len(), "{what}");
            // A place in a picture carries the rounding error of a matrix, times how steep the picture is.
            let most = if what.starts_with("resample") { 1e-4 } else { 2e-5 };
            let off = want.iter().zip(got).position(|(w, g)| !near(*w, *g, most));
            wrong.extend(off.map(|i| format!("{depth:?} {what}: value {i} is {}, on the GPU {}", want[i], got[i])));
        }
    }
    assert!(wrong.is_empty(), "{} operations differ:\n{}", wrong.len(), wrong.join("\n"));
}

/// Opaque pixels average to exactly half a step again and again, and a steep mask shows a single step.
#[test]
fn smaller_copies_are_the_same_on_both() {
    fn copies<K: Open>(k: &K, px: &[Px], mask: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let (large, small) = (Rect::new(0, 0, 256, 256), Rect::new(0, 0, 128, 128));
        let shares = Shares { across: 0.5, down: 0.5 };
        let (mut onto, mut onto_mask) = (k.filled(small, [0.0; 4]), k.filled_mask(small, 0.0));
        k.read(&mut onto, &k.shrink(&k.put(large, px), small, shares, Depth::U16));
        k.read_mask(&mut onto_mask, &k.shrink_mask(&k.put_mask(large, mask), small, shares, Depth::U16));
        (k.get(&onto), k.get_mask(&onto_mask))
    }
    let Some(gpu) = gpu("smaller_copies_are_the_same_on_both") else { return };
    let mut rng = Rng::new(3);
    let mut value = || rng.below(65536) as f32 / 65535.0;
    let px: Vec<Px> = (0..256 * 256).map(|_| [value(), value(), value(), 1.0]).collect();
    let mask: Vec<f32> = (0..256 * 256).map(|_| value()).collect();
    let steps = |v: Vec<f32>| v.into_iter().map(|v| (v * 65535.0).round() as u32).collect::<Vec<_>>();
    let ((want, want_mask), (got, got_mask)) = (copies(&Cpu, &px, &mask), copies(&Recorder::new(gpu), &px, &mask));
    let differ = |want: Vec<f32>, got: Vec<f32>| steps(want).iter().zip(&steps(got)).filter(|(w, g)| w != g).count();
    assert_eq!((differ(want, got), differ(want_mask, got_mask)), (0, 0), "pixels and masks that differ");
}

/// The same document on the GPU, with nothing kept there yet.
fn on_gpu(doc: &Document, gpu: &Arc<Gpu>, cache_bytes: usize) -> Document {
    fill(doc, Document::on_gpu(gpu.clone(), doc.size, doc.depth, cache_bytes))
}

/// Premultiplied, so that colour counts as much as it shows.
fn shown(depth: Depth, samples: &[u8]) -> Vec<f32> {
    let values: Vec<f32> = match depth {
        Depth::U8 => samples.iter().map(|v| f32::from(*v) / 255.0).collect(),
        Depth::U16 => samples.as_chunks().0.iter().map(|v| f32::from(u16::from_ne_bytes(*v)) / 65535.0).collect(),
        Depth::F32 => samples.as_chunks().0.iter().map(|v| f32::from_ne_bytes(*v)).collect(),
    };
    values.as_chunks::<4>().0.iter().flat_map(|&[r, g, b, a]| [r * a, g * a, b * a, a]).collect()
}

#[test]
fn documents_look_the_same_on_both() {
    let Some(gpu) = gpu("documents_look_the_same_on_both") else { return };
    seeds(30, |seed| {
        let (_, _, doc) = random(seed);
        let there = on_gpu(&doc, gpu, CACHE);
        // The port's tolerances (`pictures.rs` in its conformance suite).
        let most = match doc.depth {
            Depth::U8 => 1.02 / 255.0,
            Depth::U16 => 4.0 / 65535.0,
            Depth::F32 => 1e-4,
        };
        for level in 0..3 {
            let (want, got) = (shown(doc.depth, &tiles(&doc, level)), shown(doc.depth, &tiles(&there, level)));
            let off = |i: &usize| !near(want[*i], got[*i], most);
            let wrong: Vec<usize> = (0..want.len()).filter(off).collect();
            // A rounding error can tip a pixel that sits on the edge of a sharp range or of its
            // random number. Those are few; a wrong kernel is not.
            assert!(
                wrong.len() <= want.len() / 20_000,
                "seed {seed}, level {level} of {:?}: {} of {} values differ, the first {} is {}, on the GPU {}\n{:#?}",
                doc.depth,
                wrong.len(),
                want.len(),
                wrong[0],
                want[wrong[0]],
                got[wrong[0]],
                doc.layers
            );
        }
    });
}

#[test]
fn tiles_on_the_gpu_equal_one_pass() {
    let Some(gpu) = gpu("tiles_on_the_gpu_equal_one_pass") else { return };
    seeds(15, |seed| {
        let doc = on_gpu(&random(seed).2, gpu, CACHE);
        let Engine::Gpu(_, cache, _) = &doc.engine else { unreachable!("made on the GPU") };
        for level in 0..2 {
            let k = Recorder::new(gpu);
            let whole = render::one_pass(&doc, &k, cache, level);
            let mut out = vec![0; PlaneId::Pixels(0).tile_bytes(doc.depth)];
            let mut want = out.clone();
            for at in doc.canvas(level).tiles() {
                k.finish(doc.depth, &whole, Rect::of_tile(at), &mut want).unwrap();
                doc.render_tile(level, at, &mut out).unwrap();
                assert!(out == want, "seed {seed}: tile {at:?} at level {level}\n{:#?}", doc.layers);
            }
        }
    });
}

#[test]
fn nothing_old_stays_on_the_gpu() {
    let Some(gpu) = gpu("nothing_old_stays_on_the_gpu") else { return };
    seeds(4, |seed| {
        let (mut rng, mut last, doc) = random(seed);
        let mut doc = on_gpu(&doc, gpu, CACHE);
        tiles(&doc, 1);
        for step in 0..3 {
            let (what, _) = edit(&mut rng, &mut last, &mut doc);
            // Without a cache nothing old can stay.
            let new = on_gpu(&doc, gpu, 0);
            for level in 0..2 {
                assert!(tiles(&doc, level) == tiles(&new, level), "seed {seed}, step {step}, {what}: level {level}\n{:#?}", doc.layers);
            }
        }
    });
}

#[test]
fn a_document_that_stays_near_equals_one_on_the_cpu() {
    let Some(gpu) = gpu("a_document_that_stays_near_equals_one_on_the_cpu") else { return };
    seeds(4, |seed| {
        let (mut rng, mut last, doc) = random(seed);
        let mut doc = on_gpu(&doc, gpu, CACHE);
        for step in 0..4 {
            // Both caches have to notice an edit, also the one that is not in use.
            doc.stay_near(true);
            tiles(&doc, 1);
            doc.stay_near(false);
            tiles(&doc, 1);
            let (what, _) = edit(&mut rng, &mut last, &mut doc);
            let cpu = fill(&doc, Document::new(doc.size, doc.depth, 0));
            let there = on_gpu(&doc, gpu, 0);
            for level in 0..2 {
                doc.stay_near(true);
                assert!(tiles(&doc, level) == tiles(&cpu, level), "seed {seed}, step {step}, {what}: near, level {level}");
                doc.stay_near(false);
                assert!(tiles(&doc, level) == tiles(&there, level), "seed {seed}, step {step}, {what}: far, level {level}");
            }
        }
    });
}

#[test]
fn a_tile_written_again_replaces_its_copy_on_the_gpu() {
    let Some(gpu) = gpu("a_tile_written_again_replaces_its_copy_on_the_gpu") else { return };
    let id = PlaneId::Pixels(1);
    let mut doc = Document::on_gpu(gpu.clone(), (TILE, TILE), Depth::U8, CACHE);
    let at = |offset| vec![layer(1, Content::pixels(offset))];
    let full = |v: u8| vec![v; id.tile_bytes(Depth::U8)];
    let first = |doc: &Document| tiles(doc, 0)[0];
    doc.set_layers(at([0, 0]), &[1]);
    for v in [255, 200] {
        doc.write_tile(id, (0, 0), Some(&full(v)));
        assert_eq!(first(&doc), v);
    }
    doc.set_layers(at([9, 0]), &[1]);
    assert_eq!(first(&doc), 0, "moved away");
    doc.set_layers(vec![], &[1]);
    doc.set_layers(at([0, 0]), &[1]);
    assert_eq!(first(&doc), 0, "a new layer with an old id");
    doc.write_tile(id, (0, 0), Some(&full(150)));
    assert_eq!(first(&doc), 150);
}

#[test]
fn a_lost_gpu_is_reported() {
    let Some(_) = gpu("a_lost_gpu_is_reported") else { return };
    let gpu = Gpu::open(&adapters()[0]).unwrap();
    let doc = on_gpu(&random(1).2, &gpu, CACHE);
    let mut out = vec![0; PlaneId::Pixels(0).tile_bytes(doc.depth)];
    assert_eq!(doc.render_tile(0, (0, 0), &mut out), Ok(()));
    gpu.lose();
    assert!(matches!(doc.render_tile(0, (0, 0), &mut out), Err(Lost(_))));
}
