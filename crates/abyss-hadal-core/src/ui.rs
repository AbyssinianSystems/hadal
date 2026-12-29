// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! UI state: the shell's, not any document's. Only shell commands change it (the fields are
//! `pub(crate)`), so an app crate cannot reach it.

use crate::remora::{Browser, OLD_PANEL, PANEL};
use crate::settings::DeviceSetting;
use command_registry::Value;
use dock_layout::{Axis, Group, Layout, Node, Side};
use std::path::PathBuf;

#[derive(Debug)]
pub(crate) struct Ui {
    pub(crate) layout: Layout,
    /// Where `layout.save` writes when given no path.
    pub(crate) layout_path: Option<PathBuf>,
    pub(crate) palette_open: bool,
    pub(crate) settings_open: bool,
    pub(crate) quit_requested: bool,
    pub(crate) device: DeviceSetting,
    /// The asset browser: folder, listing and filter.
    pub(crate) remora: Browser,
    /// Canvas size in logical pixels. The GUI keeps it current through `Shell::set_viewport`;
    /// headless runs use the default. Not a command: it follows the window, it is not a user
    /// action.
    pub(crate) viewport: [f64; 2],
}

impl Ui {
    pub(crate) const DEFAULT_VIEWPORT: [f64; 2] = [1280.0, 800.0];

    pub(crate) fn new(layout: Layout, layout_path: Option<PathBuf>, device: DeviceSetting) -> Ui {
        Ui {
            layout,
            layout_path,
            palette_open: false,
            settings_open: false,
            quit_requested: false,
            device,
            remora: Browser::default(),
            viewport: Ui::DEFAULT_VIEWPORT,
        }
    }
}

/// List of open panels, by id. Fills the `panel` parameter of the `layout.*_tab` commands.
pub const PANELS: &str = "layout.panels";
/// List of panel groups, by depth-first index. Fills `layout.move_tab` and `layout.split_tab`
/// `group`.
pub const GROUPS: &str = "layout.groups";
/// The four sides of a group. Fills `layout.split_tab` `side`.
/// `ParamSpec::choices` source: the journals `doc.recover` can bring back.
pub const RECOVERIES: &str = "recoveries";
pub const SIDES: &str = "layout.sides";
/// What an engine can run on, as far as the engines have listed it. Fills `device.use` `device`.
pub const DEVICES: &str = "device.devices";

/// One valid value of a parameter, with the label a UI shows for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub value: Value,
    pub label: String,
}

/// The valid values of a parameter now, for a picker.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choices {
    pub list: Vec<Choice>,
    /// The value a required parameter starts with, for example the selected layer. `None`: the user has
    /// to pick one.
    pub picked: Option<Value>,
}

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

impl Ui {
    /// The valid values of the list named `source` (see `ParamSpec::choices`), for pickers.
    /// Unknown sources give an empty list.
    pub(crate) fn choices(&self, source: &str) -> Vec<Choice> {
        match source {
            PANELS => self.layout.panels().into_iter().map(|p| Choice { value: Value::Text(p.into()), label: panel_title(p) }).collect(),
            GROUPS => self
                .layout
                .groups()
                .into_iter()
                .zip(self.layout.places())
                .enumerate()
                .map(|(i, (g, place))| {
                    let panels: Vec<_> = g.tabs.iter().map(|t| panel_title(t)).collect();
                    Choice { value: Value::Int(i as i64), label: format!("{}: {}", place_name(&place), panels.join(", ")) }
                })
                .collect(),
            SIDES => Side::ALL
                .into_iter()
                .map(|side| {
                    let name = side.name();
                    Choice { value: Value::Text(name.into()), label: format!("{}{}", name[..1].to_uppercase(), &name[1..]) }
                })
                .collect(),
            DEVICES => {
                let choice = |id: &str, label: String| Choice { value: Value::Text(id.into()), label };
                [choice("auto", "Automatic".into()), choice("cpu", "Any CPU".into())]
                    .into_iter()
                    .chain(self.device.devices().into_iter().map(|d| choice(&d.id, format!("{} ({})", d.name, d.id))))
                    .collect()
            }
            _ => vec![],
        }
    }
}

/// A panel's title, as its tab shows it.
pub fn panel_title(id: &str) -> String {
    match id {
        "canvas" => "Canvas".into(),
        "properties" => "Properties".into(),
        "brush" => "Brush".into(),
        "history" => "History".into(),
        "layers" => "Layers".into(),
        "queue" => "Queue".into(),
        "remora" => "Remora".into(),
        other => other.into(),
    }
}

/// "Right, bottom" for a group reached by going right then down; "Main" for a lone group.
fn place_name(place: &[Side]) -> String {
    if place.is_empty() {
        return "Main".into();
    }
    let words: Vec<_> = place
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let w = match s {
                Side::Left => "left",
                Side::Right => "right",
                Side::Top => "top",
                Side::Bottom => "bottom",
            };
            if i == 0 { format!("{}{}", w[..1].to_uppercase(), &w[1..]) } else { w.to_string() }
        })
        .collect();
    words.join(", ")
}

/// Gives the asset browser its new id in a layout from before it was called Remora (ADR-055).
pub(crate) fn rename_old_panel(l: &mut Layout) {
    fn rename(n: &mut Node) {
        match n {
            Node::Split { a, b, .. } => {
                rename(a);
                rename(b);
            }
            Node::Group(g) => g.tabs.iter_mut().filter(|t| *t == OLD_PANEL).for_each(|t| *t = PANEL.into()),
        }
    }
    rename(&mut l.root);
}

/// `saved` with any panel of the default layout it lacks added to its last group, so a new panel
/// does not throw away a layout saved before it existed. `None` if it holds a panel this build
/// does not have.
pub(crate) fn with_new_panels(mut saved: Layout) -> Option<Layout> {
    fn last(n: &mut Node) -> &mut Group {
        match n {
            Node::Split { b, .. } => last(b),
            Node::Group(g) => g,
        }
    }
    rename_old_panel(&mut saved);
    let default = default_layout();
    let known = default.panels();
    if saved.panels().iter().any(|p| !known.contains(p)) {
        return None;
    }
    for p in known {
        if saved.group_of(p).is_none() {
            last(&mut saved.root).tabs.push(p.to_string());
        }
    }
    Some(saved)
}

/// Canvas left; properties and the brush above history, layers, the export queue and Remora on the right.
pub fn default_layout() -> Layout {
    Layout::new(Node::Split {
        axis: Axis::Row,
        ratio: 0.76,
        a: Box::new(Node::Group(Group::new(&["canvas"]))),
        b: Box::new(Node::Split {
            axis: Axis::Column,
            ratio: 0.45,
            a: Box::new(Node::Group(Group::new(&["properties", "brush"]))),
            b: Box::new(Node::Group(Group::new(&["history", "layers", "queue", "remora"]))),
        }),
    })
}
