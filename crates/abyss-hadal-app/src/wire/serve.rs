// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The app's end of a connection.
//!
//! One thread reads what Hadal says. The caller's thread answers what needs no engine, so an app that panics there
//! ends. Each engine has a thread that passes its answers on, in order, and waits for shared memory if there is
//! none left. Nothing holds up the reading: new shared memory arrives that way, and so do the image files that
//! an engine or a command waits for.

use super::convert::{self, need};
use super::images::FarImages;
use super::messages::{self as m, Ask, Say};
use super::{VERSION, receive, send};
use crate::doc::{DocId, DocState, LiveStroke, Outline, Revision, Thumbnails};
use crate::engine::{EngineHealth, Kept};
use crate::images::Images;
use crate::link::{DocAt, EngineRequest, HoldId, Link, Synced};
use command_registry::CommandSpec;
use gpu_canvas::{Pyramid, TileKey};
use port_harness::device::DeviceChoice;
use port_harness::pool::{Access, AdapterPool, Lease, PoolSpec};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

/// Serves an app to the Hadal at the other end, until Hadal stops it or goes away. The app's engines have
/// stopped when this returns. `app` makes the app, with the image files that Hadal reads and writes for it as soon
/// as it is connected. `name` and `version` are the app's own, for the user.
///
/// An error says why the connection did not come about, for example that the versions do not fit, or broke.
pub fn serve(
    from: impl Read + Send + 'static,
    to: impl Write + Send + 'static,
    app: impl FnOnce(Arc<dyn Images>) -> Arc<dyn Link>,
    name: &str,
    version: &str,
) -> Result<(), String> {
    let images = Arc::new(FarImages::default());
    let link = app(images.clone());
    let end = run(Box::new(from), Box::new(to), &link, &images, name, version);
    images.close();
    link.stop();
    end
}

fn run(
    mut from: Box<dyn Read + Send>,
    mut to: Box<dyn Write + Send>,
    link: &Arc<dyn Link>,
    images: &Arc<FarImages>,
    name: &str,
    version: &str,
) -> Result<(), String> {
    let lost = |e: std::io::Error| format!("the connection to Hadal broke: {e}");
    let hello = m::Hello { major: VERSION.major, minor: VERSION.minor, app: name.into(), version: version.into() };
    send(&mut *to, &m::ToHadal { id: 0, slots: vec![], say: Some(Say::Hello(hello)) }).map_err(lost)?;
    let welcome = receive::<m::ToApp>(&mut *from).map_err(lost)?.ok_or("Hadal went away before it answered")?;
    let (pool, minor, hadal) = match welcome.ask {
        Some(Ask::Welcome(w)) => {
            let p = need(w.pool, "shared memory")?;
            let pool = AdapterPool::open(&PoolSpec { id: p.name, slot_bytes: p.slot_bytes, slots: p.slots }).map_err(|e| e.to_string())?;
            let free = w.free.unwrap_or_default().free;
            let pool = Pool { pool, slot_bytes: p.slot_bytes as usize, free: Mutex::new(Some(free)), more: Condvar::new() };
            (pool, w.minor, w.version)
        }
        Some(Ask::Refused(r)) => return Err(r.why),
        _ => return Err("Hadal answered the hello with something this app does not know".into()),
    };
    let manifest = link.manifest();
    let commands = manifest.commands.iter().map(|c| (c.spec.id, (c.spec.clone(), c.creates.is_some()))).collect();
    let line = Arc::new(Line { to: Mutex::new(to), pool });
    let app = Arc::new(App {
        link: link.clone(),
        name: name.into(),
        paints: manifest.paints,
        commands,
        line: line.clone(),
        stopping: Mutex::default(),
    });
    app.say(0, Say::Manifest(manifest.clone().into()));
    images.connect(&line, minor, &hadal);
    let mut engines = BTreeMap::new();
    for e in &manifest.engines {
        engines.insert(e.port, Engine::start(app.clone(), e.port));
    }
    let (asks, asked) = mpsc::channel();
    let images = images.clone();
    let read = move || {
        let end = loop {
            match receive::<m::ToApp>(&mut *from) {
                Ok(Some(m::ToApp { ask: Some(Ask::Slots(s)), .. })) => line.pool.add(s.free),
                Ok(Some(m::ToApp { id, ask })) => {
                    // What is about image files is not for the thread that may wait for them.
                    let was_known = ask.is_some();
                    let ask = ask.and_then(|a| images.hear(a));
                    if !was_known || ask.is_some() {
                        let _ = asks.send((id, ask));
                    }
                }
                Ok(None) => break Ok(()),
                Err(e) => break Err(lost(e)),
            }
        };
        // Whoever waits for Hadal waits no longer.
        line.pool.close();
        images.close();
        end
    };
    let reader = std::thread::Builder::new().name("hadal-reads".into()).spawn(read).map_err(|e| format!("cannot start a thread: {e}"))?;
    for (id, ask) in asked {
        app.answer(id, ask, &mut engines);
    }
    let end = reader.join().unwrap_or_else(|_| Err("bug: the app stopped reading what Hadal says".into()));
    link.stop();
    engines.into_values().for_each(Engine::finish);
    let stopping = std::mem::take(&mut *lock(&app.stopping));
    stopping.into_iter().for_each(|t| drop(t.join()));
    end
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The shared memory, and the slots that may be filled now.
pub(super) struct Pool {
    pub pool: AdapterPool,
    slot_bytes: usize,
    /// `None`: Hadal is gone.
    free: Mutex<Option<Vec<m::Slot>>>,
    more: Condvar,
}

impl Pool {
    fn add(&self, slots: Vec<m::Slot>) {
        if let Some(free) = &mut *lock(&self.free) {
            free.extend(slots);
        }
        self.more.notify_all();
    }

    fn close(&self) {
        *lock(&self.free) = None;
        self.more.notify_all();
    }

    fn take_now(&self) -> Option<m::Slot> {
        lock(&self.free).as_mut()?.pop()
    }

    fn take(&self) -> Result<m::Slot, String> {
        let mut free = lock(&self.free);
        loop {
            match free.as_mut() {
                None => return Err("Hadal is gone".into()),
                Some(slots) => {
                    if let Some(slot) = slots.pop() {
                        return Ok(slot);
                    }
                }
            }
            free = self.more.wait(free).unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn fill(&self, slot: m::Slot, bytes: &[u8]) -> Result<(), String> {
        let lease = Lease { slot: slot.slot, generation: slot.generation, access: Access::Write };
        let to = self.pool.write(lease).map_err(|e| e.to_string())?;
        to.get_mut(..bytes.len()).ok_or("a slot is too small")?.copy_from_slice(bytes);
        Ok(())
    }

    /// Puts the bytes of each item into a slot, and passes the items on, some at a time, each with the place of
    /// its slot in the list after them. The last time there can be none. Nothing may be larger than a slot.
    pub fn share<'a, T>(
        &self,
        items: impl IntoIterator<Item = (T, Option<&'a [u8]>)>,
        mut pass: impl FnMut(Vec<(T, Option<u32>)>, Vec<m::Slot>),
    ) -> Result<(), String> {
        /// Enough that Hadal can copy them out while the next are filled.
        const AT_ONCE: usize = 32;
        let (mut ready, mut slots) = (vec![], vec![]);
        for (item, bytes) in items {
            let at = match bytes {
                None => None,
                Some(bytes) => {
                    let slot = match self.take_now() {
                        Some(slot) => slot,
                        None => {
                            // Hadal can only give back what it was passed.
                            if !ready.is_empty() {
                                pass(std::mem::take(&mut ready), std::mem::take(&mut slots));
                            }
                            self.take()?
                        }
                    };
                    let filled = self.fill(slot, bytes);
                    slots.push(slot);
                    if let Err(why) = filled {
                        // Hadal never hears of these.
                        self.add(slots);
                        return Err(why);
                    }
                    Some(slots.len() as u32 - 1)
                }
            };
            ready.push((item, at));
            if ready.len() == AT_ONCE {
                pass(std::mem::take(&mut ready), std::mem::take(&mut slots));
            }
        }
        pass(ready, slots);
        Ok(())
    }
}

/// What the app says to Hadal, and the memory they share.
pub(super) struct Line {
    to: Mutex<Box<dyn Write + Send>>,
    pub pool: Pool,
}

impl Line {
    pub fn say(&self, id: u64, say: Say) {
        self.fill(id, vec![], say);
    }

    /// Says what is in these slots.
    pub fn fill(&self, id: u64, slots: Vec<m::Slot>, say: Say) {
        let mut to = lock(&self.to);
        if let Err(e) = send(&mut **to, &m::ToHadal { id, slots, say: Some(say) }) {
            tracing::warn!("an answer to Hadal is lost: {e}");
            // If only this one was too long. If Hadal is gone, the reading ends too.
            let _ = send(&mut **to, &m::ToHadal { id, slots: vec![], say: Some(Say::Failed(m::Failed { why: e.to_string() })) });
        }
    }
}

struct App {
    link: Arc<dyn Link>,
    name: String,
    paints: bool,
    /// By id: its spec, and whether it makes a new document.
    commands: BTreeMap<&'static str, (CommandSpec, bool)>,
    line: Arc<Line>,
    /// Waits for the engines after Hadal said stop.
    stopping: Mutex<Vec<JoinHandle<()>>>,
}

impl App {
    fn say(&self, id: u64, say: Say) {
        self.line.say(id, say);
    }

    fn reply(&self, id: u64, answer: Result<Say, String>) {
        self.say(id, answer.unwrap_or_else(|why| Say::Failed(m::Failed { why })));
    }

    fn answer(self: &Arc<App>, id: u64, ask: Option<Ask>, engines: &mut BTreeMap<&'static str, Engine>) {
        let Some(ask) = ask else {
            if id != 0 {
                self.reply(id, Err(format!("this version of {} cannot do what Hadal asked", self.name)));
            }
            return;
        };
        match ask {
            // Only said once, before.
            Ask::Welcome(_) | Ask::Refused(_) => {}
            // For the thread that reads.
            Ask::Slots(_) | Ask::Image(_) | Ask::ImagePart(_) | Ask::MoreTiles(_) | Ask::ImageDone(_) => {}
            Ask::Ping(_) => self.say(id, Say::Done(m::Done {})),
            Ask::Stop(_) => {
                let (app, engines) = (self.clone(), std::mem::take(engines));
                // Not here: what an engine still has to say may wait for shared memory.
                let stopping = std::thread::spawn(move || {
                    app.link.stop();
                    engines.into_values().for_each(Engine::finish);
                    app.say(id, Say::Done(m::Done {}));
                });
                lock(&self.stopping).push(stopping);
            }
            Ask::Close(c) => self.link.close(DocId(c.doc)),
            Ask::Release(r) => self.link.release(HoldId(r.hold)),
            // No app works ahead yet, so there is nothing to pause.
            Ask::Pause(_) => {}
            Ask::Create(c) => self.create(id, c),
            Ask::Open(_) | Ask::Run(_) | Ask::Restore(_) | Ask::Paint(_) => {
                let state = self.change(ask);
                self.reply(id, state);
            }
            Ask::ListChoices(c) => self.say(id, Say::Choices(self.link.choices(DocId(c.doc), &c.source).into())),
            Ask::Hold(h) => {
                let states: Vec<_> = h.states.iter().map(|s| (DocId(s.doc), Revision(s.revision))).collect();
                self.say(id, Say::Held(m::Held { hold: self.link.hold(&states).0 }));
            }
            Ask::Upgrade(u) => {
                let done = convert::invocation(u.run).and_then(|run| self.link.upgrade(u.from, run));
                self.reply(id, done.map(|run| Say::Upgraded(m::Upgraded { run: Some(run.into()) })));
            }
            Ask::SetDevice(d) => match DeviceChoice::parse(&d.device, d.threads) {
                Ok(choice) => self.link.engine(&d.port, EngineRequest::Device(choice)),
                Err(why) => tracing::warn!("the device setting is ignored: {why}"),
            },
            Ask::Sync(m::Sync { ref port, .. })
            | Ask::Export(m::Export { ref port, .. })
            | Ask::AskVersion(m::AskVersion { ref port })
            | Ask::Keep(m::Keep { ref port, .. })
            | Ask::WarmUp(m::WarmUp { ref port }) => match engines.get_mut(port.as_str()) {
                Some(engine) => engine.ask(self, id, ask),
                None => self.reply(id, Err(format!("{} has no engine for port `{port}`", self.name))),
            },
        }
    }

    fn spec(&self, id: &str) -> Result<&CommandSpec, String> {
        self.commands.get(id).map(|(spec, _)| spec).ok_or_else(|| format!("{} has no command `{id}`", self.name))
    }

    /// What changes a document's state.
    fn change(&self, ask: Ask) -> Result<Say, String> {
        let (doc, state) = match ask {
            Ask::Open(o) => (o.doc, self.link.open(DocId(o.doc), Path::new(&o.source))?),
            Ask::Run(r) => {
                let run = convert::invocation(r.run)?;
                // Hadal checked them too, but it may know the command from another version of the app.
                let args = self.spec(&run.id)?.validate(&run.args).map_err(|e| e.to_string())?;
                (r.doc, self.link.run(DocId(r.doc), &run.id, &args)?)
            }
            Ask::Restore(r) => (r.doc, self.link.restore(DocId(r.doc), Revision(r.revision))?),
            Ask::Paint(p) => {
                let setup = convert::setup(need(p.setup, "a stroke's brush")?)?;
                let stroke = brush_model::Stroke { setup, points: p.points.into_iter().map(Into::into).collect() };
                (p.doc, self.link.paint(DocId(p.doc), need(p.target, "a stroke's target")?.into(), stroke)?)
            }
            _ => return Err("bug: this changes no document".into()),
        };
        Ok(Say::State(self.state(DocId(doc), &state)))
    }

    fn state(&self, doc: DocId, state: &DocState) -> m::State {
        let on_documents = self.commands.iter().filter(|(_, (_, creates))| !creates);
        let blocked = on_documents.filter_map(|(id, _)| {
            let why = self.link.check(doc, id).err()?;
            Some(m::Blocked { command: id.to_string(), why })
        });
        let (target, no_target) = match self.paints.then(|| self.link.target(doc)) {
            Some(Ok(target)) => (Some(target.into()), String::new()),
            Some(Err(why)) => (None, why),
            None => (None, String::new()),
        };
        m::State {
            doc: doc.0,
            revision: state.revision.0,
            summary: state.shown.summary.clone(),
            panels: state.shown.panels.iter().map(Into::into).collect(),
            blocked: blocked.collect(),
            target,
            no_target,
        }
    }

    fn create(self: &Arc<App>, id: u64, c: m::Create) {
        let (done, made) = mpsc::channel();
        let started = convert::invocation(c.run).and_then(|run| {
            let args = self.spec(&run.id)?.validate(&run.args).map_err(|e| e.to_string())?;
            self.link.create(&run.id, &args, PathBuf::from(c.to), done)
        });
        let ok = started.is_ok();
        self.reply(id, started.map(|name| Say::Created(m::Created { name })));
        if ok {
            let app = self.clone();
            std::thread::spawn(move || {
                let made = made.recv().unwrap_or_else(|_| Err("the file was not written".into()));
                app.reply(id, made.map(|()| Say::Done(m::Done {})));
            });
        }
    }
}

/// What an engine was asked, on its way back.
enum Waiting {
    Synced { docs: Vec<DocId>, answer: Receiver<Synced> },
    Version(Receiver<Result<String, String>>),
    Kept(Receiver<Option<Kept>>),
    WarmedUp(Receiver<()>),
}

struct Engine {
    port: &'static str,
    /// The stroke this engine was last told of.
    stroke: Option<LiveStroke>,
    waiting: Sender<(u64, Waiting)>,
    thread: JoinHandle<()>,
}

impl Engine {
    fn start(app: Arc<App>, port: &'static str) -> Engine {
        let (waiting, asked) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name(format!("hadal-answers-{port}"))
            .spawn(move || {
                let answers =
                    Answers { app, port, health: None, pictures: BTreeMap::new(), thumbnails: BTreeMap::new(), outlines: BTreeMap::new() };
                answers.run(asked);
            })
            .expect("cannot start a thread");
        Engine { port, stroke: None, waiting, thread }
    }

    /// Waits until all answers are passed on.
    fn finish(self) {
        drop(self.waiting);
        let _ = self.thread.join();
    }

    fn ask(&mut self, app: &App, id: u64, ask: Ask) {
        let (request, waiting) = match ask {
            Ask::Sync(s) => match self.docs(s.docs) {
                Ok(docs) => {
                    let (reply, answer) = mpsc::channel();
                    let ids = docs.iter().map(|d| d.id).collect();
                    (EngineRequest::Sync { docs, list: s.list_devices, reply }, Waiting::Synced { docs: ids, answer })
                }
                Err((why, refused_stroke)) => {
                    return app.say(id, Say::Synced(m::Synced { failed: Some(why), refused_stroke, ..Default::default() }));
                }
            },
            Ask::Export(e) => match self.docs(e.docs) {
                Ok(docs) => {
                    let (reply, answer) = mpsc::channel();
                    let ids = docs.iter().map(|d| d.id).collect();
                    let options = convert::export_options(e.quality, e.background);
                    let request = EngineRequest::Export { docs, doc: DocId(e.doc), path: e.path.into(), options, reply };
                    (request, Waiting::Synced { docs: ids, answer })
                }
                Err((why, refused_stroke)) => {
                    let exported = Some(m::Exported { failed: Some(why.clone()), bytes: 0 });
                    return app.say(id, Say::Synced(m::Synced { failed: Some(why), refused_stroke, exported, ..Default::default() }));
                }
            },
            Ask::AskVersion(_) => {
                let (reply, answer) = mpsc::channel();
                (EngineRequest::Version(reply), Waiting::Version(answer))
            }
            Ask::Keep(k) => {
                let (reply, answer) = mpsc::channel();
                (EngineRequest::Keep(DocId(k.doc), reply), Waiting::Kept(answer))
            }
            Ask::WarmUp(_) => {
                let (reply, answer) = mpsc::channel();
                (EngineRequest::WarmUp(reply), Waiting::WarmedUp(answer))
            }
            _ => return app.reply(id, Err("bug: this is not for an engine".into())),
        };
        app.link.engine(self.port, request);
        let _ = self.waiting.send((id, waiting));
    }

    /// The error comes with the stroke it is about.
    fn docs(&mut self, docs: Vec<m::DocAt>) -> Result<Vec<DocAt>, (String, Option<u64>)> {
        let before = self.stroke.take();
        let mut out = vec![];
        for d in docs {
            let stroke = match d.stroke {
                None => None,
                Some(s) => {
                    let id = s.id;
                    let stroke = stroke(s, before.as_ref()).map_err(|why| (why, Some(id)))?;
                    self.stroke = Some(stroke.clone());
                    Some(stroke)
                }
            };
            out.push(DocAt {
                id: DocId(d.doc),
                revision: Revision(d.revision),
                source: d.source.into(),
                name: d.name,
                kept: d.kept.map(Into::into),
                stroke,
            });
        }
        Ok(out)
    }
}

/// `before` with what came since, or a new one.
fn stroke(s: m::LiveStroke, before: Option<&LiveStroke>) -> Result<LiveStroke, String> {
    let target = need(s.target, "a stroke's target")?.into();
    let (setup, mut points) = match (s.setup, before) {
        (Some(setup), _) => (Arc::new(convert::setup(setup)?), Arc::default()),
        (None, Some(b)) if b.id == s.id => (b.setup.clone(), b.points.clone()),
        _ => return Err("a stroke's brush is missing".into()),
    };
    if points.len() as u64 != s.from {
        return Err("a part of a stroke is missing".into());
    }
    Arc::make_mut(&mut points).extend(s.points.into_iter().map(brush_model::Point::from));
    Ok(LiveStroke { id: s.id, target, setup, points })
}

/// Passes an engine's answers on.
struct Answers {
    app: Arc<App>,
    port: &'static str,
    /// As Hadal knows it.
    health: Option<EngineHealth>,
    /// What Hadal has of each document from this engine. The other end keeps the same.
    pictures: BTreeMap<DocId, Arc<Pyramid>>,
    thumbnails: BTreeMap<DocId, Thumbnails>,
    outlines: BTreeMap<DocId, Outline>,
}

impl Answers {
    fn run(mut self, asked: Receiver<(u64, Waiting)>) {
        self.tell_health();
        for (id, waiting) in asked {
            let gone = |_| format!("the {} engine of {} stopped working", self.port, self.app.name);
            let answer = match waiting {
                Waiting::Synced { docs, answer } => match answer.recv().map_err(gone) {
                    Ok(done) => {
                        self.tell_health();
                        self.synced(id, &docs, done).inspect_err(|_| {
                            // Hadal takes nothing from an answer that fails.
                            self.pictures.clear();
                            self.thumbnails.clear();
                            self.outlines.clear();
                        })
                    }
                    Err(e) => Err(e),
                },
                Waiting::Version(answer) => {
                    answer.recv().map_err(gone).and_then(|v| v).map(|version| Say::EngineVersion(m::EngineVersion { version }))
                }
                Waiting::Kept(answer) => answer.recv().map_err(gone).and_then(|kept| self.kept(id, kept)),
                Waiting::WarmedUp(answer) => answer.recv().map_err(gone).map(|()| Say::Done(m::Done {})),
            };
            self.tell_health();
            self.app.reply(id, answer);
        }
    }

    fn tell_health(&mut self) {
        let now = self.app.link.health(self.port);
        if self.health.as_ref() != Some(&now) {
            self.app.say(0, Say::Health(convert::health(self.port, now.clone())));
            self.health = Some(now);
        }
    }

    fn synced(&mut self, id: u64, docs: &[DocId], done: Synced) -> Result<Say, String> {
        let app = self.app.clone();
        for new in done.pixels {
            let (doc, p) = (new.doc, new.pyramid);
            let before = self.pictures.get(&doc).filter(|b| new.edited && (b.width, b.height) == (p.width, p.height));
            let grid = &p.levels[0];
            let all = (0..grid.tiles_y).flat_map(|y| (0..grid.tiles_x).map(move |x| TileKey { level: 0, x, y }));
            // An edit shares the tiles it left alone, and `before` keeps them where they are.
            let changed = all.filter(|k| before.is_none_or(|b| !std::ptr::eq(b.tile(*k).as_ptr(), p.tile(*k).as_ptr())));
            let whole = before.is_none();
            app.line.pool.share(changed.map(|k| ((k.x, k.y), Some(p.tile(k)))), |tiles, slots| {
                let tiles = tiles.into_iter().map(|((x, y), at)| m::Tile { x, y, at: at.expect("each has pixels") }).collect();
                app.line.fill(
                    id,
                    slots,
                    Say::Pixels(m::Pixels { doc: doc.0, width: p.width, height: p.height, edited: new.edited, whole, tiles }),
                );
            })?;
            self.pictures.insert(doc, p);
        }
        for (doc, mut all) in done.thumbnails {
            // An engine should keep to `Thumbnail::EDGE`, which is far below this.
            all.retain(|of, t| {
                let fits = t.rgba().len() <= app.line.pool.slot_bytes;
                if !fits {
                    tracing::warn!("the thumbnail of {of:?} is left out: {:?} is too large", t.size());
                }
                fits
            });
            let before = self.thumbnails.get(&doc);
            let items = all.iter().map(|(of, t)| {
                let same = before.and_then(|b| b.get(of)).is_some_and(|b| b.size() == t.size() && Arc::ptr_eq(b.rgba(), t.rgba()));
                ((*of, t.size()), (!same).then_some(&t.rgba()[..]))
            });
            app.line.pool.share(items, |list, slots| {
                let one = |((of, (width, height)), at): ((crate::Target, _), _)| m::Thumbnail { of: Some(of.into()), width, height, at };
                app.line.fill(id, slots, Say::Thumbnails(m::Thumbnails { doc: doc.0, list: list.into_iter().map(one).collect() }));
            })?;
            self.thumbnails.insert(doc, all);
        }
        for (doc, outline) in done.outlines {
            if !self.outlines.get(&doc).is_some_and(|o| o.id() == outline.id()) {
                app.say(id, Say::Outline((doc, &outline).into()));
                self.outlines.insert(doc, outline);
            }
        }
        self.pictures.retain(|doc, _| docs.contains(doc));
        self.thumbnails.retain(|doc, _| docs.contains(doc));
        self.outlines.retain(|doc, _| docs.contains(doc));
        let exported = done.export.map(|e| match e {
            Ok(bytes) => m::Exported { failed: None, bytes },
            Err(why) => m::Exported { failed: Some(why), bytes: 0 },
        });
        let devices = done.devices.map(|d| match d {
            Ok(list) => m::Devices { failed: None, list: list.into_iter().map(Into::into).collect() },
            Err(why) => m::Devices { failed: Some(why), list: vec![] },
        });
        Ok(Say::Synced(m::Synced {
            failed: done.synced.err(),
            refused: done.refused.iter().map(|d| d.0).collect(),
            refused_stroke: done.refused_stroke,
            notices: done.notices,
            exported,
            devices,
        }))
    }

    fn kept(&self, id: u64, kept: Option<Kept>) -> Result<Say, String> {
        let any = kept.is_some();
        // Small parts go together: a slot costs the same however little is in it.
        let size = self.app.line.pool.slot_bytes;
        let mut slot = Vec::with_capacity(size);
        for part in kept.unwrap_or_default().0 {
            let mut rest = &part[..];
            while !rest.is_empty() {
                let (now, later) = rest.split_at(rest.len().min(size - slot.len()));
                slot.extend_from_slice(now);
                rest = later;
                if slot.len() == size {
                    self.part(id, &slot)?;
                    slot.clear();
                }
            }
        }
        if !slot.is_empty() {
            self.part(id, &slot)?;
        }
        Ok(Say::Kept(m::Kept { any }))
    }

    fn part(&self, id: u64, bytes: &[u8]) -> Result<(), String> {
        let at = self.app.line.pool.take()?;
        self.app.line.pool.fill(at, bytes).inspect_err(|_| self.app.line.pool.add(vec![at]))?;
        self.app.line.fill(id, vec![at], Say::Part(m::Part { bytes: bytes.len() as u64 }));
        Ok(())
    }
}
