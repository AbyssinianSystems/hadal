// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What of a canvas strokes and fills may change, and how much: one number from 0 to 1 for each of its
//! pixels, at the document's depth.

use crate::{Combine, MAX_OFFSET};
use brush_model::Mode;
use port_harness::PortError;
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

/// What the adapter must declare to hold a selection.
pub const SELECTION: &str = "raster.selection";

/// What the adapter must declare to fill.
pub const FILL: &str = "raster.fill";

/// The most corners of a [`Area::Polygon`].
pub const MAX_CORNERS: usize = 1 << 15;

/// The largest radius of a feather, and of growing and shrinking, in pixels.
pub const MAX_SELECT_RADIUS: u32 = 500;

/// A selection's tiles by `(tx, ty)` on the canvas, one sample per pixel. Nothing is selected in one that is
/// missing, and samples past the edge of the canvas are 0.
pub type SelectionTiles = BTreeMap<(u32, u32), Arc<[u8]>>;

/// A closed shape on the canvas, in pixels. How much of a pixel it covers is the mean over 16 lines, at
/// (n + 0.5) / 16 of the pixel's height, of how much of the line is inside.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub enum Area {
    Rectangle {
        at: [f32; 2],
        size: [f32; 2],
    },
    /// The one that fits in this rectangle.
    Ellipse {
        at: [f32; 2],
        size: [f32; 2],
    },
    /// By its corners, at least three. The last one joins the first. Where it crosses itself, all it goes
    /// round is inside (the "nonzero" rule).
    Polygon(Vec<[f32; 2]>),
}

/// A change to the selection. A document without one counts as selected whole in all but the first two.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub enum SelectStep {
    /// Goes back to no selection: everything can be painted.
    Drop,
    /// Selects nothing, so nothing can be painted.
    Nothing,
    All,
    /// `None`: in place of what was selected.
    Area {
        area: Area,
        combine: Option<Combine>,
    },
    Invert,
    /// Softens the edge: three box blurs one after the other, whose radii are as equal as whole numbers can
    /// be and add up to this. Past the edge of the canvas its nearest pixel repeats.
    Feather(u32),
    /// Each pixel gets the highest value among those at most `radius` away: where `dx² + dy²` is no more than
    /// `radius² + radius`.
    Grow(u32),
    /// The lowest one. The edge of the canvas is not an edge of the selection.
    Shrink(u32),
}

impl SelectStep {
    /// The checks both sides make.
    pub fn validate(&self) -> Result<(), PortError> {
        let invalid = |why: String| Err(PortError::InvalidRequest(why));
        let on_plane = |v: &f32| v.abs() <= MAX_OFFSET as f32;
        match self {
            SelectStep::Area { area: Area::Rectangle { at, size } | Area::Ellipse { at, size }, .. } => {
                // `all` also refuses what is not a number.
                if !at.iter().chain(size).all(on_plane) || !size.iter().all(|v| *v > 0.0) {
                    return invalid(format!("an area of {size:?} at {at:?}"));
                }
            }
            SelectStep::Area { area: Area::Polygon(corners), .. } => {
                if !(3..=MAX_CORNERS).contains(&corners.len()) {
                    return invalid(format!("an area with {} corners, it can have 3 to {MAX_CORNERS}", corners.len()));
                }
                if !corners.as_flattened().iter().all(on_plane) {
                    return invalid("a corner too far from the canvas".into());
                }
            }
            SelectStep::Feather(r) | SelectStep::Grow(r) | SelectStep::Shrink(r) if !(1..=MAX_SELECT_RADIUS).contains(r) => {
                return invalid(format!("a radius of {r} pixels, it can be 1 to {MAX_SELECT_RADIUS}"));
            }
            _ => {}
        }
        Ok(())
    }
}

/// The colour a fill puts on a plane. A mask takes the colour's brightness, `0.3 r + 0.59 g + 0.11 b`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct FillPaint {
    /// As the document stores colours. Each is a finite number, 0 to 1 but in `F32` documents.
    pub color: [f32; 3],
    /// Over 0, at most 1.
    pub opacity: f32,
    /// As for a stroke.
    pub mode: Mode,
}
