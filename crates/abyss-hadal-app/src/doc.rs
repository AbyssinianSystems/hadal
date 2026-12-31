// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What Hadal and an app call a document, its state and what is shown of it.

use brush_model::commands::Target;
use brush_model::{Point, Setup};
use command_registry::Value;
use std::any::Any;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DocId(pub u64);

/// Names one state of one document. An app never gives the same one to two states, so Hadal can tell
/// whether a document changed, and ask for an earlier state back, without reading either.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Revision(pub u64);

/// A document's state, as an app shares it with panels in the same process.
pub type View = Arc<dyn Any + Send + Sync>;

/// The state a document is in, as Hadal knows it.
#[derive(Clone, Default)]
pub struct DocState {
    pub revision: Revision,
    /// The state itself, from an app in the same process. Only panels that are still written for one app
    /// read it, until apps describe their panels (#309). Nothing else may need it.
    pub view: Option<View>,
}

impl std::fmt::Debug for DocState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.revision.fmt(f)
    }
}

impl PartialEq for DocState {
    fn eq(&self, o: &DocState) -> bool {
        self.revision == o.revision
    }
}

/// A stroke that is not finished, with the brush that was in hand when it began. Cheap to clone.
#[derive(Clone, Debug)]
pub struct LiveStroke {
    /// No other stroke has it. A stroke only ever gains points.
    pub id: u64,
    pub target: Target,
    pub setup: Arc<Setup>,
    pub points: Arc<Vec<Point>>,
}

impl PartialEq for LiveStroke {
    fn eq(&self, o: &LiveStroke) -> bool {
        (self.id, self.points.len()) == (o.id, o.points.len())
    }
}

/// A small picture of what is on one layer or mask, for a list of them. Cheap to clone: pixels are shared.
#[derive(Clone, PartialEq)]
pub struct Thumbnail {
    width: u32,
    height: u32,
    rgba: Arc<[u8]>,
}

impl Thumbnail {
    /// The longest side an engine should give one: enough for a list row at twice the normal size, and not so
    /// much more than that at the normal size that thin lines get lost.
    pub const EDGE: u32 = 64;

    /// `rgba` is sRGB with straight alpha, 8 bits a channel, rows from the top.
    ///
    /// # Panics
    /// If `rgba` is not `width * height` pixels.
    pub fn new(width: u32, height: u32, rgba: impl Into<Arc<[u8]>>) -> Thumbnail {
        let rgba = rgba.into();
        assert_eq!(rgba.len(), width as usize * height as usize * 4, "a {width}x{height} thumbnail");
        Thumbnail { width, height, rgba }
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn rgba(&self) -> &Arc<[u8]> {
        &self.rgba
    }
}

impl std::fmt::Debug for Thumbnail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Thumbnail {{ {}x{} }}", self.width, self.height)
    }
}

/// The thumbnails of a document's layers and masks.
pub type Thumbnails = BTreeMap<Target, Thumbnail>;

/// One valid value of a parameter, with the label a UI shows for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub value: Value,
    pub label: String,
}

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

/// The valid values of a parameter now, for a picker.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choices {
    pub list: Vec<Choice>,
    /// The value a required parameter starts with, for example the selected layer. `None`: the user has
    /// to pick one.
    pub picked: Option<Value>,
}
