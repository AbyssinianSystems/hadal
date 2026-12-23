// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one interface to everything that touches pixels, with the CPU's kernels (`cpu.rs`) and the
//! GPU's (`gpu/`) behind it. Which dabs go where, in which order, is written once above it, in
//! `stroke.rs`. The CPU's are the reference: `compare.rs` runs whole strokes on both.

use crate::image::Level;
use brush_model::{Join, Mode};
use raster_engine::{Depth, Lost};

/// A tile's position in its plane.
pub type At = (i32, i32);

/// Pixels of a tile from (x0, y0) up to, not including, (x1, y1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl Part {
    pub fn hull(self, o: Part) -> Part {
        Part { x0: self.x0.min(o.x0), y0: self.y0.min(o.y0), x1: self.x1.max(o.x1), y1: self.y1.max(o.y1) }
    }
}

/// How a tip gets its values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tip {
    Round,
    Image,
}

/// What stays the same for a whole stroke.
#[derive(Clone, Copy, Debug)]
pub struct Style {
    pub depth: Depth,
    /// The tiles have one value for each pixel. It is worked on as an opaque grey.
    pub mask: bool,
    pub mode: Mode,
    /// Dabs mix with the layer as they land.
    pub wet: bool,
    pub pigment: bool,
    pub tip: Tip,
    pub second: Option<(Tip, Join)>,
    pub grain: Option<Join>,
}

/// A dab on one tile. Lengths are in pixels, places from the tile's first pixel's middle.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(feature = "wgpu", derive(bytemuck::Pod, bytemuck::Zeroable))]
pub struct Stamp {
    /// `to` of `round_tip`, and the dab's middle.
    pub to: [f32; 4],
    pub second_to: [f32; 4],
    pub at: [f32; 2],
    pub second_at: [f32; 2],
    pub color: [f32; 3],
    pub hardness: f32,
    pub flow: f32,
    pub opacity: f32,
    pub grain: f32,
    pub second: f32,
    /// Where the tile's first pixel lies in the grain, and the step from a pixel to the next, in pixels
    /// of the grain's level.
    pub grain_at: [f32; 2],
    pub grain_step: [f32; 2],
    /// Of the tip, the second tip and the grain: `start`, `width` and `height`, then a 0.
    pub levels: [[u32; 4]; 3],
    /// The pixels it can reach: x0, y0, x1, y1.
    pub part: [u32; 4],
}

impl Stamp {
    pub fn part(&self) -> Part {
        let [x0, y0, x1, y1] = self.part;
        Part { x0, y0, x1, y1 }
    }

    pub fn level(&self, n: usize) -> Level {
        let [start, width, height, _] = self.levels[n];
        Level { start, width, height }
    }
}

/// A pixel that a wet brush looks at, by its place in the tile's list, and how much it counts.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
#[cfg_attr(feature = "wgpu", derive(bytemuck::Pod, bytemuck::Zeroable))]
pub struct Sample {
    pub index: u32,
    pub weight: f32,
}

/// What a wet brush does with the colour it has just picked up.
#[derive(Clone, Copy, Debug)]
pub struct Reload {
    /// Whose colour: symmetry's copies each have their own.
    pub lane: u32,
    /// How much of the colour picked up before stays. All of it is new to a lane that has none yet.
    pub keep: f32,
    /// The brush's paint, and how much of the dab it is.
    pub color: [f32; 3],
    pub own: f32,
}

/// The tiles a stroke touches, being painted. Every tile given to the others was opened before.
pub trait Kernels {
    /// How many threads it may use from now on, where that means anything.
    fn set_threads(&mut self, _threads: usize) {}
    /// A tile as it was before the stroke: samples of the plane's [`Depth`], straight.
    fn open(&mut self, at: At, before: Box<[u8]>);
    /// Takes back everything painted. The tiles stay open.
    fn restart(&mut self);
    /// Paints dabs in order. In the wet, each has the colour that `reload` made for its lane, `lane`.
    fn stamp(&mut self, work: &[(At, Vec<Stamp>)], lane: u32);
    /// Adds what the layer has at some pixels to what a lane is picking up.
    fn pick_up(&mut self, lane: u32, from: &[(At, Vec<Sample>)]);
    fn reload(&mut self, with: Reload);
    /// The tiles as they are now with the stroke, in the plane's own form. The parts have everything that
    /// changed since a tile was last asked for.
    fn finish(&mut self, tiles: &[(At, Part)]) -> Result<Vec<Vec<u8>>, Lost>;
}
