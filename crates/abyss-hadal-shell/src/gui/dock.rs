// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The bridge between the toolkit-neutral `dock-layout` model and iced's `pane_grid`.
//! The model is the truth; `pane_grid` is a view of it that reports drags and resizes back.

use dock_layout::{Axis, Group, Layout, Node};
use iced::widget::pane_grid::{self, Configuration};

pub type Panes = pane_grid::State<Group>;

pub fn to_panes(l: &Layout) -> Panes {
    fn conf(n: &Node) -> Configuration<Group> {
        match n {
            Node::Group(g) => Configuration::Pane(g.clone()),
            Node::Split { axis, ratio, a, b } => Configuration::Split {
                // iced names the divider: a vertical divider puts panes side by side.
                axis: match axis {
                    Axis::Row => pane_grid::Axis::Vertical,
                    Axis::Column => pane_grid::Axis::Horizontal,
                },
                ratio: *ratio,
                a: Box::new(conf(a)),
                b: Box::new(conf(b)),
            },
        }
    }
    pane_grid::State::with_configuration(conf(&l.root))
}

pub fn from_panes(p: &Panes) -> Layout {
    fn node(p: &Panes, n: &pane_grid::Node) -> Node {
        match n {
            pane_grid::Node::Pane(pane) => Node::Group(p.get(*pane).expect("pane in layout").clone()),
            pane_grid::Node::Split { axis, ratio, a, b, .. } => Node::Split {
                axis: match axis {
                    pane_grid::Axis::Vertical => Axis::Row,
                    pane_grid::Axis::Horizontal => Axis::Column,
                },
                ratio: *ratio,
                a: Box::new(node(p, a)),
                b: Box::new(node(p, b)),
            },
        }
    }
    Layout::new(node(p, p.layout()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_survives_a_trip_through_pane_grid() {
        let l = abyss_hadal_core::default_layout();
        assert_eq!(from_panes(&to_panes(&l)), l);
    }
}
