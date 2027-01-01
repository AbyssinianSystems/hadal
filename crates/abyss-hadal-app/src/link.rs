// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The messages between Hadal and an app.

use crate::app::Selects;
use crate::doc::{Choices, DocId, DocState, LiveStroke, Outline, Revision, Thumbnails};
use crate::engine::{EngineHealth, Kept, NewPixels};
use crate::export::{ExportOptions, ExportType};
use brush_model::Stroke;
use brush_model::commands::Target;
use command_registry::{Args, CommandSpec, Invocation};
use port_harness::device::{Device, DeviceChoice};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

/// Everything Hadal asks of an app. Each method is one message and its answer, so what goes in and out is
/// data. None waits for an engine or a file: what takes long answers through a [`Sender`], and one that is
/// dropped without an answer means that the work died.
pub trait Link: Send + Sync {
    /// What the app is and has. It never changes.
    fn manifest(&self) -> Manifest;

    /// Takes a command from version `from` of the app's set to the next one ([`Manifest::upgrades`]).
    fn upgrade(&self, from: u32, command: Invocation) -> Result<Invocation, String>;

    /// Opens a document of the app from `source`. An error means that the app stopped working, and there is no
    /// document: whether the file is any good, its engine finds out later.
    fn open(&self, doc: DocId, source: &Path) -> Result<DocState, String>;

    /// Forgets a document and all its states.
    fn close(&self, doc: DocId);

    /// Whether `command` can run on the document now, or why not.
    fn check(&self, doc: DocId, command: &str) -> Result<(), String>;

    /// Runs a command on a document. An error leaves the document as it was. One that changed nothing
    /// answers with the same revision.
    fn run(&self, doc: DocId, command: &str, args: &Args) -> Result<DocState, String>;

    /// Runs a command that makes a new document ([`ManifestCommand::creates`]). The answer is the
    /// document's name, and `done` hears when the file it starts from is at `to`.
    fn create(&self, command: &str, args: &Args, to: PathBuf, done: Sender<Result<(), String>>) -> Result<String, String>;

    /// Goes back to an earlier state of a document: undo. The states after it are gone; redo runs the
    /// command again.
    fn restore(&self, doc: DocId, to: Revision) -> Result<DocState, String>;

    /// The valid values of the app's list called `source` ([`command_registry::ParamSpec::choices`]).
    fn choices(&self, doc: DocId, source: &str) -> Choices;

    /// What a stroke of the pointer paints on in the document, or why there is nothing.
    fn target(&self, doc: DocId) -> Result<Target, String>;

    /// Adds a finished stroke to the document. An error leaves the document as it was.
    fn paint(&self, doc: DocId, target: Target, stroke: Stroke) -> Result<DocState, String>;

    /// Keeps these states until [`Link::release`], whatever happens to their documents: an export that
    /// waits for its engine still gets the document as it was.
    fn hold(&self, states: &[(DocId, Revision)]) -> HoldId;

    fn release(&self, hold: HoldId);

    /// Passes a request on to the engine of one of the app's ports. An engine works through its requests
    /// in order.
    fn engine(&self, port: &str, request: EngineRequest);

    /// The engine's condition after its last request.
    fn health(&self, port: &str) -> EngineHealth;

    /// Ends the app: its engines finish what they were asked and stop. Returns when they have.
    fn stop(&self);
}

/// What an app is and has.
#[derive(Clone, Debug)]
pub struct Manifest {
    /// See [`crate::App::id`].
    pub id: &'static str,
    /// See [`crate::App::title`].
    pub title: Option<&'static str>,
    pub commands_version: u32,
    /// The oldest version of the command set that files may be pinned at.
    pub oldest: u32,
    pub commands: Vec<ManifestCommand>,
    /// The versions and commands that [`Link::upgrade`] has a step for.
    pub upgrades: Vec<(u32, &'static str)>,
    pub file_types: &'static [&'static str],
    pub document_type: Option<&'static str>,
    pub exports: &'static [ExportType],
    /// Brushes work on its documents.
    pub paints: bool,
    /// See [`crate::App::crop`].
    pub crop: Option<&'static str>,
    /// See [`crate::App::place`].
    pub place: Option<&'static str>,
    /// See [`crate::App::selects`].
    pub selects: Option<Selects>,
    pub engines: Vec<EngineInfo>,
}

#[derive(Clone, Debug)]
pub struct ManifestCommand {
    pub spec: CommandSpec,
    /// It makes a new document, which starts from a file with this extension.
    pub creates: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EngineInfo {
    pub port: &'static str,
    /// It follows the device setting ([`crate::PortEngine::has_devices`]).
    pub has_devices: bool,
}

/// States an app holds for Hadal ([`Link::hold`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HoldId(pub u64);

/// A document as an engine is to have it.
#[derive(Clone, Debug)]
pub struct DocAt {
    pub id: DocId,
    pub revision: Revision,
    pub source: PathBuf,
    pub name: String,
    /// The file with what this engine had the document keep, if there is one.
    pub kept: Option<PathBuf>,
    /// The stroke under the pointer, if it is on this document.
    pub stroke: Option<LiveStroke>,
}

/// What Hadal asks of an engine.
#[derive(Debug)]
pub enum EngineRequest {
    /// The device setting ([`crate::PortEngine::set_device`]).
    Device(DeviceChoice),
    /// Brings the engine to `docs`, which are all of the app's, and gets their pixels.
    Sync {
        docs: Vec<DocAt>,
        /// Also list the engine's devices.
        list: bool,
        reply: Sender<Synced>,
    },
    /// Brings the engine to `docs` and writes document `doc` to `path`. Their states are current or held.
    Export { docs: Vec<DocAt>, doc: DocId, path: PathBuf, options: ExportOptions, reply: Sender<Synced> },
    /// Asks what serves the port ([`crate::PortEngine::version`]).
    Version(Sender<Result<String, String>>),
    /// [`crate::PortEngine::keep`].
    Keep(DocId, Sender<Option<Kept>>),
    /// [`crate::PortEngine::warm_up`]. The answer comes when it is over, also if it failed.
    WarmUp(Sender<()>),
}

/// An engine's answer to a sync or an export.
#[derive(Clone)]
pub struct Synced {
    pub pixels: Vec<NewPixels>,
    pub thumbnails: Vec<(DocId, Thumbnails)>,
    pub outlines: Vec<(DocId, Outline)>,
    pub refused: Vec<DocId>,
    pub refused_stroke: Option<u64>,
    /// What to tell the user, also about an export.
    pub notices: Vec<String>,
    /// An export only runs if its sync succeeded.
    pub synced: Result<(), String>,
    /// The bytes an export wrote.
    pub export: Option<Result<u64, String>>,
    /// What the engine can run on, if Hadal asked.
    pub devices: Option<Result<Vec<Device>, String>>,
}

impl Synced {
    /// The answer of an engine that did nothing but fail.
    pub fn failed(why: String) -> Synced {
        Synced {
            pixels: vec![],
            thumbnails: vec![],
            outlines: vec![],
            refused: vec![],
            refused_stroke: None,
            notices: vec![],
            synced: Err(why),
            export: None,
            devices: None,
        }
    }
}
