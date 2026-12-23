// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! How long a layered document takes to redraw, in process, on every core.
//!
//! ```text
//! cargo run --release -p raster-engine --example layers_bench -- [--runs N] [--threads N] [--gpu N]
//! ```
//!
//! The documents are those of Tyrian's engine spike: an opaque layer, then layers with soft alpha
//! that take turns at Normal, Screen and Overlay, then a tone adjustment (Levels with a gamma). Each
//! run changes one layer's opacity and renders every tile in view. Only the layers' smaller copies and
//! what is below the changed layer are reused. Layer 2, counted from the bottom, is the worst place:
//! next to nothing is below it. The first render is timed apart: it is what opening a document costs.
//!
//! `--gpu 0` runs on the first GPU, and lists them all. `--threads` is then how many tiles are asked for at
//! once.
//!
//! Times are for the engine alone. An app adds the port: about a copy per tile, and its own upload.

use raster_engine::gpu::{Gpu, adapters};
use raster_engine::{Band, Combine, Input, Sampling, Transform};
use raster_engine::{BlendMode, Composite, Content, Depth, Document, Layer, MaskSource, MaskStep, Op, PlaneId, TILE};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

const CACHE: usize = 2 << 30;
const UHD: (u32, u32) = (3840, 2160);
/// 33 MP.
const LARGE: (u32, u32) = (7680, 4320);
/// `docs/design-engine-ports.md`, 3.6: a preview while a slider moves.
const PREVIEW_BUDGET_MS: f64 = 50.0;

fn layer(id: u64, content: Content) -> Layer {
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

#[derive(Clone)]
struct Setup {
    threads: usize,
    runs: usize,
    gpu: Option<Arc<Gpu>>,
}

struct Bench {
    doc: Document,
    layers: Vec<Layer>,
    size: (u32, u32),
    setup: Setup,
}

impl Bench {
    /// `count` pixel layers, numbered from 1, with `more` on top.
    fn new(size: (u32, u32), count: u64, more: Vec<Layer>, setup: &Setup) -> Bench {
        let modes = [BlendMode::Normal, BlendMode::Screen, BlendMode::Overlay];
        let mut layers: Vec<Layer> = (0..count).map(|n| layer(n + 1, Content::pixels([0, 0]))).collect();
        for (n, l) in layers.iter_mut().skip(1).enumerate() {
            l.blend = modes[n % 3];
        }
        layers.extend(more);
        let mut doc = match &setup.gpu {
            Some(gpu) => Document::on_gpu(gpu.clone(), size, Depth::U8, CACHE),
            None => Document::new(size, Depth::U8, CACHE),
        };
        doc.set_layers(layers.clone(), &[]);
        for n in 0..count as u32 {
            for ty in 0..size.1.div_ceil(TILE) {
                for tx in 0..size.0.div_ceil(TILE) {
                    doc.write_tile(PlaneId::Pixels(u64::from(n) + 1), (tx as i32, ty as i32), Some(&picture(n, tx, ty)));
                }
            }
        }
        Bench { doc, layers, size, setup: setup.clone() }
    }

    /// Renders every tile at `level`.
    fn render(&self, level: u8) {
        let (cols, rows) = (self.size.0.div_ceil(TILE << level), self.size.1.div_ceil(TILE << level));
        let next = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..self.setup.threads {
                s.spawn(|| {
                    let mut out = vec![0; PlaneId::Pixels(0).tile_bytes(Depth::U8)];
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed) as u32;
                        if i >= cols * rows {
                            return;
                        }
                        self.doc.render_tile(level, (i % cols, i / cols), &mut out).unwrap_or_else(|e| panic!("{e}"));
                        std::hint::black_box(&out);
                    }
                });
            }
        });
    }

    /// Prints a row: the first render, then the median and the worst while the opacity of layer `edited`,
    /// counted from the bottom, changes.
    fn report(&mut self, what: &str, edited: usize, level: u8, budget: Option<f64>) {
        self.report_edit(what, edited, level, budget, |layer, part| layer.opacity = 0.3 + 0.5 * part);
    }

    /// The same for any change: `edit` gets the layer and how far the runs are, 0 to 1. Not counted are
    /// the first two changes: the second one puts by what is below the layer.
    fn report_edit(&mut self, what: &str, edited: usize, level: u8, budget: Option<f64>, edit: impl Fn(&mut Layer, f32)) {
        let time = |b: &Bench| {
            let start = Instant::now();
            b.render(level);
            start.elapsed().as_secs_f64() * 1e3
        };
        let first = time(self);
        let id = self.layers[edited - 1].id;
        let mut times: Vec<f64> = (0..self.setup.runs + 2)
            .map(|i| {
                edit(&mut self.layers[edited - 1], i as f32 / self.setup.runs as f32);
                let layers = self.layers.clone();
                let start = Instant::now();
                self.doc.set_layers(layers, &[id]);
                self.render(level);
                start.elapsed().as_secs_f64() * 1e3
            })
            .skip(2)
            .collect();
        times.sort_by(f64::total_cmp);
        let (p50, worst) = (times[times.len() / 2], times[times.len() - 1]);
        let verdict = match budget {
            Some(b) if p50 <= b => format!("within {b} ms"),
            Some(b) => format!("over {b} ms"),
            None => String::new(),
        };
        println!("| {what} | {first:.0} | {p50:.0} / {worst:.0} | {verdict} |");
    }
}

/// Smooth gradients with a little noise; soft alpha on every layer but the first.
fn picture(n: u32, tx: u32, ty: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((TILE * TILE * 4) as usize);
    for i in 0..TILE * TILE {
        let (x, y) = (tx * TILE + i % TILE, ty * TILE + i / TILE);
        let noise = (x * 31 + y * 17 + n * 97) as u8 & 15;
        let shade = (x / 16 + y / 8 * (n + 1)) as u8;
        out.extend([shade ^ noise, shade.wrapping_add(80), 255 - shade, if n == 0 { 255 } else { (x / 12) as u8 }]);
    }
    out
}

fn main() {
    let mut setup = Setup { runs: 10, threads: std::thread::available_parallelism().map_or(1, |n| n.get()), gpu: None };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let value = args.next().and_then(|v| v.parse::<usize>().ok());
        match (arg.as_str(), value) {
            ("--runs", Some(n)) if n > 0 => setup.runs = n,
            ("--threads", Some(n)) if n > 0 => setup.threads = n,
            ("--gpu", Some(n)) => {
                let all = adapters();
                all.iter().enumerate().for_each(|(i, a)| println!("GPU {i}: {} ({:?}, {})", a.name, a.kind, a.driver));
                let adapter = all.get(n).unwrap_or_else(|| panic!("there is no GPU {n}"));
                setup.gpu = Some(Gpu::open(adapter).unwrap_or_else(|e| panic!("GPU {n}: {e}")));
            }
            _ => {
                eprintln!("usage: layers_bench [--runs N] [--threads N] [--gpu N]");
                std::process::exit(2);
            }
        }
    }
    let tone = || layer(100, Content::Adjustment(Op::Levels { in_black: 0.0, in_white: 1.0, gamma: 1.1, out_black: 0.0, out_white: 1.0 }));
    println!("{} threads, {} runs, ms\n", setup.threads, setup.runs);
    println!("| What | First render | After an edit, p50 / worst | Budget |\n| --- | --- | --- | --- |");
    for count in [5, 20] {
        let mut bench = Bench::new(UHD, count, vec![tone()], &setup);
        for edited in [2, count as usize] {
            bench.report(&format!("{count} layers, 3840 x 2160, full size, layer {edited}"), edited, 0, None);
        }
    }
    let mut bench = Bench::new(LARGE, 5, vec![tone()], &setup);
    for (level, view) in [(1, "3840 x 2160"), (2, "1920 x 1080"), (3, "960 x 540")] {
        for edited in [2, 5] {
            bench.report(&format!("5 layers, 33 MP, previewed at {view}, layer {edited}"), edited, level, Some(PREVIEW_BUDGET_MS));
        }
    }
    for (sampling, what) in [(Sampling::Linear, "Linear"), (Sampling::Cubic, "Cubic")] {
        for (level, view) in [(1, "3840 x 2160"), (2, "1920 x 1080")] {
            bench.report_edit(
                &format!("5 layers, 33 MP, one being turned ({what}), at {view}"),
                2,
                level,
                Some(PREVIEW_BUDGET_MS),
                |l, part| {
                    let (sin, cos) = f64::from(0.1 + part).sin_cos();
                    let matrix = [[cos, -sin, 1500.0], [sin, cos, -700.0], [0.0, 0.0, 1.0]];
                    l.content = Content::Pixels { offset: [0, 0], transform: Some(Transform { matrix, sampling }), repeat: None };
                },
            );
        }
    }
    bench.layers.swap(1, 2);
    bench.report("5 layers, 33 MP, a slider next to the turned one, at 3840 x 2160", 2, 1, Some(PREVIEW_BUDGET_MS));
    drop(bench);
    let blur = layer(101, Content::Adjustment(Op::BoxBlur { radius: 20 }));
    let mut bench = Bench::new(UHD, 5, vec![blur], &setup);
    bench.report("5 layers under a 20 px blur, 3840 x 2160, layer 2", 2, 0, None);
    drop(bench);
    let bright = MaskSource::Brightness { of: Input::Below, band: Band { rise: [0.2, 0.4], fall: [0.8, 1.0] } };
    let mask = vec![MaskStep::Shape { source: bright, invert: false, combine: Combine::Intersect }];
    let mut bench = Bench::new(UHD, 5, vec![Layer { mask, ..tone() }], &setup);
    bench.report("5 layers, the adjustment masked by brightness, 3840 x 2160, layer 2", 2, 0, None);
}
