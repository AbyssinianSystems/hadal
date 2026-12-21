// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Dock layout as data.
//!
//! A layout is a binary tree: splits with a ratio, and leaves that are groups of tabbed panels.
//! Panels are named by string ids the host app defines. The tree saves to and loads from TOML so
//! layouts are config as code. Drawing, dragging and hit testing belong to the UI; the UI keeps
//! this model in step and saves it.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const FORMAT: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    /// `a` left, `b` right.
    Row,
    /// `a` top, `b` bottom.
    Column,
}

/// Which side of a split a node sits on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    pub const ALL: [Side; 4] = [Side::Left, Side::Right, Side::Top, Side::Bottom];

    /// The lowercase name command files use.
    pub fn name(self) -> &'static str {
        match self {
            Side::Left => "left",
            Side::Right => "right",
            Side::Top => "top",
            Side::Bottom => "bottom",
        }
    }

    pub fn parse(s: &str) -> Option<Side> {
        Side::ALL.into_iter().find(|side| side.name() == s)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Node {
    Split {
        axis: Axis,
        /// Share of the space given to `a`, 0..1 exclusive.
        ratio: f32,
        a: Box<Node>,
        b: Box<Node>,
    },
    Group(Group),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub tabs: Vec<String>,
    #[serde(default)]
    pub active: usize,
}

impl Group {
    pub fn new(tabs: &[&str]) -> Group {
        Group { tabs: tabs.iter().map(|t| t.to_string()).collect(), active: 0 }
    }
    pub fn active_tab(&self) -> &str {
        &self.tabs[self.active]
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    pub format: u32,
    pub root: Node,
}

#[derive(Debug, PartialEq, thiserror::Error)]
pub enum Error {
    #[error("layout file: {0}")]
    Parse(String),
    #[error("layout format {0} is not supported (this build reads {FORMAT})")]
    Format(u32),
    #[error("invalid layout: {0}")]
    Invalid(String),
}

impl Layout {
    pub fn new(root: Node) -> Layout {
        Layout { format: FORMAT, root }
    }

    pub fn parse(src: &str) -> Result<Layout, Error> {
        let l: Layout = toml::from_str(src).map_err(|e| Error::Parse(e.to_string()))?;
        if l.format != FORMAT {
            return Err(Error::Format(l.format));
        }
        l.validate()?;
        Ok(l)
    }

    pub fn to_text(&self) -> String {
        toml::to_string(self).expect("layout serialises")
    }

    /// Every group non-empty with a valid active tab, ratios inside 0..1, no panel twice.
    pub fn validate(&self) -> Result<(), Error> {
        fn walk(n: &Node, seen: &mut BTreeSet<String>) -> Result<(), Error> {
            match n {
                Node::Split { ratio, a, b, .. } => {
                    if !(*ratio > 0.0 && *ratio < 1.0) {
                        return Err(Error::Invalid(format!("split ratio {ratio} is not inside 0..1")));
                    }
                    walk(a, seen)?;
                    walk(b, seen)
                }
                Node::Group(g) => {
                    if g.tabs.is_empty() {
                        return Err(Error::Invalid("empty panel group".into()));
                    }
                    if g.active >= g.tabs.len() {
                        return Err(Error::Invalid(format!("active tab {} of {} tabs", g.active, g.tabs.len())));
                    }
                    for t in &g.tabs {
                        if !seen.insert(t.clone()) {
                            return Err(Error::Invalid(format!("panel `{t}` appears twice")));
                        }
                    }
                    Ok(())
                }
            }
        }
        walk(&self.root, &mut BTreeSet::new())
    }

    /// All panel ids, in tree order.
    pub fn panels(&self) -> Vec<&str> {
        self.groups().into_iter().flat_map(|g| g.tabs.iter().map(String::as_str)).collect()
    }

    /// Groups in depth-first order. Group indices below refer to this order.
    pub fn groups(&self) -> Vec<&Group> {
        fn walk<'a>(n: &'a Node, out: &mut Vec<&'a Group>) {
            match n {
                Node::Split { a, b, .. } => {
                    walk(a, out);
                    walk(b, out)
                }
                Node::Group(g) => out.push(g),
            }
        }
        let mut out = vec![];
        walk(&self.root, &mut out);
        out
    }

    /// Where each group sits, in the order of [`Layout::groups`]: the sides taken from the root
    /// down. A layout that is a single group gives one empty path.
    pub fn places(&self) -> Vec<Vec<Side>> {
        fn walk(n: &Node, path: &mut Vec<Side>, out: &mut Vec<Vec<Side>>) {
            match n {
                Node::Split { axis, a, b, .. } => {
                    let (sa, sb) = match axis {
                        Axis::Row => (Side::Left, Side::Right),
                        Axis::Column => (Side::Top, Side::Bottom),
                    };
                    for (side, child) in [(sa, a), (sb, b)] {
                        path.push(side);
                        walk(child, path, out);
                        path.pop();
                    }
                }
                Node::Group(_) => out.push(path.clone()),
            }
        }
        let mut out = vec![];
        walk(&self.root, &mut vec![], &mut out);
        out
    }

    fn groups_mut(&mut self) -> Vec<&mut Group> {
        fn walk<'a>(n: &'a mut Node, out: &mut Vec<&'a mut Group>) {
            match n {
                Node::Split { a, b, .. } => {
                    walk(a, out);
                    walk(b, out)
                }
                Node::Group(g) => out.push(g),
            }
        }
        let mut out = vec![];
        walk(&mut self.root, &mut out);
        out
    }

    /// Index of the group holding `panel`.
    pub fn group_of(&self, panel: &str) -> Option<usize> {
        self.groups().iter().position(|g| g.tabs.iter().any(|t| t == panel))
    }

    /// Makes `panel` the active tab of its group.
    pub fn select(&mut self, panel: &str) -> Result<(), Error> {
        let gi = self.group_of(panel).ok_or_else(|| Error::Invalid(format!("no panel `{panel}`")))?;
        let mut groups = self.groups_mut();
        let g = &mut groups[gi];
        g.active = g.tabs.iter().position(|t| t == panel).unwrap();
        Ok(())
    }

    /// Moves `panel` to the end of group `to` and makes it active there. A group the move leaves
    /// empty is removed and its sibling takes its place, so group indices after the call can
    /// differ from before.
    pub fn move_tab(&mut self, panel: &str, to: usize) -> Result<(), Error> {
        let from = self.group_of(panel).ok_or_else(|| Error::Invalid(format!("no panel `{panel}`")))?;
        let n = self.groups().len();
        if to >= n {
            return Err(Error::Invalid(format!("no group {to} (there are {n})")));
        }
        if from == to {
            return Ok(());
        }
        let anchor = self.groups()[to].tabs[0].clone();
        self.take(panel, from);
        let Some(Node::Group(dst)) = find_group(&mut self.root, &anchor) else { unreachable!("anchor panel is in a group") };
        dst.tabs.push(panel.to_string());
        dst.active = dst.tabs.len() - 1;
        Ok(())
    }

    /// Removes `panel` from group `from`, and the group too if that empties it.
    fn take(&mut self, panel: &str, from: usize) {
        let mut groups = self.groups_mut();
        let src = &mut groups[from];
        src.tabs.retain(|t| t != panel);
        if src.tabs.is_empty() {
            let root = std::mem::replace(&mut self.root, Node::Group(Group::new(&[])));
            self.root = prune(root).expect("a move or split always leaves its target group");
        } else {
            src.active = src.active.min(src.tabs.len() - 1);
        }
    }

    /// Moves `panel` to position `index` within its own group and makes it active. `index` is
    /// where the tab ends up, so `0` puts it first and `tabs - 1` last.
    pub fn reorder_tab(&mut self, panel: &str, index: usize) -> Result<(), Error> {
        let gi = self.group_of(panel).ok_or_else(|| Error::Invalid(format!("no panel `{panel}`")))?;
        let mut groups = self.groups_mut();
        let g = &mut groups[gi];
        let n = g.tabs.len();
        if index >= n {
            return Err(Error::Invalid(format!("no tab position {index} (the group has {n} tabs)")));
        }
        let i = g.tabs.iter().position(|t| t == panel).unwrap();
        let t = g.tabs.remove(i);
        g.tabs.insert(index, t);
        g.active = index;
        Ok(())
    }

    /// Takes `panel` out of its group and puts it in a new group on `side` of group `to`, which
    /// gets half the space. `to` may be the panel's own group when that group has other tabs.
    /// A group the move leaves empty is removed and its sibling takes its place, so group
    /// indices after the call can differ from before.
    pub fn split_tab(&mut self, panel: &str, to: usize, side: Side) -> Result<(), Error> {
        let from = self.group_of(panel).ok_or_else(|| Error::Invalid(format!("no panel `{panel}`")))?;
        let groups = self.groups();
        let n = groups.len();
        let Some(target) = groups.get(to) else {
            return Err(Error::Invalid(format!("no group {to} (there are {n})")));
        };
        // Panels are unique, so any other panel of the target names it once the tree changes.
        let Some(anchor) = target.tabs.iter().find(|t| *t != panel).cloned() else {
            return Err(Error::Invalid(format!("`{panel}` is the only tab in its group")));
        };
        self.take(panel, from);
        let node = find_group(&mut self.root, &anchor).expect("anchor panel is in the layout");
        let old = std::mem::replace(node, Node::Group(Group::new(&[])));
        let new = Box::new(Node::Group(Group::new(&[panel])));
        let (axis, a, b) = match side {
            Side::Left => (Axis::Row, new, Box::new(old)),
            Side::Right => (Axis::Row, Box::new(old), new),
            Side::Top => (Axis::Column, new, Box::new(old)),
            Side::Bottom => (Axis::Column, Box::new(old), new),
        };
        *node = Node::Split { axis, ratio: 0.5, a, b };
        Ok(())
    }
}

/// Removes empty groups; a split left with one child becomes that child.
fn prune(n: Node) -> Option<Node> {
    match n {
        Node::Group(g) if g.tabs.is_empty() => None,
        Node::Group(g) => Some(Node::Group(g)),
        Node::Split { axis, ratio, a, b } => match (prune(*a), prune(*b)) {
            (Some(a), Some(b)) => Some(Node::Split { axis, ratio, a: Box::new(a), b: Box::new(b) }),
            (one, None) | (None, one) => one,
        },
    }
}

/// The group node holding `panel`.
fn find_group<'a>(n: &'a mut Node, panel: &str) -> Option<&'a mut Node> {
    match n {
        Node::Group(g) => g.tabs.iter().any(|t| t == panel).then_some(n),
        Node::Split { a, b, .. } => find_group(a, panel).or_else(|| find_group(b, panel)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Layout {
        Layout::new(Node::Split {
            axis: Axis::Row,
            ratio: 0.75,
            a: Box::new(Node::Group(Group::new(&["canvas"]))),
            b: Box::new(Node::Split {
                axis: Axis::Column,
                ratio: 0.5,
                a: Box::new(Node::Group(Group::new(&["properties"]))),
                b: Box::new(Node::Group(Group::new(&["history", "layers"]))),
            }),
        })
    }

    #[test]
    fn text_round_trips() {
        let l = sample();
        let txt = l.to_text();
        assert_eq!(Layout::parse(&txt).unwrap(), l, "{txt}");
        assert_eq!(l.panels(), ["canvas", "properties", "history", "layers"]);
    }

    #[test]
    fn invalid_layouts_are_errors() {
        let txt = sample().to_text();
        assert!(matches!(Layout::parse(&txt.replace("0.75", "1.5")), Err(Error::Invalid(_))));
        assert!(matches!(Layout::parse(&txt.replace("\"layers\"", "\"canvas\"")), Err(Error::Invalid(_))));
        assert!(matches!(Layout::parse(&txt.replace("format = 1", "format = 9")), Err(Error::Format(9))));
        assert!(matches!(Layout::parse("nonsense"), Err(Error::Parse(_))));
    }

    #[test]
    fn places_follow_group_order() {
        use Side::*;
        assert_eq!(sample().places(), [vec![Left], vec![Right, Top], vec![Right, Bottom]]);
        assert_eq!(Layout::new(Node::Group(Group::new(&["a"]))).places(), [vec![]]);
    }

    #[test]
    fn move_and_select() {
        let mut l = sample();
        l.move_tab("layers", 1).unwrap();
        assert_eq!(l.groups()[1].tabs, ["properties", "layers"]);
        assert_eq!(l.groups()[1].active_tab(), "layers");
        assert_eq!(l.groups()[2].tabs, ["history"]);
        l.select("properties").unwrap();
        assert_eq!(l.groups()[1].active, 0);
        // Moving a group's last tab closes that group; its sibling takes the space.
        l.move_tab("history", 0).unwrap();
        assert_eq!(l.places(), [vec![Side::Left], vec![Side::Right]]);
        assert_eq!(l.groups()[0].tabs, ["canvas", "history"]);
        assert!(l.move_tab("history", 2).is_err());
        l.validate().unwrap();
    }

    fn round_trips(l: &Layout) {
        l.validate().unwrap();
        assert_eq!(&Layout::parse(&l.to_text()).unwrap(), l);
    }

    #[test]
    fn reorder_within_a_group() {
        let mut l = sample();
        l.reorder_tab("layers", 0).unwrap();
        assert_eq!(l.groups()[2].tabs, ["layers", "history"]);
        assert_eq!(l.groups()[2].active_tab(), "layers");
        l.reorder_tab("layers", 1).unwrap();
        assert_eq!(l.groups()[2].tabs, ["history", "layers"]);
        l.reorder_tab("canvas", 0).unwrap();
        assert!(l.reorder_tab("layers", 2).is_err(), "past the end");
        assert!(l.reorder_tab("nope", 0).is_err());
        round_trips(&l);
    }

    #[test]
    fn split_beside_another_group() {
        use Side::*;
        let mut l = sample();
        l.split_tab("layers", 0, Bottom).unwrap();
        assert_eq!(l.places(), [vec![Left, Top], vec![Left, Bottom], vec![Right, Top], vec![Right, Bottom]]);
        assert_eq!(l.panels(), ["canvas", "layers", "properties", "history"]);
        round_trips(&l);
    }

    #[test]
    fn split_own_group() {
        use Side::*;
        let mut l = sample();
        l.split_tab("history", 2, Left).unwrap();
        assert_eq!(l.groups().len(), 4);
        assert_eq!(l.places()[2], [Right, Bottom, Left]);
        assert_eq!(l.groups()[2].tabs, ["history"]);
        assert_eq!(l.groups()[3].tabs, ["layers"]);
        assert!(l.split_tab("layers", 3, Top).is_err(), "only tab, onto its own group");
        round_trips(&l);
    }

    #[test]
    fn split_removes_the_emptied_group() {
        use Side::*;
        let mut l = sample();
        // Properties is alone: its group goes and history+layers take the whole right column.
        l.split_tab("properties", 0, Top).unwrap();
        assert_eq!(l.places(), [vec![Left, Top], vec![Left, Bottom], vec![Right]]);
        assert_eq!(l.panels(), ["properties", "canvas", "history", "layers"]);
        round_trips(&l);
        // A single-group layout cannot lose its only group.
        let mut one = Layout::new(Node::Group(Group::new(&["a"])));
        assert!(one.split_tab("a", 0, Left).is_err());
        assert!(sample().split_tab("layers", 9, Left).is_err());
    }
}
