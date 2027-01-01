// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The app's side of [`Link`]: keeps the states of its documents and passes messages to its handlers and
//! engines.

use crate::app::{App, Command, Commands, Handler, NewFile};
use crate::doc::{Choices, DocId, DocState, Revision};
use crate::engine::{EngineDoc, EngineHealth, Work, Worker};
use crate::export::ExportTo;
use crate::link::{DocAt, EngineInfo, EngineRequest, HoldId, Link, Manifest, ManifestCommand};
use brush_model::Stroke;
use brush_model::commands::Target;
use command_registry::{Args, Invocation, Kind, ParamKind};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Whether a command takes the rectangle of [`App::crop`].
pub(crate) fn can_crop(spec: &crate::CommandSpec) -> bool {
    ["x", "y", "width", "height"].iter().all(|n| spec.params.iter().any(|p| p.name == *n))
}

/// The first of an app's commands for selections that cannot do what [`App::selects`] says, if there is one.
pub(crate) fn cannot_select(s: &crate::Selects, spec: impl Fn(&str) -> Option<crate::CommandSpec>) -> Option<&'static str> {
    let fits = |id: &str, takes: &[&str]| {
        spec(id).is_some_and(|c| {
            let needed = |p: &crate::ParamSpec| p.default.is_some() || takes.contains(&p.name);
            c.kind == Kind::Edit && takes.iter().all(|n| c.params.iter().any(|p| p.name == *n)) && c.params.iter().all(needed)
        })
    };
    let (shape, lasso) = (["x", "y", "width", "height", "how"], ["points", "how"]);
    let all = [(s.rectangle, &shape[..]), (s.ellipse, &shape), (s.lasso, &lasso), (s.none, &[])];
    all.into_iter().find(|(id, takes)| !fits(id, takes)).map(|(id, _)| id)
}

/// Whether a command is an edit that needs nothing but the file of [`App::place`].
pub(crate) fn can_place(spec: &crate::CommandSpec) -> bool {
    let mut needed = spec.params.iter().filter(|p| p.default.is_none());
    spec.kind == Kind::Edit && needed.next().is_some_and(|p| p.name == "path" && p.kind == ParamKind::Path) && needed.next().is_none()
}

/// Whether what a command says about the files it has the document keep ([`crate::ParamSpec::kept`]) makes
/// sense: they are paths, and their names go in a text that can be left out.
pub(crate) fn can_keep(spec: &crate::CommandSpec) -> bool {
    let is_text = |name| spec.params.iter().any(|p| p.name == name && p.kind == ParamKind::Text && p.default.is_some());
    spec.params.iter().all(|p| p.kept.is_none_or(|name| spec.kind == Kind::Edit && p.kind == ParamKind::Path && is_text(name)))
}

/// Puts the messages around an app, in this process. Its engines start their threads now.
///
/// Panics on a bug in the app's code: a command outside its prefix, two engines for one port, or a command of
/// [`App::crop`], [`App::place`] or [`App::selects`] that it does not have.
pub fn link<A: App>(app: A) -> Arc<dyn Link> {
    start(app)
}

/// As [`link`], with a way to read the states, which Hadal does not have. For an app's own tests.
pub fn link_and_peek<A: App>(app: A) -> (Arc<dyn Link>, Peek<A::Doc>) {
    let runner = start(app);
    let peeked = runner.clone();
    (runner, Peek(Box::new(move |doc| peeked.lock().states.now(doc).ok().map(|(_, s)| s.clone()))))
}

type Read<D> = dyn Fn(DocId) -> Option<Arc<D>> + Send + Sync;

/// Reads the states of an app's documents ([`link_and_peek`]).
pub struct Peek<D>(Box<Read<D>>);

impl<D> Peek<D> {
    /// The state the document is in. `None` if the app does not have it.
    pub fn state(&self, doc: DocId) -> Option<Arc<D>> {
        (self.0)(doc)
    }
}

fn start<A: App>(mut app: A) -> Arc<Runner<A>> {
    let mut commands = Commands::new(app.id());
    app.commands(&mut commands);
    let mut engines = BTreeMap::new();
    let mut infos = vec![];
    for e in app.engines() {
        let info = EngineInfo { port: e.port(), has_devices: e.has_devices() };
        infos.push(info);
        assert!(engines.insert(info.port, Worker::start(e)).is_none(), "app `{}` has two engines for port `{}`", app.id(), info.port);
    }
    let creates = |c: &Command<A::Doc>| match c.handler {
        Handler::Create { ext, .. } => Some(ext),
        Handler::Change { .. } => None,
    };
    if let Some(id) = app.crop() {
        let fits = commands.list.iter().any(|c| c.spec.id == id && can_crop(&c.spec));
        assert!(fits, "app `{}` crops with `{id}`, which it has not registered with x, y, width and height", app.id());
    }
    if let Some(id) = app.place() {
        let fits = commands.list.iter().any(|c| c.spec.id == id && can_place(&c.spec));
        assert!(fits, "app `{}` places files with `{id}`, which it has not registered as an edit that needs only a path", app.id());
    }
    let spec = |id: &str| commands.list.iter().map(|c| &c.spec).find(|c| c.id == id).cloned();
    if let Some(id) = app.selects().and_then(|s| cannot_select(&s, spec)) {
        panic!("app `{}` selects with `{id}`, which it has not registered as an edit with the parameters of `Selects`", app.id());
    }
    if let Some(c) = commands.list.iter().find(|c| !can_keep(&c.spec)) {
        panic!("`{}` has the document keep a file: that is for a path of an edit, with an optional text for its name", c.spec.id);
    }
    let manifest = Manifest {
        id: app.id(),
        title: app.title(),
        commands_version: app.commands_version(),
        oldest: commands.oldest,
        commands: commands.list.iter().map(|c| ManifestCommand { spec: c.spec.clone(), creates: creates(c) }).collect(),
        upgrades: commands.steps.iter().map(|(from, id, _)| (*from, *id)).collect(),
        file_types: app.file_types(),
        document_type: app.document_type(),
        exports: app.exports(),
        paints: app.painter().is_some(),
        crop: app.crop(),
        place: app.place(),
        selects: app.selects(),
        engines: infos,
    };
    let states = States { docs: BTreeMap::new(), held: BTreeMap::new(), last: 0 };
    Arc::new(Runner { manifest, inner: Mutex::new(Inner { app, commands, states, engines }) })
}

struct Runner<A: App> {
    manifest: Manifest,
    /// Never locked while an engine works or a file is written.
    inner: Mutex<Inner<A>>,
}

struct Inner<A: App> {
    app: A,
    commands: Commands<A::Doc>,
    states: States<A::Doc>,
    engines: BTreeMap<&'static str, Worker<A::Doc>>,
}

/// The state a document is in after a change, or why it did not change.
type Changed<D> = Result<(Revision, Arc<D>), String>;

/// The states of the open documents.
struct States<D> {
    /// For each document the state it is in, last, and before it those that undo can go back to.
    docs: BTreeMap<DocId, Vec<(Revision, Arc<D>)>>,
    held: BTreeMap<HoldId, Vec<(Revision, Arc<D>)>>,
    /// The last number given to a revision or a hold.
    last: u64,
}

impl<D: Clone + PartialEq + Send + Sync + 'static> States<D> {
    fn number(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    fn now(&self, doc: DocId) -> Result<&(Revision, Arc<D>), String> {
        self.docs.get(&doc).and_then(|all| all.last()).ok_or_else(|| "the app does not have this document".into())
    }

    fn get(&self, doc: DocId, revision: Revision) -> Option<Arc<D>> {
        let mut all = self.docs.get(&doc).into_iter().chain(self.held.values()).flat_map(|s| s.iter().rev());
        all.find(|(r, _)| *r == revision).map(|(_, s)| s.clone())
    }

    /// Changes a document's state. An error leaves it alone. With `undoable` the state from before stays
    /// for [`States::restore`].
    fn change(&mut self, doc: DocId, undoable: bool, f: impl FnOnce(&mut D) -> Result<(), String>) -> Changed<D> {
        let (revision, before) = self.now(doc)?;
        let mut state = D::clone(before);
        f(&mut state)?;
        if state == **before {
            return Ok((*revision, before.clone()));
        }
        let (revision, state) = (Revision(self.number()), Arc::new(state));
        let all = self.docs.get_mut(&doc).expect("found above");
        if !undoable {
            all.pop();
        }
        all.push((revision, state.clone()));
        Ok((revision, state))
    }

    fn restore(&mut self, doc: DocId, to: Revision) -> Changed<D> {
        let all = self.docs.get_mut(&doc).ok_or("the app does not have this document")?;
        let at = all.iter().rposition(|(r, _)| *r == to).ok_or("the app no longer has this state")?;
        all.truncate(at + 1);
        Ok(all[at].clone())
    }
}

/// The answer to a change, for Hadal.
fn answer<A: App>(app: &A, changed: Changed<A::Doc>) -> Result<DocState, String> {
    changed.map(|(revision, state)| DocState { revision, shown: Arc::new(app.show(&state)) })
}

impl<A: App> Runner<A> {
    fn lock(&self) -> MutexGuard<'_, Inner<A>> {
        // A handler works on a copy, so one that panicked left the states whole.
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<A: App> Inner<A> {
    fn command(&self, id: &str) -> Result<&Command<A::Doc>, String> {
        find(&self.commands, id)
    }

    fn engine_docs(&self, docs: Vec<DocAt>) -> Vec<EngineDoc<A::Doc>> {
        let doc = |d: DocAt| {
            let state = self.states.get(d.id, d.revision);
            if state.is_none() {
                tracing::error!(doc = d.id.0, "bug: an engine was asked for a state the app no longer has");
            }
            Some(EngineDoc { id: d.id, source: d.source, name: d.name, state: state?, kept: d.kept, stroke: d.stroke })
        };
        docs.into_iter().filter_map(doc).collect()
    }
}

fn find<'c, D>(commands: &'c Commands<D>, id: &str) -> Result<&'c Command<D>, String> {
    commands.list.iter().find(|c| c.spec.id == id).ok_or_else(|| format!("app `{}` has no command `{id}`", commands.app))
}

impl<A: App> Link for Runner<A> {
    fn manifest(&self) -> Manifest {
        self.manifest.clone()
    }

    fn upgrade(&self, from: u32, command: Invocation) -> Result<Invocation, String> {
        let step = self.lock().commands.steps.iter().find(|(f, id, _)| *f == from && *id == command.id).map(|(.., step)| step.clone());
        step.map_or(Ok(command.clone()), |step| step(command))
    }

    fn open(&self, doc: DocId, source: &Path) -> Result<DocState, String> {
        let mut inner = self.lock();
        let state = Arc::new(inner.app.new_doc(source));
        let revision = Revision(inner.states.number());
        inner.states.docs.insert(doc, vec![(revision, state.clone())]);
        Ok(DocState { revision, shown: Arc::new(inner.app.show(&state)) })
    }

    fn close(&self, doc: DocId) {
        self.lock().states.docs.remove(&doc);
    }

    fn check(&self, doc: DocId, command: &str) -> Result<(), String> {
        let inner = self.lock();
        match &inner.command(command)?.handler {
            Handler::Change { check, .. } => check(&inner.states.now(doc)?.1),
            Handler::Create { .. } => Ok(()),
        }
    }

    fn run(&self, doc: DocId, command: &str, args: &Args) -> Result<DocState, String> {
        let Inner { app, commands, states, .. } = &mut *self.lock();
        let Command { spec, handler: Handler::Change { run, .. } } = find(commands, command)? else {
            return Err(format!("`{command}` works on no document"));
        };
        answer(app, states.change(doc, spec.kind == Kind::Edit, |state| run(state, args)))
    }

    fn create(&self, command: &str, args: &Args, to: PathBuf, done: Sender<Result<(), String>>) -> Result<String, String> {
        let inner = self.lock();
        let Handler::Create { run, .. } = &inner.command(command)?.handler else {
            return Err(format!("`{command}` makes no document"));
        };
        let NewFile { name, make } = run(args)?;
        let thread = std::thread::Builder::new().name("hadal-new-file".into());
        thread.spawn(move || drop(done.send(make(&to)))).map_err(|e| format!("cannot start a thread: {e}"))?;
        Ok(name)
    }

    fn restore(&self, doc: DocId, to: Revision) -> Result<DocState, String> {
        let Inner { app, states, .. } = &mut *self.lock();
        answer(app, states.restore(doc, to))
    }

    fn choices(&self, doc: DocId, source: &str) -> Choices {
        let inner = self.lock();
        inner.states.now(doc).map(|(_, state)| inner.app.choices(state, source)).unwrap_or_default()
    }

    fn target(&self, doc: DocId) -> Result<Target, String> {
        let inner = self.lock();
        inner.app.painter().ok_or("this app does not paint")?.target(&inner.states.now(doc)?.1)
    }

    fn paint(&self, doc: DocId, target: Target, stroke: Stroke) -> Result<DocState, String> {
        let Inner { app, states, .. } = &mut *self.lock();
        let painter = app.painter().ok_or("this app does not paint")?;
        answer(app, states.change(doc, true, |state| painter.paint(state, target, stroke)))
    }

    fn hold(&self, states: &[(DocId, Revision)]) -> HoldId {
        let all = &mut self.lock().states;
        let held = states.iter().filter_map(|(doc, r)| Some((*r, all.get(*doc, *r)?))).collect();
        let id = HoldId(all.number());
        all.held.insert(id, held);
        id
    }

    fn release(&self, hold: HoldId) {
        self.lock().states.held.remove(&hold);
    }

    fn engine(&self, port: &str, request: EngineRequest) {
        let inner = self.lock();
        let Some(engine) = inner.engines.get(port) else { return };
        engine.send(match request {
            EngineRequest::Device(choice) => Work::Device(choice),
            EngineRequest::Sync { docs, list, reply } => Work::Sync { docs: inner.engine_docs(docs), list, reply },
            EngineRequest::Export { docs, doc, path, options, reply } => {
                Work::Export { docs: inner.engine_docs(docs), doc, to: ExportTo::new(path, options), reply }
            }
            EngineRequest::Version(reply) => Work::Version(reply),
            EngineRequest::Keep(doc, reply) => Work::Keep(doc, reply),
            EngineRequest::WarmUp(reply) => Work::WarmUp(reply),
        });
    }

    fn health(&self, port: &str) -> EngineHealth {
        self.lock().engines.get(port).map(Worker::health).unwrap_or_default()
    }

    fn stop(&self) {
        // Not under the lock: each waits for its thread.
        let engines = std::mem::take(&mut self.lock().engines);
        drop(engines);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: DocId = DocId(1);

    fn states() -> States<u32> {
        let mut s = States { docs: BTreeMap::new(), held: BTreeMap::new(), last: 0 };
        let first = (Revision(s.number()), Arc::new(0));
        s.docs.insert(DOC, vec![first]);
        s
    }

    fn set(s: &mut States<u32>, undoable: bool, to: u32) -> Revision {
        let state = s.change(DOC, undoable, |n| {
            *n = to;
            Ok(())
        });
        state.unwrap().0
    }

    fn now(s: &States<u32>) -> (Revision, u32) {
        let (r, n) = s.now(DOC).unwrap();
        (*r, **n)
    }

    #[test]
    fn a_state_from_before_an_edit_comes_back_and_later_ones_go() {
        let mut s = states();
        let first = now(&s).0;
        let one = set(&mut s, true, 1);
        let two = set(&mut s, true, 2);
        assert_eq!(s.restore(DOC, first).unwrap().0, first);
        assert_eq!(now(&s), (first, 0));
        assert!(s.restore(DOC, one).is_err() && s.get(DOC, two).is_none());
        assert!(![first, one, two].contains(&set(&mut s, true, 1)), "a revision is never given twice");
    }

    #[test]
    fn a_change_that_does_nothing_or_fails_keeps_the_revision() {
        let mut s = states();
        let before = now(&s);
        assert_eq!(set(&mut s, true, 0), before.0);
        let failed = s.change(DOC, true, |n| {
            *n = 9;
            Err("no".into())
        });
        assert_eq!((failed.unwrap_err().as_str(), now(&s), s.docs[&DOC].len()), ("no", before, 1));
    }

    #[test]
    fn a_change_outside_the_history_leaves_no_state_behind() {
        let mut s = states();
        let first = now(&s).0;
        let view = set(&mut s, false, 5);
        assert!(s.get(DOC, first).is_none());
        set(&mut s, true, 6);
        s.restore(DOC, view).unwrap();
        assert_eq!(now(&s), (view, 5));
    }

    #[test]
    fn a_held_state_outlives_its_document() {
        let mut s = states();
        let r = set(&mut s, true, 3);
        let kept = vec![(r, s.get(DOC, r).unwrap())];
        s.held.insert(HoldId(9), kept);
        s.docs.remove(&DOC);
        assert_eq!(s.get(DOC, r).as_deref(), Some(&3));
        s.held.remove(&HoldId(9));
        assert!(s.get(DOC, r).is_none());
    }
}
