// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Hadal's end of a connection: a [`Link`] whose app is at the other end.
//!
//! One thread reads what the app says and copies pixels out of the shared memory at once, so that the app
//! can use it again. Another one writes, so that nobody here waits for an app that is slow to read, and the
//! two sides cannot block each other. What Hadal asks often (can this command run, what would a stroke paint
//! on, how is the engine) comes with each state and is answered from here.
//!
//! The app is another program: what it says is checked, and never a reason to panic.

use super::convert::{self, need};
use super::images::{self, Desk};
use super::messages::{self as m, Ask, Say};
use super::{VERSION, Version, receive, send, settle};
use crate::doc::{Choices, DocId, DocState, Outline, Revision, Thumbnail, Thumbnails};
use crate::engine::{EngineHealth, EngineState, Kept, NewPixels};
use crate::images::Images;
use crate::link::{DocAt, EngineRequest, HoldId, Link, Manifest, Synced};
use brush_model::Stroke;
use brush_model::commands::Target;
use command_registry::{Args, Invocation};
use gpu_canvas::{Pyramid, TILE, TILE_BYTES};
use port_harness::pool::{Access, HostPool, Lease, PoolSpec};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Two pictures of a 4K canvas. Memory that is never filled costs nothing.
const SLOTS: u32 = 300;

/// How long an app may take to answer what needs no engine and no file. It should be a few milliseconds.
const ANSWER_WITHIN: Duration = Duration::from_secs(5);

/// How often an app is asked whether it still works, while Hadal waits for one of its engines.
const PING_EVERY: Duration = Duration::from_secs(2);

/// How long an app may take to stop, with engines that finish an export.
const STOP_WITHIN: Duration = Duration::from_secs(30);

/// How Hadal connects to an app.
pub(crate) struct Settings {
    /// Hadal's own version, for the user.
    pub version: String,
    /// The shared memory, and as the app has to open it.
    pub pool: (HostPool, PoolSpec),
    pub answer_within: Duration,
    /// What the app has to say it is.
    pub manifest: Option<m::Manifest>,
    /// What reads and writes image files for it.
    pub images: Option<Arc<dyn Images>>,
}

/// New shared memory for one app.
pub(crate) fn pool() -> Result<HostPool, String> {
    HostPool::create("hadal", SLOTS + images::SLOTS, TILE_BYTES as u64).map_err(|e| e.to_string())
}

/// Hadal's end of a connection to an app that [`super::serve`]s. Waits for the app's hello and its manifest.
/// `version` is Hadal's own, for the user, and `images` reads and writes image files for the app.
///
/// An error says why the app cannot be used: it speaks another version, it is gone, or it breaks a rule for
/// apps.
pub fn connect(
    from: impl Read + Send + 'static,
    to: impl Write + Send + 'static,
    version: &str,
    images: Option<Arc<dyn Images>>,
) -> Result<Arc<dyn Link>, String> {
    let pool = pool()?;
    let spec = pool.spec();
    let settings = Settings { version: version.into(), pool: (pool, spec), answer_within: ANSWER_WITHIN, manifest: None, images };
    connect_as(from, to, settings).map(|remote| remote as Arc<dyn Link>).map_err(|e| e.why)
}

/// Why there is no connection to an app.
pub(crate) struct NoApp {
    pub why: String,
    /// The program is not the one that Hadal read the manifest of.
    pub changed: bool,
}

impl From<String> for NoApp {
    fn from(why: String) -> NoApp {
        NoApp { why, changed: false }
    }
}

/// As [`connect`]. It waits for as long as the app takes to say what it is.
pub(crate) fn connect_as(
    from: impl Read + Send + 'static,
    mut to: impl Write + Send + 'static,
    settings: Settings,
) -> Result<Arc<Remote>, NoApp> {
    let Settings { version, pool: (pool, spec), answer_within, manifest: expected, images } = settings;
    // A message is read in two parts.
    let mut from = std::io::BufReader::new(from);
    let broke = |e: std::io::Error| format!("the connection to the app broke: {e}");
    let mut next = || receive::<m::ToHadal>(&mut from).map_err(broke)?.ok_or("the app stopped before it was ready".to_string());
    let Some(Say::Hello(hello)) = next()?.say else {
        return Err("the app did not say which version of the app interface it speaks".to_string().into());
    };
    let its = Version { major: hello.major, minor: hello.minor };
    if let Err(why) = settle(VERSION, &format!("Hadal {version}"), its, &format!("{} {}", hello.app, hello.version)) {
        // It may not wait for the answer.
        let _ = send(&mut to, &m::ToApp { id: 0, ask: Some(Ask::Refused(m::Refused { why: why.clone() })) });
        return Err(NoApp { why, changed: true });
    }
    let free = (0..SLOTS).map(|_| fresh(&pool)).collect::<Result<_, _>>()?;
    let welcome = m::Welcome {
        major: VERSION.major,
        minor: VERSION.minor,
        version,
        pool: Some(m::Pool { name: spec.id, slot_bytes: spec.slot_bytes, slots: spec.slots }),
        free: Some(m::Slots { free }),
    };
    send(&mut to, &m::ToApp { id: 0, ask: Some(Ask::Welcome(welcome)) }).map_err(broke)?;
    let Some(Say::Manifest(manifest)) = next()?.say else {
        return Err(format!("{} did not say what it can do", hello.app).into());
    };
    if expected.is_some_and(|e| e != manifest) {
        let why = format!("{} was changed since Hadal started. Start Hadal again to use it", hello.app);
        return Err(NoApp { why, changed: true });
    }
    let manifest = convert::manifest(manifest)?;

    let (out, queue) = mpsc::channel::<m::ToApp>();
    let inner = Inner {
        out: Some(out),
        last: 0,
        waiting: BTreeMap::new(),
        docs: BTreeMap::new(),
        health: BTreeMap::new(),
        strokes: BTreeMap::new(),
        gone: None,
        hung: false,
    };
    let pool = Arc::new(pool);
    let desk = Arc::new(Desk::new(images, pool.clone()));
    let shared = Arc::new(Shared { name: hello.app, answer_within, desk, inner: Mutex::new(inner) });
    let thread = |what: &str| std::thread::Builder::new().name(format!("hadal-{what}-{}", manifest.id));
    let failed = |e| format!("cannot start a thread: {e}");
    // Ends when `out` is dropped, and closes the connection with it.
    let writer = shared.clone();
    let write = move || {
        for message in queue {
            if let Err(e) = send(&mut to, &message) {
                writer.over(&format!("nothing can be sent to it: {e}"));
                return;
            }
        }
    };
    thread("to").spawn(write).map_err(failed)?;
    let says = shared.clone();
    let to_app = Arc::new(move |ask| says.lock().ask(ask, None));
    let reader = Reader { shared: shared.clone(), pool, to_app, pictures: BTreeMap::new(), thumbnails: BTreeMap::new() };
    thread("from").spawn(move || reader.run(&mut from)).map_err(failed)?;
    Ok(Arc::new(Remote { manifest, shared }))
}

/// A slot for the app to fill.
fn fresh(pool: &HostPool) -> Result<m::Slot, String> {
    let lease = pool.alloc_write().map_err(|e| e.to_string())?;
    Ok(m::Slot { slot: lease.slot, generation: lease.generation })
}

struct Shared {
    /// The app's, for the user.
    name: String,
    answer_within: Duration,
    /// Its image files.
    desk: Arc<Desk>,
    inner: Mutex<Inner>,
}

struct Inner {
    /// To the writer. `None`: the app stopped.
    out: Option<Sender<m::ToApp>>,
    /// The last request's number.
    last: u64,
    waiting: BTreeMap<u64, Waiting>,
    docs: BTreeMap<DocId, Known>,
    health: BTreeMap<String, EngineHealth>,
    /// Why the app is gone. Not set if Hadal ended the connection.
    gone: Option<String>,
    /// It is gone because it took too long.
    hung: bool,
    /// By port: the stroke its engine was last told of, and how many of its points.
    strokes: BTreeMap<String, (u64, usize)>,
}

/// What an app said about a document's state.
struct Known {
    blocked: BTreeMap<String, String>,
    target: Result<Target, String>,
}

/// Who waits for an answer. Dropped without one, they hear that the app is gone.
enum Waiting {
    Answer(Sender<Result<Say, String>>),
    /// Two answers: the name, then whether the file is there.
    Create {
        name: Option<Sender<Result<Say, String>>>,
        done: Sender<Result<(), String>>,
    },
    Synced {
        port: String,
        docs: Vec<DocId>,
        reply: Sender<Synced>,
        so_far: SoFar,
    },
    Version(Sender<Result<String, String>>),
    Kept {
        reply: Sender<Option<Kept>>,
        parts: Vec<Arc<[u8]>>,
    },
    WarmedUp(Sender<()>),
}

/// The first parts of an answer to a sync.
#[derive(Default)]
struct SoFar {
    pictures: BTreeMap<DocId, Tiles>,
    thumbnails: BTreeMap<DocId, Thumbnails>,
    outlines: BTreeMap<DocId, Outline>,
    /// What was wrong with them.
    broken: Option<String>,
}

#[derive(Default)]
struct Tiles {
    width: u32,
    height: u32,
    edited: bool,
    whole: bool,
    /// By row and column.
    tiles: BTreeMap<(u32, u32), Arc<[u8]>>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The app is gone. Whoever waits for it hears that.
    fn over(&self, why: &str) {
        let mut inner = self.lock();
        // Without it, Hadal has ended the connection itself.
        if inner.out.take().is_some() {
            tracing::error!("{}: {why}", self.name);
            inner.gone = Some(why.into());
            for health in inner.health.values_mut() {
                health.state = EngineState::Down;
                health.pid = None;
                health.last_loss = Some(self.stopped());
            }
        }
        inner.waiting.clear();
        drop(inner);
        self.desk.close();
    }

    fn stopped(&self) -> String {
        format!("{} stopped working", self.name)
    }

    /// Asks and waits. An error is the app's, or says that it stopped.
    fn ask(&self, ask: Ask) -> Result<Say, String> {
        let (reply, answer) = mpsc::channel();
        self.lock().ask(ask, Some(Waiting::Answer(reply)));
        self.answer(&answer).unwrap_or_else(|| Err(self.stopped()))
    }

    /// The answer to a request that takes no time. `None`: the app is gone, or has stopped working and counts
    /// as gone from now on.
    fn answer<T>(&self, answer: &Receiver<T>) -> Option<T> {
        loop {
            match answer.recv_timeout(self.answer_within) {
                Ok(answer) => return Some(answer),
                Err(RecvTimeoutError::Disconnected) => return None,
                // It waits for Hadal, which has a limit of its own for that.
                Err(RecvTimeoutError::Timeout) if self.desk.owes() => {}
                Err(RecvTimeoutError::Timeout) => {
                    self.lock().hung = true;
                    self.over(&format!("it did not answer for {} s", self.answer_within.as_secs_f32()));
                    return None;
                }
            }
        }
    }

    /// The answer to a request that may take as long as it likes, provided that the app itself still answers.
    /// `None`: it does not, or it is gone, or the work died, or it is later than `until`.
    fn slow_answer<T>(&self, answer: &Receiver<T>, until: Option<Instant>) -> Option<T> {
        while until.is_none_or(|t| Instant::now() < t) {
            match answer.recv_timeout(PING_EVERY.min(self.answer_within)) {
                Ok(answer) => return Some(answer),
                Err(RecvTimeoutError::Disconnected) => return None,
                // Any answer will do. Without one the app is gone, and so is what is waited for.
                Err(RecvTimeoutError::Timeout) => drop(self.ask(Ask::Ping(m::Ping {}))),
            }
        }
        None
    }

    fn state(&self, ask: Ask) -> Result<DocState, String> {
        match self.ask(ask)? {
            Say::State(s) => Ok(convert::doc_state(s)),
            _ => Err(self.odd()),
        }
    }

    fn odd(&self) -> String {
        format!("{} gave an answer that does not fit", self.name)
    }
}

impl Inner {
    /// To an app that stopped, nothing is sent, and `waiting` is dropped.
    fn ask(&mut self, ask: Ask, waiting: Option<Waiting>) {
        let Some(out) = &self.out else { return };
        let id = if waiting.is_some() { self.last + 1 } else { 0 };
        if out.send(m::ToApp { id, ask: Some(ask) }).is_ok()
            && let Some(waiting) = waiting
        {
            self.last = id;
            self.waiting.insert(id, waiting);
        }
    }

    /// The documents for an engine. Of a stroke it was told of before, only what is new.
    fn docs(&mut self, port: &str, docs: Vec<DocAt>) -> Vec<m::DocAt> {
        let before = self.strokes.remove(port);
        let mut out = vec![];
        for d in docs {
            let stroke = d.stroke.map(|s| {
                let from = before.filter(|(id, _)| *id == s.id).map(|(_, n)| n);
                self.strokes.insert(port.into(), (s.id, s.points.len()));
                m::LiveStroke {
                    id: s.id,
                    target: Some(s.target.into()),
                    setup: from.is_none().then(|| (&*s.setup).into()),
                    from: from.unwrap_or(0) as u64,
                    points: convert::points(s.points.get(from.unwrap_or(0)..).unwrap_or_default()),
                }
            });
            out.push(m::DocAt {
                doc: d.id.0,
                revision: d.revision.0,
                source: convert::path(&d.source),
                name: d.name,
                kept: d.kept.as_deref().map(convert::path),
                stroke,
            });
        }
        out
    }
}

/// An app at the other end of a connection.
pub(crate) struct Remote {
    manifest: Manifest,
    shared: Arc<Shared>,
}

impl Remote {
    /// Why the app is gone, if it is.
    pub fn gone(&self) -> Option<String> {
        self.shared.lock().gone.clone()
    }

    /// Whether it is gone because it took too long.
    pub fn hung(&self) -> bool {
        self.shared.lock().hung
    }

    /// See [`Shared::slow_answer`].
    pub fn wait<T>(&self, answer: &Receiver<T>) -> Option<T> {
        self.shared.slow_answer(answer, None)
    }

    /// [`Link::check`], as the app last said it, also if it is gone.
    pub fn last_check(&self, doc: DocId, command: &str) -> Result<(), String> {
        let inner = self.shared.lock();
        inner.docs.get(&doc).and_then(|d| d.blocked.get(command)).map_or(Ok(()), |why| Err(why.clone()))
    }

    /// [`Link::target`], as the app last said it, also if it is gone.
    pub fn last_target(&self, doc: DocId) -> Result<Target, String> {
        self.shared.lock().docs.get(&doc).ok_or("the app does not have this document")?.target.clone()
    }
}

impl Link for Remote {
    fn manifest(&self) -> Manifest {
        self.manifest.clone()
    }

    fn upgrade(&self, from: u32, command: Invocation) -> Result<Invocation, String> {
        match self.shared.ask(Ask::Upgrade(m::Upgrade { from, run: Some(command.into()) }))? {
            Say::Upgraded(u) => convert::invocation(u.run),
            _ => Err(self.shared.odd()),
        }
    }

    fn open(&self, doc: DocId, source: &Path) -> Result<DocState, String> {
        self.shared.state(Ask::Open(m::Open { doc: doc.0, source: convert::path(source) }))
    }

    fn close(&self, doc: DocId) {
        let mut inner = self.shared.lock();
        inner.docs.remove(&doc);
        inner.ask(Ask::Close(m::Close { doc: doc.0 }), None);
    }

    fn check(&self, doc: DocId, command: &str) -> Result<(), String> {
        if self.shared.lock().out.is_none() {
            return Err(self.shared.stopped());
        }
        self.last_check(doc, command)
    }

    fn run(&self, doc: DocId, command: &str, args: &Args) -> Result<DocState, String> {
        let run = Some(Invocation { id: command.into(), args: args.clone().into_map() }.into());
        self.shared.state(Ask::Run(m::Run { doc: doc.0, run }))
    }

    fn create(&self, command: &str, args: &Args, to: PathBuf, done: Sender<Result<(), String>>) -> Result<String, String> {
        let (reply, answer) = mpsc::channel();
        let run = Some(Invocation { id: command.into(), args: args.clone().into_map() }.into());
        let ask = Ask::Create(m::Create { run, to: convert::path(&to) });
        self.shared.lock().ask(ask, Some(Waiting::Create { name: Some(reply), done }));
        match self.shared.answer(&answer).unwrap_or_else(|| Err(self.shared.stopped()))? {
            Say::Created(c) => Ok(c.name),
            _ => Err(self.shared.odd()),
        }
    }

    fn restore(&self, doc: DocId, to: Revision) -> Result<DocState, String> {
        self.shared.state(Ask::Restore(m::Restore { doc: doc.0, revision: to.0 }))
    }

    fn choices(&self, doc: DocId, source: &str) -> Choices {
        match self.shared.ask(Ask::ListChoices(m::ListChoices { doc: doc.0, source: source.into() })) {
            Ok(Say::Choices(c)) => c.into(),
            _ => Choices::default(),
        }
    }

    fn target(&self, doc: DocId) -> Result<Target, String> {
        if !self.manifest.paints {
            return Err("this app does not paint".into());
        }
        if self.shared.lock().out.is_none() {
            return Err(self.shared.stopped());
        }
        self.last_target(doc)
    }

    fn paint(&self, doc: DocId, target: Target, stroke: Stroke) -> Result<DocState, String> {
        let (setup, points) = (Some((&stroke.setup).into()), convert::points(&stroke.points));
        self.shared.state(Ask::Paint(m::Paint { doc: doc.0, target: Some(target.into()), setup, points }))
    }

    fn hold(&self, states: &[(DocId, Revision)]) -> HoldId {
        let states = states.iter().map(|(doc, r)| m::HeldState { doc: doc.0, revision: r.0 }).collect();
        match self.shared.ask(Ask::Hold(m::Hold { states })) {
            Ok(Say::Held(h)) => HoldId(h.hold),
            // An app never gives this number, and what needs the states fails by itself.
            _ => HoldId(0),
        }
    }

    fn release(&self, hold: HoldId) {
        self.shared.lock().ask(Ask::Release(m::Release { hold: hold.0 }), None);
    }

    fn engine(&self, port: &str, request: EngineRequest) {
        let mut inner = self.shared.lock();
        let ids = |docs: &[DocAt]| docs.iter().map(|d| d.id).collect();
        let port = port.to_string();
        let (ask, waiting) = match request {
            EngineRequest::Device(choice) => {
                (Ask::SetDevice(m::SetDevice { port, device: choice.id().into(), threads: choice.threads() }), None)
            }
            EngineRequest::Sync { docs, list, reply } => {
                let waiting = Waiting::Synced { port: port.clone(), docs: ids(&docs), reply, so_far: SoFar::default() };
                (Ask::Sync(m::Sync { docs: inner.docs(&port, docs), port, list_devices: list }), Some(waiting))
            }
            EngineRequest::Export { docs, doc, path, options, reply } => {
                let waiting = Waiting::Synced { port: port.clone(), docs: ids(&docs), reply, so_far: SoFar::default() };
                let background = options.background.map(|[r, g, b]| m::Rgba { r, g, b, a: 1.0 });
                let (docs, path, quality) = (inner.docs(&port, docs), convert::path(&path), options.quality.map(Into::into));
                (Ask::Export(m::Export { docs, port, doc: doc.0, path, quality, background }), Some(waiting))
            }
            EngineRequest::Version(reply) => (Ask::AskVersion(m::AskVersion { port }), Some(Waiting::Version(reply))),
            EngineRequest::Keep(doc, reply) => (Ask::Keep(m::Keep { port, doc: doc.0 }), Some(Waiting::Kept { reply, parts: vec![] })),
            EngineRequest::WarmUp(reply) => (Ask::WarmUp(m::WarmUp { port }), Some(Waiting::WarmedUp(reply))),
        };
        inner.ask(ask, waiting);
    }

    fn health(&self, port: &str) -> EngineHealth {
        self.shared.lock().health.get(port).cloned().unwrap_or_default()
    }

    fn stop(&self) {
        let (reply, answer) = mpsc::channel();
        self.shared.lock().ask(Ask::Stop(m::Stop {}), Some(Waiting::Answer(reply)));
        // Its engines finish what they were asked first.
        if self.shared.slow_answer(&answer, Some(Instant::now() + STOP_WITHIN)).is_none() {
            tracing::warn!("{} did not say that its engines have stopped", self.shared.name);
        }
        // Ends the writer, which closes the connection.
        self.shared.lock().out = None;
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.shared.lock().out = None;
    }
}

struct Reader {
    shared: Arc<Shared>,
    pool: Arc<HostPool>,
    to_app: Arc<dyn Fn(Ask) + Send + Sync>,
    /// What each engine last gave of each document. The app keeps the same, and sends only what differs.
    pictures: BTreeMap<(String, DocId), Arc<Pyramid>>,
    thumbnails: BTreeMap<(String, DocId), Thumbnails>,
}

impl Reader {
    fn run(mut self, from: &mut dyn Read) {
        loop {
            match receive::<m::ToHadal>(from) {
                Ok(Some(m::ToHadal { id, slots, say })) => {
                    if let Err(why) = self.hear(id, slots, say) {
                        return self.shared.over(&why);
                    }
                }
                Ok(None) => break,
                Err(e) => return self.shared.over(&format!("it cannot be read: {e}")),
            }
        }
        self.shared.over("it closed the connection");
    }

    /// An error means that the shared memory is no longer sure.
    fn hear(&mut self, id: u64, slots: Vec<m::Slot>, say: Option<Say>) -> Result<(), String> {
        if slots.is_empty() {
            let say = self.shared.desk.hear(&[], say, &self.to_app)?;
            self.act(id, &[], say);
            return Ok(());
        }
        let seal = |s: &m::Slot| self.pool.seal(Lease { slot: s.slot, generation: s.generation, access: Access::Write });
        let slots = slots.iter().map(seal).collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
        let say = self.shared.desk.hear(&slots, say, &self.to_app)?;
        self.act(id, &slots, say);
        let again = |s: Lease| self.pool.release(s).map_err(|e| e.to_string()).and_then(|()| fresh(&self.pool));
        let free = slots.into_iter().map(again).collect::<Result<_, _>>()?;
        self.shared.lock().ask(Ask::Slots(m::Slots { free }), None);
        Ok(())
    }

    fn act(&mut self, id: u64, slots: &[Lease], say: Option<Say>) {
        // Pixels are copied without the lock, which the window's thread needs.
        let say = match say {
            Some(Say::Pixels(p)) => return self.pixels(id, slots, p),
            Some(Say::Thumbnails(t)) => return self.thumbnails(id, slots, t),
            Some(Say::Outline(o)) => {
                let outline = convert::outline(&o);
                return self.gather(id, |so_far| {
                    so_far.outlines.insert(DocId(o.doc), outline);
                    Ok(())
                });
            }
            Some(Say::Part(p)) => return self.part(id, slots, p),
            other => other,
        };
        let shared = self.shared.clone();
        let mut inner = shared.lock();
        match &say {
            // What it said last can still come after it is over.
            Some(Say::Health(_)) if inner.out.is_none() => return,
            Some(Say::Health(h)) => {
                inner.health.insert(h.port.clone(), h.clone().into());
                return;
            }
            Some(Say::State(s)) => {
                let no_target = if s.no_target.is_empty() { "there is nothing to paint on" } else { &s.no_target };
                let target = s.target.map(Into::into).ok_or_else(|| no_target.to_string());
                let blocked = s.blocked.iter().map(|b| (b.command.clone(), b.why.clone())).collect();
                inner.docs.insert(DocId(s.doc), Known { blocked, target });
            }
            _ => {}
        }
        // An app that is newer may say more than this side knows: something new, or a new part of an answer.
        // What this side waits for still comes.
        let Some(say) = say else { return };
        let Some(waiting) = inner.waiting.remove(&id) else { return };
        let say = match say {
            Say::Failed(f) => Err(f.why),
            say => Ok(say),
        };
        // Nobody listening any more is fine: each `send` here may fail.
        match (waiting, say) {
            (Waiting::Answer(reply), say) => drop(reply.send(say)),
            (Waiting::Create { name: Some(reply), done }, say) => {
                if matches!(say, Ok(Say::Created(_))) {
                    inner.waiting.insert(id, Waiting::Create { name: None, done });
                }
                let _ = reply.send(say);
            }
            (Waiting::Create { name: None, done }, say) => drop(done.send(say.map(|_| ()))),
            (Waiting::Version(reply), Ok(Say::EngineVersion(v))) => drop(reply.send(Ok(v.version))),
            (Waiting::Version(reply), say) => drop(reply.send(Err(say.err().unwrap_or_else(|| shared.odd())))),
            (Waiting::Kept { reply, parts }, Ok(Say::Kept(k))) => drop(reply.send(k.any.then_some(Kept(parts)))),
            (Waiting::WarmedUp(reply), _) => drop(reply.send(())),
            (Waiting::Synced { port, docs, reply, so_far }, Ok(Say::Synced(s))) => {
                drop(inner);
                let _ = reply.send(self.synced(&port, &docs, so_far, s));
            }
            // Dropped: the work died.
            (Waiting::Kept { .. } | Waiting::Synced { .. }, say) => {
                tracing::warn!("{}: {}", shared.name, say.err().unwrap_or_else(|| shared.odd()));
            }
        }
    }

    /// The first `bytes` bytes of the slot in this place.
    fn read(&self, slots: &[Lease], at: u32, bytes: u64) -> Result<Arc<[u8]>, String> {
        let slot = slots.get(at as usize).ok_or("its shared memory is missing")?;
        if bytes > TILE_BYTES as u64 {
            return Err(format!("{bytes} bytes do not fit into a slot"));
        }
        let mut out: Arc<[u8]> = std::iter::repeat_n(0, bytes as usize).collect();
        self.pool.read_into(*slot, Arc::get_mut(&mut out).expect("not shared yet")).map_err(|e| e.to_string())?;
        Ok(out)
    }

    fn pixels(&self, id: u64, slots: &[Lease], p: m::Pixels) {
        let all: Vec<_> = p.tiles.iter().map(|t| self.read(slots, t.at, TILE_BYTES as u64).map(|px| ((t.y, t.x), px))).collect();
        self.gather(id, |so_far| {
            let new = Tiles { width: p.width, height: p.height, edited: p.edited, whole: p.whole, tiles: BTreeMap::new() };
            let picture = so_far.pictures.entry(DocId(p.doc)).or_insert(new);
            all.into_iter().try_for_each(|tile| tile.map(|(at, px)| drop(picture.tiles.insert(at, px))))
        });
    }

    fn thumbnails(&self, id: u64, slots: &[Lease], t: m::Thumbnails) {
        let doc = DocId(t.doc);
        let port = match self.shared.lock().waiting.get(&id) {
            Some(Waiting::Synced { port, .. }) => port.clone(),
            _ => String::new(),
        };
        let before = self.thumbnails.get(&(port, doc));
        let one = |t: &m::Thumbnail| {
            let of: Target = need(t.of, "a thumbnail's layer")?.into();
            let Some(at) = t.at else {
                let same = before.and_then(|b| b.get(&of)).cloned();
                return Ok((of, need(same, "the pixels of a thumbnail")?));
            };
            let bytes = u64::from(t.width).saturating_mul(u64::from(t.height)).saturating_mul(4);
            let rgba = self.read(slots, at, bytes)?;
            Ok((of, Thumbnail::new(t.width, t.height, rgba)))
        };
        let all: Vec<Result<_, String>> = t.list.iter().map(one).collect();
        self.gather(id, |so_far| {
            let have = so_far.thumbnails.entry(doc).or_default();
            all.into_iter().try_for_each(|t| t.map(|(of, t)| drop(have.insert(of, t))))
        });
    }

    fn gather(&self, id: u64, add: impl FnOnce(&mut SoFar) -> Result<(), String>) {
        if let Some(Waiting::Synced { so_far, .. }) = self.shared.lock().waiting.get_mut(&id)
            && let Err(why) = add(so_far)
        {
            so_far.broken = Some(why);
        }
    }

    fn part(&self, id: u64, slots: &[Lease], p: m::Part) {
        let part = self.read(slots, 0, p.bytes);
        let mut inner = self.shared.lock();
        match (inner.waiting.get_mut(&id), part) {
            (Some(Waiting::Kept { parts, .. }), Ok(part)) => parts.push(part),
            (Some(Waiting::Kept { .. }), Err(why)) => {
                tracing::warn!("what {} wants saved is left out: {why}", self.shared.name);
                inner.waiting.remove(&id);
            }
            _ => {}
        }
    }

    fn synced(&mut self, port: &str, docs: &[DocId], so_far: SoFar, s: m::Synced) -> Synced {
        let mut pixels = vec![];
        let mut broken = so_far.broken;
        for (doc, tiles) in so_far.pictures {
            let key = (port.to_string(), doc);
            let edited = tiles.edited;
            match picture(self.pictures.get(&key), tiles) {
                Ok(pyramid) => {
                    let pyramid = Arc::new(pyramid);
                    self.pictures.insert(key, pyramid.clone());
                    pixels.push(NewPixels { doc, pyramid, edited });
                }
                Err(why) => broken = Some(why),
            }
        }
        for (doc, all) in &so_far.thumbnails {
            self.thumbnails.insert((port.to_string(), *doc), all.clone());
        }
        self.pictures.retain(|(p, doc), _| p != port || docs.contains(doc));
        self.thumbnails.retain(|(p, doc), _| p != port || docs.contains(doc));
        let result = |failed: Option<String>| failed.map_or(Ok(()), Err);
        Synced {
            pixels,
            thumbnails: so_far.thumbnails.into_iter().collect(),
            outlines: so_far.outlines.into_iter().collect(),
            refused: s.refused.into_iter().map(DocId).collect(),
            refused_stroke: s.refused_stroke,
            notices: s.notices,
            synced: match broken {
                Some(why) => Err(format!("{} sent a broken picture: {why}", self.shared.name)),
                None => result(s.failed),
            },
            export: s.exported.map(|e| result(e.failed).map(|()| e.bytes)),
            devices: s.devices.map(|d| result(d.failed).map(|()| d.list.into_iter().map(Into::into).collect())),
        }
    }
}

/// `before` with these tiles in it, or a new picture.
fn picture(before: Option<&Arc<Pyramid>>, new: Tiles) -> Result<Pyramid, String> {
    let Tiles { width, height, edited, whole, tiles } = new;
    let (across, down) = (width.div_ceil(TILE), height.div_ceil(TILE));
    if tiles.keys().any(|(y, x)| *y >= down || *x >= across) {
        return Err(format!("a tile is outside of {width} x {height} pixels"));
    }
    if whole && (tiles.is_empty() || tiles.len() as u64 != u64::from(across) * u64::from(down)) {
        return Err(format!("{} tiles do not cover {width} x {height} pixels", tiles.len()));
    }
    match before.filter(|b| edited && (b.width, b.height) == (width, height)) {
        Some(b) => {
            let mut p = b.snapshot();
            p.replace_tiles(tiles.into_iter().map(|((y, x), px)| ((x, y), px)));
            Ok(p)
        }
        None if whole => Ok(Pyramid::from_shared_tiles(width, height, tiles.into_values())),
        None => Err("an edit of a picture that is not there".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_that_does_not_fit_is_refused() {
        let tiles = |width, height, whole: bool, at: &[(u32, u32)]| {
            let tiles = at.iter().map(|at| (*at, vec![at.0 as u8; TILE_BYTES].into())).collect();
            Tiles { width, height, edited: !whole, whole, tiles }
        };
        let first = Arc::new(picture(None, tiles(300, 10, true, &[(0, 0), (0, 1)])).unwrap());
        for bad in [
            tiles(300, 10, true, &[(0, 0)]),
            tiles(0, 0, true, &[]),
            tiles(u32::MAX, u32::MAX, true, &[(0, 0)]),
            tiles(300, 10, false, &[(1, 0)]),
            tiles(301, 10, false, &[(0, 0)]),
        ] {
            assert!(picture(Some(&first), bad).is_err());
        }
        assert!(picture(None, tiles(300, 10, false, &[(0, 0)])).is_err());
        assert_eq!(picture(Some(&first), tiles(300, 10, false, &[(0, 1)])).unwrap().generation, first.generation + 1);
    }
}
