// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The document model: open documents, each owned by one app, which has its state.

use crate::journal::{Folder, Stamp};
use abyss_hadal_app::{DocId, DocState, Outline, Panel, Shown, Thumbnail, Thumbnails};
use brush_model::commands::Target;
use gpu_canvas::{Pyramid, View};
use std::path::{Path, PathBuf};
use std::sync::Arc;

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

/// One open document. Fields are private: commands change them, everything else reads.
#[derive(Clone, Debug)]
pub struct Document {
    pub(crate) id: DocId,
    pub(crate) source: PathBuf,
    pub(crate) name: String,
    /// The owning app's id, or [`crate::SHELL_DOCS`] for documents the shell opens itself
    /// (image files, test images).
    pub(crate) app: &'static str,
    /// As its app last gave it. A document of the shell has none.
    pub(crate) state: DocState,
    pub(crate) zoom: Zoom,
    /// Image pixel at the viewport centre. `None` centres the image.
    pub(crate) center: Option<[f64; 2]>,
    /// `None` until an engine renders the document, or for documents without pixels.
    pub(crate) image: Option<Image>,
    /// Behind the state while the engine works, and empty for an app without layers.
    pub(crate) thumbnails: Thumbnails,
    /// As the thumbnails. Empty also if nothing is selected.
    pub(crate) outline: Outline,
    /// The Hadal document it was opened from or last saved to.
    pub(crate) file: Option<PathBuf>,
    /// The history position (`History::position`) that is safe on disk; `None` if none is.
    pub(crate) saved: Option<u64>,
    /// The source file as it was when opened. `None` for a source in `folder`, which is ours.
    pub(crate) stamp: Option<Stamp>,
    /// Holds the source of a document that has a `file`, and the crash journal.
    pub(crate) folder: Option<Arc<Folder>>,
}

impl PartialEq for Document {
    fn eq(&self, o: &Document) -> bool {
        self.id == o.id
            && self.source == o.source
            && self.name == o.name
            && self.app == o.app
            && self.state == o.state
            && self.zoom == o.zoom
            && self.center == o.center
            && self.image == o.image
            && self.thumbnails == o.thumbnails
            && self.outline == o.outline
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
    /// What the app has to show of it. Empty for a document of the shell.
    pub fn shown(&self) -> &Shown {
        &self.state.shown
    }
    /// What the app has to show in the panel `id`.
    pub fn panel(&self, id: &str) -> Option<&Panel> {
        self.shown().panels.iter().find(|p| p.id == id)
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

    /// Where the selection ends, as the engine last gave it. Empty if nothing is selected, or nothing to show.
    pub fn outline(&self) -> &Outline {
        &self.outline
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
    /// Closed since [`Documents::take_closed`], with the app of each.
    closed: Vec<(DocId, &'static str)>,
}

impl Default for Documents {
    fn default() -> Documents {
        Documents { docs: vec![], active: None, next_id: 1, closed: vec![] }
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

    /// Adds a document and makes it active. `open` gives it its state, or says why there is no document.
    pub(crate) fn add(
        &mut self,
        source: PathBuf,
        name: String,
        app: &'static str,
        open: impl FnOnce(DocId, &Path) -> Result<DocState, String>,
    ) -> Result<DocId, String> {
        let id = DocId(self.next_id);
        self.next_id += 1;
        let stamp = Stamp::of(&source).ok();
        let state = open(id, &source)?;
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
            outline: Outline::default(),
            file: None,
            saved: Some(0),
            stamp,
            folder: None,
        });
        self.active = Some(id);
        Ok(id)
    }

    /// Removes a document; the next one (or the last) becomes active if it was.
    pub(crate) fn remove(&mut self, id: DocId) -> bool {
        let Some(i) = self.docs.iter().position(|d| d.id == id) else { return false };
        let gone = self.docs.remove(i);
        self.closed.push((id, gone.app));
        if self.active == Some(id) {
            self.active = self.docs.get(i.min(self.docs.len().saturating_sub(1))).map(|d| d.id);
        }
        true
    }

    /// The documents that were closed since the last call, for their apps to forget.
    pub(crate) fn take_closed(&mut self) -> Vec<(DocId, &'static str)> {
        std::mem::take(&mut self.closed)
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
            // Of another size, as after a crop, the old centre is somewhere else or nowhere: the zoom stays.
            d.center.take_if(|_| d.image.as_ref().is_none_or(|i| i.size() != image.size()));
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
    fn an_image_of_another_size_is_centred_at_the_same_zoom() {
        let mut docs = Documents::default();
        let state = DocState { revision: abyss_hadal_app::Revision(1), shown: Default::default() };
        let id = docs.add("a".into(), "a".into(), "app", |_, _| Ok(state)).unwrap();
        let image = |w| Arc::new(Pyramid::from_shared_tiles(w, 10, [tile(1)]));
        docs.set_image(id, image(100));
        let away = View { center: [90.0, 5.0], zoom: 2.0, size: [50.0, 50.0] };
        docs.get_mut(id).unwrap().set_view(away);
        docs.set_image(id, image(100));
        assert_eq!(docs.get(id).unwrap().view(away.size), Some(away));
        docs.set_image(id, image(40));
        assert_eq!(docs.get(id).unwrap().view(away.size), Some(View { center: [20.0, 5.0], ..away }));
    }

    #[test]
    fn an_edit_keeps_the_image_id_and_the_mips_it_did_not_touch() {
        let mut docs = Documents::default();
        let id = docs.add("a".into(), "a".into(), "app", |_, _| Ok(DocState::default())).unwrap();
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
