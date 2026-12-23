// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Loops the compiler turns into vector instructions, and the widest of those the processor has.
//!
//! Every loop over pixels works on a [`Block`] of them in arrays of its own: the compiler then knows
//! that nothing overlaps and that every index is inside, and needs no checks. Results are the same on
//! every processor, because no step merges a multiplication and an addition.

#![allow(unsafe_code)]

use crate::vector::vec4f;
use std::ops::Range;

#[cfg(test)]
thread_local! {
    /// Makes [`widest`] act on this thread as on a processor without AVX2.
    pub static PLAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Pixels in a block.
pub const N: usize = 64;

/// One number for each pixel of a block.
pub type Lane = [f32; N];

/// The four channels of a block.
pub type Block = [Lane; 4];

/// Runs `f` compiled for AVX2 if the processor has it. Only what is inlined into `f` gains.
#[inline(always)]
pub fn widest<R>(f: impl FnOnce() -> R) -> R {
    #[cfg(target_arch = "x86_64")]
    {
        #[target_feature(enable = "avx2")]
        fn with_avx2<R>(f: impl FnOnce() -> R) -> R {
            f()
        }
        #[cfg(test)]
        let plain = PLAIN.get();
        #[cfg(not(test))]
        let plain = false;
        if !plain && std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: the processor has AVX2, the only thing the call asks for.
            return unsafe { with_avx2(f) };
        }
    }
    f()
}

#[inline(always)]
pub fn load(from: &[f32]) -> Lane {
    let mut lane = [0.0; N];
    lane[..from.len()].copy_from_slice(from);
    lane
}

/// `f` of each of four things. `<[T; 4]>::map` is not always inlined, and then copies whole blocks.
#[inline(always)]
pub fn four<T, R>([a, b, c, d]: [T; 4], f: impl Fn(T) -> R) -> [R; 4] {
    [f(a), f(b), f(c), f(d)]
}

/// The pixels at `at` of four channels, with zeros after them if they are fewer than a block.
#[inline(always)]
pub fn load_block(from: [&[f32]; 4], at: Range<usize>) -> Block {
    four(
        from,
        #[inline(always)]
        |c| load(&c[at.clone()]),
    )
}

#[inline(always)]
pub fn pixel(block: &Block, i: usize) -> vec4f {
    vec4f(block[0][i], block[1][i], block[2][i], block[3][i])
}

#[inline(always)]
pub fn set_pixel(block: &mut Block, i: usize, p: vec4f) {
    [block[0][i], block[1][i], block[2][i], block[3][i]] = [p.x, p.y, p.z, p.w];
}

/// `f(a, b)` of every pair, into `a`.
pub fn zip(a: &mut [f32], b: &[f32], f: impl Fn(f32, f32) -> f32) {
    widest(
        #[inline(always)]
        || a.iter_mut().zip(b).for_each(|(a, b)| *a = f(*a, *b)),
    );
}

/// Four equally long channels after `f` has changed each block of them.
pub fn map_blocks(from: [&[f32]; 4], f: impl Fn(&mut Block)) -> [Vec<f32>; 4] {
    let len = from[0].len();
    let mut out = from.map(|c| Vec::with_capacity(c.len()));
    widest(
        #[inline(always)]
        || {
            for start in (0..len).step_by(N) {
                let end = (start + N).min(len);
                let mut block = load_block(from, start..end);
                f(&mut block);
                out.iter_mut().zip(&block).for_each(|(o, b)| o.extend_from_slice(&b[..end - start]));
            }
        },
    );
    out
}
