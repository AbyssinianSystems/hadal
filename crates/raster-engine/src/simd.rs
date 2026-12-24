// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Loops the compiler turns into vector instructions, and the widest of those the processor has.
//!
//! Every loop over pixels works on a [`Block`] of them in arrays of its own: the compiler then knows
//! that nothing overlaps and that every index is inside, and needs no checks. Results are the same on
//! every processor, because no step merges a multiplication and an addition.

#![allow(unsafe_code)]

use crate::buffer::Buffer;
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

/// Four channels of a block that is only read, where they are.
pub type Lanes<'a> = [&'a Lane; 4];

/// `from` as a block, without a copy if it is a whole one. Otherwise `spare` holds it, with zeros after.
#[inline(always)]
pub fn load<'a>(from: &'a [f32], spare: &'a mut Lane) -> &'a Lane {
    if let Ok(lane) = from.try_into() {
        return lane;
    }
    fill(spare, from);
    spare
}

/// Written out, because the compiler makes a call of any longer copy, and of a loop too.
#[inline(always)]
fn copy(to: &mut Lane, from: &Lane) {
    let (to, from) = (to.as_chunks_mut::<{ N / 8 }>().0, from.as_chunks::<{ N / 8 }>().0);
    to[0] = from[0];
    to[1] = from[1];
    to[2] = from[2];
    to[3] = from[3];
    to[4] = from[4];
    to[5] = from[5];
    to[6] = from[6];
    to[7] = from[7];
}

/// Writes the start of a block over `to`, which is no longer than one.
#[inline(always)]
pub fn store(to: &mut [f32], lane: &Lane) {
    if let Ok(to) = <&mut Lane>::try_from(&mut *to) {
        copy(to, lane);
    } else {
        to.copy_from_slice(&lane[..to.len()]);
    }
}

/// The pixels at `at` of four channels, as [`load`] gives them.
#[inline(always)]
pub fn load_block<'a>([r, g, b, a]: [&'a [f32]; 4], at: Range<usize>, [x, y, z, w]: &'a mut Block) -> Lanes<'a> {
    [load(&r[at.clone()], x), load(&g[at.clone()], y), load(&b[at.clone()], z), load(&a[at], w)]
}

/// The same into a block of its own, to change.
#[inline(always)]
pub fn copy_block([r, g, b, a]: [&[f32]; 4], at: Range<usize>, block: &mut Block) {
    fill(&mut block[0], &r[at.clone()]);
    fill(&mut block[1], &g[at.clone()]);
    fill(&mut block[2], &b[at.clone()]);
    fill(&mut block[3], &a[at]);
}

#[inline(always)]
fn fill(lane: &mut Lane, from: &[f32]) {
    if let Ok(from) = from.try_into() {
        copy(lane, from);
    } else {
        lane[..from.len()].copy_from_slice(from);
        lane[from.len()..].fill(0.0);
    }
}

#[inline(always)]
pub fn lanes([r, g, b, a]: &Block) -> Lanes<'_> {
    [r, g, b, a]
}

#[inline(always)]
pub fn pixel(block: Lanes, i: usize) -> vec4f {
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
pub fn map_blocks(from: [&[f32]; 4], f: impl Fn(&mut Block)) -> [Buffer; 4] {
    let len = from[0].len();
    let mut out = from.map(|c| Buffer::of_any(c.len()));
    widest(
        #[inline(always)]
        || {
            let mut block = [[0.0; N]; 4];
            for start in (0..len).step_by(N) {
                let end = (start + N).min(len);
                copy_block(from, start..end, &mut block);
                f(&mut block);
                let [r, g, b, a] = &mut out;
                store(&mut r[start..end], &block[0]);
                store(&mut g[start..end], &block[1]);
                store(&mut b[start..end], &block[2]);
                store(&mut a[start..end], &block[3]);
            }
        },
    );
    out
}
