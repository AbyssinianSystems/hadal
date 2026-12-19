// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Small pure helpers both sides of the stub port use, so host and adapter agree on them.

use crate::{StubDelta, StubState, TILE};

/// Tile grid for an image: `(columns, rows)`, edge tiles included.
pub fn tile_grid(width: u32, height: u32) -> (u32, u32) {
    (width.div_ceil(TILE), height.div_ceil(TILE))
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
        assert_eq!(tile_grid(130, 65), (3, 2));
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
