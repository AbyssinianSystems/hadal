// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Dragging a panel tab (issues #7 and #70).
//!
//! The widgets only report hover (which tab, which group's tab bar, which zone of a group's
//! body) and the left button going down and up anywhere in the window. A press over a panel tab
//! starts a drag. The release turns into one command, so every drop is the same command a
//! workflow file or the palette runs:
//!
//! - over another tab of the same group, or the empty end of its own bar: `layout.reorder_tab`;
//! - over another group's tab bar or the middle of its body: `layout.move_tab`;
//! - over an edge of a group's body (its own included): `layout.split_tab` on that side.
//!
//! A release anywhere else does nothing; a release over the tab itself is a plain click, which
//! the tab's button handles.

use dock_layout::{Layout, Side};

/// What a release would do right now. Groups are depth-first indexes, as in the commands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Drop {
    /// `layout.reorder_tab`: the new position within the panel's own group.
    Reorder(usize),
    /// `layout.move_tab`: join this group.
    Join(usize),
    /// `layout.split_tab`: a new group on this side of this group.
    Split(usize, Side),
}

/// Hover and drag state.
#[derive(Debug, Default)]
pub struct TabDrag {
    hover_tab: Option<String>,
    hover_bar: Option<usize>,
    /// The zone of a group's body under the cursor: an edge, or `None` for the middle.
    hover_zone: Option<(usize, Option<Side>)>,
    /// The panel being dragged.
    dragging: Option<String>,
}

impl TabDrag {
    /// The cursor entered (`true`) or left a panel tab.
    pub fn tab(&mut self, panel: &str, inside: bool) {
        if inside {
            self.hover_tab = Some(panel.to_string());
        } else if self.hover_tab.as_deref() == Some(panel) {
            self.hover_tab = None;
        }
    }

    /// The cursor entered (`true`) or left group `g`'s tab bar. Leaving one bar and entering the
    /// next can arrive in either order, so a leave only clears its own group.
    pub fn bar(&mut self, g: usize, inside: bool) {
        if inside {
            self.hover_bar = Some(g);
        } else if self.hover_bar == Some(g) {
            self.hover_bar = None;
        }
    }

    /// The cursor entered (`true`) or left a drop zone of group `g`'s body: an edge, or the
    /// middle (`None`). The zones are only drawn during a drag.
    pub fn zone(&mut self, g: usize, side: Option<Side>, inside: bool) {
        if inside {
            self.hover_zone = Some((g, side));
        } else if self.hover_zone == Some((g, side)) {
            self.hover_zone = None;
        }
    }

    /// The left button went down: a drag starts if it went down over a panel tab of `layout`.
    pub fn press(&mut self, layout: &Layout) {
        self.dragging = self.hover_tab.clone().filter(|p| layout.group_of(p).is_some());
        // Zones vanish when a drag ends without reporting a leave.
        self.hover_zone = None;
    }

    /// The left button went up. Returns the panel and what to do with it, if anything.
    pub fn release(&mut self, layout: &Layout) -> Option<(String, Drop)> {
        let drop = self.target(layout);
        let panel = self.dragging.take()?;
        self.hover_zone = None;
        Some((panel, drop?))
    }

    /// What a release would do right now, for drawing the drop state.
    pub fn target(&self, layout: &Layout) -> Option<Drop> {
        let panel = self.dragging.as_deref()?;
        let from = layout.group_of(panel)?;
        let groups = layout.groups();
        let index_in = |g: usize, p: &str| groups[g].tabs.iter().position(|t| t == p);
        if let Some(over) = self.hover_tab.as_deref() {
            if over == panel {
                return None;
            }
            if let Some(g) = layout.group_of(over) {
                return Some(if g == from { Drop::Reorder(index_in(g, over)?) } else { Drop::Join(g) });
            }
        }
        if let Some(g) = self.hover_bar.filter(|g| *g < groups.len()) {
            let last = groups[g].tabs.len() - 1;
            return match g == from {
                false => Some(Drop::Join(g)),
                // The empty end of its own bar: move to the end.
                true => (index_in(g, panel)? != last).then_some(Drop::Reorder(last)),
            };
        }
        let (g, side) = self.hover_zone.filter(|(g, _)| *g < groups.len())?;
        match side {
            None => (g != from).then_some(Drop::Join(g)),
            // A group's only tab has nothing to split away from.
            Some(side) => (g != from || groups[g].tabs.len() > 1).then_some(Drop::Split(g, side)),
        }
    }

    /// The zone of a body under the cursor, for drawing it as the drop target.
    pub fn zone_over(&self) -> Option<(usize, Option<Side>)> {
        self.hover_zone
    }

    /// The panel tab under the cursor.
    pub fn tab_over(&self) -> Option<&str> {
        self.hover_tab.as_deref()
    }

    pub fn dragging(&self) -> bool {
        self.dragging.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Layout {
        abyss_hadal_core::default_layout()
    }

    /// Default layout: 0 canvas, 1 properties, 2 history and layers.
    fn grab(d: &mut TabDrag, panel: &str, bar: usize) {
        d.bar(bar, true);
        d.tab(panel, true);
        d.press(&layout());
        assert!(d.dragging());
        d.tab(panel, false);
    }

    #[test]
    fn drop_on_another_group_moves_the_tab() {
        let l = layout();
        let mut d = TabDrag::default();
        grab(&mut d, "layers", 2);
        // Entering the next bar can arrive before leaving the last one.
        d.bar(1, true);
        d.bar(2, false);
        assert_eq!(d.target(&l), Some(Drop::Join(1)));
        assert_eq!(d.release(&l), Some(("layers".into(), Drop::Join(1))));
        assert!(!d.dragging());

        grab(&mut d, "layers", 2);
        d.bar(2, false);
        d.zone(0, None, true);
        assert_eq!(d.release(&l), Some(("layers".into(), Drop::Join(0))), "middle of the canvas body");
    }

    #[test]
    fn drop_on_a_tab_of_the_same_group_reorders() {
        let l = layout();
        let mut d = TabDrag::default();
        grab(&mut d, "layers", 2);
        d.tab("history", true);
        assert_eq!(d.target(&l), Some(Drop::Reorder(0)));
        assert_eq!(d.tab_over(), Some("history"));
        assert_eq!(d.release(&l), Some(("layers".into(), Drop::Reorder(0))));

        grab(&mut d, "history", 2);
        assert_eq!(d.release(&l), Some(("history".into(), Drop::Reorder(1))), "empty end of its own bar");
        grab(&mut d, "layers", 2);
        assert_eq!(d.release(&l), None, "already last");
    }

    #[test]
    fn drop_on_an_edge_splits() {
        let l = layout();
        let mut d = TabDrag::default();
        grab(&mut d, "layers", 2);
        d.bar(2, false);
        d.zone(0, Some(Side::Bottom), true);
        assert_eq!(d.target(&l), Some(Drop::Split(0, Side::Bottom)));
        assert_eq!(d.zone_over(), Some((0, Some(Side::Bottom))));
        // Moving between zones: the old leave can come after the new enter.
        d.zone(2, Some(Side::Left), true);
        d.zone(0, Some(Side::Bottom), false);
        assert_eq!(d.release(&l), Some(("layers".into(), Drop::Split(2, Side::Left))), "own group, other tabs remain");
        assert_eq!(d.zone_over(), None);

        grab(&mut d, "properties", 1);
        d.bar(1, false);
        d.zone(1, Some(Side::Top), true);
        assert_eq!(d.release(&l), None, "only tab, own group");
        grab(&mut d, "properties", 1);
        d.bar(1, false);
        d.zone(1, None, true);
        assert_eq!(d.release(&l), None, "middle of its own group");
    }

    #[test]
    fn release_over_itself_or_outside_any_target_does_nothing() {
        let l = layout();
        let mut d = TabDrag::default();
        d.bar(2, true);
        d.tab("history", true);
        d.press(&l);
        assert_eq!(d.release(&l), None, "a click on the tab");

        d.press(&l);
        d.tab("history", false);
        d.bar(2, false);
        assert_eq!(d.release(&l), None, "dropped on the status bar");
        assert!(!d.dragging());
    }

    #[test]
    fn press_away_from_a_tab_starts_nothing() {
        let l = layout();
        let mut d = TabDrag::default();
        d.bar(1, true);
        d.press(&l);
        assert!(!d.dragging());
        assert_eq!(d.release(&l), None);
        // A tab that left the layout since it was hovered.
        d.tab("gone", true);
        d.press(&l);
        assert!(!d.dragging());
    }
}
