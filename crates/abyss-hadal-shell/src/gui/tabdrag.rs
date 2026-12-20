// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Dragging a panel tab onto another group's tab bar (issue #7).
//!
//! The widgets only report hover (which tab, which group's tab bar) and the left button going
//! down and up anywhere in the window. A press over a panel tab starts a drag; a release over
//! another group's tab bar becomes `layout.move_tab`, so the drop is the same command a
//! workflow file or the palette runs. A release anywhere else does nothing; a release over the
//! tab itself is a plain click, which the tab's button handles.

/// Hover and drag state. Groups are depth-first indexes, as in `layout.move_tab`.
#[derive(Debug, Default)]
pub struct TabDrag {
    hover_tab: Option<String>,
    hover_group: Option<usize>,
    /// The panel being dragged and the group it started in.
    dragging: Option<(String, usize)>,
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
    pub fn group(&mut self, g: usize, inside: bool) {
        if inside {
            self.hover_group = Some(g);
        } else if self.hover_group == Some(g) {
            self.hover_group = None;
        }
    }

    /// The left button went down. `group_of` finds the group holding a panel.
    pub fn press(&mut self, group_of: impl Fn(&str) -> Option<usize>) {
        self.dragging = self.hover_tab.as_deref().and_then(|p| Some((p.to_string(), group_of(p)?)));
    }

    /// The left button went up. Returns the panel and target group to move it to, if the drag
    /// ended over another group's tab bar.
    pub fn release(&mut self) -> Option<(String, usize)> {
        let (panel, from) = self.dragging.take()?;
        let to = self.hover_group?;
        (to != from).then_some((panel, to))
    }

    /// The group a drop would land in right now, for highlighting its tab bar.
    pub fn target(&self) -> Option<usize> {
        let (_, from) = self.dragging.as_ref()?;
        self.hover_group.filter(|g| g != from)
    }

    pub fn dragging(&self) -> bool {
        self.dragging.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group_of(p: &str) -> Option<usize> {
        match p {
            "properties" => Some(1),
            "history" | "layers" => Some(2),
            _ => None,
        }
    }

    #[test]
    fn drop_on_another_group_moves_the_tab() {
        let mut d = TabDrag::default();
        d.group(2, true);
        d.tab("layers", true);
        d.press(group_of);
        assert!(d.dragging());
        assert_eq!(d.target(), None, "still over its own group");
        d.tab("layers", false);
        // Entering the next bar can arrive before leaving the last one.
        d.group(1, true);
        d.group(2, false);
        assert_eq!(d.target(), Some(1));
        assert_eq!(d.release(), Some(("layers".into(), 1)));
        assert!(!d.dragging());
    }

    #[test]
    fn release_over_own_group_or_outside_any_bar_does_nothing() {
        let mut d = TabDrag::default();
        d.group(2, true);
        d.tab("history", true);
        d.press(group_of);
        assert_eq!(d.release(), None, "a click on the tab");

        d.press(group_of);
        d.tab("history", false);
        d.group(2, false);
        assert_eq!(d.release(), None, "dropped on the canvas");
        assert!(!d.dragging());
    }

    #[test]
    fn press_away_from_a_tab_starts_nothing() {
        let mut d = TabDrag::default();
        d.group(1, true);
        d.press(group_of);
        assert!(!d.dragging());
        assert_eq!(d.release(), None);
        // A tab that left the layout since it was hovered.
        d.tab("gone", true);
        d.press(group_of);
        assert!(!d.dragging());
    }
}
