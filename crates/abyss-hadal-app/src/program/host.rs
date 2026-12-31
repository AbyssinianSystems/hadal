// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! An app's program behind a [`Link`]: starts it when it is needed, and again after it stopped working.
//!
//! Hadal never sees which process it talks to. It has revisions and holds of its own here, and this side
//! keeps how each document came to be ([`State`]), so that a new process can be brought to the same point.

use super::Limits;
use super::state::{State, Step};
use crate::doc::{Choices, DocId, DocState, Revision};
use crate::engine::{EngineHealth, EngineState, Kept};
use crate::images::Images;
use crate::link::{DocAt, EngineRequest, HoldId, Link, Manifest, Synced};
use crate::wire::{self, NoApp, Remote, messages as m};
use brush_model::Stroke;
use brush_model::commands::Target;
use command_registry::{Args, Invocation};
use port_harness::device::DeviceChoice;
use port_harness::program::Program;
use port_harness::supervisor::RestartPolicy;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How often one request may find that the program has stopped working.
const TRIES: u32 = 3;

/// A document at which the program stopped working this often in a row, while it was brought back, is given up.
const DEATHS: u32 = 2;

/// How long a program may take to end after its engines have.
const END_WITHIN: Duration = Duration::from_secs(2);

/// An app that is a program ([`super::app`]). Dropping it ends the program.
pub struct AppProgram(Arc<Host>);

struct Host {
    path: PathBuf,
    /// The app's name, for the user.
    name: String,
    hadal: String,
    limits: Limits,
    images: Option<Arc<dyn Images>>,
    /// What the program has to say that it is.
    expected: m::Manifest,
    manifest: Manifest,
    stopped: AtomicBool,
    /// Held while the program answers or starts. `seen` may be locked inside it, never the other way round.
    work: Mutex<Work>,
    /// What the window's thread reads for every frame. Only ever held for a moment.
    seen: Mutex<Seen>,
}

#[derive(Default)]
struct Seen {
    /// The last process, also after it is gone.
    remote: Option<Arc<Remote>>,
    /// How often the program had to be started again.
    restarts: u32,
    /// Why it last went away or did not start.
    last_loss: Option<String>,
    /// It is not there, but was.
    down: bool,
    /// The documents that it could not be given back, and why.
    lost: BTreeMap<DocId, String>,
}

#[derive(Default)]
struct Work {
    running: Option<Running>,
    /// How many processes there have been.
    generation: u64,
    /// The last number given to a revision or a hold.
    last: u64,
    docs: BTreeMap<DocId, Doc>,
    holds: BTreeMap<HoldId, Hold>,
    /// By port: the device setting, and whether to get ready early.
    devices: BTreeMap<String, DeviceChoice>,
    warm: BTreeSet<String>,
    ports: BTreeMap<String, Port>,
    /// The last starts all failed.
    failed: Option<Failed>,
    /// To say with the next answer of an engine.
    notices: Vec<String>,
}

/// Starts that failed, one after the other.
struct Failed {
    count: u32,
    why: String,
    /// Not before then. `None`: never, because the program is not the one that Hadal knows.
    again: Option<Instant>,
}

struct Running {
    remote: Arc<Remote>,
    program: Program,
    /// This process's revision of each of ours.
    theirs: BTreeMap<Revision, Revision>,
}

struct Doc {
    now: Arc<State>,
    shown: DocState,
    /// How often in a row the program stopped working when it was given this document back.
    deaths: u32,
    lost: Option<String>,
    /// By port: an engine has shown it.
    drawn: BTreeSet<String>,
}

/// States that some request or export still needs.
struct Hold {
    states: Vec<(DocId, Arc<State>)>,
    /// The holds of the running process for them.
    theirs: Vec<HoldId>,
}

/// The requests to one engine. A thread waits for their answers, in order.
struct Port {
    queue: Sender<Job>,
    /// For each unfinished request, the process it was sent to.
    sent: Arc<Mutex<VecDeque<Option<u64>>>>,
    thread: JoinHandle<()>,
}

struct Job {
    request: EngineRequest,
    hold: Option<HoldId>,
    sent: Option<Sent>,
}

/// A request on its way.
struct Sent {
    to: Arc<Remote>,
    answer: Answer,
}

enum Answer {
    Synced(Receiver<Synced>),
    Version(Receiver<Result<String, String>>),
    Kept(Receiver<Option<Kept>>),
    WarmedUp(Receiver<()>),
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl AppProgram {
    /// The app at `path`, which is `expected` according to its manifest. Does not start it.
    pub(super) fn new(
        path: PathBuf,
        name: String,
        expected: m::Manifest,
        hadal: &str,
        limits: Limits,
        images: Option<Arc<dyn Images>>,
    ) -> Result<AppProgram, String> {
        let manifest = wire::read_manifest(expected.clone())?;
        let (stopped, work, seen) = Default::default();
        Ok(AppProgram(Arc::new(Host { path, name, hadal: hadal.into(), limits, images, expected, manifest, stopped, work, seen })))
    }

    /// The process that runs now. It may be on its way out.
    pub fn pid(&self) -> Option<u32> {
        lock(&self.0.work).running.as_ref().map(|r| r.program.pid())
    }
}

impl Drop for AppProgram {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Host {
    fn is_gone(remote: &Remote) -> bool {
        remote.gone().is_some()
    }

    /// The running program, started if need be, with every document as it was.
    fn alive<'w>(&self, work: &'w mut Work) -> Result<&'w mut Running, String> {
        if work.running.as_ref().is_some_and(|r| Host::is_gone(&r.remote)) {
            self.bury(work);
        }
        while work.running.is_none() {
            if self.stopped.load(Ordering::SeqCst) {
                return Err(format!("{} was ended", self.name));
            }
            if let Some(why) = work.failed.as_ref().and_then(Failed::wait) {
                return Err(why);
            }
            let started = match self.start(work) {
                Ok(started) => started,
                Err(e) => return Err(self.failed(work, e)),
            };
            if !self.bring_back(work, started) {
                // At most `DEATHS` times for each document.
                continue;
            }
            work.failed = None;
            let running = work.running.as_ref().expect("brought back");
            let mut seen = lock(&self.seen);
            seen.down = false;
            if seen.remote.replace(running.remote.clone()).is_some() {
                seen.restarts += 1;
                tracing::warn!(pid = running.program.pid(), "{} was started again", self.name);
                if work.docs.values().any(|d| d.lost.is_none()) {
                    work.notices.push(format!("{} stopped working, so Hadal started it again. Your edits are back.", self.name));
                }
            }
        }
        Ok(work.running.as_mut().expect("checked above"))
    }

    /// Notes a failed start, and when the next one may be. Each can hold the window for a while, so they
    /// follow the engines' restart policy: a longer pause after each, and a long one after a few.
    fn failed(&self, work: &mut Work, e: NoApp) -> String {
        let policy = RestartPolicy::default();
        let why = format!("{} could not start: {}", self.name, e.why);
        tracing::error!("{why}");
        let count = work.failed.as_ref().map_or(0, |f| f.count) + 1;
        let pause = match count < policy.attempts {
            true => policy.backoff_max.min(policy.backoff_initial * 2u32.pow(count - 1)),
            false => policy.window,
        };
        work.failed = Some(Failed { count, why: why.clone(), again: (!e.changed).then(|| Instant::now() + pause) });
        let mut seen = lock(&self.seen);
        (seen.down, seen.last_loss) = (true, Some(why.clone()));
        why
    }

    /// A new process that has said what it is, within the time limit.
    fn start(&self, work: &mut Work) -> Result<Running, NoApp> {
        work.generation += 1;
        let until = Instant::now() + self.limits.start;
        let pool = wire::pool()?;
        let started = port_harness::program::start(self.manifest.id, &self.path, &pool, self.limits.start)?;
        tracing::info!(pid = started.program.pid(), "{} started", self.name);
        let settings = wire::Settings {
            version: self.hadal.clone(),
            pool: (pool, started.pool),
            answer_within: self.limits.answer,
            manifest: Some(self.expected.clone()),
            images: self.images.clone(),
        };
        let (reply, answer) = mpsc::channel();
        let (from, to) = (started.from, started.to);
        // It ends when the program does, which is killed below if it takes too long.
        let connect = move || drop(reply.send(wire::connect_as(from, to, settings)));
        let thread = std::thread::Builder::new().name(format!("hadal-start-{}", self.manifest.id));
        thread.spawn(connect).map_err(|e| e.to_string())?;
        let slow = |_| Err(format!("it did not say what it is within {} s", self.limits.start.as_secs_f32()).into());
        let remote = answer.recv_timeout(until.saturating_duration_since(Instant::now())).unwrap_or_else(slow)?;
        for (port, choice) in &work.devices {
            remote.engine(port, EngineRequest::Device(choice.clone()));
        }
        for port in &work.warm {
            remote.engine(port, EngineRequest::WarmUp(mpsc::channel().0));
        }
        Ok(Running { remote, program: started.program, theirs: BTreeMap::new() })
    }

    /// Ends what is left of a process that stopped working, and remembers why.
    fn bury(&self, work: &mut Work) {
        let Some(running) = work.running.take() else { return };
        self.gone(running);
    }

    fn gone(&self, running: Running) {
        // It closed the connection because it ended: how is more to the point.
        let ended = running.program.end(Duration::from_millis(100));
        let why = ended.or(running.remote.gone()).unwrap_or_default();
        let why = format!("{} stopped working ({why})", self.name);
        tracing::error!("{why}");
        let mut seen = lock(&self.seen);
        (seen.down, seen.last_loss) = (true, Some(why));
    }

    fn last_loss(&self) -> String {
        lock(&self.seen).last_loss.clone().unwrap_or_else(|| format!("{} stopped working", self.name))
    }

    /// Gives a new process the documents, and the states that are held. False: it stopped working on the way.
    fn bring_back(&self, work: &mut Work, mut running: Running) -> bool {
        // Those of the process before, which may also have stopped on the way.
        work.holds.values_mut().for_each(|h| h.theirs.clear());
        let mut ids: BTreeSet<DocId> = work.docs.keys().copied().collect();
        ids.extend(work.holds.values().flat_map(|h| h.states.iter().map(|(doc, _)| *doc)));
        for id in ids {
            let now = work.docs.get(&id).filter(|d| d.lost.is_none()).map(|d| d.now.clone());
            let on_the_way: BTreeSet<Revision> = now.iter().flat_map(|n| n.back()).map(|s| s.revision).collect();
            let held = work.holds.values().flat_map(|h| &h.states).filter(|(doc, _)| *doc == id);
            // Those that are not on the way to `now` first, because each takes the document's place.
            let mut aside: BTreeMap<Revision, Arc<State>> =
                held.filter(|(_, s)| !on_the_way.contains(&s.revision)).map(|(_, s)| (s.revision, s.clone())).collect();
            while let Some((_, state)) = aside.pop_last() {
                let back = self.replay(&mut work.holds, &mut running, id, &state);
                for s in state.back() {
                    aside.remove(&s.revision);
                }
                match back {
                    Ok(_) => {}
                    Err(why) if Host::is_gone(&running.remote) => {
                        // Rather than try again and again for a request that can also fail.
                        tracing::error!("an earlier state of a document is given up: {why}");
                        for hold in work.holds.values_mut() {
                            hold.states.retain(|(doc, s)| *doc != id || s.revision != state.revision);
                        }
                        self.gone(running);
                        return false;
                    }
                    Err(why) => tracing::error!("an earlier state of a document did not come back: {why}"),
                }
                running.remote.close(id);
            }
            let Some(now) = now else { continue };
            let back = self.replay(&mut work.holds, &mut running, id, &now);
            let doc = work.docs.get_mut(&id).expect("`now` is its");
            match back {
                Ok(shown) => (doc.shown, doc.deaths) = (shown, 0),
                Err(why) if Host::is_gone(&running.remote) => {
                    doc.deaths += 1;
                    let given_up = doc.deaths == DEATHS;
                    self.gone(running);
                    if given_up {
                        self.lose(work, id, &why);
                    }
                    return false;
                }
                Err(why) => {
                    running.remote.close(id);
                    self.lose(work, id, &why);
                }
            }
        }
        work.running = Some(running);
        true
    }

    /// Takes a document of a running process through all its steps. The states that are held on the way are
    /// held there too.
    fn replay(&self, holds: &mut BTreeMap<HoldId, Hold>, running: &mut Running, id: DocId, to: &Arc<State>) -> Result<DocState, String> {
        let steps: Vec<_> = to.back().collect();
        let mut shown = DocState::default();
        for state in steps.into_iter().rev() {
            shown = running.step(id, state)?;
            for hold in holds.values_mut() {
                if hold.states.iter().any(|(doc, s)| *doc == id && s.revision == state.revision) {
                    hold.theirs.push(running.remote.hold(&[(id, running.theirs[&state.revision])]));
                }
            }
        }
        Ok(shown)
    }

    /// The app no longer has this document. Undo can bring it back.
    fn lose(&self, work: &mut Work, id: DocId, why: &str) {
        let Some(doc) = work.docs.get_mut(&id) else { return };
        let why = format!("{} could not bring this document back: {why}. Undo the last edit to try again.", self.name);
        tracing::error!(doc = id.0, "{why}");
        doc.lost = Some(why.clone());
        doc.deaths = 0;
        lock(&self.seen).lost.insert(id, why.clone());
        work.notices.push(why);
    }

    /// Has the program do something it answers at once. If it stops working, it gets a second chance: nothing
    /// that it had done by then is left anyway. One that hung does not, because somebody is waiting.
    fn direct<T>(&self, work: &mut Work, mut f: impl FnMut(&mut Running) -> Result<T, String>) -> Result<T, String> {
        let mut again = true;
        loop {
            let running = self.alive(work)?;
            let done = f(running);
            let Err(why) = done else { return done };
            if !Host::is_gone(&running.remote) {
                return Err(why);
            }
            let hung = running.remote.hung();
            self.bury(work);
            if hung || !again {
                return Err(format!("{}. The document is as it was before.", self.last_loss()));
            }
            again = false;
        }
    }

    /// Changes a document by one step.
    fn change(&self, id: DocId, step: Step) -> Result<DocState, String> {
        let work = &mut *lock(&self.work);
        // First, because it may lose the document.
        self.alive(work)?;
        let doc = work.docs.get(&id).ok_or("the app does not have this document")?;
        if let Some(why) = &doc.lost {
            return Err(why.clone());
        }
        let (before, shown) = (doc.now.clone(), doc.shown.clone());
        work.last += 1;
        let state = Arc::new(State { revision: Revision(work.last), step, before: Some(before.clone()) });
        let new = self.direct(work, |running| {
            let was = running.theirs.get(&before.revision).copied();
            let new = running.step(id, &state)?;
            Ok((was != running.theirs.get(&state.revision).copied()).then_some(new))
        })?;
        // It changed nothing.
        let Some(new) = new else { return Ok(shown) };
        let doc = work.docs.get_mut(&id).expect("found above");
        (doc.now, doc.shown) = (state, new.clone());
        Ok(new)
    }

    /// The state that Hadal calls `revision`.
    fn find(work: &Work, id: DocId, revision: Revision) -> Option<Arc<State>> {
        let held = || work.holds.values().flat_map(|h| &h.states).find(|(d, s)| *d == id && s.revision == revision);
        work.docs.get(&id).and_then(|d| d.now.find(revision)).or_else(|| held().map(|(_, s)| s.clone()))
    }

    fn keep(work: &mut Work, states: impl Iterator<Item = (DocId, Revision)>) -> HoldId {
        let states = states.filter_map(|(id, r)| Some((id, Host::find(work, id, r)?))).collect();
        work.last += 1;
        let hold = HoldId(work.last);
        work.holds.insert(hold, Hold { states, theirs: vec![] });
        hold
    }

    /// Has the running process hold them too. If there is none, the next one will.
    fn hold_there(work: &mut Work, hold: HoldId) {
        let Some(running) = &work.running else { return };
        let Some(hold) = work.holds.get_mut(&hold) else { return };
        let theirs: Vec<_> = hold.states.iter().filter_map(|(id, s)| Some((*id, *running.theirs.get(&s.revision)?))).collect();
        hold.theirs.push(running.remote.hold(&theirs));
    }

    fn let_go(work: &mut Work, hold: HoldId) {
        let Some(hold) = work.holds.remove(&hold) else { return };
        if let Some(running) = &work.running {
            hold.theirs.into_iter().for_each(|h| running.remote.release(h));
        }
    }

    /// Sends a request to the running process.
    fn pass(&self, work: &mut Work, request: &EngineRequest, port: &str) -> Result<Sent, String> {
        let Work { running: Some(running), docs: ours, .. } = work else { return Err(self.last_loss()) };
        let docs_there = |docs: &[DocAt], needed: Option<DocId>| -> Result<Vec<DocAt>, String> {
            let mut there = vec![];
            for d in docs {
                match running.theirs.get(&d.revision) {
                    Some(revision) => there.push(DocAt { revision: *revision, ..d.clone() }),
                    // The others are not the worse for one that is lost.
                    None if needed != Some(d.id) => {}
                    None => {
                        let lost = ours.get(&d.id).and_then(|o| o.lost.clone());
                        return Err(lost.unwrap_or_else(|| format!("{} no longer has this state of {}", self.name, d.name)));
                    }
                }
            }
            Ok(there)
        };
        let (request, answer) = match request {
            EngineRequest::Sync { docs, list, .. } => {
                let (reply, answer) = mpsc::channel();
                (EngineRequest::Sync { docs: docs_there(docs, None)?, list: *list, reply }, Answer::Synced(answer))
            }
            EngineRequest::Export { docs, doc, path, options, .. } => {
                let (reply, answer) = mpsc::channel();
                let docs = docs_there(docs, Some(*doc))?;
                (EngineRequest::Export { docs, doc: *doc, path: path.clone(), options: *options, reply }, Answer::Synced(answer))
            }
            EngineRequest::Version(_) => {
                let (reply, answer) = mpsc::channel();
                (EngineRequest::Version(reply), Answer::Version(answer))
            }
            EngineRequest::Keep(doc, _) => {
                let (reply, answer) = mpsc::channel();
                (EngineRequest::Keep(*doc, reply), Answer::Kept(answer))
            }
            EngineRequest::WarmUp(_) => {
                let (reply, answer) = mpsc::channel();
                (EngineRequest::WarmUp(reply), Answer::WarmedUp(answer))
            }
            EngineRequest::Device(_) => return Err("bug: a device setting has no answer".into()),
        };
        running.remote.engine(port, request);
        Ok(Sent { to: running.remote.clone(), answer })
    }

    /// Passes the answers of one engine on, in the order of the requests.
    fn wait(&self, port: &str, jobs: Receiver<Job>, unfinished: &Mutex<VecDeque<Option<u64>>>) {
        for Job { request, hold, mut sent } in jobs {
            let mut tries = 0;
            let failed = loop {
                if let Some(Sent { to, answer }) = sent.take() {
                    match self.deliver(&to, answer, &request, port) {
                        true => break None,
                        // Hadal ended it, or it answers although this work died.
                        false if !Host::is_gone(&to) => break None,
                        false => {}
                    }
                    if matches!(request, EngineRequest::Keep(..) | EngineRequest::WarmUp(_)) {
                        // A new process has nothing to keep yet, and it warms up anyway.
                        break None;
                    }
                    tries += 1;
                    // Not at once if a new process did not help: whatever it was may need a moment to pass.
                    std::thread::sleep(Duration::from_millis(100) * (tries - 1));
                }
                let work = &mut *lock(&self.work);
                if tries == TRIES {
                    self.notice(work);
                    break Some(self.last_loss());
                }
                match self.alive(work).map(drop).and_then(|()| self.pass(work, &request, port)) {
                    Ok(s) => sent = Some(s),
                    Err(why) => break Some(why),
                }
                if let Some(front) = lock(unfinished).front_mut() {
                    *front = Some(work.generation);
                }
            };
            if let Some(why) = failed {
                match request {
                    EngineRequest::Sync { reply, .. } | EngineRequest::Export { reply, .. } => drop(reply.send(Synced::failed(why))),
                    EngineRequest::Version(reply) => drop(reply.send(Err(why))),
                    // Dropped: there is no answer.
                    _ => {}
                }
            }
            let work = &mut *lock(&self.work);
            lock(unfinished).pop_front();
            if let Some(hold) = hold {
                Host::let_go(work, hold);
            }
        }
    }

    /// Notes why the program went away, if nobody did yet.
    fn notice(&self, work: &mut Work) {
        if work.running.as_ref().is_some_and(|r| Host::is_gone(&r.remote)) {
            self.bury(work);
        }
    }

    /// Waits for an answer and passes it on. False: there is none.
    fn deliver(&self, from: &Remote, answer: Answer, request: &EngineRequest, port: &str) -> bool {
        // Nobody listening any more is fine: each `send` here may fail.
        match (answer, request) {
            (Answer::Synced(answer), EngineRequest::Sync { reply, docs, .. } | EngineRequest::Export { reply, docs, .. }) => {
                let Some(mut synced) = from.wait(&answer) else { return false };
                let work = &mut *lock(&self.work);
                let mut notices = std::mem::take(&mut work.notices);
                notices.append(&mut synced.notices);
                synced.notices = notices;
                // Hadal closes a document that is refused. That is for one that never opened, and an engine
                // that was started again does not know which those are: a file may have gone since.
                synced.refused.retain(|id| work.docs.get(id).is_none_or(|d| !d.drawn.contains(port)));
                if synced.synced.is_ok() {
                    for doc in docs.iter().filter(|d| !synced.refused.contains(&d.id)) {
                        work.docs.entry(doc.id).and_modify(|d| _ = d.drawn.insert(port.into()));
                    }
                }
                let _ = reply.send(synced);
            }
            (Answer::Version(answer), EngineRequest::Version(reply)) => {
                let Some(version) = from.wait(&answer) else { return false };
                let _ = reply.send(version);
            }
            (Answer::Kept(answer), EngineRequest::Keep(_, reply)) => {
                let Some(kept) = from.wait(&answer) else { return false };
                let _ = reply.send(kept);
            }
            (Answer::WarmedUp(answer), EngineRequest::WarmUp(reply)) => {
                if from.wait(&answer).is_none() {
                    return false;
                }
                let _ = reply.send(());
            }
            _ => return false,
        }
        true
    }

    /// Queues a request, and sends it now if that keeps the order.
    fn ask(self: &Arc<Host>, work: &mut Work, port: &str, request: EngineRequest) {
        let hold = match &request {
            EngineRequest::Sync { docs, .. } | EngineRequest::Export { docs, .. } => {
                Some(Host::keep(work, docs.iter().map(|d| (d.id, d.revision))))
            }
            _ => None,
        };
        let generation = work.generation;
        let running = work.running.as_ref().is_some_and(|r| !Host::is_gone(&r.remote));
        let in_order = work.ports.get(port).is_none_or(|p| lock(&p.sent).iter().all(|s| *s == Some(generation)));
        let sent = if running && in_order { self.pass(work, &request, port).ok() } else { None };
        if let (None, Some(hold)) = (&sent, hold) {
            Host::hold_there(work, hold);
        }
        if !work.ports.contains_key(port) {
            let (queue, jobs) = mpsc::channel();
            let unfinished = Arc::new(Mutex::new(VecDeque::new()));
            let (host, name, theirs) = (self.clone(), port.to_string(), unfinished.clone());
            let thread = std::thread::Builder::new().name(format!("hadal-waits-{port}"));
            let thread = thread.spawn(move || host.wait(&name, jobs, &theirs)).expect("cannot start a thread");
            work.ports.insert(port.into(), Port { queue, sent: unfinished, thread });
        }
        let to = &work.ports[port];
        lock(&to.sent).push_back(sent.is_some().then_some(generation));
        let _ = to.queue.send(Job { request, hold, sent });
    }
}

impl Failed {
    /// Why the program cannot be started now.
    fn wait(&self) -> Option<String> {
        let Some(again) = self.again else { return Some(self.why.clone()) };
        let left = again.checked_duration_since(Instant::now())?.as_secs();
        Some(format!("{}. Hadal tries again in {} s", self.why, left + 1))
    }
}

impl Running {
    /// Runs one step, and notes this process's revision of the state it leads to.
    fn step(&mut self, id: DocId, state: &State) -> Result<DocState, String> {
        let new = match &state.step {
            Step::Open(source) => self.remote.open(id, source),
            Step::Run(command, args) => self.remote.run(id, command, args),
            Step::Paint(target, stroke) => self.remote.paint(id, *target, Stroke::clone(stroke)),
        }?;
        self.theirs.insert(state.revision, new.revision);
        Ok(DocState { revision: state.revision, shown: new.shown })
    }
}

impl Link for AppProgram {
    fn manifest(&self) -> Manifest {
        self.0.manifest.clone()
    }

    fn upgrade(&self, from: u32, command: Invocation) -> Result<Invocation, String> {
        self.0.direct(&mut lock(&self.0.work), |r| r.remote.upgrade(from, command.clone()))
    }

    fn open(&self, id: DocId, source: &Path) -> Result<DocState, String> {
        let work = &mut *lock(&self.0.work);
        work.last += 1;
        let now = Arc::new(State { revision: Revision(work.last), step: Step::Open(source.into()), before: None });
        let shown = self.0.direct(work, |r| r.step(id, &now))?;
        work.docs.insert(id, Doc { now, shown: shown.clone(), deaths: 0, lost: None, drawn: BTreeSet::new() });
        Ok(shown)
    }

    fn close(&self, id: DocId) {
        let work = &mut *lock(&self.0.work);
        work.docs.remove(&id);
        lock(&self.0.seen).lost.remove(&id);
        if let Some(running) = &work.running {
            running.remote.close(id);
        }
    }

    fn check(&self, id: DocId, command: &str) -> Result<(), String> {
        let seen = lock(&self.0.seen);
        // One that stopped working will be back by the time that the command runs.
        seen.lost.get(&id).map_or_else(|| seen.remote.as_ref().map_or(Ok(()), |r| r.last_check(id, command)), |why| Err(why.clone()))
    }

    fn run(&self, id: DocId, command: &str, args: &Args) -> Result<DocState, String> {
        self.0.change(id, Step::Run(command.into(), args.clone()))
    }

    fn create(&self, command: &str, args: &Args, to: PathBuf, done: Sender<Result<(), String>>) -> Result<String, String> {
        let work = &mut *lock(&self.0.work);
        let (name, remote, made) = self.0.direct(work, |r| {
            let (reply, made) = mpsc::channel();
            Ok((r.remote.create(command, args, to.clone(), reply)?, r.remote.clone(), made))
        })?;
        // Dropped without an answer if the program stops working.
        let wait = move || remote.wait(&made).map(|made| done.send(made));
        std::thread::Builder::new().name("hadal-new-file".into()).spawn(wait).map_err(|e| format!("cannot start a thread: {e}"))?;
        Ok(name)
    }

    /// Whatever becomes of the program, the document is in that state from now on: a process that sees it again
    /// is given that one, and never the later ones, which may be what it cannot take. So this
    /// is no error if none can be started either: Hadal's history has moved by then. What the panels show is
    /// that of the later state until the program is back.
    fn restore(&self, id: DocId, to: Revision) -> Result<DocState, String> {
        let (host, work) = (&self.0, &mut *lock(&self.0.work));
        let doc = work.docs.get_mut(&id).ok_or("the app does not have this document")?;
        let state = doc.now.find(to).ok_or("the app no longer has this state")?;
        let before = std::mem::replace(&mut doc.now, state.clone());
        let was_lost = doc.lost.take().is_some();
        lock(&host.seen).lost.remove(&id);
        let Work { running, holds, docs, .. } = &mut *work;
        if let Some(running) = running {
            let there = match running.theirs.get(&to) {
                _ if was_lost => host.replay(holds, running, id, &state),
                Some(theirs) => running.remote.restore(id, *theirs),
                None => Err("the app no longer has this state".into()),
            };
            let doc = docs.get_mut(&id).expect("found above");
            match there {
                Ok(there) => {
                    doc.shown = DocState { revision: to, shown: there.shown };
                    return Ok(doc.shown.clone());
                }
                Err(_) if Host::is_gone(&running.remote) => {}
                Err(why) if was_lost => {
                    running.remote.close(id);
                    host.lose(work, id, &why);
                }
                Err(why) => {
                    doc.now = before;
                    return Err(why);
                }
            }
        }
        if let Err(why) = host.alive(work) {
            tracing::error!("an earlier state is not shown yet: {why}");
        }
        let doc = work.docs.get_mut(&id).expect("found above");
        doc.shown.revision = to;
        Ok(doc.shown.clone())
    }

    fn choices(&self, id: DocId, source: &str) -> Choices {
        self.0.direct(&mut lock(&self.0.work), |r| Ok(r.remote.choices(id, source))).unwrap_or_default()
    }

    fn target(&self, id: DocId) -> Result<Target, String> {
        if !self.0.manifest.paints {
            return Err("this app does not paint".into());
        }
        let seen = lock(&self.0.seen);
        match (seen.lost.get(&id), &seen.remote) {
            (Some(why), _) => Err(why.clone()),
            (None, Some(remote)) => remote.last_target(id),
            (None, None) => Err("the app does not have this document".into()),
        }
    }

    fn paint(&self, id: DocId, target: Target, stroke: Stroke) -> Result<DocState, String> {
        self.0.change(id, Step::Paint(target, stroke.into()))
    }

    fn hold(&self, states: &[(DocId, Revision)]) -> HoldId {
        let work = &mut *lock(&self.0.work);
        let hold = Host::keep(work, states.iter().copied());
        Host::hold_there(work, hold);
        hold
    }

    fn release(&self, hold: HoldId) {
        Host::let_go(&mut lock(&self.0.work), hold);
    }

    fn engine(&self, port: &str, request: EngineRequest) {
        let work = &mut *lock(&self.0.work);
        if self.0.stopped.load(Ordering::SeqCst) {
            return;
        }
        match &request {
            EngineRequest::Device(choice) => {
                work.devices.insert(port.into(), choice.clone());
                if let Some(running) = &work.running {
                    running.remote.engine(port, request);
                }
                return;
            }
            EngineRequest::WarmUp(reply) => {
                work.warm.insert(port.into());
                if work.running.is_none() {
                    // It does so when it starts.
                    let _ = reply.send(());
                    return;
                }
            }
            // Nothing to bring up to date, and no reason to start.
            EngineRequest::Sync { docs, list: false, reply } if docs.is_empty() && work.running.is_none() => {
                let _ = reply.send(Synced { synced: Ok(()), ..Synced::failed(String::new()) });
                return;
            }
            EngineRequest::Keep(..) if work.running.is_none() => return,
            _ => {}
        }
        self.0.ask(work, port, request);
    }

    fn health(&self, port: &str) -> EngineHealth {
        let seen = lock(&self.0.seen);
        let mut health = seen.remote.as_ref().map(|r| r.health(port)).unwrap_or_default();
        health.restarts += seen.restarts;
        if seen.down || seen.remote.as_ref().is_some_and(|r| Host::is_gone(r)) {
            (health.state, health.pid) = (EngineState::Down, None);
            let stopped = || format!("{} stopped working", self.0.name);
            health.last_loss = seen.last_loss.clone().filter(|_| seen.down).or(health.last_loss).or_else(|| Some(stopped()));
        } else if health.last_loss.is_none() {
            health.last_loss = seen.last_loss.clone();
        }
        health
    }

    fn stop(&self) {
        self.0.stopped.store(true, Ordering::SeqCst);
        let (running, ports) = {
            let work = &mut *lock(&self.0.work);
            (work.running.take(), std::mem::take(&mut work.ports))
        };
        if let Some(Running { remote, program, .. }) = running {
            remote.stop();
            // Its last words are said. Without a connection it ends.
            if program.end(END_WITHIN).is_none() {
                tracing::warn!("{} did not end by itself", self.0.name);
            }
        }
        for Port { queue, thread, .. } in ports.into_values() {
            drop(queue);
            let _ = thread.join();
        }
    }
}
