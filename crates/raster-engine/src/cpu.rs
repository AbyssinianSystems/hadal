// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The CPU's kernels: loops over blocks of pixels, plain Rust.

use crate::buffer::Buffer;
use crate::cache::Cache;
use crate::formulas::*;
use crate::kernels::{Bytes, Kernels, Raw, Shares};
use crate::maths::{FULL, from_whole, to_whole, whole};
use crate::model::{Band, Combine, Op};
use crate::op::box_blur;
use crate::paint::{Row, Style};
use crate::place::{Job, MOST, NEAREST_TIP};
use crate::region::{Picture, Px, Rect, Region};
use crate::simd::{N, load_block, pixel, set_pixel, store, widest, zip};
use crate::vector::vec4f;
use crate::{Depth, Lost, TILE};

pub struct Cpu;

impl Bytes for Picture {
    fn bytes(&self) -> usize {
        self.channels.iter().map(|c| c.bytes()).sum()
    }
}

/// It decodes tiles where they are.
pub enum NoTile {}

impl Bytes for NoTile {
    fn bytes(&self) -> usize {
        match *self {}
    }
}

impl Kernels for Cpu {
    type Picture = Picture;
    type Mask = Region;
    type View = View;
    type Tile = NoTile;

    /// The three pictures a step uses then fit in the processor's first cache (48 KiB).
    const BAND: u32 = 4;

    fn apart<R>(&self, work: impl FnOnce(&Cpu) -> R) -> R {
        work(self)
    }

    fn rect(picture: &Picture) -> Rect {
        picture.rect
    }

    fn filled(&self, rect: Rect, value: Px) -> Picture {
        Picture::filled(rect, value)
    }

    fn unwritten(&self, rect: Rect) -> Picture {
        Picture::of_any(rect)
    }

    fn filled_mask(&self, rect: Rect, value: f32) -> Region {
        Region::filled(rect, value)
    }

    fn duplicate(&self, picture: &Picture) -> Picture {
        picture.clone()
    }

    fn copy(&self, onto: &mut Picture, from: &Picture, by: (i32, i32)) {
        onto.copy(from, by);
    }

    fn decode(&self, _: &Cache<Cpu>, onto: &mut Picture, tile: Raw) {
        runs(tile, onto.rect, 4, |run, samples| decode_pixels(tile.depth, samples, onto.row_mut(run, run.y0)));
    }

    fn decode_mask(&self, _: &Cache<Cpu>, onto: &mut Region, tile: Raw) {
        runs(tile, onto.rect, 1, |run, samples| decode(tile.depth, samples, onto.row_mut(run, run.y0)));
    }

    fn shrink(&self, from: &Picture, rect: Rect, shares: Shares, depth: Depth) -> View {
        View::new(rect, depth, from.channels.iter().map(|c| shrink(rect, from.rect, shares, c)))
    }

    fn shrink_mask(&self, from: &Region, rect: Rect, shares: Shares, depth: Depth) -> View {
        View::new(rect, depth, std::iter::once(shrink(rect, from.rect, shares, &from.px)))
    }

    fn read(&self, onto: &mut Picture, view: &View) {
        let rect = onto.rect;
        onto.channels.iter_mut().enumerate().for_each(|(c, channel)| view.copy_to(c, rect, channel));
    }

    fn read_mask(&self, onto: &mut Region, view: &View) {
        view.copy_to(0, onto.rect, &mut onto.px);
    }

    fn resample(&self, onto: &mut Picture, from: &Picture, job: &Job, float: bool) {
        let [r, g, b, a] = from.channels.each_ref().map(|c| &c[..]);
        let px: Vec<Px> = r.iter().zip(g).zip(b.iter().zip(a)).map(|((r, g), (b, a))| [*r, *g, *b, *a]).collect();
        let (low, high) = if float { (f32::MIN, f32::MAX) } else { (0.0, 1.0) };
        resample(job, from.rect, &px, [0.0; 4], |at, row| {
            let [r, g, b, a] = onto.row_mut(at, at.y0);
            for ((p, (r, g)), (b, a)) in row.iter().zip(r.iter_mut().zip(g)).zip(b.iter_mut().zip(a)) {
                let done = settled(vec4f(p[0], p[1], p[2], p[3]), low, high);
                (*r, *g, *b, *a) = (done.x, done.y, done.z, done.w);
            }
        });
    }

    fn resample_mask(&self, onto: &mut Region, from: &Region, job: &Job, outside: f32) {
        resample(job, from.rect, from.px.as_chunks().0, [outside], |at, row| {
            onto.row_mut(at, at.y0).iter_mut().zip(row).for_each(|(to, [v])| *to = unit(*v));
        });
    }

    fn keep(&self, picture: Picture, depth: Depth) -> View {
        View::new(picture.rect, depth, picture.channels.iter().map(|c| c.to_vec()))
    }

    fn keep_mask(&self, mask: Region) -> View {
        View { rect: mask.rect, channels: vec![Samples::Float(mask.px.to_vec())] }
    }

    fn run(&self, op: &Op, input: &Picture, level: u8, float: bool) -> Picture {
        op.run(input, level, float)
    }

    fn run_on_mask(&self, op: &Op, mask: &Region, level: u8) -> Region {
        Region { rect: mask.rect, px: op.run_on_mask(mask.rect, &mask.px, level) }
    }

    fn brightness(&self, of: &Picture, rect: Rect, band: Band) -> Region {
        let band = band.numbers();
        from_picture(
            of,
            rect,
            #[inline(always)]
            |p| brightness_mask(p, band),
        )
    }

    fn hue(&self, of: &Picture, rect: Rect, center: f32, width: f32, softness: f32) -> Region {
        from_picture(
            of,
            rect,
            #[inline(always)]
            |p| hue_mask(p, center, width, softness),
        )
    }

    fn detail(&self, of: &Picture, rect: Rect, radius: u32, level: u8, band: Band) -> Region {
        let band = band.numbers();
        let mut grey = from_picture(of, rect, detail_grey);
        let mean = box_blur(rect, &grey.px, radius, level);
        zip(
            &mut grey.px,
            &mean,
            #[inline(always)]
            |v, mean| detail_mask(v, mean, band),
        );
        grey
    }

    fn combine(&self, mask: &mut Region, shape: &Region, combine: Combine, invert: bool) {
        // 1 minus the shape, or the shape.
        let (slope, offset) = if invert { (-1.0, 1.0) } else { (1.0, 0.0) };
        let (mask, shape) = (&mut mask.px, &shape.px);
        match combine {
            Combine::Intersect => zip(
                mask,
                shape,
                #[inline(always)]
                |m, s| intersect(m, slope_offset(s, slope, offset)),
            ),
            Combine::Add => zip(
                mask,
                shape,
                #[inline(always)]
                |m, s| add(m, slope_offset(s, slope, offset)),
            ),
            Combine::Subtract => zip(
                mask,
                shape,
                #[inline(always)]
                |m, s| take_away(m, slope_offset(s, slope, offset)),
            ),
            Combine::Exclude => zip(
                mask,
                shape,
                #[inline(always)]
                |m, s| exclude(m, slope_offset(s, slope, offset)),
            ),
        }
    }

    fn join(&self, style: &Style, onto: &mut Picture, own: &Picture, mask: Option<&Region>) {
        let rect = onto.rect;
        let [r, g, b, a] = onto.channels.each_mut().map(|c| c.chunks_exact_mut(rect.width()));
        style.join(r.zip(g).zip(b.zip(a)).zip(rect.y0..).map(|(((r, g), (b, a)), y)| Row {
            onto: [r, g, b, a],
            own: own.row(rect, y),
            mask: mask.map(|m| m.row(rect, y)),
            at: (rect.x0, y),
        }));
    }

    fn finish(&self, depth: Depth, done: &Picture, tile: Rect, out: &mut [u8]) -> Result<(), Lost> {
        let (rect, pixel) = (done.rect, 4 * depth.sample_bytes());
        for y in rect.y0..rect.y1 {
            let start = ((y - tile.y0) * TILE + rect.x0 - tile.x0) as usize * pixel;
            encode_pixels(depth, done.row(rect, y), &mut out[start..start + rect.width() * pixel]);
        }
        Ok(())
    }
}

/// Calls `f(run, samples)` for each stretch of a row in `rect` that lies on the tile, with the tile's
/// samples there.
fn runs(tile: Raw, rect: Rect, channels: usize, mut f: impl FnMut(Rect, &[u8])) {
    let edge = TILE as i32;
    let ((x0, y0), sample) = (tile.origin, channels * tile.depth.sample_bytes());
    let (left, right) = (x0.max(rect.x0 as i32), (x0 + edge).min(rect.x1 as i32));
    if left >= right {
        return;
    }
    for y in y0.max(rect.y0 as i32)..(y0 + edge).min(rect.y1 as i32) {
        let start = ((y - y0) * edge + left - x0) as usize * sample;
        let len = (right - left) as usize * sample;
        f(Rect::new(left as u32, y as u32, right as u32, y as u32 + 1), &tile.samples[start..start + len]);
    }
}

/// Channel by channel.
pub struct View {
    rect: Rect,
    channels: Vec<Samples>,
}

enum Samples {
    Whole(Vec<u16>),
    Float(Vec<f32>),
}

impl Bytes for View {
    fn bytes(&self) -> usize {
        let bytes = |s: &Samples| match s {
            Samples::Whole(v) => size_of_val(&v[..]),
            Samples::Float(v) => size_of_val(&v[..]),
        };
        self.channels.iter().map(bytes).sum()
    }
}

impl View {
    fn new(rect: Rect, depth: Depth, channels: impl Iterator<Item = Vec<f32>>) -> View {
        let keep =
            |c: Vec<f32>| if depth == Depth::F32 { Samples::Float(c) } else { Samples::Whole(c.into_iter().map(to_whole).collect()) };
        View { rect, channels: channels.map(keep).collect() }
    }

    /// Copies one channel of the pixels both cover into `out`, which fills `rect`.
    fn copy_to(&self, channel: usize, rect: Rect, out: &mut [f32]) {
        let both = rect.and(self.rect);
        let span = |r: Rect, y: u32| {
            let start = (y - r.y0) as usize * r.width() + (both.x0 - r.x0) as usize;
            start..start + both.width()
        };
        for y in both.y0..both.y1 {
            let (to, from) = (&mut out[span(rect, y)], span(self.rect, y));
            match &self.channels[channel] {
                Samples::Whole(v) => widest(
                    #[inline(always)]
                    || to.iter_mut().zip(&v[from]).for_each(|(o, v)| *o = from_whole(*v)),
                ),
                Samples::Float(v) => to.copy_from_slice(&v[from]),
            }
        }
    }
}

/// The mean of the two by two values of `from` under each pixel of `rect`.
fn shrink(rect: Rect, from: Rect, shares: Shares, values: &[f32]) -> Vec<f32> {
    let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let mut out = Vec::with_capacity(rect.area());
    for row in 0..rect.height() {
        let down = if row + 1 == rect.height() { shares.down } else { 0.5 };
        let top = &values[2 * row * from.width()..][..from.width()];
        let bottom = if down > 0.0 { &values[(2 * row + 1) * from.width()..][..from.width()] } else { top };
        let (tops, bottoms) = (top.as_chunks::<2>().0, bottom.as_chunks::<2>().0);
        out.extend(tops.iter().zip(bottoms).map(|(t, b)| mix((t[0] + t[1]) * 0.5, (b[0] + b[1]) * 0.5, down)));
        let last = 2 * (rect.width() - 1);
        let end = |row: &[f32]| if shares.across > 0.0 { mix(row[last], row[last + 1], shares.across) } else { row[last] };
        let value = mix(end(top), end(bottom), down);
        out.truncate((row + 1) * rect.width() - 1);
        out.push(value);
    }
    out
}

/// Straight samples to premultiplied pixels.
fn decode_pixels(depth: Depth, samples: &[u8], out: [&mut [f32]; 4]) {
    match depth {
        Depth::U8 => to_premultiplied(
            samples.as_chunks::<4>().0,
            out,
            #[inline(always)]
            |p| std::array::from_fn(|c| f32::from(p[c]) * (1.0 / 255.0)),
        ),
        Depth::U16 => to_premultiplied(
            samples.as_chunks::<8>().0,
            out,
            #[inline(always)]
            |p| std::array::from_fn(|c| f32::from(u16::from_ne_bytes([p[2 * c], p[2 * c + 1]])) * (1.0 / FULL)),
        ),
        Depth::F32 => to_premultiplied(
            samples.as_chunks::<16>().0,
            out,
            #[inline(always)]
            |p| std::array::from_fn(|c| f32::from_ne_bytes([p[4 * c], p[4 * c + 1], p[4 * c + 2], p[4 * c + 3]])),
        ),
    }
}

fn to_premultiplied<const B: usize>(from: &[[u8; B]], mut out: [&mut [f32]; 4], decode: impl Fn([u8; B]) -> Px) {
    widest(
        #[inline(always)]
        || {
            for (n, from) in from.chunks(N).enumerate() {
                let mut raw = [[0; B]; N];
                raw[..from.len()].copy_from_slice(from);
                let mut block = [[0.0; N]; 4];
                for (i, raw) in raw.iter().enumerate() {
                    let [r, g, b, a] = decode(*raw);
                    set_pixel(&mut block, i, premultiplied(vec4f(r, g, b, a)));
                }
                out.iter_mut().zip(&block).for_each(|(o, c)| store(&mut o[n * N..][..from.len()], c));
            }
        },
    );
}

fn decode(depth: Depth, samples: &[u8], out: &mut [f32]) {
    match depth {
        Depth::U8 => out.iter_mut().zip(samples).for_each(|(o, v)| *o = f32::from(*v) * (1.0 / 255.0)),
        Depth::U16 => {
            out.iter_mut().zip(samples.as_chunks().0).for_each(|(o, v)| *o = f32::from(u16::from_ne_bytes(*v)) * (1.0 / FULL));
        }
        Depth::F32 => out.iter_mut().zip(samples.as_chunks().0).for_each(|(o, v)| *o = f32::from_ne_bytes(*v)),
    }
}

/// Premultiplied pixels to straight samples.
pub fn encode_pixels(depth: Depth, px: [&[f32]; 4], out: &mut [u8]) {
    match depth {
        Depth::U8 => to_straight(
            px,
            out.as_chunks_mut::<4>().0,
            #[inline(always)]
            |p| std::array::from_fn(|c| whole(unit(p[c]) * 255.0) as u8),
        ),
        Depth::U16 => to_straight(
            px,
            out.as_chunks_mut::<8>().0,
            #[inline(always)]
            |p| {
                let [r, g, b, a] = p.map(|v| to_whole(v).to_ne_bytes());
                [r[0], r[1], g[0], g[1], b[0], b[1], a[0], a[1]]
            },
        ),
        Depth::F32 => to_straight(
            px,
            out.as_chunks_mut::<16>().0,
            #[inline(always)]
            |p| {
                let p = p.map(f32::to_ne_bytes);
                std::array::from_fn(|i| p[i / 4][i % 4])
            },
        ),
    }
}

fn to_straight<const B: usize>(px: [&[f32]; 4], out: &mut [[u8; B]], encode: impl Fn(Px) -> [u8; B]) {
    widest(
        #[inline(always)]
        || {
            let mut spare = [[0.0; N]; 4];
            for (n, out) in out.chunks_mut(N).enumerate() {
                let block = load_block(px, n * N..n * N + out.len(), &mut spare);
                let mut raw = [[0; B]; N];
                for (i, raw) in raw.iter_mut().enumerate() {
                    let p = straight(pixel(block, i));
                    *raw = encode([p.x, p.y, p.z, p.w]);
                }
                out.copy_from_slice(&raw[..out.len()]);
            }
        },
    );
}

/// `f` of every pixel in `rect`.
fn from_picture(picture: &Picture, rect: Rect, f: impl Fn(vec4f) -> f32) -> Region {
    let mut px = Buffer::with_room(rect.area());
    widest(
        #[inline(always)]
        || {
            let mut spare = [[0.0; N]; 4];
            for y in rect.y0..rect.y1 {
                let row = picture.row(rect, y);
                for start in (0..rect.width()).step_by(N) {
                    let end = (start + N).min(rect.width());
                    let block = load_block(row, start..end, &mut spare);
                    let mut lane = [0.0; N];
                    for (i, value) in lane.iter_mut().enumerate() {
                        *value = f(pixel(block, i));
                    }
                    px.extend_from_slice(&lane[..end - start]);
                }
            }
        },
    );
    Region { rect, px }
}

/// The pixels along one axis that a place is made from, and how much each counts.
struct Taps {
    first: i32,
    count: usize,
    weights: [f32; MOST_TAPS],
}

/// A cubic reaches 2 pixels both ways, widened up to `place::MOST`.
const MOST_TAPS: usize = 34;

impl Taps {
    /// Around `at`, for a filter that reaches `reach` when it is not widened.
    #[inline(always)]
    fn new(at: f32, wide: f32, reach: f32, filter: impl Fn(f32) -> f32) -> Taps {
        let (middle, reach) = (at - 0.5, reach * wide);
        let (first, end) = ((middle - reach).floor() as i32 + 1, (middle + reach).ceil() as i32);
        let count = ((end - first).max(0) as usize).min(MOST_TAPS);
        let (mut weights, by) = ([0.0; MOST_TAPS], 1.0 / wide);
        for (i, w) in weights[..count].iter_mut().enumerate() {
            *w = filter(((first + i as i32) as f32 - middle) * by);
        }
        Taps { first, count, weights }
    }

    /// The pixel that has the place in it, the later one if it is as good as between two.
    #[inline(always)]
    fn nearest(at: f32) -> Taps {
        let mut weights = [0.0; MOST_TAPS];
        weights[0] = 1.0;
        Taps { first: (at + NEAREST_TIP).floor() as i32, count: 1, weights }
    }

    /// Those that lie in `start..end`, with their positions counted from `start`.
    #[inline(always)]
    fn within(&self, origin: i32, start: u32, end: u32) -> (usize, &[f32]) {
        let first = origin + self.first - start as i32;
        let skip = (-first).clamp(0, self.count as i32);
        let stop = ((end - start) as i32 - first).clamp(skip, self.count as i32);
        ((first + skip) as usize, &self.weights[skip as usize..stop as usize])
    }
}

/// Calls `put(at, values)` for each row of the job's pixels. `px` fills `from`, and past it every value
/// is `outside`.
fn resample<const C: usize>(job: &Job, from: Rect, px: &[[f32; C]], outside: [f32; C], put: impl FnMut(Rect, &[[f32; C]])) {
    match job.reach {
        0.0 => resample_with(
            job,
            from,
            px,
            outside,
            put,
            #[inline(always)]
            |at, _| Taps::nearest(at),
        ),
        1.0 => resample_with(
            job,
            from,
            px,
            outside,
            put,
            #[inline(always)]
            |at, wide| Taps::new(at, wide, 1.0, tent),
        ),
        _ => resample_with(
            job,
            from,
            px,
            outside,
            put,
            #[inline(always)]
            |at, wide| Taps::new(at, wide, 2.0, cubic),
        ),
    }
}

#[inline(always)]
fn resample_with<const C: usize>(
    job: &Job,
    from: Rect,
    px: &[[f32; C]],
    outside: [f32; C],
    mut put: impl FnMut(Rect, &[[f32; C]]),
    taps: impl Fn(f32, f32) -> Taps,
) {
    let [mx, my, mw] = job.matrix;
    let mut out = vec![outside; job.rect.width()];
    widest(
        #[inline(always)]
        || {
            for y in job.rect.y0..job.rect.y1 {
                let dy = (y as i32 - job.middle.1) as f32 + 0.5;
                for (x, out) in (job.rect.x0..).zip(&mut out) {
                    let dx = (x as i32 - job.middle.0) as f32 + 0.5;
                    let w = mw[0] * dx + mw[1] * dy + mw[2];
                    *out = outside;
                    if w <= 0.0 {
                        continue;
                    }
                    let by = 1.0 / w;
                    let (u, v) = ((mx[0] * dx + mx[1] * dy + mx[2]) * by, (my[0] * dx + my[1] * dy + my[2]) * by);
                    let across = widened((mx[0] - u * mw[0]) * by, (mx[1] - u * mw[1]) * by, MOST);
                    let down = widened((my[0] - v * mw[0]) * by, (my[1] - v * mw[1]) * by, MOST);
                    let (across, down) = (taps(u, across), taps(v, down));
                    let (left, wx) = across.within(job.origin.0, from.x0, from.x1);
                    let (top, wy) = down.within(job.origin.1, from.y0, from.y1);
                    if wx.is_empty() || wy.is_empty() {
                        continue;
                    }
                    let mut sum = [0.0; C];
                    for (row, wy) in px[top * from.width()..].chunks(from.width()).zip(wy) {
                        let mut line = [0.0; C];
                        for (p, w) in row[left..left + wx.len()].iter().zip(wx) {
                            for c in 0..C {
                                line[c] += (p[c] - outside[c]) * w;
                            }
                        }
                        for c in 0..C {
                            sum[c] += line[c] * wy;
                        }
                    }
                    let all = |t: &Taps| t.weights[..t.count].iter().sum::<f32>();
                    let by = 1.0 / (all(&across) * all(&down));
                    for c in 0..C {
                        out[c] = outside[c] + sum[c] * by;
                    }
                }
                put(Rect { y0: y, y1: y + 1, ..job.rect }, &out);
            }
        },
    );
}
