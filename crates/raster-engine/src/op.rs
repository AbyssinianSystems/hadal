// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Operations on a region. What a region lacks around its edges makes its outer pixels wrong as far
//! as the operation reads; the caller asks for that much more than it uses.

use crate::buffer::Buffer;
use crate::formulas::{clamp_alpha, even_levels, invert, levels, slope_offset, slope_offset_power};
use crate::maths::{max, min};
use crate::model::Op;
use crate::region::{Picture, Rect};
use crate::simd::{Block, N, lanes, map_blocks, pixel, set_pixel, widest};

impl Op {
    /// Runs on premultiplied pixels at `level`. `float`: keep colours outside 0 to 1.
    pub(crate) fn run(&self, input: &Picture, level: u8, float: bool) -> Picture {
        match *self {
            Op::Invert => each_colour(
                input,
                float,
                #[inline(always)]
                |v, _| invert(v),
            ),
            Op::Levels { in_black, in_white, gamma, out_black, out_white } => {
                let (scale, exponent, range) = (1.0 / (in_white - in_black), 1.0 / gamma, out_white - out_black);
                if gamma == 1.0 {
                    each_colour(
                        input,
                        float,
                        #[inline(always)]
                        |v, _| even_levels(v, in_black, scale, out_black, range),
                    )
                } else {
                    each_colour(
                        input,
                        float,
                        #[inline(always)]
                        |v, _| levels(v, in_black, scale, exponent, out_black, range),
                    )
                }
            }
            Op::BoxBlur { radius } => {
                let mut channels = input.channels.iter().map(|c| box_blur(input.rect, c, radius, level));
                Picture { rect: input.rect, channels: std::array::from_fn(|_| channels.next().expect("four channels")) }
            }
            Op::SlopeOffsetPower { slope, offset, power } => {
                if power == [1.0; 3] {
                    each_colour(
                        input,
                        float,
                        #[inline(always)]
                        |v, k| slope_offset(v, slope[k], offset[k]),
                    )
                } else {
                    each_colour(
                        input,
                        float,
                        #[inline(always)]
                        |v, k| slope_offset_power(v, slope[k], offset[k], power[k]),
                    )
                }
            }
            Op::ClampAlpha { low, high } => each_block(
                input,
                #[inline(always)]
                |block| {
                    for i in 0..N {
                        let clamped = clamp_alpha(pixel(lanes(block), i), low, high);
                        set_pixel(block, i, clamped);
                    }
                },
            ),
        }
    }

    /// Runs on a mask that fills `rect`, as on an opaque grey picture.
    pub(crate) fn run_on_mask(&self, rect: Rect, mask: &[f32], level: u8) -> Buffer {
        if let Op::BoxBlur { radius } = self {
            return box_blur(rect, mask, *radius, level);
        }
        let grey = Picture { rect, channels: [mask, mask, mask, &vec![1.0; mask.len()]].map(Buffer::copy_of) };
        let [red, ..] = self.run(&grey, level, false).channels;
        red
    }

    /// How far it reads at `level`, in pixels of that level.
    pub(crate) fn reach_at(&self, level: u8) -> u32 {
        match self {
            Op::BoxBlur { radius } => window(*radius, level).reach(),
            _ => 0,
        }
    }
}

fn each_block(input: &Picture, f: impl Fn(&mut Block)) -> Picture {
    Picture { rect: input.rect, channels: map_blocks(input.channels.each_ref().map(|c| &c[..]), f) }
}

/// Replaces every straight colour value `v` of channel `k` with `f(v, k)`.
fn each_colour(input: &Picture, float: bool, f: impl Fn(f32, usize) -> f32) -> Picture {
    let (low, high) = if float { (f32::MIN, f32::MAX) } else { (0.0, 1.0) };
    each_block(
        input,
        #[inline(always)]
        |[r, g, b, a]| {
            // A loop for each channel: with a power in it, the compiler gives up on all three in one.
            let mut by = [0.0; N];
            for (by, a) in by.iter_mut().zip(&*a) {
                *by = if *a > 0.0 { 1.0 / *a } else { 0.0 };
            }
            for (k, channel) in [r, g, b].into_iter().enumerate() {
                let mut done = [0.0; N];
                for i in 0..N {
                    done[i] = min(max(f(channel[i] * by[i], k), low), high) * a[i];
                }
                *channel = done;
            }
        },
    )
}

/// The pixels a box blur averages: `whole` on each side of the middle one, and `part` of one more.
#[derive(Clone, Copy)]
pub struct Window {
    pub whole: usize,
    pub part: f64,
}

impl Window {
    /// What one pixel counts.
    pub fn share(&self) -> f64 {
        1.0 / (2.0 * self.whole as f64 + 1.0 + 2.0 * self.part)
    }

    fn reach(&self) -> u32 {
        self.whole as u32 + u32::from(self.part > 0.0)
    }
}

/// The window of a full-size `radius` at `level`, never narrower than one pixel.
pub fn window(radius: u32, level: u8) -> Window {
    let side = (f64::from(2 * radius + 1) / f64::from(1u32 << level) - 1.0).max(0.0) / 2.0;
    Window { whole: side as usize, part: side.fract() }
}

pub fn blur_reach(radius: u32, level: u8) -> u32 {
    window(radius, level).reach()
}

/// How many full-size pixels a change can move, at whatever level is looked at. A preview reads whole
/// pixels of its own size, so this can be up to twice the radius.
pub fn blur_spread(radius: u32) -> u32 {
    // Past these levels the window is one pixel.
    let levels = (0..32).take_while(|level| 1u32 << level <= 2 * radius);
    levels.map(|level| blur_reach(radius, level as u8) << level).max().unwrap_or(0)
}

/// `v` to the nearest multiple of 2^-30. An `f64` holds sums of those without rounding up to 2^23,
/// so for a window of 513 pixels as bright as 16 000.
#[inline(always)]
fn exact(v: f32) -> f64 {
    // An f64 of this size has no digits past 2^-30.
    const ROUND: f64 = 6_291_456.0;
    (f64::from(v) + ROUND) - ROUND
}

/// The mean around every value of `input`, which fills `rect`. Past its edges the nearest value
/// repeats.
///
/// The running sums add up [`exact`] numbers, so they are exact too: otherwise what leaves the window
/// would leave a rest behind, and pixels would depend on where the region starts.
pub fn box_blur(rect: Rect, input: &[f32], radius: u32, level: u8) -> Buffer {
    let w = window(radius, level);
    let (width, height) = (rect.width(), rect.height());
    let by = w.share();
    // Before the start and past the end: the first and the last.
    let clamp = |i: isize, len: usize| i.clamp(0, len as isize - 1) as usize;
    let whole = w.whole as isize;

    let mut across = Buffer::with_room(input.len());
    // A row with its ends repeated as far as the window reaches.
    let pad = w.whole + 1;
    let mut padded = vec![0.0f64; width + 2 * pad];
    for row in input.chunks_exact(width) {
        padded[..pad].fill(exact(row[0]));
        padded[pad + width..].fill(exact(row[width - 1]));
        padded[pad..].iter_mut().zip(row).for_each(|(p, v)| *p = exact(*v));
        let mut sum: f64 = padded[1..2 * pad].iter().sum();
        let (before, leaves, enters) = (&padded[..width], &padded[1..=width], &padded[2 * pad..]);
        across.extend(before.iter().zip(leaves).zip(enters).map(|((before, leaves), enters)| {
            let mean = (sum + (before + enters) * w.part) * by;
            sum += enters - leaves;
            mean as f32
        }));
    }

    // Row by row, with a sum per column.
    let row = |i: isize| &across[clamp(i, height) * width..][..width];
    let mut sums = vec![0.0f64; width];
    for i in -whole..=whole {
        sums.iter_mut().zip(row(i)).for_each(|(s, v)| *s += exact(*v));
    }
    let mut out = Buffer::filled(input.len(), 0.0);
    widest(
        #[inline(always)]
        || {
            for (i, out) in out.chunks_exact_mut(width).enumerate() {
                let i = i as isize;
                let (before, leaves, enters) = (row(i - whole - 1), row(i - whole), row(i + whole + 1));
                for ((((out, sum), before), leaves), enters) in out.iter_mut().zip(&mut sums).zip(before).zip(leaves).zip(enters) {
                    let (before, leaves, enters) = (exact(*before), exact(*leaves), exact(*enters));
                    *out = ((*sum + (before + enters) * w.part) * by) as f32;
                    *sum += enters - leaves;
                }
            }
        },
    );
    out
}
