// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! [`Kernels`] on the CPU, with loops as `raster_engine::simd` wants them.

use crate::formulas::*;
use crate::image::Level;
use crate::kernels::{At, Kernels, Part, Reload, Sample, Stamp, Style, Tip};
use brush_model::{Join, Mode};
use raster_engine::simd::{Block, Lane, N, copy_block, lanes, load_block, pixel, set_pixel, widest};
use raster_engine::vector::{vec3f, vec4f};
use raster_engine::{Depth, Lost, TILE};
use std::collections::HashMap;
use std::sync::Mutex;

const EDGE: usize = TILE as usize;
const NOTHING: vec4f = vec4f { x: 0.0, y: 0.0, z: 0.0, w: 0.0 };
/// Fewer pixels than this are not worth another thread.
const PIXELS_PER_THREAD: usize = 100_000;

pub struct Cpu {
    style: Style,
    /// Of all images: `Images::px`.
    images: Vec<u8>,
    threads: usize,
    tiles: HashMap<At, Tile>,
    lanes: Vec<Picked>,
}

struct Tile {
    before: Box<[u8]>,
    /// In the wet the layer as painted so far, else the stroke alone. Premultiplied, a list for each
    /// channel.
    px: [Box<[f32]>; 4],
    /// `before` with the stroke, as it was last asked for.
    now: Box<[u8]>,
}

/// What a lane of a wet brush carries.
#[derive(Clone, Copy)]
struct Picked {
    sum: vec4f,
    weight: f32,
    carried: vec4f,
    /// Whether it has picked up anything yet.
    has: bool,
    /// What the next dab is painted with.
    dab: vec4f,
}

const CLEAN: Picked = Picked { sum: NOTHING, weight: 0.0, carried: NOTHING, has: false, dab: NOTHING };

impl Cpu {
    pub fn new(style: Style, images: Vec<u8>, lanes: usize, threads: usize) -> Cpu {
        Cpu { style, images, threads, tiles: HashMap::new(), lanes: vec![CLEAN; lanes] }
    }

    /// Runs `work` on each item, on as many threads as `pixels` are worth.
    fn share_out<T: Send>(&self, items: Vec<T>, pixels: usize, work: impl Fn(T) + Sync) {
        let threads = self.threads.min(items.len()).min(pixels / PIXELS_PER_THREAD + 1);
        if threads <= 1 {
            return items.into_iter().for_each(work);
        }
        let queue = Mutex::new(items.into_iter());
        let next = || queue.lock().unwrap_or_else(|e| e.into_inner()).next();
        let run = || {
            while let Some(item) = next() {
                work(item);
            }
        };
        std::thread::scope(|s| {
            (1..threads).for_each(|_| drop(s.spawn(run)));
            run();
        });
    }
}

fn area(p: Part) -> usize {
    ((p.x1 - p.x0) * (p.y1 - p.y0)) as usize
}

/// The whole tiles among `work`, each once, for threads to share.
fn pick<W>(tiles: &mut HashMap<At, Tile>, work: impl Iterator<Item = (At, W)>) -> Vec<(&mut Tile, W)> {
    let mut work: HashMap<At, W> = work.collect();
    tiles.iter_mut().filter_map(|(at, tile)| Some((tile, work.remove(at)?))).collect()
}

impl Kernels for Cpu {
    fn set_threads(&mut self, threads: usize) {
        self.threads = threads;
    }

    fn open(&mut self, at: At, before: Box<[u8]>) {
        let mut tile = Tile { now: before.clone(), before, px: std::array::from_fn(|_| vec![0.0; EDGE * EDGE].into()) };
        tile.start(&self.style);
        self.tiles.insert(at, tile);
    }

    fn restart(&mut self) {
        for tile in self.tiles.values_mut() {
            tile.start(&self.style);
        }
        self.lanes.fill(CLEAN);
    }

    fn stamp(&mut self, work: &[(At, Vec<Stamp>)], lane: u32) {
        let pixels = work.iter().flat_map(|(_, stamps)| stamps).map(|s| area(s.part())).sum();
        let dab = self.lanes[lane as usize].dab;
        let mut tiles = std::mem::take(&mut self.tiles);
        let items = pick(&mut tiles, work.iter().map(|(at, stamps)| (*at, stamps)));
        self.share_out(items, pixels, |(tile, stamps)| {
            for s in stamps {
                tile.stamp(s, &self.style, &self.images, dab);
            }
        });
        self.tiles = tiles;
    }

    fn pick_up(&mut self, lane: u32, from: &[(At, Vec<Sample>)]) {
        let lane = &mut self.lanes[lane as usize];
        for (at, samples) in from {
            let px = &self.tiles[at].px;
            for s in samples {
                let i = s.index as usize;
                lane.sum = lane.sum + vec4f(px[0][i], px[1][i], px[2][i], px[3][i]) * s.weight;
                lane.weight += s.weight;
            }
        }
    }

    fn reload(&mut self, with: Reload) {
        let lane = &mut self.lanes[with.lane as usize];
        *lane = reloaded(lane, with, self.style.pigment);
    }

    fn finish(&mut self, wanted: &[(At, Part)]) -> Result<Vec<Vec<u8>>, Lost> {
        let pixels = wanted.iter().map(|(_, part)| area(*part)).sum();
        let mut tiles = std::mem::take(&mut self.tiles);
        let items = pick(&mut tiles, wanted.iter().copied());
        self.share_out(items, pixels, |(tile, part)| tile.finish(&self.style, part));
        self.tiles = tiles;
        Ok(wanted.iter().map(|(at, _)| self.tiles[at].now.to_vec()).collect())
    }
}

/// `reload` in `kernels.wgsl`.
fn reloaded(lane: &Picked, with: Reload, pigment: bool) -> Picked {
    // Past the edge of the canvas there is nothing to pick up.
    let found = if lane.weight > 0.0 { lane.sum * (1.0 / lane.weight) } else { lane.carried };
    let carried = lerp(found, lane.carried, if lane.has { with.keep } else { 0.0 });
    let paint = vec4f(with.color[0], with.color[1], with.color[2], 1.0);
    let dab = if pigment { worked_pigment(carried, paint, with.own) } else { worked(carried, paint, with.own) };
    Picked { carried, has: lane.has || lane.weight > 0.0, dab, ..CLEAN }
}

impl Tile {
    fn start(&mut self, style: &Style) {
        self.now.copy_from_slice(&self.before);
        if !style.wet {
            self.px.iter_mut().for_each(|c| c.fill(0.0));
            return;
        }
        for start in (0..EDGE * EDGE).step_by(N) {
            let mut block = [[0.0; N]; 4];
            widest(
                #[inline(always)]
                || {
                    read(style, &self.before, start, &mut block);
                    for i in 0..N {
                        let p = premultiplied(pixel(lanes(&block), i));
                        set_pixel(&mut block, i, p);
                    }
                },
            );
            self.px.iter_mut().zip(&block).for_each(|(to, from)| to[start..start + N].copy_from_slice(from));
        }
    }

    fn stamp(&mut self, s: &Stamp, style: &Style, images: &[u8], dab: vec4f) {
        // One loop for each way to paint, so that none of them asks which it is for every pixel.
        let color = vec3f(s.color[0], s.color[1], s.color[2]);
        match (style.wet, style.pigment) {
            (false, false) => self.each(s, style, images, s.flow, |b, a| laid(b, color, a, s.opacity)),
            (false, true) => self.each(s, style, images, s.flow, |b, a| laid_pigment(b, color, a, s.opacity)),
            (true, false) => self.each(s, style, images, s.flow * s.opacity, |p, a| worked(p, dab, a)),
            (true, true) => self.each(s, style, images, s.flow * s.opacity, |p, a| worked_pigment(p, dab, a)),
        }
    }

    /// `f` of every pixel under a dab and how much of it lands there.
    fn each(&mut self, s: &Stamp, style: &Style, images: &[u8], strength: f32, f: impl Fn(vec4f, f32) -> vec4f) {
        let part = s.part();
        widest(
            #[inline(always)]
            || {
                let mut block = [[0.0; N]; 4];
                for y in part.y0..part.y1 {
                    for x in (part.x0..part.x1).step_by(N) {
                        let len = (part.x1 - x).min(N as u32) as usize;
                        let shape = coverage(s, style, images, x, y);
                        if shape.iter().all(|a| *a == 0.0) {
                            continue;
                        }
                        let start = y as usize * EDGE + x as usize;
                        copy_block([0, 1, 2, 3].map(|c| &self.px[c][start..start + len]), 0..len, &mut block);
                        for (i, a) in shape.iter().enumerate() {
                            let p = f(pixel(lanes(&block), i), a * strength);
                            set_pixel(&mut block, i, p);
                        }
                        self.px.iter_mut().zip(&block).for_each(|(to, from)| to[start..start + len].copy_from_slice(&from[..len]));
                    }
                }
            },
        );
    }

    fn finish(&mut self, style: &Style, part: Part) {
        match (style.wet, style.mode, style.pigment) {
            (true, Mode::Inside, _) => {
                self.settle(style, part, |b, p| if b.w == 0.0 || p.w == 0.0 || p == premultiplied(b) { b } else { inside_wet(b, p) })
            }
            (_, Mode::Inside, false) => self.settle(style, part, |b, s| if s.w == 0.0 || b.w == 0.0 { b } else { inside(b, s) }),
            (_, Mode::Inside, true) => self.settle(style, part, |b, s| if s.w == 0.0 || b.w == 0.0 { b } else { inside_pigment(b, s) }),
            (true, ..) => self.settle(style, part, |b, p| if p == premultiplied(b) { b } else { straight(p) }),
            (_, Mode::Erase, _) => self.settle(style, part, |b, s| if s.w == 0.0 { b } else { straight(erased(premultiplied(b), s)) }),
            (_, Mode::Paint, false) => self.settle(style, part, |b, s| if s.w == 0.0 { b } else { straight(over(premultiplied(b), s)) }),
            (_, Mode::Paint, true) => {
                self.settle(style, part, |b, s| if s.w == 0.0 { b } else { straight(over_pigment(premultiplied(b), s)) });
            }
            // The layer lies on the stroke.
            (_, Mode::Behind, false) => self.settle(style, part, |b, s| if s.w == 0.0 { b } else { straight(over(s, premultiplied(b))) }),
            (_, Mode::Behind, true) => {
                self.settle(style, part, |b, s| if s.w == 0.0 { b } else { straight(over_pigment(s, premultiplied(b))) });
            }
        }
    }

    /// `f` of each straight pixel as it was and what was painted, into `now`.
    fn settle(&mut self, style: &Style, part: Part, f: impl Fn(vec4f, vec4f) -> vec4f) {
        // Whole blocks: what lies beside the part comes out as it was.
        let (from, to) = (part.x0 as usize / N * N, part.x1 as usize);
        widest(
            #[inline(always)]
            || {
                let mut spare = [[0.0; N]; 4];
                for y in part.y0 as usize..part.y1 as usize {
                    for x in (from..to).step_by(N) {
                        let start = y * EDGE + x;
                        let mut block = [[0.0; N]; 4];
                        read(style, &self.before, start, &mut block);
                        let painted = load_block([0, 1, 2, 3].map(|c| &self.px[c][start..start + N]), 0..N, &mut spare);
                        for i in 0..N {
                            let p = f(pixel(lanes(&block), i), pixel(painted, i));
                            set_pixel(&mut block, i, p);
                        }
                        write(style, &mut self.now, start, &block);
                    }
                }
            },
        );
    }
}

/// How much of a dab lands on the `N` pixels from (x, y), before flow. Past its part it is anything.
#[inline(always)]
fn coverage(s: &Stamp, style: &Style, images: &[u8], x: u32, y: u32) -> Lane {
    let mut lane = tip(style.tip, s.to, s.at, s, 0, images, x, y);
    if let Some((kind, join)) = style.second {
        let second = tip(kind, s.second_to, s.second_at, s, 1, images, x, y);
        joined(&mut lane, &second, join, s.second);
    }
    if let Some(join) = style.grain {
        let (level, mut grain) = (s.level(2), [0.0; N]);
        for (i, v) in grain.iter_mut().enumerate() {
            let gx = s.grain_at[0] + (x as f32 + i as f32) * s.grain_step[0];
            let gy = s.grain_at[1] + y as f32 * s.grain_step[1];
            *v = look(images, level, gx, gy, true);
        }
        joined(&mut lane, &grain, join, s.grain);
    }
    lane
}

#[inline(always)]
#[allow(clippy::too_many_arguments)] // One of two tips of a stamp.
fn tip(kind: Tip, to: [f32; 4], at: [f32; 2], s: &Stamp, n: usize, images: &[u8], x: u32, y: u32) -> Lane {
    let (to, dy, left) = (vec4f(to[0], to[1], to[2], to[3]), y as f32 - at[1], x as f32 - at[0]);
    let mut lane = [0.0; N];
    match kind {
        Tip::Round => {
            for (i, v) in lane.iter_mut().enumerate() {
                *v = round_tip(left + i as f32, dy, to, s.hardness);
            }
        }
        Tip::Image => {
            let level = s.level(n);
            let half = [level.width as f32 * 0.5, level.height as f32 * 0.5];
            for (i, v) in lane.iter_mut().enumerate() {
                let dx = left + i as f32;
                let (u, w) = (dx * to.x + dy * to.y, dx * to.z + dy * to.w);
                *v = look(images, level, (u + 1.0) * half[0] - 0.5, (w + 1.0) * half[1] - 0.5, false);
            }
        }
    }
    lane
}

/// An image at (x, y), 0 being the middle of its first pixel. It repeats, or is 0 past its edge.
#[inline(always)]
fn look(images: &[u8], level: Level, x: f32, y: f32, repeats: bool) -> f32 {
    let (left, top) = (x.floor(), y.floor());
    let (w, h) = (level.width as i32, level.height as i32);
    let texel = |x: i32, y: i32| {
        let (x, y) = if repeats { (x.rem_euclid(w), y.rem_euclid(h)) } else { (x, y) };
        if x < 0 || y < 0 || x >= w || y >= h {
            return 0.0;
        }
        f32::from(images[level.start as usize + (y * w + x) as usize]) / 255.0
    };
    // Far outside, adding 1 must not overflow.
    let (l, t) = (left.clamp(-1e6, 1e6) as i32, top.clamp(-1e6, 1e6) as i32);
    between(texel(l, t), texel(l + 1, t), texel(l, t + 1), texel(l + 1, t + 1), x - left, y - top)
}

#[inline(always)]
fn joined(lane: &mut Lane, with: &Lane, join: Join, depth: f32) {
    let f = match join {
        Join::Multiply => join_multiply,
        Join::Subtract => join_subtract,
        Join::Darken => join_darken,
        Join::Lighten => join_lighten,
    };
    lane.iter_mut().zip(with).for_each(|(t, s)| *t = as_deep(*t, f(*t, *s), depth));
}

/// `N` straight pixels from pixel `start` on. A mask's value is an opaque grey.
#[inline(always)]
fn read(style: &Style, from: &[u8], start: usize, block: &mut Block) {
    let channels = if style.mask { 1 } else { 4 };
    let size = style.depth.sample_bytes();
    let from = &from[start * channels * size..][..N * channels * size];
    match style.depth {
        Depth::U8 => spread(style.mask, block, |i| f32::from(from[i]) / 255.0),
        Depth::U16 => spread(style.mask, block, |i| f32::from(u16::from_ne_bytes([from[2 * i], from[2 * i + 1]])) / 65535.0),
        Depth::F32 => {
            let from = from.as_chunks::<4>().0;
            spread(style.mask, block, |i| f32::from_ne_bytes(from[i]));
        }
    }
}

#[inline(always)]
fn spread(mask: bool, block: &mut Block, sample: impl Fn(usize) -> f32) {
    for i in 0..N {
        let p = if mask {
            let v = sample(i);
            vec4f(v, v, v, 1.0)
        } else {
            vec4f(sample(4 * i), sample(4 * i + 1), sample(4 * i + 2), sample(4 * i + 3))
        };
        set_pixel(block, i, p);
    }
}

#[inline(always)]
fn write(style: &Style, to: &mut [u8], start: usize, block: &Block) {
    let channels = if style.mask { 1 } else { 4 };
    let size = style.depth.sample_bytes();
    let to = &mut to[start * channels * size..][..N * channels * size];
    for i in 0..N * channels {
        let v = block[i % channels][i / channels];
        match style.depth {
            // Adding a half and cutting off rounds.
            Depth::U8 => to[i] = (unit(v) * 255.0 + 0.5) as u8,
            Depth::U16 => to[2 * i..2 * i + 2].copy_from_slice(&((unit(v) * 65535.0 + 0.5) as u16).to_ne_bytes()),
            Depth::F32 => to[4 * i..4 * i + 4].copy_from_slice(&v.to_ne_bytes()),
        }
    }
}

const _: () = assert!(EDGE.is_multiple_of(N));
