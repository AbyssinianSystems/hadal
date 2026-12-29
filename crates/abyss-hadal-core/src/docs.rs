// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The document model: open documents, each owned by one app and holding that app's state.

use crate::journal::{Folder, Stamp};
use brush_model::commands::Target;
use gpu_canvas::{Pyramid, View};
use std::any::Any;
use std::collections::BTreeMap;
use std::fmt::Debug;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DocId(pub u64);

/// An app's per-document state: the desired state its engines sync to and its edits change.
///
/// Implemented for every `Clone + PartialEq + Debug + Send + 'static` type, so an app declares a
/// plain struct and gets this for free. The shell holds it as `Box<dyn DocState>` and never
/// names the concrete type; the app gets it back with [`Document::state_as`].
pub trait DocState: Any + Send + Debug {
    fn clone_box(&self) -> Box<dyn DocState>;
    fn eq_dyn(&self, other: &dyn DocState) -> bool;
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

impl<T: Clone + PartialEq + Debug + Send + 'static> DocState for T {
    fn clone_box(&self) -> Box<dyn DocState> {
        Box::new(self.clone())
    }
    fn eq_dyn(&self, other: &dyn DocState) -> bool {
        other.as_any().downcast_ref::<T>() == Some(self)
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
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
    /// Unique per image for the life of the process; the renderer keys its tile cache on it. An
    /// engine edit keeps it and raises [`Pyramid::generation`].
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
        (self.id, self.pyramid.generation) == (other.id, other.pyramid.generation)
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

/// One open document. Fields are private: commands change them, everything else reads.
#[derive(Debug)]
pub struct Document {
    pub(crate) id: DocId,
    pub(crate) source: PathBuf,
    pub(crate) name: String,
    /// The owning app's id, or [`crate::SHELL_DOCS`] for documents the shell opens itself
    /// (image files, test images).
    pub(crate) app: &'static str,
    pub(crate) state: Box<dyn DocState>,
    pub(crate) zoom: Zoom,
    /// Image pixel at the viewport centre. `None` centres the image.
    pub(crate) center: Option<[f64; 2]>,
    /// `None` until an engine renders the document, or for documents without pixels.
    pub(crate) image: Option<Image>,
    /// Behind the state while the engine works, and empty for an app without layers.
    pub(crate) thumbnails: Thumbnails,
    /// The Hadal document it was opened from or last saved to.
    pub(crate) file: Option<PathBuf>,
    /// The history position (`History::position`) that is safe on disk; `None` if none is.
    pub(crate) saved: Option<u64>,
    /// The source file as it was when opened. `None` for a source in `folder`, which is ours.
    pub(crate) stamp: Option<Stamp>,
    /// Holds the source of a document that has a `file`, and the crash journal.
    pub(crate) folder: Option<Arc<Folder>>,
}

impl Clone for Document {
    fn clone(&self) -> Document {
        Document {
            id: self.id,
            source: self.source.clone(),
            name: self.name.clone(),
            app: self.app,
            state: self.state.clone_box(),
            zoom: self.zoom,
            center: self.center,
            image: self.image.clone(),
            thumbnails: self.thumbnails.clone(),
            file: self.file.clone(),
            saved: self.saved,
            stamp: self.stamp,
            folder: self.folder.clone(),
        }
    }
}

impl PartialEq for Document {
    fn eq(&self, o: &Document) -> bool {
        self.id == o.id
            && self.source == o.source
            && self.name == o.name
            && self.app == o.app
            && self.state.eq_dyn(&*o.state)
            && self.zoom == o.zoom
            && self.center == o.center
            && self.image == o.image
            && self.thumbnails == o.thumbnails
            && self.file == o.file
            && self.saved == o.saved
    }
}

impl Document {
    pub fn id(&self) -> DocId {
        self.id
    }
    /// The file its engines read: the one the user opened, or a copy Hadal keeps while a document
    /// that has a [`Document::file`] is open.
    pub fn source(&self) -> &Path {
        &self.source
    }
    /// The Hadal document it was opened from or last saved to.
    pub fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }
    /// The file the user knows it by. Of one that comes from no file ([`Document::is_new`]), its name.
    pub fn path(&self) -> &Path {
        if self.is_new() { Path::new(&self.name) } else { self.file().unwrap_or(&self.source) }
    }
    /// Whether it was made in Hadal and not saved yet ([`crate::Context::create`]).
    pub fn is_new(&self) -> bool {
        self.file.is_none() && self.folder.as_ref().is_some_and(|f| f.holds(&self.source))
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    /// The id of the app that owns this document.
    pub fn app(&self) -> &'static str {
        self.app
    }
    pub fn state(&self) -> &dyn DocState {
        &*self.state
    }
    /// The app state as its concrete type; `None` if this document holds another type.
    pub fn state_as<S: Any>(&self) -> Option<&S> {
        self.state.as_any().downcast_ref()
    }
    pub fn zoom(&self) -> Zoom {
        self.zoom
    }
    pub fn image(&self) -> Option<&Image> {
        self.image.as_ref()
    }
    /// What the engine last showed of a layer or a mask. `None` until it has, or if it gives none.
    pub fn thumbnail(&self, of: Target) -> Option<&Thumbnail> {
        self.thumbnails.get(&of)
    }

    /// Screen pixels per image pixel in a viewport of `viewport` logical pixels.
    pub fn scale(&self, viewport: [f64; 2]) -> f64 {
        match (self.zoom, &self.image) {
            (Zoom::Scale(s), _) => s,
            // Fit shrinks large images but never enlarges past 100% (archive issue #31): above 100% the
            // canvas samples nearest, so a fractional enlargement draws uneven pixel widths.
            (Zoom::Fit, Some(img)) => View::fit_zoom(img.size(), viewport).min(1.0),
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
    pub(crate) fn set_view(&mut self, v: View) {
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

/// The open documents, in tab order, and which one is active.
#[derive(Debug)]
pub struct Documents {
    docs: Vec<Document>,
    active: Option<DocId>,
    next_id: u64,
}

impl Default for Documents {
    fn default() -> Documents {
        Documents { docs: vec![], active: None, next_id: 1 }
    }
}

impl Documents {
    pub fn iter(&self) -> std::slice::Iter<'_, Document> {
        self.docs.iter()
    }
    pub fn len(&self) -> usize {
        self.docs.len()
    }
    pub fn is_empty(&self) -> bool {
        self.docs.is_empty()
    }
    pub fn get(&self, id: DocId) -> Option<&Document> {
        self.docs.iter().find(|d| d.id == id)
    }
    pub fn active_id(&self) -> Option<DocId> {
        self.active
    }
    pub fn active(&self) -> Option<&Document> {
        self.active.and_then(|id| self.get(id))
    }

    pub(crate) fn get_mut(&mut self, id: DocId) -> Option<&mut Document> {
        self.docs.iter_mut().find(|d| d.id == id)
    }
    pub(crate) fn active_mut(&mut self) -> Option<&mut Document> {
        self.active.and_then(|id| self.get_mut(id))
    }
    pub(crate) fn by_index(&self, i: usize) -> Option<&Document> {
        self.docs.get(i)
    }
    pub(crate) fn set_active(&mut self, id: Option<DocId>) {
        self.active = id;
    }

    /// Adds a document and makes it active.
    pub(crate) fn add(&mut self, source: PathBuf, name: String, app: &'static str, state: Box<dyn DocState>) -> DocId {
        let id = DocId(self.next_id);
        self.next_id += 1;
        let stamp = Stamp::of(&source).ok();
        self.docs.push(Document {
            id,
            source,
            name,
            app,
            state,
            zoom: Zoom::Fit,
            center: None,
            image: None,
            thumbnails: Thumbnails::new(),
            file: None,
            saved: Some(0),
            stamp,
            folder: None,
        });
        self.active = Some(id);
        id
    }

    /// Removes a document; the next one (or the last) becomes active if it was.
    pub(crate) fn remove(&mut self, id: DocId) -> bool {
        let Some(i) = self.docs.iter().position(|d| d.id == id) else { return false };
        self.docs.remove(i);
        if self.active == Some(id) {
            self.active = self.docs.get(i.min(self.docs.len().saturating_sub(1))).map(|d| d.id);
        }
        true
    }

    /// A fresh image id. Never reused, so a renderer never shows stale tiles.
    pub(crate) fn next_image_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub(crate) fn set_image(&mut self, id: DocId, pyramid: Arc<Pyramid>) {
        let image = Image::from_arc(self.next_image_id(), pyramid);
        if let Some(d) = self.get_mut(id) {
            d.image = Some(image);
        }
    }

    /// Replaces a document's pixels with an edit of them, under the same image id. Mips the
    /// canvas built for tiles the edit left alone carry over. A pyramid that cannot be a later
    /// state of the shown one gets a new id instead, so stale tiles never stay on screen.
    pub(crate) fn edit_image(&mut self, id: DocId, pyramid: Arc<Pyramid>) {
        let Some(shown) = self.get_mut(id).and_then(|d| d.image.as_mut()) else { return self.set_image(id, pyramid) };
        let old = &shown.pyramid;
        if (old.width, old.height) != (pyramid.width, pyramid.height) || pyramid.generation <= old.generation {
            return self.set_image(id, pyramid);
        }
        pyramid.adopt(old);
        shown.pyramid = pyramid;
    }
}

/// A document's name from its source: the file name.
pub(crate) fn name_of(source: &Path) -> String {
    source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| source.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpu_canvas::{TILE, TILE_BYTES, TileKey};

    fn tile(v: u8) -> Arc<[u8]> {
        vec![v; TILE_BYTES].into()
    }

    #[test]
    fn an_edit_keeps_the_image_id_and_the_mips_it_did_not_touch() {
        let mut docs = Documents::default();
        let id = docs.add("a".into(), "a".into(), "app", Box::new(()));
        // Four tiles in a row: two level-1 tiles.
        let mut engine = Pyramid::from_shared_tiles(4 * TILE, TILE, (0..4).map(|_| tile(100)));
        docs.edit_image(id, Arc::new(engine.snapshot()));
        let first = docs.get(id).unwrap().image().expect("an edit without an image sets one").clone();
        first.pyramid.build_all_levels();

        engine.replace_tiles([((0, 0), tile(200))]);
        docs.edit_image(id, Arc::new(engine.snapshot()));
        let second = docs.get(id).unwrap().image().unwrap().clone();
        assert_eq!(second.id, first.id);
        assert_ne!(second, first, "same image, other pixels");
        assert_eq!((first.pyramid.pixel(0, 0, 0)[0], second.pyramid.pixel(0, 0, 0)[0]), (100, 200));
        let mip = |p: &Pyramid, x| p.tile(TileKey { level: 1, x, y: 0 }).as_ptr();
        assert_eq!(mip(&second.pyramid, 1), mip(&first.pyramid, 1), "carried over, not rebuilt");
        assert_eq!(second.pyramid.pixel(1, 0, 0)[0], 200);

        // Not a later state of the shown pixels, or another size: a new image.
        docs.edit_image(id, Arc::new(engine.snapshot()));
        let third = docs.get(id).unwrap().image().unwrap().id;
        assert_ne!(third, first.id);
        let mut other = Pyramid::from_shared_tiles(TILE, TILE, [tile(1)]);
        (0..5).for_each(|_| other.replace_tiles([((0, 0), tile(2))]));
        docs.edit_image(id, Arc::new(other));
        assert_ne!(docs.get(id).unwrap().image().unwrap().id, third);
    }
}
