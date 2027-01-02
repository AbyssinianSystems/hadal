// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tile geometry and checks both sides use, so host and adapter agree on them.

use crate::{Depth, FillPaint, Graph, LayerId, MAX_LEVEL, MAX_OFFSET, Plane, Rect, TILE};
use brush_model::{Mode, Setup};
use port_harness::PortError;
use std::collections::BTreeSet;

/// Size of the canvas at `level`.
pub fn level_size((width, height): (u32, u32), level: u8) -> (u32, u32) {
    (width.div_ceil(1 << level), height.div_ceil(1 << level))
}

/// Tile grid at `level`: `(columns, rows)`, edge tiles included.
pub fn tile_grid(size: (u32, u32), level: u8) -> (u32, u32) {
    let (w, h) = level_size(size, level);
    (w.div_ceil(TILE), h.div_ceil(TILE))
}

/// The `(tx, ty)` tiles at `level` that `rects` touch, clipped to the canvas. The rects come from
/// the adapter, so any values are fine.
pub fn tiles_under((width, height): (u32, u32), level: u8, rects: &[Rect]) -> BTreeSet<(u32, u32)> {
    let edge = u64::from(TILE) << level;
    let tile = |v: u32| (u64::from(v) / edge) as u32;
    rects
        .iter()
        .map(|&[x0, y0, x1, y1]| [x0, y0, x1.min(width), y1.min(height)])
        .filter(|[x0, y0, x1, y1]| x0 < x1 && y0 < y1)
        .flat_map(|[x0, y0, x1, y1]| (tile(y0)..=tile(y1 - 1)).flat_map(move |ty| (tile(x0)..=tile(x1 - 1)).map(move |tx| (tx, ty))))
        .collect()
}

/// The canvas pixels under tile (tx, ty) of a plane at `offset`, grown by `reach` on every side.
/// `None` if none of them is on the canvas.
pub fn tile_rect((width, height): (u32, u32), offset: [i32; 2], (tx, ty): (i32, i32), reach: u32) -> Option<Rect> {
    let span = |offset: i32, t: i32, size: u32| {
        let start = i64::from(offset) + i64::from(t) * i64::from(TILE);
        let clip = |v: i64| v.clamp(0, i64::from(size)) as u32;
        let (a, b) = (clip(start - i64::from(reach)), clip(start + i64::from(TILE) + i64::from(reach)));
        (a < b).then_some((a, b))
    };
    let ((x0, x1), (y0, y1)) = (span(offset[0], tx, width)?, span(offset[1], ty, height)?);
    Some([x0, y0, x1, y1])
}

/// Refuses a layer tile too far from the plane's origin ([`MAX_OFFSET`]).
pub fn check_tile_position(tx: i32, ty: i32) -> Result<(), PortError> {
    let max = MAX_OFFSET.unsigned_abs() / TILE;
    if tx.unsigned_abs() > max || ty.unsigned_abs() > max {
        return Err(PortError::InvalidRequest(format!("tile ({tx}, {ty}) is more than {max} tiles from the origin")));
    }
    Ok(())
}

/// Refuses a stroke that cannot be: `images` are the sizes of the images that came with it.
pub fn check_stroke(graph: &Graph, layer: LayerId, plane: Plane, setup: &Setup, images: [Option<(u32, u32)>; 3]) -> Result<(), PortError> {
    let invalid = |why: String| Err(PortError::InvalidRequest(why));
    check_paintable(graph, layer, plane, setup.brush.mode)?;
    setup.validate().or_else(invalid)?;
    for (name, size) in setup.brush.images().into_iter().zip(images) {
        let fits = |v: u32| (1..=brush_model::MAX_IMAGE_EDGE).contains(&v);
        match (name, size) {
            (None, None) => {}
            (Some(_), Some((w, h))) if fits(w) && fits(h) => {}
            _ => return invalid(format!("the brush's image {name:?} came with the size {size:?}")),
        }
    }
    Ok(())
}

/// Refuses a plane that cannot be painted that way.
fn check_paintable(graph: &Graph, layer: LayerId, plane: Plane, mode: Mode) -> Result<(), PortError> {
    let invalid = |why: String| Err(PortError::InvalidRequest(why));
    if !graph.has_plane(layer, plane) {
        return invalid(format!("{layer:?} has no {plane:?} plane"));
    }
    // What is painted is given on the canvas, and only moved from there to the plane.
    if graph.layer(layer).is_some_and(|l| l.is_resampled(plane)) {
        return invalid(format!("{layer:?} is transformed or repeats there, which paint cannot follow"));
    }
    match mode {
        Mode::Behind if plane != Plane::Pixels => invalid("a mask has nothing behind it".into()),
        Mode::Inside if plane != Plane::Pixels => invalid("a mask has no transparency to keep".into()),
        _ => Ok(()),
    }
}

/// Refuses a fill that cannot be.
pub fn check_fill(graph: &Graph, depth: Depth, layer: LayerId, plane: Plane, paint: &FillPaint) -> Result<(), PortError> {
    check_paintable(graph, layer, plane, paint.mode)?;
    let fits = |v: &f32| v.is_finite() && (depth == Depth::F32 || (0.0..=1.0).contains(v));
    if !paint.color.iter().all(fits) || !(paint.opacity > 0.0 && paint.opacity <= 1.0) {
        return Err(PortError::InvalidRequest(format!("a fill with {paint:?}")));
    }
    Ok(())
}

/// Refuses a level or a canvas tile that does not exist.
pub fn check_canvas_tile(size: (u32, u32), level: u8, (tx, ty): (u32, u32)) -> Result<(), PortError> {
    if level > MAX_LEVEL {
        return Err(PortError::InvalidRequest(format!("level {level} is past {MAX_LEVEL}")));
    }
    let (cols, rows) = tile_grid(size, level);
    if tx >= cols || ty >= rows {
        return Err(PortError::InvalidRequest(format!("tile ({tx}, {ty}) is outside the {cols} x {rows} grid of level {level}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Content, Layer, Mask, MaskSource, MaskStep, Sampling, Transform};

    #[test]
    fn strokes_need_a_plane_that_is_only_moved() {
        let graph = |content: Content, on_mask: Option<Transform>| {
            let mut mask = Mask::plain([3, 4], 1.0);
            for step in &mut mask.steps {
                if let MaskStep::Shape(shape) = step
                    && let MaskSource::Painted(p) = &mut shape.source
                {
                    p.transform = on_mask;
                }
            }
            Graph { layers: vec![Layer { mask: Some(mask), ..Layer::new(LayerId(1), content) }] }
        };
        let transform = Some(Transform { matrix: [[2.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.0, 1.0]], sampling: Sampling::Linear });
        let goes = |g: &Graph, plane| check_stroke(g, LayerId(1), plane, &Setup::default(), [None; 3]).is_ok();
        let both = |g: Graph| [Plane::Pixels, Plane::Mask(0)].map(|plane| goes(&g, plane));
        assert_eq!(both(graph(Content::pixels([5, 6]), None)), [true, true]);
        assert_eq!(both(graph(Content::Pixels { offset: [0, 0], transform, repeat: None }, None)), [false, true]);
        assert_eq!(both(graph(Content::Pixels { offset: [0, 0], transform: None, repeat: Some([9, 9]) }, None)), [false, true]);
        assert_eq!(both(graph(Content::pixels([5, 6]), transform)), [true, false]);
    }

    #[test]
    fn grids_shrink_with_the_level() {
        assert_eq!(tile_grid((300, 270), 0), (2, 2));
        assert_eq!(level_size((300, 270), 1), (150, 135));
        assert_eq!(tile_grid((300, 270), 1), (1, 1));
        assert_eq!(level_size((1, 1025), 10), (1, 2));
    }

    #[test]
    fn rects_pick_the_tiles_they_touch_at_each_level() {
        let size = (1000, 600);
        let under = |level, rect| tiles_under(size, level, &[rect]).into_iter().collect::<Vec<_>>();
        assert_eq!(under(0, [0, 0, 256, 256]), [(0, 0)], "end exclusive");
        assert_eq!(under(0, [255, 0, 257, 1]), [(0, 0), (1, 0)]);
        assert_eq!(under(1, [511, 0, 513, 1]), [(0, 0), (1, 0)]);
        assert_eq!(under(0, [768, 512, u32::MAX, u32::MAX]), [(3, 2)], "clipped");
        assert!(under(0, [5, 5, 5, 9]).is_empty());
        assert!(under(0, [1000, 0, u32::MAX, 9]).is_empty());
    }

    #[test]
    fn plane_tiles_land_on_the_canvas() {
        let size = (300, 270);
        assert_eq!(tile_rect(size, [0, 0], (0, 0), 0), Some([0, 0, 256, 256]));
        assert_eq!(tile_rect(size, [-10, 20], (0, 1), 0), None, "below the canvas");
        assert_eq!(tile_rect(size, [-10, 5], (1, 0), 0), Some([246, 5, 300, 261]));
        assert_eq!(tile_rect(size, [0, 0], (-1, 0), 0), None);
        assert_eq!(tile_rect(size, [0, 0], (-1, 0), 4), Some([0, 0, 4, 260]));
    }
}
