// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The state commands act on.

use design_tokens::Rgba;
use dock_layout::{Axis, Group, Layout, Node};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DocId(pub u64);

/// The stub port's desired state (`design-engine-ports.md` 3.13).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StubState {
    pub invert: bool,
    pub tint: Option<Rgba>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Zoom {
    Fit,
    /// 1.0 is 100%.
    Scale(f64),
}

impl Zoom {
    pub const MIN: f64 = 1.0 / 64.0;
    pub const MAX: f64 = 64.0;

    pub fn label(self) -> String {
        match self {
            Zoom::Fit => "Fit".into(),
            Zoom::Scale(s) => format!("{:.0}%", s * 100.0),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Document {
    pub id: DocId,
    pub source: PathBuf,
    pub name: String,
    pub stub: StubState,
    pub zoom: Zoom,
}

#[derive(Debug)]
pub struct Workspace {
    pub docs: Vec<Document>,
    pub active: Option<DocId>,
    next_id: u64,
    pub layout: Layout,
    /// Where `layout.save` writes when given no path.
    pub layout_path: Option<PathBuf>,
    pub palette_open: bool,
    pub quit_requested: bool,
}

impl Workspace {
    pub fn new(layout: Layout, layout_path: Option<PathBuf>) -> Workspace {
        Workspace { docs: vec![], active: None, next_id: 1, layout, layout_path, palette_open: false, quit_requested: false }
    }

    pub fn add(&mut self, source: PathBuf) -> DocId {
        let id = DocId(self.next_id);
        self.next_id += 1;
        let name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| source.display().to_string());
        self.docs.push(Document { id, source, name, stub: StubState::default(), zoom: Zoom::Fit });
        self.active = Some(id);
        id
    }

    pub fn doc(&self, id: DocId) -> Option<&Document> {
        self.docs.iter().find(|d| d.id == id)
    }

    pub fn doc_mut(&mut self, id: DocId) -> Option<&mut Document> {
        self.docs.iter_mut().find(|d| d.id == id)
    }

    pub fn active_doc(&self) -> Option<&Document> {
        self.active.and_then(|id| self.doc(id))
    }

    pub fn active_doc_mut(&mut self) -> Option<&mut Document> {
        self.active.and_then(|id| self.doc_mut(id))
    }
}

/// Canvas left; properties above history and layers on the right.
pub fn default_layout() -> Layout {
    Layout::new(Node::Split {
        axis: Axis::Row,
        ratio: 0.76,
        a: Box::new(Node::Group(Group::new(&["canvas"]))),
        b: Box::new(Node::Split {
            axis: Axis::Column,
            ratio: 0.45,
            a: Box::new(Node::Group(Group::new(&["properties"]))),
            b: Box::new(Node::Group(Group::new(&["history", "layers"]))),
        }),
    })
}
