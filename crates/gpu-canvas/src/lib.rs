// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! A tiled GPU viewport for very large images.
//!
//! - [`Pyramid`]: the image as 256 px tiles with mips averaged in linear light.
//! - [`View`]: centre and zoom, screen to image maths.
//! - [`TileCache`]: picks visible tiles, keeps GPU slots, budgets uploads per frame, falls back
//!   to coarser tiles while finer ones load. [`UploadBudget`] sizes that budget from what
//!   uploads cost on the machine.
//! - `render::CanvasRenderer` (feature `wgpu`): draws the plan. Tiles are premultiplied in
//!   linear light and sit in an sRGB atlas, so the GPU decodes before filtering; tiles composite
//!   over the surround colour in a linear float target; one final pass writes the result to the caller's target, encoding to sRGB in
//!   the shader when the target format does not. Dashed lines, such as a selection's outline, go over it.
//!
//! Toolkit-neutral: the caller supplies a wgpu device, a target format and a render pass.

pub mod bench;
mod cache;
#[cfg(feature = "wgpu")]
mod lines;
pub mod patterns;
mod pyramid;
#[cfg(feature = "wgpu")]
pub mod render;
mod view;

pub use cache::{FramePlan, Quad, TileCache, UploadBudget};
pub use pyramid::{Pyramid, TILE, TILE_BYTES, TileKey, linear_to_srgb, premultiply_srgb, srgb_to_linear};
pub use view::View;
