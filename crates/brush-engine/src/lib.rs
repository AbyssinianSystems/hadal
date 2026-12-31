// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Paints brush strokes onto the tiles of a layer or a mask, on the CPU or on a GPU.
//!
//! A [`Stroke`] takes a pen's points as they come and gives back the tiles they change. What a brush and
//! a point are is in `brush-model`; tiles are `raster-engine`'s. The engine starts no threads that outlive
//! a call.
//!
//! - `path.rs` turns points into dabs: smoothing, spacing, and every setting's value there.
//! - `stroke.rs` sorts dabs onto tiles. It is written over [`kernels::Kernels`], which the CPU
//!   (`cpu.rs`) and the GPU (`gpu/`) each have; what they do to one pixel is written once, in
//!   `formulas.rs`.
//!
//! A stroke comes in one of two ways. Most brushes paint the stroke by itself, up to its opacity, and it
//! then goes on the layer as a whole. A brush with smudge works in the wet: every dab looks at the layer
//! under it, mixes what it finds into what it carries, and mixes that into the layer.
//!
//! The same stroke gives the same pixels on the same device, however its points were split up. Pixels
//! the stroke does not reach keep their bits.

mod cpu;
mod formulas;
#[cfg(feature = "wgpu")]
pub mod gpu;
mod image;
mod kernels;
mod path;
mod stroke;

pub use image::Image;
pub use path::MAX_DABS;
pub use stroke::{Device, Error, MAX_TILE_POSITION, MAX_TILES, Painted, Stroke, Target};

#[cfg(test)]
mod choices;
#[cfg(all(test, feature = "wgpu"))]
mod compare;
#[cfg(test)]
mod tests;
