// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The app seam (ADR-003). An app reaches the shell only through [`App`]: it names itself,
//! registers its commands under its own id prefix, names the file types it opens and makes their
//! document state, and supplies an engine for each port it uses.

use crate::context::Context;
use crate::docs::{DocId, DocState, Thumbnails};
use crate::jobs::EngineDoc;
use crate::painting::Painter;
use crate::ui::Choices;
use command_registry::{Args, CommandError, CommandSet, CommandSpec, Effect, Invocation, Kind};
use gpu_canvas::Pyramid;
use port_harness::device::{Device, DeviceChoice, DeviceStatus};
use std::path::Path;
use std::sync::Arc;

/// Command id groups the shell owns. No app may use one of these as its id.
pub const SHELL_GROUPS: &[&str] = &[
    "app", "brush", "device", "doc", "file", "font", "history", "layout", "palette", "queue", "recipe", "remora", "settings", "tool",
    "view",
];

/// The command set that holds every shell command (ADR-007). Not an app id.
pub const SHELL_SET: &str = "hadal";

/// The version of [`SHELL_SET`]. A bump is a planned change: ADR-007, "Bumping a version", says what
/// is one and what its pull request must hold. `docs/commands/hadal.md` lists them.
pub const SHELL_SET_VERSION: u32 = 6;

/// The owner of documents the shell opens itself (image files, test images). Not an app id.
pub const SHELL_DOCS: &str = "shell";

/// One app linked into the suite. See ADR-003.
pub trait App: Send {
    /// Stable id: lowercase ASCII letters, digits and `_`. Every command the app registers is
    /// `<id>.<verb>`. Never rename it: workflow files and recipes name its commands.
    fn id(&self) -> &'static str;

    /// The version of the app's command set, whose name is [`App::id`]. Command files, recipes and
    /// workflows pin it (ADR-007). A bump is a planned change with an upgrade step
    /// ([`AppCommands::upgrade`]) where old files need one.
    fn commands_version(&self) -> u32 {
        1
    }

    /// Registers the app's commands. Called once, when the shell starts.
    fn commands(&self, r: &mut AppCommands<'_>);

    /// File extensions the app opens, lowercase, without the dot.
    fn file_types(&self) -> &'static [&'static str];

    /// The extension of the app's own documents, lowercase, without the dot: what `file.save_as`
    /// writes, with the edits and their undo history in it (ADR-056). `None`: its documents cannot
    /// be saved, only exported.
    fn document_type(&self) -> Option<&'static str> {
        None
    }

    /// The extension of the files `file.export` writes for the app's documents, lowercase, without the
    /// dot: what the export dialog offers. `None`: they cannot be exported.
    fn export_type(&self) -> Option<&'static str> {
        None
    }

    /// The state of a document freshly opened from `source`.
    fn new_doc(&self, source: &Path) -> Box<dyn DocState>;

    /// How brushes work on the app's documents. `None`: they do not. The answer never changes.
    fn painter(&self) -> Option<&dyn Painter> {
        None
    }

    /// The valid values of the list named `source` for `doc`, the state of one of the app's documents,
    /// so a form offers a picker ([`ParamSpec::choices`](crate::ParamSpec::choices)). The app names its
    /// lists `<id>.<list>`. An empty list leaves a text field.
    fn choices(&self, _doc: &dyn DocState, _source: &str) -> Choices {
        Choices::default()
    }

    /// One engine per port the app uses. Called once, when the shell starts. If two apps name
    /// the same port, the shell keeps the first engine and both apps share it.
    fn engines(&mut self) -> Vec<Box<dyn PortEngine>> {
        vec![]
    }
}

/// An app's view of the command registry: its own command set and id prefix.
pub struct AppCommands<'r> {
    pub(crate) app: &'static str,
    pub(crate) set: CommandSet<'r, Context>,
}

impl AppCommands<'_> {
    /// Registers one command. One marked `needs_document` runs only on the app's own documents:
    /// on any other, menus and the palette grey it out and running it says which files it
    /// works on. Panics if the id is outside the app's prefix, if an edit is not
    /// marked `needs_document` (every edit acts on a document), or on a duplicate id or
    /// shortcut: all are bugs in the app's code, caught the first time the suite starts.
    pub fn register(
        &mut self,
        spec: CommandSpec,
        handler: impl Fn(&mut Context, &Args) -> Result<Effect<Context>, String> + Send + Sync + 'static,
    ) {
        self.register_when(spec, |_| Ok(()), handler);
    }

    /// As [`AppCommands::register`], for a command that can only run when `check` passes
    /// ([`CommandSet::register_when`]). Menus, the palette and buttons grey it out while the check
    /// fails.
    pub fn register_when(
        &mut self,
        spec: CommandSpec,
        check: impl Fn(&Context) -> Result<(), CommandError> + Send + Sync + 'static,
        handler: impl Fn(&mut Context, &Args) -> Result<Effect<Context>, String> + Send + Sync + 'static,
    ) {
        self.allowed(&spec);
        let (app, title, needs_document) = (self.app, spec.title, spec.needs_document);
        let owned = move |ctx: &Context| {
            if needs_document {
                ctx.owned_by(app, title)?;
            }
            check(ctx)
        };
        self.set.register_when(spec, owned, handler);
    }

    /// Registers the step that takes command `id` from set version `from` to the next one
    /// ([`CommandSet::upgrade`]). Panics if `id` is outside the app's prefix.
    pub fn upgrade(
        &mut self,
        from: u32,
        id: &'static str,
        step: impl Fn(Invocation) -> Result<Invocation, String> + Send + Sync + 'static,
    ) {
        self.own(id);
        self.set.upgrade(from, id, step);
    }

    /// Refuses files pinned below `version` ([`CommandSet::oldest`]). Dropping versions needs an
    /// ADR (ADR-007).
    pub fn oldest(&mut self, version: u32) {
        self.set.oldest(version);
    }

    fn own(&self, id: &str) {
        let ok = id.strip_prefix(self.app).and_then(|r| r.strip_prefix('.')).is_some_and(|verb| !verb.is_empty());
        assert!(ok, "app `{}` registered `{id}`: app commands must be `{}.<verb>`", self.app, self.app);
    }

    fn allowed(&self, spec: &CommandSpec) {
        self.own(spec.id);
        assert!(spec.kind != Kind::Edit || spec.needs_document, "`{}` is an edit but not marked needs_document", spec.id);
    }
}

/// The host half of one port: keeps an engine in step with the documents' desired state
/// (`design-engine-ports.md` 2.1, 2.2) and exports through it.
///
/// The engine runs on its own worker thread, never the caller's (ADR-012). After a command
/// changes the documents, the shell sends the engine a copy of them and calls [`sync`] there, so
/// undo, redo and recipes need no engine code of their own. Requests to one engine arrive one at
/// a time, in order; while one runs, later changes coalesce into one sync of the latest state.
///
/// [`sync`]: PortEngine::sync
pub trait PortEngine: Send {
    /// The port's name, as its descriptor gives it. The shell keys engines by it.
    fn port(&self) -> &'static str;

    /// Brings the engine to the documents' desired state: open new documents, apply changed
    /// state, close removed ones, and hand back pixels. May block: it runs on the engine's thread.
    fn sync(&mut self, docs: &mut EngineDocs) -> Result<(), String>;

    /// Writes document `doc` to `path`. The shell syncs first, to the documents as they were when
    /// the export ran. Returns the bytes written, or an error naming why this engine cannot
    /// export it.
    fn export(&mut self, doc: DocId, path: &Path) -> Result<u64, String>;

    /// What a saved document should hold so that this engine need not work it out again when the document
    /// is opened, such as painted tiles. It is a cache: the edits stay the truth, and a document without
    /// it opens too. The engine finds it again at [`EngineDoc::kept`], possibly in another build or on
    /// another device, so it has to say which edits it belongs to. Return what is there, for the last
    /// synced state; do not start the engine for it.
    fn keep(&mut self, _doc: DocId) -> Option<Kept> {
        None
    }

    /// The adapter and engine behind this port, with their versions, as the adapter's handshake
    /// gave them. Starts the engine if it is not running, since only a started one can say. Tide
    /// puts this in its cache keys (ADR-028): two engines whose output may differ must not
    /// report the same text. May block: it runs on the engine's thread.
    fn version(&mut self) -> Result<String, String> {
        self.health().version.ok_or_else(|| format!("the {} engine reports no version", self.port()))
    }

    /// Gets ready what the first document would otherwise wait for: starts the engine, compiles its
    /// shaders. The window asks for it once, after its first frame; nothing else does, so a run without a
    /// window pays only for what it uses. Leave it out for an engine that is ready at once. A failure is
    /// only logged, and the first request that needs the engine tries again. May block: it runs on the
    /// engine's thread, and requests made meanwhile wait.
    fn warm_up(&mut self) -> Result<(), String> {
        Ok(())
    }

    /// Whether the engine can run on more than one device, and so follows the device setting
    /// (ADR-049). The settings page says of the others that they ignore it.
    fn has_devices(&self) -> bool {
        false
    }

    /// The device setting, before the first request and again each time the user chooses. Keep it
    /// and apply it with the next request that needs the engine; do not start the engine for it. A
    /// device the engine cannot use is not an error: use the next best and say why in
    /// [`EngineHealth::device`], as `port_harness::device_client::DeviceClient::follow` does.
    fn set_device(&mut self, _choice: &DeviceChoice) {}

    /// What the engine can run on. Starts it if it is not running. May block: it runs on the
    /// engine's thread. Only asked if [`PortEngine::has_devices`].
    fn devices(&mut self) -> Result<Vec<Device>, String> {
        Ok(vec![])
    }

    /// The engine's condition now. The shell reads it after each request and shows it
    /// (`app.engine_status`, the status bar).
    fn health(&self) -> EngineHealth {
        EngineHealth { state: EngineState::Up, ..EngineHealth::default() }
    }
}

/// What an engine keeps in a saved document ([`PortEngine::keep`]): the parts of one file, in order.
/// Pixels can be shared here instead of copied.
#[derive(Clone, Default)]
pub struct Kept(pub Vec<Arc<[u8]>>);

/// Whether an engine can take work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EngineState {
    /// Not used yet: engines start on first use, or in [`PortEngine::warm_up`].
    #[default]
    NotStarted,
    Up,
    /// It stopped and did not come back by itself. Its next request starts it again.
    Down,
}

/// An engine's condition, as it last reported it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EngineHealth {
    pub state: EngineState,
    /// The adapter's process id, when it runs out of process.
    pub pid: Option<u32>,
    /// Restarts so far, over the whole session.
    pub restarts: u32,
    /// Why the engine last went down or could not start. Kept after it recovers.
    pub last_loss: Option<String>,
    /// What is running: adapter and engine, with versions.
    pub version: Option<String>,
    /// The device in use, for a running engine that has a choice.
    pub device: Option<DeviceStatus>,
}

/// An image file as the viewport shows it. Cheap to clone: pixels are shared.
#[derive(Clone)]
pub struct OpenedImage {
    pub pyramid: Arc<Pyramid>,
    /// What the user should know about how it is shown: a full sentence for the status line.
    pub notice: Option<String>,
}

impl From<Pyramid> for OpenedImage {
    fn from(pyramid: Pyramid) -> OpenedImage {
        OpenedImage { pyramid: pyramid.into(), notice: None }
    }
}

/// Opens image files for the shell: `file.open` uses it for files no app claims (ADR-009). The
/// image codec port's host side implements it (`abyss-hadal-port-image-host`); the core knows no
/// port.
pub trait ImageOpener: std::fmt::Debug + Send + Sync {
    /// The port behind it, for the engine status line.
    fn port(&self) -> &'static str;

    /// Extensions it opens, lowercase, without the dot.
    fn file_types(&self) -> &'static [&'static str];

    /// Decodes a file to viewport pixels. Runs on a load's own thread, so it may block.
    fn open(&self, path: &Path) -> Result<OpenedImage, String>;

    /// An open is running now. Must not block.
    fn busy(&self) -> bool;

    /// The engine's condition after its last open. Must not block.
    fn health(&self) -> EngineHealth;
}

/// Pixels an engine hands back for one document.
#[derive(Clone)]
pub(crate) struct NewPixels {
    pub(crate) doc: DocId,
    pub(crate) pyramid: Arc<Pyramid>,
    /// The image the document already shows, edited, rather than another one.
    pub(crate) edited: bool,
}

/// What an engine may do during [`PortEngine::sync`]: read a copy of the documents, give them
/// pixels, and refuse one it cannot open. Pixels and refusals reach the real documents when the
/// shell applies the finished request.
pub struct EngineDocs {
    pub(crate) docs: Vec<EngineDoc>,
    pub(crate) pixels: Vec<NewPixels>,
    pub(crate) thumbnails: Vec<(DocId, Thumbnails)>,
    pub(crate) refused: Vec<DocId>,
    pub(crate) refused_stroke: Option<u64>,
    pub(crate) notices: Vec<String>,
}

impl EngineDocs {
    pub fn iter(&self) -> std::slice::Iter<'_, EngineDoc> {
        self.docs.iter()
    }

    pub fn get(&self, id: DocId) -> Option<&EngineDoc> {
        self.docs.iter().find(|d| d.id == id)
    }

    /// Gives `id` a new image. The canvas uploads all of it.
    pub fn set_pixels(&mut self, id: DocId, pyramid: Pyramid) {
        self.pixels.retain(|p| p.doc != id);
        self.pixels.push(NewPixels { doc: id, pyramid: Arc::new(pyramid), edited: false });
    }

    /// Gives `id` an edit of the image it has: the canvas uploads only the changed tiles and
    /// keeps the rest (ADR-029). `pyramid` must descend from the one this engine last gave for
    /// `id`, through [`Pyramid::snapshot`] and writes (`replace_tiles`, `write_rgba8`): the
    /// writes record what changed.
    pub fn edit_pixels(&mut self, id: DocId, pyramid: Pyramid) {
        // Over an image from this same sync it is still a new image to the document.
        let edited = !self.pixels.iter().any(|p| p.doc == id && !p.edited);
        self.pixels.retain(|p| p.doc != id);
        self.pixels.push(NewPixels { doc: id, pyramid: Arc::new(pyramid), edited });
    }

    /// Gives `id` the small pictures of its layers and masks, for the Layers panel. They replace all it had,
    /// so pass the unchanged ones too: a clone is cheap. Without a call it keeps those it has.
    pub fn set_thumbnails(&mut self, id: DocId, thumbnails: Thumbnails) {
        self.thumbnails.retain(|(doc, _)| *doc != id);
        self.thumbnails.push((id, thumbnails));
    }

    /// Tells the user something about a document, for example that its colours could not be read: a full
    /// sentence for the status line. It shows if the sync succeeds.
    pub fn say(&mut self, notice: impl Into<String>) {
        self.notices.push(notice.into());
    }

    /// Gives up the [`LiveStroke`](crate::LiveStroke) `id`, which the engine will not paint, for example
    /// because it is too long. Return the reason as the sync's error. A stroke that was lost with the
    /// adapter is not refused: the next sync has it again.
    pub fn refuse_stroke(&mut self, id: u64) {
        self.refused_stroke = Some(id);
    }

    /// Closes a document the engine could not open, so it never shows as open.
    pub fn refuse(&mut self, id: DocId) {
        self.docs.retain(|d| d.id != id);
        self.pixels.retain(|p| p.doc != id);
        self.thumbnails.retain(|(doc, _)| *doc != id);
        self.refused.push(id);
    }
}

/// Checks an app id; the reason if it is unusable.
pub(crate) fn check_app_id(id: &str) -> Result<(), String> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') {
        return Err(format!("app id `{id}` must be lowercase ASCII letters, digits and `_`"));
    }
    if SHELL_GROUPS.contains(&id) || id == SHELL_DOCS || id == SHELL_SET {
        return Err(format!("app id `{id}` is reserved by the shell"));
    }
    Ok(())
}
