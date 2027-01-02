// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What an app writes: [`App`].

use crate::doc::Choices;
use crate::engine::PortEngine;
use crate::export::ExportType;
use crate::panel::Shown;
use brush_model::Stroke;
use brush_model::commands::Target;
use command_registry::{Args, CommandSpec, Invocation, Kind};
use std::fmt::Debug;
use std::path::Path;
use std::sync::Arc;

/// An app of the suite. [`link`](crate::link()) makes it one Hadal can use.
pub trait App: Send + 'static {
    /// The state of a document: what its commands edit and its engines follow. Hadal never reads it. The
    /// states before each edit are kept for undo, so it should be cheap to clone.
    type Doc: Clone + PartialEq + Debug + Send + Sync + 'static;

    /// Stable id: lowercase ASCII letters, digits and `_`. Every command the app registers is
    /// `<id>.<verb>`. Never rename it: workflow files and recipes name its commands.
    fn id(&self) -> &'static str;

    /// What the window calls itself while one of the app's documents is in front. `None`: the suite's name.
    fn title(&self) -> Option<&'static str> {
        None
    }

    /// The version of the app's command set, whose name is [`App::id`]. Command files, recipes and
    /// workflows pin it (ADR-007). A bump is a planned change with an upgrade step
    /// ([`Commands::upgrade`]) where old files need one.
    fn commands_version(&self) -> u32 {
        1
    }

    /// Registers the app's commands. Called once, at start.
    fn commands(&self, r: &mut Commands<Self::Doc>);

    /// File extensions the app opens, lowercase, without the dot.
    fn file_types(&self) -> &'static [&'static str];

    /// The extension of the app's own documents, lowercase, without the dot: what `file.save_as`
    /// writes, with the edits and their undo history in it (ADR-056). `None`: its documents cannot
    /// be saved, only exported.
    fn document_type(&self) -> Option<&'static str> {
        None
    }

    /// The files `file.export` writes for the app's documents: what the export dialog offers, the usual one
    /// first. Empty: they cannot be exported. The answer never changes.
    fn exports(&self) -> &'static [ExportType] {
        &[]
    }

    /// The state of a document freshly opened from `source`.
    fn new_doc(&self, source: &Path) -> Self::Doc;

    /// What Hadal shows of a document in this state: its panels, as data. Called after every change, on the
    /// thread the change was made on, so it should be quick.
    fn show(&self, _doc: &Self::Doc) -> Shown {
        Shown::default()
    }

    /// How brushes work on the app's documents. `None`: they do not. The answer never changes.
    fn painter(&self) -> Option<&dyn Painter<Self::Doc>> {
        None
    }

    /// The command that cuts a document to a rectangle: an edit with the whole numbers `x`, `y`, `width` and
    /// `height`, in the document's pixels. Hadal's crop tool runs it. `None`: its documents cannot be
    /// cropped. The answer never changes.
    fn crop(&self) -> Option<&'static str> {
        None
    }

    /// The command that puts a file into a document that is open, such as a picture as a new layer: an edit
    /// that needs nothing but the text `path`. Hadal runs it when a file the app opens ([`App::file_types`])
    /// is dropped on one of its documents, and asks for the file when it is picked from a menu. `None`: the
    /// file opens as a document of its own. The answer never changes.
    fn place(&self) -> Option<&'static str> {
        None
    }

    /// The commands that change which part of a document is selected. Hadal's selection tools run them. `None`:
    /// its documents have no selection. The answer never changes.
    fn selects(&self) -> Option<Selects> {
        None
    }

    /// The valid values of the list named `source` for `doc`, so a form offers a picker
    /// ([`ParamSpec::choices`](crate::ParamSpec::choices)). The app names its lists `<id>.<list>`. An
    /// empty list leaves a text field.
    fn choices(&self, _doc: &Self::Doc, _source: &str) -> Choices {
        Choices::default()
    }

    /// One engine per port the app uses. Called once, at start.
    fn engines(&mut self) -> Vec<Box<dyn PortEngine<Self::Doc>>> {
        vec![]
    }
}

/// The commands behind Hadal's selection tools ([`App::selects`]). All are edits. The first three take the text
/// `how`: [`replace`](Selects::REPLACE) the selection, [`add`](Selects::ADD) to it,
/// [`subtract`](Selects::SUBTRACT) from it, or keep only what is in both ([`intersect`](Selects::INTERSECT)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selects {
    /// Takes the numbers `x`, `y`, `width` and `height`, in the document's pixels.
    pub rectangle: &'static str,
    /// As `rectangle`, which is around the ellipse.
    pub ellipse: &'static str,
    /// Takes the text `points`: the corners of a shape, each as `x,y`, with spaces between them.
    /// At most [`MAX_CORNERS`](Selects::MAX_CORNERS) of them.
    pub lasso: &'static str,
    /// Drops the selection, so that all of the document can be changed. It needs no argument.
    pub none: &'static str,
}

impl Selects {
    pub const MAX_CORNERS: usize = 1 << 15;
    pub const REPLACE: &'static str = "replace";
    pub const ADD: &'static str = "add";
    pub const SUBTRACT: &'static str = "subtract";
    pub const INTERSECT: &'static str = "intersect";
}

/// How an app's documents are painted on ([`App::painter`]).
pub trait Painter<D> {
    /// What a stroke of the pointer paints on in this document, or why there is nothing.
    fn target(&self, doc: &D) -> Result<Target, String>;

    /// Adds a finished stroke to the document's state. An error brings back the state from before.
    fn paint(&self, doc: &mut D, target: Target, stroke: Stroke) -> Result<(), String>;
}

/// Writes a file.
type Make = Box<dyn FnOnce(&Path) -> Result<(), String> + Send>;

/// A document that comes from no file of the user's ([`Commands::create`]).
pub struct NewFile {
    /// The document's name.
    pub name: String,
    /// Writes the file it starts from. Runs on a thread of its own and may block.
    pub make: Make,
}

type Check<D> = Box<dyn Fn(&D) -> Result<(), String> + Send>;
type Change<D> = Box<dyn Fn(&mut D, &Args) -> Result<(), String> + Send>;
type Create = Box<dyn Fn(&Args) -> Result<NewFile, String> + Send>;
type Step = Arc<dyn Fn(Invocation) -> Result<Invocation, String> + Send + Sync>;

pub(crate) enum Handler<D> {
    /// Changes a document's state.
    Change { check: Check<D>, run: Change<D> },
    /// Starts a new document, from a file with this extension.
    Create { ext: &'static str, run: Create },
}

pub(crate) struct Command<D> {
    pub(crate) spec: CommandSpec,
    pub(crate) handler: Handler<D>,
}

/// An app's own command set.
pub struct Commands<D> {
    pub(crate) app: &'static str,
    pub(crate) list: Vec<Command<D>>,
    pub(crate) steps: Vec<(u32, &'static str, Step)>,
    pub(crate) oldest: u32,
}

impl<D> Commands<D> {
    pub(crate) fn new(app: &'static str) -> Commands<D> {
        Commands { app, list: vec![], steps: vec![], oldest: 1 }
    }

    /// Registers a command that works on one of the app's documents: on any other, menus and the palette
    /// grey it out and running it says which files it works on. The handler changes the document's state;
    /// an error leaves the state alone. If the command is an edit, undo brings the state from before it
    /// back. If it is a view command, it is not part of the history.
    ///
    /// Panics if the id is outside the app's prefix or the spec is not marked `needs_document`. A
    /// duplicate id or shortcut panics when the shell gets the app. All are bugs in the app's code,
    /// caught the first time the suite starts.
    pub fn register(&mut self, spec: CommandSpec, handler: impl Fn(&mut D, &Args) -> Result<(), String> + Send + 'static) {
        self.register_when(spec, |_| Ok(()), handler);
    }

    /// As [`Commands::register`], for a command that can only run when `check` passes. Menus, the palette
    /// and buttons grey it out while the check fails.
    pub fn register_when(
        &mut self,
        spec: CommandSpec,
        check: impl Fn(&D) -> Result<(), String> + Send + 'static,
        handler: impl Fn(&mut D, &Args) -> Result<(), String> + Send + 'static,
    ) {
        self.own(spec.id);
        let what = if spec.kind == Kind::Edit { "is an edit" } else { "works on a document" };
        assert!(spec.needs_document, "`{}` {what} but not marked needs_document", spec.id);
        self.add(spec, Handler::Change { check: Box::new(check), run: Box::new(handler) });
    }

    /// Registers a command that opens a new document which comes from no file of the user's. The handler
    /// says what it is called and how to write the file it starts from: `ext`, one of the types the app
    /// opens. Hadal keeps that file while the document is open, so saving, recipes and crash recovery work
    /// as for any other. The document appears once the file is written.
    pub fn create(&mut self, spec: CommandSpec, ext: &'static str, handler: impl Fn(&Args) -> Result<NewFile, String> + Send + 'static) {
        self.own(spec.id);
        assert!(spec.kind != Kind::Edit && !spec.needs_document, "`{}` makes a document, so it edits none", spec.id);
        self.add(spec, Handler::Create { ext, run: Box::new(handler) });
    }

    /// Registers the step that takes command `id` from set version `from` to the next one
    /// ([`CommandSet::upgrade`](command_registry::CommandSet::upgrade)). Panics if `id` is outside the
    /// app's prefix.
    pub fn upgrade(
        &mut self,
        from: u32,
        id: &'static str,
        step: impl Fn(Invocation) -> Result<Invocation, String> + Send + Sync + 'static,
    ) {
        self.own(id);
        self.steps.push((from, id, Arc::new(step)));
    }

    /// Refuses files pinned below `version` ([`CommandSet::oldest`](command_registry::CommandSet::oldest)).
    /// Dropping versions needs an ADR (ADR-007).
    pub fn oldest(&mut self, version: u32) {
        self.oldest = version;
    }

    fn own(&self, id: &str) {
        let ok = id.strip_prefix(self.app).and_then(|r| r.strip_prefix('.')).is_some_and(|verb| !verb.is_empty());
        assert!(ok, "app `{}` registered `{id}`: app commands must be `{}.<verb>`", self.app, self.app);
    }

    fn add(&mut self, spec: CommandSpec, handler: Handler<D>) {
        self.list.push(Command { spec, handler });
    }
}
