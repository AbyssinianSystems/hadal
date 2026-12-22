// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Small pure helpers both sides of the stub port use, so host and adapter agree on them.

use crate::{StubDelta, StubState, TILE};
use std::collections::BTreeSet;

/// Tile grid for an image: `(columns, rows)`, edge tiles included.
pub fn tile_grid(width: u32, height: u32) -> (u32, u32) {
    (width.div_ceil(TILE), height.div_ceil(TILE))
}

/// The `(tx, ty)` tiles that `[x0, y0, x1, y1]` rects (end exclusive) touch, clipped to the
/// image. The rects come from the adapter, so any values are fine.
pub fn tiles_under(width: u32, height: u32, rects: &[[u32; 4]]) -> BTreeSet<(u32, u32)> {
    rects
        .iter()
        .map(|&[x0, y0, x1, y1]| [x0, y0, x1.min(width), y1.min(height)])
        .filter(|[x0, y0, x1, y1]| x0 < x1 && y0 < y1)
        .flat_map(|[x0, y0, x1, y1]| {
            (y0 / TILE..=(y1 - 1) / TILE).flat_map(move |ty| (x0 / TILE..=(x1 - 1) / TILE).map(move |tx| (tx, ty)))
        })
        .collect()
}

/// Copies the in-image part of a tile into `rgba`, the whole image as RGBA8 rows.
pub fn copy_tile(width: u32, height: u32, (tx, ty): (u32, u32), tile: &[u8], rgba: &mut [u8]) {
    let (x0, y0) = (tx * TILE, ty * TILE);
    let n = (width - x0).min(TILE) as usize * 4;
    for row in 0..(height - y0).min(TILE) {
        let src = (row * TILE) as usize * 4;
        let dst = ((y0 + row) as usize * width as usize + x0 as usize) * 4;
        rgba[dst..dst + n].copy_from_slice(&tile[src..src + n]);
    }
}

/// Applies a delta to a state. Deltas are absolute values, so applying one twice is harmless
/// (the supervisor may retry an idempotent request after a restart).
pub fn apply_delta(state: &mut StubState, delta: &StubDelta) {
    match delta {
        StubDelta::Invert(on) => state.invert = *on,
        StubDelta::Tint(tint) => state.tint = *tint,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_counts_edge_tiles() {
        assert_eq!(tile_grid(0, 0), (0, 0));
        assert_eq!(tile_grid(1, 1), (1, 1));
        assert_eq!(tile_grid(TILE, TILE), (1, 1));
        assert_eq!(tile_grid(TILE + 1, 2 * TILE), (2, 2));
        assert_eq!(tile_grid(2 * TILE + 2, TILE + 1), (3, 2));
    }

    #[test]
    fn rects_pick_the_tiles_they_touch() {
        let (w, h) = (2 * TILE + 2, TILE + 1); // 3x2 tiles
        let under = |rects: &[[u32; 4]]| tiles_under(w, h, rects).into_iter().collect::<Vec<_>>();
        assert_eq!(under(&[[0, 0, w, h]]).len(), 6);
        assert_eq!(under(&[[0, 0, TILE, TILE]]), [(0, 0)], "end exclusive");
        assert_eq!(under(&[[TILE - 1, 0, TILE + 1, 1], [0, 0, 1, 1]]), [(0, 0), (1, 0)]);
        assert_eq!(under(&[[2 * TILE, TILE, u32::MAX, u32::MAX]]), [(2, 1)], "clipped");
        assert!(under(&[[5, 5, 5, 9], [9, 0, 3, 1], [w, 0, u32::MAX, 1]]).is_empty());
        assert!(under(&[]).is_empty());
    }

    #[test]
    fn copied_tiles_are_cropped_to_the_image() {
        let (w, h) = (TILE + 6, TILE + 1);
        let mut out = vec![0u8; (w * h * 4) as usize];
        for ty in 0..2u32 {
            for tx in 0..2u32 {
                // Pixels are [tx, ty, x, y]; the padding is garbage that must not reach the image.
                let tile: Vec<u8> = (0..TILE * TILE)
                    .flat_map(|i| {
                        let (x, y) = (i % TILE, i / TILE);
                        if tx * TILE + x < w && ty * TILE + y < h {
                            [tx as u8, ty as u8, (x % 200) as u8, (y % 200) as u8]
                        } else {
                            [0xEE; 4]
                        }
                    })
                    .collect();
                copy_tile(w, h, (tx, ty), &tile, &mut out);
            }
        }
        let px = |x: u32, y: u32| -> [u8; 4] { out[((y * w + x) * 4) as usize..][..4].try_into().unwrap() };
        assert_eq!(px(0, 0), [0, 0, 0, 0]);
        assert_eq!(px(TILE - 1, TILE - 1), [0, 0, 55, 55]);
        assert_eq!(px(TILE + 5, TILE), [1, 1, 5, 0]);
        assert_eq!(px(3, TILE), [0, 1, 3, 0]);
        assert!(!out.contains(&0xEE));
    }

    #[test]
    fn delta_is_absolute() {
        let mut s = StubState::default();
        apply_delta(&mut s, &StubDelta::Invert(true));
        apply_delta(&mut s, &StubDelta::Invert(true));
        assert!(s.invert);
        apply_delta(&mut s, &StubDelta::Tint(Some([1, 2, 3])));
        assert_eq!(s.tint, Some([1, 2, 3]));
        apply_delta(&mut s, &StubDelta::Tint(None));
        assert_eq!(s, StubState { invert: true, tint: None });
    }
}
