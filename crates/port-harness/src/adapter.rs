// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The adapter runtime (3.2, 3.3), on plain threads: C engines block, so no async here.
//!
//! - A reader thread receives frames. It answers `Ping` itself at once, so a worker stuck in C
//!   code does not stop pings. `Cancel` sets the request's flag. `Unknown` gets
//!   `InvalidRequest`. `Shutdown` drains and exits.
//! - Requests queue by lane (interactive first). A queued request whose `coalesce_key` matches
//!   a newer one is answered `Cancelled` and dropped.
//! - `max_concurrency` worker threads call [`Handler::handle`].
//! - The adapter watches its parent pid and exits if the host dies (macOS has no parent-death
//!   signal; harmless elsewhere).
//! - Diagnostics go to stderr as plain lines (`eprintln!`), not `tracing`: the adapter has no
//!   subscriber, and the host pipes its stderr into the host log tagged with label and pid
//!   (`spawn.rs`).
//!
//! Slice 1.

use crate::descriptor::{Lane, PortDescriptor};
use crate::error::PortError;
use crate::grant::{FileRef, GrantRx, RequestFiles};
use crate::link::AdapterLink;
use crate::pool::AdapterPool;
use crate::wire::{Event, Frame, Hello, RequestId, Revision, WIRE_VERSION};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

/// The port-specific part of an adapter.
pub trait Handler<P: PortDescriptor>: Send + Sync + 'static {
    /// The handshake to send. `wire_version` and `pid` are filled in by the runtime.
    fn hello(&self) -> Hello;

    /// Runs one request on a worker thread. Check `ctx.cancelled()` between chunks.
    fn handle(&self, req: P::Request, ctx: &RequestCtx<'_, P>) -> Result<P::Reply, PortError>;
}

/// What a handler can see and do while running one request.
pub struct RequestCtx<'a, P: PortDescriptor> {
    pub id: RequestId,
    pub rev: Option<Revision>,
    /// The shared pool, if the host sent one in `Accept`.
    pub pool: Option<&'a AdapterPool>,
    pub(crate) _inner: std::marker::PhantomData<&'a P>,
    cancel: Arc<AtomicBool>,
    tx: UnboundedSender<Frame<P>>,
    files: RequestFiles,
}

impl<P: PortDescriptor> RequestCtx<'_, P> {
    /// True once the host sent `Cancel` for this request or the link to the host broke.
    ///
    /// A newer revision of the same document does not set it: the host drops the stale reply
    /// and the running request finishes (ADR-017). A queued request replaced by a newer one
    /// with the same coalesce key never reaches a handler at all.
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    /// Reports progress. Batch work must call this within its watchdog interval (3.2).
    pub fn progress(&self, done: u64, total: u64) {
        let _ = self.tx.send(Frame::Event { id: self.id, event: Event::Progress { done, total } });
    }

    pub fn event(&self, event: P::Event) {
        let _ = self.tx.send(Frame::Event { id: self.id, event: Event::Port(event) });
    }

    /// Takes a file the host granted with this call (`CallOptions::files`), by its position.
    /// Each file can be taken once; files not taken are closed when the request ends. The
    /// handle's access is what the host opened it with. This is how an adapter reads and
    /// writes user files: its sandbox gives it no paths of its own (archive issue #71).
    pub fn file(&self, r: FileRef) -> Result<std::fs::File, PortError> {
        self.files.take(r)
    }
}

struct Queued<P: PortDescriptor> {
    id: RequestId,
    rev: Option<Revision>,
    body: P::Request,
    cancel: Arc<AtomicBool>,
    /// Grant tokens; closed with the request if never taken.
    files: RequestFiles,
}

/// Shared between the reader thread and the workers, under one mutex.
struct State<P: PortDescriptor> {
    /// One queue per lane, in priority order: interactive, background, batch.
    lanes: [VecDeque<Queued<P>>; 3],
    /// Cancel flags of every queued or running request.
    flags: HashMap<RequestId, Arc<AtomicBool>>,
    shutdown: bool,
    /// The link broke: workers stop taking work.
    lost: Option<String>,
}

struct Shared<P: PortDescriptor> {
    state: Mutex<State<P>>,
    wake: Condvar,
}

impl<P: PortDescriptor> Shared<P> {
    fn lock(&self) -> MutexGuard<'_, State<P>> {
        // A panicking handler poisons nothing we rely on: the state stays consistent between
        // statements, so keep going with it.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn lane_index(lane: Lane) -> usize {
    match lane {
        Lane::Interactive => 0,
        Lane::Background => 1,
        Lane::Batch => 2,
    }
}

/// Serves `link` until `Shutdown` or the link closes. Sends `Hello` first, waits for `Accept`
/// (opening the pool it names) or `Reject` (returns the reason as `Err`).
///
/// `Ok(())` after `Shutdown` once queued and running requests have replied; `Err` if the
/// link broke. Requests that arrive while draining are answered `Cancelled`.
pub fn serve<P: PortDescriptor, H: Handler<P>>(link: AdapterLink<P>, handler: H) -> Result<(), String> {
    let AdapterLink { tx, mut rx, grants } = link;
    let hello = runtime_hello(&handler);
    let workers = hello.max_concurrency.max(1) as usize;
    tx.send(Frame::Hello(hello)).map_err(|_| "link closed before Hello".to_string())?;

    let pool = loop {
        match rx.blocking_recv() {
            Some(Ok(Frame::Accept { pool })) => break pool,
            Some(Ok(Frame::Reject { reason })) => return Err(reason),
            Some(Ok(Frame::Ping { seq })) => {
                let _ = tx.send(Frame::Pong { seq });
            }
            Some(Ok(Frame::Shutdown)) => return Ok(()),
            Some(Ok(other)) => return Err(format!("expected Accept or Reject, got {}", frame_kind(&other))),
            Some(Err(e)) => return Err(format!("link lost during handshake: {e}")),
            None => return Err("link closed during handshake".into()),
        }
    };
    let pool = open_pool(pool)?;
    run(tx, rx, grants, pool, workers, handler)
}

/// The handler's `Hello` with the runtime's fields filled in.
fn runtime_hello<P: PortDescriptor, H: Handler<P>>(handler: &H) -> Hello {
    let mut hello = handler.hello();
    hello.wire_version = WIRE_VERSION;
    hello.pid = std::process::id();
    hello
}

fn open_pool(spec: Option<crate::pool::PoolSpec>) -> Result<Option<AdapterPool>, String> {
    spec.map(|s| AdapterPool::open(&s).map_err(|e| format!("opening the shared pool: {e}"))).transpose()
}

/// After the handshake: the reader thread and the workers, until `Shutdown` or a lost link.
fn run<P: PortDescriptor, H: Handler<P>>(
    tx: UnboundedSender<Frame<P>>,
    mut rx: UnboundedReceiver<Result<Frame<P>, crate::LinkError>>,
    grants: GrantRx,
    pool: Option<AdapterPool>,
    workers: usize,
    handler: H,
) -> Result<(), String> {
    let shared = Arc::new(Shared::<P> {
        state: Mutex::new(State { lanes: Default::default(), flags: HashMap::new(), shutdown: false, lost: None }),
        wake: Condvar::new(),
    });

    // The reader is detached, not scoped: after the workers drain it may still be blocked in
    // `blocking_recv`, and it ends by itself when the link closes. Its sender sits in a slot
    // that is emptied when `serve` returns, so the outgoing channel closes then (letting the
    // writer finish and the host see the link end) even while the reader is still blocked.
    let reader_tx = Arc::new(ReaderTx(Mutex::new(Some(tx.clone()))));
    {
        let shared = shared.clone();
        let tx = reader_tx.clone();
        std::thread::Builder::new()
            .name("port-adapter-read".into())
            .spawn(move || reader::<P>(&mut rx, &tx, &shared, &grants))
            .map_err(|e| format!("spawning the reader thread: {e}"))?;
    }

    let handler = &handler;
    let pool = pool.as_ref();
    let result = std::thread::scope(|scope| {
        for n in 0..workers {
            let shared = &*shared;
            let tx = tx.clone();
            std::thread::Builder::new()
                .name(format!("port-adapter-work-{n}"))
                .spawn_scoped(scope, move || worker::<P, H>(handler, pool, shared, &tx))
                .map_err(|e| {
                    // Let the workers already started finish so the scope can end.
                    lose(shared, String::new());
                    format!("spawning worker {n}: {e}")
                })?;
        }
        Ok::<(), String>(())
    });
    reader_tx.close();
    result?;

    match shared.lock().lost.take() {
        Some(why) => Err(why),
        None => Ok(()),
    }
}

fn frame_kind<P: PortDescriptor>(f: &Frame<P>) -> &'static str {
    match f {
        Frame::Hello(_) => "Hello",
        Frame::Accept { .. } => "Accept",
        Frame::Reject { .. } => "Reject",
        Frame::Ping { .. } => "Ping",
        Frame::Pong { .. } => "Pong",
        Frame::Request { .. } => "Request",
        Frame::Reply { .. } => "Reply",
        Frame::Event { .. } => "Event",
        Frame::Cancel { .. } => "Cancel",
        Frame::Shutdown => "Shutdown",
        Frame::Unknown { .. } => "Unknown",
    }
}

/// The reader's handle on the outgoing channel; see `serve`.
struct ReaderTx<P: PortDescriptor>(Mutex<Option<UnboundedSender<Frame<P>>>>);

impl<P: PortDescriptor> ReaderTx<P> {
    fn send(&self, f: Frame<P>) -> Result<(), ()> {
        match &*self.0.lock().unwrap_or_else(|e| e.into_inner()) {
            Some(tx) => tx.send(f).map_err(|_| ()),
            None => Err(()),
        }
    }

    fn close(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

fn reader<P: PortDescriptor>(
    rx: &mut UnboundedReceiver<Result<Frame<P>, crate::LinkError>>,
    tx: &ReaderTx<P>,
    shared: &Shared<P>,
    grants: &GrantRx,
) {
    let cancelled = |id, rev| Frame::Reply { id, rev, result: Err(PortError::Cancelled) };
    loop {
        let frame = match rx.blocking_recv() {
            Some(Ok(f)) => f,
            Some(Err(e)) => return lose(shared, format!("link lost: {e}")),
            None => return lose(shared, "link closed".into()),
        };
        match frame {
            // Answered here, never queued, so a worker stuck in engine code cannot stop it.
            Frame::Ping { seq } => {
                let _ = tx.send(Frame::Pong { seq });
            }
            Frame::Request { id, lane, rev, body, files } => {
                // Owns the grants from here: dropping it (any early return) closes them.
                let files = RequestFiles::new(grants.clone(), files);
                let mut st = shared.lock();
                if st.shutdown {
                    drop(st);
                    let _ = tx.send(cancelled(id, rev));
                    continue;
                }
                // Coalescing: a newer request with the same key supersedes queued (not running)
                // ones, in any lane.
                if let Some(key) = P::coalesce_key(&body) {
                    let mut dropped = Vec::new();
                    for q in st.lanes.iter_mut() {
                        q.retain(|r| {
                            let same = P::coalesce_key(&r.body) == Some(key);
                            if same {
                                dropped.push((r.id, r.rev));
                            }
                            !same
                        });
                    }
                    for (old, old_rev) in dropped {
                        st.flags.remove(&old);
                        let _ = tx.send(cancelled(old, old_rev));
                    }
                }
                let cancel = Arc::new(AtomicBool::new(false));
                st.flags.insert(id, cancel.clone());
                st.lanes[lane_index(lane)].push_back(Queued { id, rev, body, cancel, files });
                drop(st);
                shared.wake.notify_one();
            }
            Frame::Cancel { id } => {
                // Queued: dropped and answered `Cancelled` now. Running: the handler sees the
                // flag. Unknown or finished: nothing to do.
                let mut st = shared.lock();
                let mut was_queued = None;
                for q in st.lanes.iter_mut() {
                    if let Some(i) = q.iter().position(|r| r.id == id) {
                        was_queued = q.remove(i);
                        break;
                    }
                }
                match was_queued {
                    Some(r) => {
                        st.flags.remove(&id);
                        drop(st);
                        let _ = tx.send(cancelled(r.id, r.rev));
                    }
                    None => {
                        if let Some(flag) = st.flags.get(&id) {
                            flag.store(true, Ordering::Release);
                        }
                    }
                }
            }
            Frame::Unknown { id } => {
                let _ = tx.send(Frame::Reply { id, rev: None, result: Err(PortError::InvalidRequest("unknown frame".into())) });
            }
            Frame::Shutdown => {
                shared.lock().shutdown = true;
                shared.wake.notify_all();
                // Keep reading: pings are still answered while the workers drain.
            }
            other => eprintln!("port-harness: adapter ignored an unexpected {} frame", frame_kind(&other)),
        }
    }
}

fn lose<P: PortDescriptor>(shared: &Shared<P>, why: String) {
    let mut st = shared.lock();
    for flag in st.flags.values() {
        flag.store(true, Ordering::Release);
    }
    for q in st.lanes.iter_mut() {
        q.clear();
    }
    if !st.shutdown {
        st.lost = Some(why);
    }
    st.shutdown = true;
    drop(st);
    shared.wake.notify_all();
}

fn worker<P: PortDescriptor, H: Handler<P>>(handler: &H, pool: Option<&AdapterPool>, shared: &Shared<P>, tx: &UnboundedSender<Frame<P>>) {
    loop {
        let job = {
            let mut st = shared.lock();
            loop {
                if let Some(job) = st.lanes.iter_mut().find_map(|q| q.pop_front()) {
                    break job;
                }
                if st.shutdown {
                    return;
                }
                st = shared.wake.wait(st).unwrap_or_else(|e| e.into_inner());
            }
        };
        let Queued { id, rev, body, cancel, files } = job;
        let result = if cancel.load(Ordering::Acquire) {
            Err(PortError::Cancelled)
        } else {
            let ctx = RequestCtx { id, rev, pool, _inner: std::marker::PhantomData, cancel, tx: tx.clone(), files };
            // A panic in engine glue is an engine error for this request, not a dead adapter.
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler.handle(body, &ctx))) {
                Ok(r) => r,
                Err(p) => {
                    let msg = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned());
                    Err(PortError::EngineError(format!("handler panicked: {}", msg.unwrap_or_default())))
                }
            }
        };
        shared.lock().flags.remove(&id);
        let _ = tx.send(Frame::Reply { id, rev, result });
    }
}

/// Command line every adapter binary accepts: `--socket NAME --parent PID`, optionally
/// `--grants FD` (Unix: the inherited file grant channel) and `--sandbox POLICY` (the
/// confinement to apply, `sandbox.rs`), then anything else (the manifest's `args`), kept in
/// `extra` for the port's handler.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AdapterArgs {
    pub socket: String,
    pub parent: u32,
    pub grants: Option<i32>,
    /// Encoded [`crate::sandbox::Policy`]. `None`: no sandbox (manual runs, tests).
    pub sandbox: Option<String>,
    pub extra: Vec<String>,
}

impl AdapterArgs {
    /// Parses the arguments after the program name. `--socket` and `--parent` may appear
    /// anywhere, as `--flag VALUE` or `--flag=VALUE`; everything else is kept in order in
    /// `extra`. `--parent 0` turns the parent watch off (manual runs).
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<AdapterArgs, String> {
        const FLAGS: [&str; 4] = ["--socket", "--parent", "--grants", "--sandbox"];
        let mut socket = None;
        let mut parent = None;
        let mut grants = None;
        let mut sandbox = None;
        let mut extra = Vec::new();
        let mut it = args.into_iter();
        while let Some(a) = it.next() {
            let (flag, inline) = match a.split_once('=') {
                Some((f, v)) if FLAGS.contains(&f) => (f.to_string(), Some(v.to_string())),
                _ => (a.clone(), None),
            };
            let slot = match flag.as_str() {
                "--socket" => &mut socket,
                "--parent" => &mut parent,
                "--grants" => &mut grants,
                "--sandbox" => &mut sandbox,
                _ => {
                    extra.push(a);
                    continue;
                }
            };
            let value = match inline {
                Some(v) => v,
                None => it.next().ok_or_else(|| format!("{flag} needs a value"))?,
            };
            if slot.replace(value).is_some() {
                return Err(format!("{flag} given twice"));
            }
        }
        let socket = socket.ok_or("missing --socket NAME")?;
        let parent = parent.ok_or("missing --parent PID")?;
        let parent = parent.parse::<u32>().map_err(|e| format!("--parent {parent:?}: {e}"))?;
        let grants = grants.map(|g| g.parse::<i32>().map_err(|e| format!("--grants {g:?}: {e}"))).transpose()?;
        Ok(AdapterArgs { socket, parent, grants, sandbox, extra })
    }

    pub fn to_args(&self) -> Vec<String> {
        let mut v = vec!["--socket".into(), self.socket.clone(), "--parent".into(), self.parent.to_string()];
        if let Some(g) = self.grants {
            v.extend(["--grants".into(), g.to_string()]);
        }
        if let Some(s) = &self.sandbox {
            v.extend(["--sandbox".into(), s.clone()]);
        }
        v.extend(self.extra.iter().cloned());
        v
    }
}

/// Exit code when the args are wrong.
const EXIT_USAGE: u8 = 2;
/// Exit code when the host process died.
const EXIT_ORPHANED: i32 = 3;

/// `main` for an adapter binary: parse args, build the handler from them, connect, serve.
/// Returns the process exit code.
pub fn adapter_main<P: PortDescriptor, H: Handler<P>>(make: impl FnOnce(&AdapterArgs) -> H) -> std::process::ExitCode {
    adapter_main_checked::<P, H>(|a| Ok(make(a)))
}

/// [`adapter_main`] for a handler that checks its own arguments (`AdapterArgs::extra`): an
/// `Err` exits with the usage code before connecting, so a manifest typo fails the handshake
/// with the reason on stderr instead of running with a default.
pub fn adapter_main_checked<P: PortDescriptor, H: Handler<P>>(
    make: impl FnOnce(&AdapterArgs) -> Result<H, String>,
) -> std::process::ExitCode {
    use std::process::ExitCode;
    const { assert!(crate::descriptor::valid_prefix(P::RESOURCE_PREFIX), "bad PortDescriptor::RESOURCE_PREFIX") };
    let args = match AdapterArgs::parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{}: {e}\nusage: --socket NAME --parent PID [ARGS...]", P::NAME);
            return ExitCode::from(EXIT_USAGE);
        }
    };
    let sandbox = match args.sandbox.as_deref().map(crate::sandbox::Policy::decode).transpose() {
        Ok(p) => p.map(|p| p.with_scratch(P::RESOURCE_PREFIX, args.parent)),
        Err(e) => {
            eprintln!("{}: --sandbox: {e}", P::NAME);
            return ExitCode::from(EXIT_USAGE);
        }
    };
    let fail = |e: String| {
        eprintln!("{}: {e}", P::NAME);
        ExitCode::FAILURE
    };
    // Windows: a sandboxed adapter first relaunches itself inside an AppContainer and waits
    // for that copy (sandbox.rs). Nothing below runs in this process then.
    #[cfg(windows)]
    if let Some(policy) = &sandbox
        && let Some(code) = crate::sandbox::relaunch_confined(policy)
    {
        return code;
    }
    let handler = match make(&args) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("{}: {e}", P::NAME);
            return ExitCode::from(EXIT_USAGE);
        }
    };
    // Handshake and pool open on this thread, then the sandbox, then the threads (archive issue #71):
    // Landlock confines the calling thread and the threads it starts later, so the process
    // must still be single-threaded when it locks down, or an older unconfined thread would
    // be a way out.
    let raw = match crate::link::RawStream::<P>::connect(&args.socket) {
        Ok(r) => r,
        Err(e) => return fail(e.to_string()),
    };
    let hello = runtime_hello(&handler);
    let workers = hello.max_concurrency.max(1) as usize;
    let pool = match handshake(&raw, hello) {
        Ok(Some(p)) => p,
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => return fail(e),
    };
    let pool = match open_pool(pool) {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    // From here on the engine sees untrusted input. A sandbox that was asked for and cannot be
    // applied ends the adapter: it never runs unconfined by accident.
    if let Some(policy) = &sandbox {
        match crate::sandbox::lockdown(policy) {
            Ok(report) => eprintln!("{}: sandbox: {report}", P::NAME),
            Err(e) => return fail(format!("sandbox: {e}")),
        }
    }
    if args.parent != 0
        && !crate::sandbox::parent_watch_redundant()
        && let Err(e) = watch_parent(args.parent)
    {
        eprintln!("{}: {e}", P::NAME);
        std::process::exit(EXIT_ORPHANED);
    }
    let grants = match attach_grants(&args) {
        Ok(g) => g,
        Err(e) => return fail(format!("grant channel: {e}")),
    };
    let (link, writer) = match raw.into_link() {
        Ok(l) => l,
        Err(e) => return fail(e.to_string()),
    };
    let AdapterLink { tx, rx, .. } = link;
    let result = run(tx, rx, grants, pool, workers, handler);
    // Every `tx` clone is gone with `serve`; wait for the writer to put the last replies on
    // the socket before the process exits.
    let _ = writer.join();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{}: {e}", P::NAME);
            ExitCode::FAILURE
        }
    }
}

/// The handshake over the raw stream: `Hello`, then `Accept` (the pool spec) or `Reject`.
/// `Ok(None)`: the host asked to shut down before accepting.
fn handshake<P: PortDescriptor>(raw: &crate::link::RawStream<P>, hello: Hello) -> Result<Option<Option<crate::pool::PoolSpec>>, String> {
    raw.send(&Frame::Hello(hello)).map_err(|e| format!("sending Hello: {e}"))?;
    loop {
        match raw.recv().map_err(|e| format!("link lost during handshake: {e}"))? {
            Frame::Accept { pool } => return Ok(Some(pool)),
            Frame::Reject { reason } => return Err(reason),
            Frame::Ping { seq } => raw.send(&Frame::Pong { seq }).map_err(|e| e.to_string())?,
            Frame::Shutdown => return Ok(None),
            other => return Err(format!("expected Accept or Reject, got {}", frame_kind(&other))),
        }
    }
}

/// The grant channel for a spawned adapter. Unix: the inherited fd. Windows: the host
/// duplicates handles straight into this process. Manual runs (`--grants` absent on Unix):
/// none.
fn attach_grants(args: &AdapterArgs) -> std::io::Result<GrantRx> {
    #[cfg(unix)]
    {
        match args.grants {
            Some(fd) => GrantRx::from_inherited_fd(fd),
            None => Ok(GrantRx::None),
        }
    }
    #[cfg(windows)]
    {
        let _ = args;
        Ok(GrantRx::Handles)
    }
}

/// Exits the process when `parent` dies. Windows: waits on a process handle (no polling, no
/// pid reuse race). Unix: polls `getppid` every 500 ms; reparenting means the parent died.
pub(crate) fn watch_parent(parent: u32) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
        use windows_sys::Win32::System::Threading::{INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
        // SAFETY: plain Win32 calls; the handle is owned by the watch thread and closed there.
        let h: HANDLE = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, parent) };
        if h.is_null() {
            return Err(format!("parent process {parent} is gone"));
        }
        let h = h as usize;
        std::thread::Builder::new()
            .name("port-adapter-parent".into())
            .spawn(move || {
                let h = h as HANDLE;
                // SAFETY: `h` is a valid process handle opened above.
                unsafe {
                    WaitForSingleObject(h, INFINITE);
                    CloseHandle(h);
                }
                std::process::exit(EXIT_ORPHANED);
            })
            .map_err(|e| e.to_string())?;
    }
    #[cfg(unix)]
    {
        // SAFETY: getppid has no preconditions.
        if unsafe { libc::getppid() } as u32 != parent {
            return Err(format!("parent process {parent} is gone"));
        }
        std::thread::Builder::new()
            .name("port-adapter-parent".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    // SAFETY: as above.
                    if unsafe { libc::getppid() } as u32 != parent {
                        std::process::exit(EXIT_ORPHANED);
                    }
                }
            })
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}
