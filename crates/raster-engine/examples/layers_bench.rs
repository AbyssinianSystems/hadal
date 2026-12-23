// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! How long a layered document takes to redraw, in process, on every core.
//!
//! ```text
//! cargo run --release -p raster-engine --example layers_bench -- [--runs N] [--threads N]
//! ```
//!
//! The documents are those of Cuttle's engine spike: an opaque layer, then layers with soft alpha
//! that take turns at Normal, Screen and Overlay, then a tone adjustment (Levels with a gamma). Each
//! run changes one layer's opacity and renders every tile in view, so nothing is reused but the
//! layers' smaller copies, which exist after the first run. That one is timed apart: it is what
//! opening a document costs.
//!
//! Times are for the engine alone. An app adds the port: about a copy per tile, and its own upload.

use raster_engine::{Band, Combine, Input};
use raster_engine::{BlendMode, Composite, Content, Depth, Document, Layer, MaskSource, MaskStep, Op, PlaneId, TILE};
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

struct Bench {
    doc: Document,
    layers: Vec<Layer>,
    size: (u32, u32),
    threads: usize,
    runs: usize,
}

impl Bench {
    /// `count` pixel layers, numbered from 1, with `more` on top.
    fn new(size: (u32, u32), count: u64, more: Vec<Layer>, threads: usize, runs: usize) -> Bench {
        let modes = [BlendMode::Normal, BlendMode::Screen, BlendMode::Overlay];
        let mut layers: Vec<Layer> = (0..count).map(|n| layer(n + 1, Content::Pixels { offset: [0, 0] })).collect();
        for (n, l) in layers.iter_mut().skip(1).enumerate() {
            l.blend = modes[n % 3];
        }
        layers.extend(more);
        let mut doc = Document::new(size, Depth::U8, CACHE);
        doc.set_layers(layers.clone(), &[]);
        for n in 0..count as u32 {
            for ty in 0..size.1.div_ceil(TILE) {
                for tx in 0..size.0.div_ceil(TILE) {
                    doc.write_tile(PlaneId::Pixels(u64::from(n) + 1), (tx as i32, ty as i32), Some(&picture(n, tx, ty)));
                }
            }
        }
        Bench { doc, layers, size, threads, runs }
    }

    /// Renders every tile at `level`.
    fn render(&self, level: u8) {
        let (cols, rows) = (self.size.0.div_ceil(TILE << level), self.size.1.div_ceil(TILE << level));
        let next = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..self.threads {
                s.spawn(|| {
                    let mut out = vec![0; PlaneId::Pixels(0).tile_bytes(Depth::U8)];
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed) as u32;
                        if i >= cols * rows {
                            return;
                        }
                        self.doc.render_tile(level, (i % cols, i / cols), &mut out);
                        std::hint::black_box(&out);
                    }
                });
            }
        });
    }

    /// Prints a row: the first render, then the median and the worst after an edit.
    fn report(&mut self, what: &str, level: u8, budget: Option<f64>) {
        let time = |b: &Bench| {
            let start = Instant::now();
            b.render(level);
            start.elapsed().as_secs_f64() * 1e3
        };
        let first = time(self);
        let mut times: Vec<f64> = (0..self.runs)
            .map(|i| {
                self.layers[1].opacity = 0.3 + 0.5 * i as f32 / self.runs as f32;
                let layers = self.layers.clone();
                let start = Instant::now();
                self.doc.set_layers(layers, &[2]);
                self.render(level);
                start.elapsed().as_secs_f64() * 1e3
            })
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
    let (mut runs, mut threads) = (10, std::thread::available_parallelism().map_or(1, |n| n.get()));
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let value = args.next().and_then(|v| v.parse().ok()).filter(|v| *v > 0);
        match (arg.as_str(), value) {
            ("--runs", Some(n)) => runs = n,
            ("--threads", Some(n)) => threads = n,
            _ => {
                eprintln!("usage: layers_bench [--runs N] [--threads N]");
                std::process::exit(2);
            }
        }
    }
    let tone = || layer(100, Content::Adjustment(Op::Levels { in_black: 0.0, in_white: 1.0, gamma: 1.1, out_black: 0.0, out_white: 1.0 }));
    println!("{threads} threads, {runs} runs, ms\n");
    println!("| What | First render | After an edit, p50 / worst | Budget |\n| --- | --- | --- | --- |");
    for count in [5, 20] {
        let mut bench = Bench::new(UHD, count, vec![tone()], threads, runs);
        bench.report(&format!("{count} layers, 3840 x 2160, full size"), 0, None);
    }
    let mut bench = Bench::new(LARGE, 5, vec![tone()], threads, runs);
    for (level, view) in [(1, "3840 x 2160"), (2, "1920 x 1080"), (3, "960 x 540")] {
        bench.report(&format!("5 layers, 33 MP, previewed at {view}"), level, Some(PREVIEW_BUDGET_MS));
    }
    drop(bench);
    let blur = layer(101, Content::Adjustment(Op::BoxBlur { radius: 20 }));
    let mut bench = Bench::new(UHD, 5, vec![blur], threads, runs);
    bench.report("5 layers under a 20 px blur, 3840 x 2160", 0, None);
    drop(bench);
    let bright = MaskSource::Brightness { of: Input::Below, band: Band { rise: [0.2, 0.4], fall: [0.8, 1.0] } };
    let mask = vec![MaskStep::Shape { source: bright, invert: false, combine: Combine::Intersect }];
    let mut bench = Bench::new(UHD, 5, vec![Layer { mask, ..tone() }], threads, runs);
    bench.report("5 layers, the adjustment masked by brightness, 3840 x 2160", 0, None);
}
