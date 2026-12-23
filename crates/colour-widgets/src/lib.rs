// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Colour widgets for any UI toolkit: a compact picker, a colour wheel, curves and levels.
//!
//! - [`Space`] and [`Convert`]: which RGB space a colour is in, and how it looks on a display.
//! - [`Picker`]: one colour, edited on a saturation/value square and hue strip, or on a wheel
//!   and value strip ([`PickerLayout`] says which).
//! - [`CurveEditor`] over a [`Curve`], [`LevelsEditor`] over [`Levels`]; both draw a
//!   [`Histogram`] behind.
//! - `render::Renderer` (feature `wgpu`): draws what the widgets return.
//!
//! A widget is plain state. The host sends it [`Input`] in its own coordinates and gets a
//! [`Change`] back, and asks it for [`Shape`]s to draw. The host owns text (hex fields, labels,
//! the gamut note), because text belongs to its toolkit.
//!
//! Every length is in logical pixels, with y down. Chrome colours come from the caller, as
//! sRGB-encoded RGBA with straight alpha.

mod curve;
mod input;
mod levels;
mod picker;
#[cfg(feature = "wgpu")]
pub mod render;
mod shape;
mod space;

pub use curve::{Curve, CurveEditor, CurveError, MAX_POINTS};
pub use input::{Change, Input, Key, Point, Rect};
pub use levels::{Histogram, Levels, LevelsEditor, LevelsLayout};
pub use picker::{Hsv, Picker, PickerLayout, PickerLook};
pub use shape::{Field, GraphLook, Rgba, Shape};
pub use space::{Convert, Shown, Space, Transfer};
