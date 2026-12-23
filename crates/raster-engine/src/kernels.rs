// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one interface to everything that touches pixels, with the CPU's kernels (`cpu.rs`) and the
//! GPU's (`gpu/`) behind it. What decides which operations run, on which pixels and in which order is
//! written once, over [`Kernels`], in `render.rs` and `store.rs`.
//!
//! The CPU's are the reference: `compare.rs` runs every operation here on both and compares them.

use crate::cache::Cache;
use crate::model::{Band, Combine, Op};
use crate::paint::Style;
use crate::place::Job;
use crate::region::{Px, Rect};
use crate::{Depth, Lost, PlaneId, TILE};

/// A tile of a plane as it was written, where it lies on the canvas.
#[cfg_attr(not(feature = "wgpu"), allow(dead_code))] // The CPU decodes it in place and needs no name for it.
#[derive(Clone, Copy)]
pub struct Raw<'a> {
    pub depth: Depth,
    pub id: PlaneId,
    /// Its position in the plane.
    pub at: (i32, i32),
    /// The canvas position of its first pixel.
    pub origin: (i32, i32),
    pub samples: &'a [u8],
}

impl Raw<'_> {
    /// Whether it has every pixel of `rect`.
    pub fn covers(&self, rect: Rect) -> bool {
        let along = |origin: i32, from: u32, to: u32| {
            let (origin, edge) = (i64::from(origin), i64::from(TILE));
            origin <= i64::from(from) && i64::from(to) <= origin + edge
        };
        along(self.origin.0, rect.x0, rect.x1) && along(self.origin.1, rect.y0, rect.y1)
    }
}

/// How the last column and the last row of a smaller copy are made: the share of the second of the
/// two pixels under them, 0 where there is only one. Everywhere else it is a half.
#[derive(Clone, Copy)]
pub struct Shares {
    pub across: f32,
    pub down: f32,
}

/// Something kept in the cache.
pub trait Bytes {
    fn bytes(&self) -> usize;
}

/// Pixels are premultiplied. "In `rect`" means that the result fills `rect`, and what it is made from
/// covers at least that. An operation that reads past a pixel gets its outer pixels wrong as far as
/// it reads; the caller asks for that much more than it uses.
pub trait Kernels: Sized {
    type Picture: Bytes;
    type Mask;
    /// A plane on one tile, shrunk to some level or resampled. `U8` and `U16` documents keep pixels,
    /// and masks that were shrunk, in 16 bits.
    type View: Bytes;
    /// A copy of a written tile that decoding needs.
    type Tile: Bytes;

    /// Rows worked on at a time when nothing reads past its own pixels.
    const BAND: u32;

    /// Runs `work` so that others may use its result as soon as it returns.
    fn apart<R>(&self, work: impl FnOnce(&Self) -> R) -> R;

    fn rect(picture: &Self::Picture) -> Rect;
    fn filled(&self, rect: Rect, value: Px) -> Self::Picture;
    /// Pixels of any value, for a caller that writes them all.
    fn unwritten(&self, rect: Rect) -> Self::Picture {
        self.filled(rect, [0.0; 4])
    }
    fn filled_mask(&self, rect: Rect, value: f32) -> Self::Mask;
    fn duplicate(&self, picture: &Self::Picture) -> Self::Picture;
    /// Copies the pixels both have, once `from` is moved by `by`.
    fn copy(&self, onto: &mut Self::Picture, from: &Self::Picture, by: (i32, i32));

    /// Puts a tile's pixels, or a painted shape's values, where they lie.
    fn decode(&self, cache: &Cache<Self>, onto: &mut Self::Picture, tile: Raw);
    fn decode_mask(&self, cache: &Cache<Self>, onto: &mut Self::Mask, tile: Raw);
    /// Makes a smaller copy in `rect` from the picture under it, one level larger.
    fn shrink(&self, from: &Self::Picture, rect: Rect, shares: Shares, depth: Depth) -> Self::View;
    fn shrink_mask(&self, from: &Self::Mask, rect: Rect, shares: Shares, depth: Depth) -> Self::View;
    /// Copies the pixels both have.
    fn read(&self, onto: &mut Self::Picture, view: &Self::View);
    fn read_mask(&self, onto: &mut Self::Mask, view: &Self::View);

    /// Fills the pixels of a job from the copy it reads, of which `from` has every pixel that is not
    /// empty. `float`: keep colours outside 0 to 1.
    fn resample(&self, onto: &mut Self::Picture, from: &Self::Picture, job: &Job, float: bool);
    /// The same for a painted shape, which is `outside` where `from` has nothing.
    fn resample_mask(&self, onto: &mut Self::Mask, from: &Self::Mask, job: &Job, outside: f32);
    fn keep(&self, picture: Self::Picture, depth: Depth) -> Self::View;
    fn keep_mask(&self, mask: Self::Mask) -> Self::View;

    /// `float`: keep colours outside 0 to 1.
    fn run(&self, op: &Op, input: &Self::Picture, level: u8, float: bool) -> Self::Picture;
    /// As on an opaque grey picture.
    fn run_on_mask(&self, op: &Op, mask: &Self::Mask, level: u8) -> Self::Mask;

    fn brightness(&self, of: &Self::Picture, rect: Rect, band: Band) -> Self::Mask;
    fn hue(&self, of: &Self::Picture, rect: Rect, center: f32, width: f32, softness: f32) -> Self::Mask;
    fn detail(&self, of: &Self::Picture, rect: Rect, radius: u32, level: u8, band: Band) -> Self::Mask;
    /// Joins a shape, or with `invert` 1 minus it, to a mask of the same size.
    fn combine(&self, mask: &mut Self::Mask, shape: &Self::Mask, combine: Combine, invert: bool);

    /// Puts `own` onto what is below it.
    fn join(&self, style: &Style, onto: &mut Self::Picture, own: &Self::Picture, mask: Option<&Self::Mask>);

    /// Writes a picture as straight samples into the tile `out`, which lies at `tile`. What the
    /// picture does not cover stays as it is, or becomes 0.
    fn finish(&self, depth: Depth, done: &Self::Picture, tile: Rect, out: &mut [u8]) -> Result<(), Lost>;
}
