// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Panels as an app describes them: which controls, their values, and the command each one runs. Hadal
//! draws them (ADR-062). They are data that can be sent as a message. They hold no look: a colour in here is
//! one of the document's.
//!
//! Hadal may be older than the app. It says which controls it does not know, by name, and shows the rest.

use crate::doc::Choice;
use brush_model::commands::Target;
use command_registry::{Invocation, Value};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What Hadal shows of a document, besides its pixels.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shown {
    /// The document's state in one line, for people and scripts: `hadal run` prints it.
    pub summary: String,
    pub panels: Vec<Panel>,
}

/// What an app has to show in one of Hadal's panels.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Panel {
    /// [`Panel::PROPERTIES`], [`Panel::LAYERS`] or [`Panel::CANVAS`]. Hadal has no place for others yet.
    pub id: String,
    /// From the top down.
    pub controls: Vec<Control>,
}

impl Panel {
    pub const PROPERTIES: &str = "properties";
    pub const LAYERS: &str = "layers";
    /// Stands where the canvas will be while the document has no pixels. Without it, Hadal says that the
    /// document is loading.
    pub const CANVAS: &str = "canvas";

    pub fn new(id: &str, controls: Vec<Control>) -> Panel {
        Panel { id: id.into(), controls }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Control {
    /// What a person would call it. A Hadal that does not know this kind of control shows only this.
    pub name: String,
    pub shows: Shows,
}

impl Control {
    pub fn new(name: &str, shows: Shows) -> Control {
        Control { name: name.into(), shows }
    }

    pub fn text(name: &str, role: Role, text: impl Into<String>) -> Control {
        Control::new(name, Shows::Text { text: text.into(), role })
    }

    pub fn buttons(name: &str, buttons: Vec<Button>) -> Control {
        Control::new(name, Shows::Buttons { buttons })
    }
}

/// The kinds of controls.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Shows {
    Text {
        text: String,
        #[serde(default)]
        role: Role,
    },
    /// Next to each other, on more lines if there is no room.
    Buttons {
        buttons: Vec<Button>,
    },
    /// Controls next to each other, each as wide as the others.
    Row {
        controls: Vec<Control>,
    },
    /// One value out of a list.
    Pick {
        /// Without any it cannot be used.
        options: Vec<Choice>,
        picked: Option<Value>,
        /// Shown while nothing is picked.
        empty: String,
        fill: Fill,
    },
    /// A number from 0 to 1, shown in percent. The command runs when it is let go.
    Slider {
        value: f64,
        /// One that is off only shows its value.
        on: bool,
        fill: Fill,
    },
    /// A colour that can be absent. Its values are sRGB, `#RRGGBB`.
    Colour {
        value: Option<String>,
        /// What it offers until there has been one.
        start: String,
        fill: Fill,
        clear: Option<Button>,
    },
    List(List),
    /// A kind this version does not know. An app never sends it.
    #[serde(other)]
    Unknown,
}

/// What a text is for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Over the controls it names.
    Heading,
    /// One line on what the controls work on now.
    Status,
    /// Values, in letters of one width.
    Values,
    /// An explanation. Also a role that this version does not know.
    #[default]
    #[serde(other)]
    Note,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Button {
    pub label: String,
    /// Of one that is off, only the command's id counts: its tooltip names it.
    pub run: Invocation,
    pub on: bool,
}

impl Button {
    pub fn new(label: impl Into<String>, run: Invocation) -> Button {
        Button { label: label.into(), run, on: true }
    }

    pub fn on(self, on: bool) -> Button {
        Button { on, ..self }
    }
}

/// A command that is complete but for the value from a control.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fill {
    pub run: Invocation,
    /// The argument that takes the value.
    pub arg: String,
}

impl Fill {
    pub fn new(run: Invocation, arg: &str) -> Fill {
        Fill { run, arg: arg.into() }
    }

    pub fn with(&self, v: Value) -> Invocation {
        self.run.clone().arg(&self.arg, v)
    }
}

/// Arguments that complete a command.
pub type MoreArgs = BTreeMap<String, Value>;

/// Rows in a tree, from the top down.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct List {
    /// Each row is followed by those in it.
    pub rows: Vec<Row>,
    /// Shown without rows.
    pub empty: String,
    /// Where a row is dropped: as [`Row::bottom`], for the list itself.
    pub bottom: Option<MoreArgs>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Row {
    /// No other row in the document's panels has it, and it stays the same while the row is there.
    pub id: u64,
    /// How many rows it is in.
    pub depth: u32,
    pub name: String,
    pub selected: bool,
    pub select: Option<Invocation>,
    /// What a click with Ctrl (Cmd on a Mac) runs instead: selects it too, or no longer.
    pub also: Option<Invocation>,
    /// What a click with Shift runs instead: selects all rows from the one selected before to this one.
    pub through: Option<Invocation>,
    pub visible: Option<Switch>,
    pub pictures: Vec<Picture>,
    /// At the right end, for example what is not as usual.
    pub notes: Vec<String>,
    pub rename: Option<Fill>,
    /// Moves the row when it is dropped, completed by where: [`Row::above`] of the row that will be right
    /// under it, or, without one, the `bottom` of what it will be in.
    pub moves: Option<Invocation>,
    pub above: MoreArgs,
    /// Only a row with this can have others in it.
    pub bottom: Option<MoreArgs>,
}

/// Something that is on or off.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Switch {
    pub on: bool,
    /// Changes it to the other.
    pub run: Invocation,
}

/// A small picture in a row.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Picture {
    /// Which of the engine's thumbnails it is ([`crate::Thumbnails`]).
    pub of: Option<Target>,
    /// What it is without one, or until the engine has sent it.
    pub blank: Blank,
    /// It has no effect: it is crossed out.
    pub off: bool,
    /// What a click runs. One that can be clicked has a frame while it is `picked`.
    pub pick: Option<Invocation>,
    pub picked: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Blank {
    /// The mark of a row that has others in it.
    Group,
    /// Filled with a colour of the document's: sRGB with straight alpha, each from 0 to 1.
    Colour { rgba: [f32; 4] },
    #[default]
    #[serde(other)]
    Nothing,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn run(id: &str) -> Invocation {
        Invocation::new(id).arg("layer", Value::Int(2))
    }

    /// One of each kind.
    pub(crate) fn everything() -> Shown {
        let mask = Target { layer: 2, mask: Some(0) };
        let row = Row {
            id: 2,
            depth: 1,
            name: "Ink".into(),
            selected: true,
            select: Some(run("a.select")),
            also: Some(run("a.select").arg("how", Value::Text("also".into()))),
            through: Some(run("a.select").arg("how", Value::Text("through".into()))),
            visible: Some(Switch { on: true, run: run("a.show") }),
            pictures: vec![
                Picture { of: Some(mask), blank: Blank::Colour { rgba: [0.1, 0.2, 0.3, 1.0] }, ..Picture::default() },
                Picture { blank: Blank::Group, off: true, pick: Some(run("a.select")), picked: true, of: None },
            ],
            notes: vec!["40%".into()],
            rename: Some(Fill::new(run("a.rename"), "name")),
            moves: Some(run("a.move")),
            above: [("above".to_string(), Value::Int(2))].into(),
            bottom: Some([("group".to_string(), Value::Int(2))].into()),
        };
        let options = vec![Choice { value: Value::Text("soft-light".into()), label: "Soft light".into() }];
        let fill = Fill::new(run("a.set"), "to");
        let controls = vec![
            Control::text("Title", Role::Heading, "Tint"),
            Control::buttons("Actions", vec![Button::new("Go", run("a.go")).on(false)]),
            Control::new(
                "Look",
                Shows::Row {
                    controls: vec![
                        Control::new(
                            "Mode",
                            Shows::Pick { options, picked: Some(Value::Int(1)), empty: "None".into(), fill: fill.clone() },
                        ),
                        Control::new("Opacity", Shows::Slider { value: 0.4, on: true, fill: fill.clone() }),
                    ],
                },
            ),
            Control::new(
                "Tint",
                Shows::Colour { value: None, start: "#FF8800".into(), fill, clear: Some(Button::new("Clear", run("a.clear"))) },
            ),
            Control::new("Layers", Shows::List(List { rows: vec![row], empty: "None.".into(), bottom: Some(MoreArgs::new()) })),
        ];
        Shown { summary: "layers=1".into(), panels: vec![Panel::new(Panel::LAYERS, controls)] }
    }

    #[test]
    fn a_description_can_be_sent() {
        let sent = serde_json::to_string(&everything()).unwrap();
        assert_eq!(serde_json::from_str::<Shown>(&sent).unwrap(), everything());
    }

    #[test]
    fn what_a_newer_app_sends_is_read_as_far_as_it_is_known() {
        let sent = r#"{"id": "layers", "docked": "left", "controls": [
            {"name": "Curves", "shows": {"kind": "curve", "points": [[0, 1]], "fill": {"run": {"id": "a.b"}}}},
            {"name": "Tip", "shows": {"kind": "text", "text": "Hello", "role": "shout", "size": 3}},
            {"name": "Rows", "shows": {"kind": "list", "rows": [{"id": 1, "name": "One", "badge": 7, "pictures": [{"blank": {"kind": "plaid"}}]}]}}
        ]}"#;
        let row = Row { id: 1, name: "One".into(), pictures: vec![Picture::default()], ..Row::default() };
        let want = vec![
            Control::new("Curves", Shows::Unknown),
            Control::text("Tip", Role::Note, "Hello"),
            Control::new("Rows", Shows::List(List { rows: vec![row], ..List::default() })),
        ];
        assert_eq!(serde_json::from_str::<Panel>(sent).unwrap(), Panel::new("layers", want));
    }
}
