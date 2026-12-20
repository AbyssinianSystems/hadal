// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The state commands act on.

use command_registry::Value;
use design_tokens::Rgba;
use dock_layout::{Axis, Group, Layout, Node, Side};
use gpu_canvas::{Pyramid, View};
use std::path::PathBuf;
use std::sync::Arc;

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

/// A document's pixels. Shared with the renderer, which builds mips as it needs them.
#[derive(Clone)]
pub struct Image {
    /// Unique per image for the life of the process; the renderer keys its tile cache on it.
    pub id: u64,
    pub pyramid: Arc<Pyramid>,
}

impl Image {
    /// Wraps `pyramid`. Mips are not built here: the renderer builds the ones it needs on its
    /// background worker, so a headless run builds none and the GUI builds each tile once.
    pub fn new(id: u64, pyramid: Pyramid) -> Image {
        Image::from_arc(id, Arc::new(pyramid))
    }

    /// As [`Image::new`], for pixels already shared (a background load hands them over this way).
    pub fn from_arc(id: u64, pyramid: Arc<Pyramid>) -> Image {
        Image { id, pyramid }
    }

    pub fn size(&self) -> [f64; 2] {
        [self.pyramid.width as f64, self.pyramid.height as f64]
    }
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Image {{ id: {}, {}x{} }}", self.id, self.pyramid.width, self.pyramid.height)
    }
}

impl PartialEq for Image {
    fn eq(&self, other: &Image) -> bool {
        self.id == other.id
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Document {
    pub id: DocId,
    pub source: PathBuf,
    pub name: String,
    pub stub: StubState,
    pub zoom: Zoom,
    /// Image pixel at the viewport centre. `None` centres the image.
    pub center: Option<[f64; 2]>,
    /// `None` for documents without pixels (stub files).
    pub image: Option<Image>,
}

impl Document {
    /// Screen pixels per image pixel in a viewport of `viewport` logical pixels.
    pub fn scale(&self, viewport: [f64; 2]) -> f64 {
        match (self.zoom, &self.image) {
            (Zoom::Scale(s), _) => s,
            (Zoom::Fit, Some(img)) => View::fit_zoom(img.size(), viewport),
            // Fit has no scale without pixels; steps start from 100%.
            (Zoom::Fit, None) => 1.0,
        }
    }

    /// The view in logical pixels, or `None` without pixels.
    pub fn view(&self, viewport: [f64; 2]) -> Option<View> {
        let size = self.image.as_ref()?.size();
        let center = match self.zoom {
            Zoom::Fit => None,
            Zoom::Scale(_) => self.center,
        }
        .unwrap_or([size[0] / 2.0, size[1] / 2.0]);
        Some(View { center, zoom: self.scale(viewport), size: viewport })
    }

    /// Applies a view change, leaving Fit for an explicit scale and centre.
    pub fn set_view(&mut self, v: View) {
        self.zoom = Zoom::Scale(v.zoom.clamp(Zoom::MIN, Zoom::MAX));
        self.center = Some(v.center);
    }

    /// Status bar text: "Fit (12%)" or "250%".
    pub fn zoom_label(&self, viewport: [f64; 2]) -> String {
        match self.zoom {
            Zoom::Fit if self.image.is_some() => format!("Fit ({})", Zoom::Scale(self.scale(viewport)).label()),
            z => z.label(),
        }
    }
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
    /// Canvas size in logical pixels. The GUI keeps it current; headless runs use the default.
    /// Not a command: it follows the window, it is not a user action.
    pub viewport: [f64; 2],
    /// Set by `Shell::run_deferred` while its command runs: slow pixel work is queued in
    /// `pending` instead of done in the handler.
    pub(crate) defer_loads: bool,
    pub(crate) pending: Vec<Load>,
}

/// Pixel work a command queued instead of doing (`Shell::run_deferred`). Run it anywhere with
/// [`Load::run`], then hand the result to `Shell::finish_load` on the thread that owns the shell.
pub struct Load {
    /// What is loading, for a status line: the document's name.
    pub name: String,
    pub(crate) source: PathBuf,
    pub(crate) job: Box<dyn FnOnce() -> Result<Pyramid, String> + Send>,
}

impl Load {
    /// Does the slow part (decode, level-0 build). Blocks; call off the UI thread.
    pub fn run(self) -> Result<Loaded, String> {
        let pyramid = (self.job)()?;
        Ok(Loaded { name: self.name, source: self.source, pyramid: Arc::new(pyramid) })
    }
}

impl std::fmt::Debug for Load {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Load {{ {} }}", self.source.display())
    }
}

/// A finished [`Load`]: a document ready to add. Cheap to clone (the pixels are shared).
#[derive(Clone)]
pub struct Loaded {
    pub name: String,
    pub(crate) source: PathBuf,
    pub(crate) pyramid: Arc<Pyramid>,
}

impl std::fmt::Debug for Loaded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Loaded {{ {}, {}x{} }}", self.source.display(), self.pyramid.width, self.pyramid.height)
    }
}

impl Workspace {
    pub fn new(layout: Layout, layout_path: Option<PathBuf>) -> Workspace {
        Workspace {
            docs: vec![],
            active: None,
            next_id: 1,
            layout,
            layout_path,
            palette_open: false,
            quit_requested: false,
            viewport: Workspace::DEFAULT_VIEWPORT,
            defer_loads: false,
            pending: vec![],
        }
    }

    pub const DEFAULT_VIEWPORT: [f64; 2] = [1280.0, 800.0];

    /// Adds a document named after its source and makes it active.
    pub fn add(&mut self, source: PathBuf) -> DocId {
        let name = name_of(&source);
        self.add_named(source, name)
    }

    pub fn add_named(&mut self, source: PathBuf, name: String) -> DocId {
        let id = DocId(self.next_id);
        self.next_id += 1;
        self.docs.push(Document { id, source, name, stub: StubState::default(), zoom: Zoom::Fit, center: None, image: None });
        self.active = Some(id);
        id
    }

    /// A fresh image id. Never reused, so a renderer never shows stale tiles.
    pub fn next_image_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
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

/// A document's name from its source: the file name.
pub(crate) fn name_of(source: &std::path::Path) -> String {
    source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| source.display().to_string())
}

/// List of open panels, by id. Fills `layout.select_tab` and `layout.move_tab` `panel`.
pub const PANELS: &str = "layout.panels";
/// List of panel groups, by depth-first index. Fills `layout.move_tab` `group`.
pub const GROUPS: &str = "layout.groups";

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

impl Workspace {
    /// The valid values of the list named `source` (see `ParamSpec::choices`), for pickers.
    /// Unknown sources give an empty list.
    pub fn choices(&self, source: &str) -> Vec<Choice> {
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
            _ => vec![],
        }
    }
}

/// A panel's title, as its tab shows it.
pub fn panel_title(id: &str) -> String {
    match id {
        "canvas" => "Canvas".into(),
        "properties" => "Properties".into(),
        "history" => "History".into(),
        "layers" => "Layers".into(),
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
