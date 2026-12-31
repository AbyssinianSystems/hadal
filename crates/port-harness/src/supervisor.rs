// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host side (3.2, 3.3) on tokio: spawn, handshake, ping, deadlines and watchdogs,
//! restart, and the [`Client`] the port's host code calls.
//!
//! - Spawn: the manifest is read first. Environment scrubbed, working dir a per-adapter temp
//!   dir, memory and process limits (Windows job object with kill-on-close; rlimits and
//!   parent-death signal on Linux; parent-pid watch on macOS is the adapter's side).
//! - Handshake checks: wire version, port name, port major, manifest id and hash. `Reject`
//!   with a reason on mismatch.
//! - Health: ping every `ping_every`, lost after `ping_misses` misses; per-request liveness from
//!   `PortDescriptor::liveness`. Lost adapters are killed, not asked to exit.
//! - Restart: `RestartPolicy`; after restart the `Restore` hook's requests are replayed, then
//!   the in-flight request retried once if idempotent. Out of attempts: calls fail
//!   `AdapterLost`.
//! - Latency of every call is recorded per lane (histograms in a log, 3.14).
//!
//! Behaviour details fixed by this implementation:
//! - A handshake that fails a check is answered `Reject { reason }` and `start` (or the restart
//!   attempt) fails with `PortError::Unsupported("<port> adapter rejected: <reason>")`. No
//!   Hello in time, or the adapter dying first, is `AdapterLost`.
//! - `start` does not retry: the restart policy applies only to an adapter that was up.
//! - `cancel` sends `Frame::Cancel` and the call still waits for the adapter's reply, under
//!   its liveness rule. Cancelled calls are answered `Cancelled` on a loss, never retried.
//! - Restore replay runs one request at a time, each under its own liveness rule; an engine
//!   error there is logged and replay continues, a loss fails that restart attempt.
//! - Commands that arrive while a restart is in progress (backoff, spawn, replay) wait for it.
//! - In process, a lost adapter cannot be killed: the link is dropped, and a handler stuck in
//!   a call keeps its thread until it returns.
//! - Dropping every `Client` shuts the adapter down (200 ms grace, then kill).
//!
//! Slice 2.

use crate::BoxFuture;
use crate::adapter::{self, AdapterArgs, Handler, RequestCtx};
use crate::descriptor::{Lane, Liveness, PortDescriptor};
use crate::error::PortError;
use crate::link::{self, HostLink, LinkError};
use crate::manifest::{LoadedManifest, parse_version};
use crate::pool::HostPool;
use crate::wire::{Event, Frame, Hello, RequestId, Revision, WIRE_VERSION};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, mpsc::UnboundedSender, oneshot, watch};
use tokio::time::Instant;

#[path = "spawn.rs"]
pub(crate) mod spawn;

/// One struct for the GUI and workflow `on_failure { restart { ... } }` (3.2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RestartPolicy {
    pub attempts: u32,
    pub backoff_initial: Duration,
    pub backoff_max: Duration,
    /// Attempts reset after this long without a loss.
    pub window: Duration,
}

impl Default for RestartPolicy {
    fn default() -> RestartPolicy {
        RestartPolicy {
            attempts: 3,
            backoff_initial: Duration::from_millis(100),
            backoff_max: Duration::from_secs(5),
            window: Duration::from_secs(60),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterState {
    Spawning,
    Handshaking,
    Ready,
    Busy,
    Draining,
    Stopped,
    Lost,
    Restarting,
    /// Restarts exhausted: documents stay editable, engine work fails `AdapterLost`.
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HealthConfig {
    pub ping_every: Duration,
    pub ping_misses: u32,
    pub handshake_timeout: Duration,
}

impl Default for HealthConfig {
    fn default() -> HealthConfig {
        HealthConfig { ping_every: Duration::from_secs(1), ping_misses: 3, handshake_timeout: Duration::from_secs(5) }
    }
}

/// How to start the adapter.
pub enum Launch<P: PortDescriptor> {
    /// A child process from its manifest, over a local socket.
    Process(Box<LoadedManifest>),
    /// The same handler in this process over channels (3.6 exceptions, tests, latency baseline).
    /// The factory builds a fresh handler on every (re)start.
    InProcess(Arc<dyn Fn() -> Box<dyn Handler<P>> + Send + Sync>),
}

/// Requests to replay after a restart, e.g. `set_state` for every open document (2.1).
pub trait Restore<P: PortDescriptor>: Send + Sync + 'static {
    fn restore(&self) -> BoxFuture<'_, Vec<Replay<P>>>;

    /// A replayed request was not sent or the adapter answered it with an error. The restart
    /// still counts as done (one document's source going missing should not take the engine
    /// down for the rest), so this is the hook's chance to remember that the adapter's state
    /// for that request now differs from the host's and to repair it on next use.
    fn failed(&self, _req: &P::Request, _error: &PortError) {}
}

/// One request to replay after a restart.
pub struct Replay<P: PortDescriptor> {
    pub rev: Option<Revision>,
    pub req: P::Request,
    /// File grants for the request, as in [`CallOptions::files`].
    pub files: Vec<Arc<std::fs::File>>,
}

pub struct CallOptions<P: PortDescriptor> {
    pub rev: Option<Revision>,
    /// Overrides `PortDescriptor::lane`.
    pub lane: Option<Lane>,
    /// Progress and port events for this call.
    pub events: Option<UnboundedSender<Event<P>>>,
    /// Files the host opened for this call; the request names them by position with
    /// [`crate::grant::FileRef`]. Each send (first, retry, restore) duplicates the handles into
    /// the adapter, which needs no filesystem rights of its own (archive issue #71). Open them with the
    /// least access the request needs: read-only for inputs.
    pub files: Vec<Arc<std::fs::File>>,
}

impl<P: PortDescriptor> Default for CallOptions<P> {
    fn default() -> Self {
        CallOptions { rev: None, lane: None, events: None, files: Vec::new() }
    }
}

pub struct Supervisor;

impl Supervisor {
    /// Starts the adapter and completes the handshake. Must be called inside a tokio runtime.
    pub async fn start<P: PortDescriptor>(
        launch: Launch<P>,
        pool: Option<Arc<HostPool>>,
        policy: RestartPolicy,
        health: HealthConfig,
        restore: Option<Arc<dyn Restore<P>>>,
    ) -> Result<Client<P>, PortError> {
        let launcher = match launch {
            Launch::Process(m) => Launcher::Process(m),
            Launch::InProcess(f) => Launcher::InProcess(f),
        };
        start_with(launcher, pool, policy, health, restore).await
    }
}

/// Cheap to clone; all clones talk to the same supervised adapter.
pub struct Client<P: PortDescriptor> {
    cmd: UnboundedSender<Cmd<P>>,
    state: watch::Receiver<AdapterState>,
    shared: Arc<Shared>,
}

impl<P: PortDescriptor> Clone for Client<P> {
    fn clone(&self) -> Self {
        Client { cmd: self.cmd.clone(), state: self.state.clone(), shared: self.shared.clone() }
    }
}

impl<P: PortDescriptor> Client<P> {
    /// Sends one request and waits for its reply, under the port's liveness rule. A reply for
    /// an older revision than the latest sent for that document is dropped and the call
    /// returns `Cancelled`.
    pub async fn call(&self, req: P::Request, opts: CallOptions<P>) -> Result<P::Reply, PortError> {
        self.start_call(req, opts).1.await
    }

    /// Starts a call and returns its id at once, for `cancel`.
    pub fn start_call(&self, req: P::Request, opts: CallOptions<P>) -> (RequestId, BoxFuture<'static, Result<P::Reply, PortError>>) {
        let id = RequestId(self.shared.next_id.fetch_add(1, Ordering::Relaxed));
        let lane = opts.lane.unwrap_or_else(|| P::lane(&req));
        let (tx, rx) = oneshot::channel();
        // If the supervisor has ended, the command (and `tx`) is dropped and `rx` fails below.
        let _ = self.cmd.send(Cmd::Call {
            id,
            req,
            lane,
            rev: opts.rev,
            events: opts.events,
            files: opts.files,
            started: Instant::now(),
            reply: tx,
        });
        let shared = self.shared.clone();
        (id, Box::pin(async move { rx.await.unwrap_or_else(|_| Err(PortError::AdapterLost(shared.end_reason()))) }))
    }

    /// Sends `Frame::Cancel` for `id`. The call still ends with the adapter's reply (`Cancelled`
    /// if it stopped in time) and stays under its liveness rule; drop the call's future to stop
    /// waiting. A cancelled call is never retried after a restart.
    pub fn cancel(&self, id: RequestId) {
        let _ = self.cmd.send(Cmd::Cancel(id));
    }

    /// The adapter's last accepted handshake (capabilities, engine and licence).
    pub fn hello(&self) -> Option<Hello> {
        self.shared.hello.lock().unwrap().clone()
    }

    pub fn state(&self) -> watch::Receiver<AdapterState> {
        self.state.clone()
    }

    /// Why the supervisor ended (restarts exhausted, shut down), once it has. Calls fail with
    /// this from then on; only a new supervisor brings the adapter back.
    pub fn ended(&self) -> Option<String> {
        self.shared.ended.lock().unwrap().clone()
    }

    /// Number of restarts so far.
    pub fn restarts(&self) -> u32 {
        self.shared.restarts.load(Ordering::Relaxed)
    }

    /// The child's pid, for robustness tests that kill it. `None` in process.
    pub fn pid(&self) -> Option<u32> {
        match self.shared.pid.load(Ordering::Relaxed) {
            0 => None,
            p => Some(p),
        }
    }

    /// Asks the adapter to drain and exit; waits up to `grace`, then kills.
    pub async fn shutdown(&self, grace: Duration) {
        let (tx, rx) = oneshot::channel();
        if self.cmd.send(Cmd::Shutdown { grace, done: tx }).is_ok() {
            let _ = rx.await;
        }
    }

    /// Per-lane latency percentiles so far, as text lines for the log.
    pub fn latency_report(&self) -> Vec<String> {
        self.shared.latency.lock().unwrap().report(P::NAME)
    }
}

// ---------------------------------------------------------------------------------------------
// Internals

enum Cmd<P: PortDescriptor> {
    Call {
        id: RequestId,
        req: P::Request,
        lane: Lane,
        rev: Option<Revision>,
        events: Option<UnboundedSender<Event<P>>>,
        files: Vec<Arc<std::fs::File>>,
        started: Instant,
        reply: oneshot::Sender<Result<P::Reply, PortError>>,
    },
    Cancel(RequestId),
    Shutdown {
        grace: Duration,
        done: oneshot::Sender<()>,
    },
}

/// What the supervisor task and every client share.
struct Shared {
    hello: Mutex<Option<Hello>>,
    restarts: AtomicU32,
    /// 0: none.
    pid: AtomicU32,
    next_id: AtomicU64,
    latency: Mutex<Latency>,
    /// Why the supervisor ended (restarts exhausted, shut down). Calls after that fail with it.
    ended: Mutex<Option<String>>,
}

impl Shared {
    fn end_reason(&self) -> String {
        self.ended.lock().unwrap().clone().unwrap_or_else(|| "supervisor stopped".into())
    }
}

/// Most recent samples kept per lane; enough for stable p99 without unbounded growth.
const MAX_SAMPLES: usize = 4096;

#[derive(Default)]
struct Samples {
    v: Vec<Duration>,
    total: u64,
}

#[derive(Default)]
struct Latency {
    lanes: HashMap<Lane, Samples>,
}

impl Latency {
    fn record(&mut self, lane: Lane, d: Duration) {
        let s = self.lanes.entry(lane).or_default();
        if s.v.len() < MAX_SAMPLES {
            s.v.push(d);
        } else {
            let i = (s.total % MAX_SAMPLES as u64) as usize;
            s.v[i] = d;
        }
        s.total += 1;
    }

    fn report(&self, port: &str) -> Vec<String> {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        [Lane::Interactive, Lane::Background, Lane::Batch]
            .iter()
            .filter_map(|lane| {
                let s = self.lanes.get(lane)?;
                let mut v = s.v.clone();
                v.sort();
                let pct = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
                Some(format!(
                    "{port} {lane:?}: n={} p50={:.2} ms p90={:.2} ms p99={:.2} ms max={:.2} ms (last {} samples)",
                    s.total,
                    ms(pct(0.5)),
                    ms(pct(0.9)),
                    ms(pct(0.99)),
                    ms(v[v.len() - 1]),
                    v.len()
                ))
            })
            .collect()
    }
}

/// `Launch` plus a test-only fake that hands back a link whose far end a test drives by hand.
enum Launcher<P: PortDescriptor> {
    Process(Box<LoadedManifest>),
    InProcess(Arc<dyn Fn() -> Box<dyn Handler<P>> + Send + Sync>),
    #[cfg(test)]
    Fake(Arc<dyn Fn() -> HostLink<P> + Send + Sync>),
}

impl<P: PortDescriptor> Launcher<P> {
    fn manifest(&self) -> Option<&LoadedManifest> {
        match self {
            Launcher::Process(m) => Some(m),
            _ => None,
        }
    }
}

/// A live connection to one adapter instance.
struct Conn<P: PortDescriptor> {
    link: HostLink<P>,
    process: Option<spawn::Spawned>,
    /// The pid at the far end of the link, from the kernel (archive issue #72). `None` in process.
    peer: Option<u32>,
    /// Windows: the connected adapter, opened for `PROCESS_DUP_HANDLE` (pool and grants).
    #[cfg(windows)]
    peer_handle: Option<spawn::ProcessHandle>,
}

impl<P: PortDescriptor> Conn<P> {
    fn new(link: HostLink<P>) -> Conn<P> {
        Conn {
            link,
            process: None,
            peer: None,
            #[cfg(windows)]
            peer_handle: None,
        }
    }

    /// Grants `files` to the adapter, then sends the request frame. The grants go first so
    /// they are on their way when the adapter reads the request.
    fn send_request(
        &self,
        id: RequestId,
        lane: Lane,
        rev: Option<Revision>,
        body: P::Request,
        files: &[Arc<std::fs::File>],
    ) -> Result<(), PortError> {
        let tokens = self.link.grants.send(files)?;
        let _ = self.link.tx.send(Frame::Request { id, lane, rev, body, files: tokens });
        Ok(())
    }
}

/// `serve` is generic over a sized handler; the in-process factory gives a boxed one.
struct BoxedHandler<P: PortDescriptor>(Box<dyn Handler<P>>);

impl<P: PortDescriptor> Handler<P> for BoxedHandler<P> {
    fn hello(&self) -> Hello {
        self.0.hello()
    }

    fn handle(&self, req: P::Request, ctx: &RequestCtx<'_, P>) -> Result<P::Reply, PortError> {
        self.0.handle(req, ctx)
    }
}

struct Pending<P: PortDescriptor> {
    req: P::Request,
    files: Vec<Arc<std::fs::File>>,
    lane: Lane,
    rev: Option<Revision>,
    events: Option<UnboundedSender<Event<P>>>,
    started: Instant,
    reply: oneshot::Sender<Result<P::Reply, PortError>>,
    liveness: Liveness,
    /// When the adapter counts as lost if this request has not finished (deadline) or made
    /// progress (watchdog).
    due: Instant,
    retried: bool,
    cancelled: bool,
}

fn liveness_span(l: Liveness) -> Duration {
    match l {
        Liveness::Deadline(d) | Liveness::Watchdog(d) => d,
    }
}

fn backoff(policy: &RestartPolicy, attempt: u32) -> Duration {
    let factor = 1u32.checked_shl(attempt).unwrap_or(u32::MAX);
    policy.backoff_initial.saturating_mul(factor).min(policy.backoff_max)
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

/// Before spawn: the manifest must be for this port and major version.
fn check_manifest<P: PortDescriptor>(m: &LoadedManifest) -> Result<(), PortError> {
    let v = parse_version(&m.manifest.port_version).map_err(PortError::InvalidRequest)?;
    if m.manifest.port != P::NAME {
        return Err(PortError::Unsupported(format!("manifest {} is for port {:?}, not {:?}", m.manifest.id, m.manifest.port, P::NAME)));
    }
    if v.major != P::VERSION.major {
        return Err(PortError::Unsupported(format!(
            "manifest {} declares {} port {}, host needs major {}",
            m.manifest.id,
            P::NAME,
            m.manifest.port_version,
            P::VERSION.major
        )));
    }
    Ok(())
}

/// The pool spec to send this adapter. Windows process: the section handle duplicated into the
/// adapter (a sandboxed adapter cannot open the name: an AppContainer has its own object
/// namespace). macOS process: the fd it inherited at spawn. Elsewhere the shared spec.
fn pool_spec_for<P: PortDescriptor>(pool: &HostPool, conn: &Conn<P>) -> Result<crate::pool::PoolSpec, PortError> {
    #[cfg(windows)]
    if let Some(h) = &conn.peer_handle {
        return pool.spec_for_process(h.raw()).map_err(|e| PortError::ResourceLimit(format!("sharing the pool with the adapter: {e}")));
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    if conn.process.is_some() {
        return Ok(pool.inherit().1);
    }
    let _ = conn;
    Ok(pool.spec())
}

/// The handshake checks (3.2). `Err` is the reason sent in `Reject`. `pid`: the link peer's
/// process id from the kernel, when there is a process (archive issue #72). The link already checked
/// the peer is the adapter; this catches an adapter that hands its connection on.
fn check_hello<P: PortDescriptor>(h: &Hello, manifest: Option<&LoadedManifest>, pid: Option<u32>) -> Result<(), String> {
    if let Some(pid) = pid
        && h.pid != pid
    {
        return Err(format!("Hello from pid {}, host spawned pid {pid}", h.pid));
    }
    if h.wire_version != WIRE_VERSION {
        return Err(format!("wire version {} (host speaks {WIRE_VERSION})", h.wire_version));
    }
    if h.port != P::NAME {
        return Err(format!("adapter implements port {:?}, host expects {:?}", h.port, P::NAME));
    }
    if h.port_version.major != P::VERSION.major {
        let v = h.port_version;
        return Err(format!("{} port version {}.{}.{}, host needs major {}", P::NAME, v.major, v.minor, v.patch, P::VERSION.major));
    }
    if let Some(m) = manifest {
        if h.manifest_id != m.manifest.id {
            return Err(format!("manifest id {:?}, host loaded {:?}", h.manifest_id, m.manifest.id));
        }
        if h.manifest_hash != m.hash {
            return Err(format!(
                "manifest hash {:016x} differs from the file on disk ({:016x}): stale or edited manifest",
                h.manifest_hash, m.hash
            ));
        }
    }
    Ok(())
}

async fn wait_child(p: &mut Option<spawn::Spawned>) -> String {
    match p {
        Some(sp) => match sp.child.wait().await {
            Ok(s) => format!("adapter process exited ({s})"),
            Err(e) => format!("waiting for the adapter process: {e}"),
        },
        None => std::future::pending().await,
    }
}

/// Kills a connection's process (no-op in process: dropping the link closes the adapter's
/// receiver; a handler stuck in a call keeps its thread until it returns).
async fn kill<P: PortDescriptor>(conn: Conn<P>) {
    let Conn { link, process, .. } = conn;
    drop(link);
    if let Some(mut sp) = process {
        sp.kill().await;
    }
}

/// Waits up to `grace` for the adapter to close the link or exit by itself, then kills it.
async fn retire<P: PortDescriptor>(mut conn: Conn<P>, grace: Duration) {
    let until = Instant::now() + grace;
    loop {
        tokio::select! {
            f = conn.link.rx.recv() => if !matches!(f, Some(Ok(_))) { break },
            _ = wait_child(&mut conn.process) => break,
            _ = tokio::time::sleep_until(until) => break,
        }
    }
    kill(conn).await;
}

async fn start_with<P: PortDescriptor>(
    launcher: Launcher<P>,
    pool: Option<Arc<HostPool>>,
    policy: RestartPolicy,
    health: HealthConfig,
    restore: Option<Arc<dyn Restore<P>>>,
) -> Result<Client<P>, PortError> {
    let (state_tx, state_rx) = watch::channel(AdapterState::Spawning);
    let shared = Arc::new(Shared {
        hello: Mutex::new(None),
        restarts: AtomicU32::new(0),
        pid: AtomicU32::new(0),
        next_id: AtomicU64::new(1),
        latency: Mutex::new(Latency::default()),
        ended: Mutex::new(None),
    });
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let mut sup = Sup {
        launcher,
        pool,
        policy,
        health,
        restore,
        shared: shared.clone(),
        state: state_tx,
        cmds: cmd_rx,
        conn: None,
        pending: HashMap::new(),
        latest_rev: HashMap::new(),
        ping_seq: 0,
        ping_awaiting: false,
        ping_missed: 0,
        next_ping: Instant::now(),
        restarts_used: 0,
        last_loss: None,
    };
    if let Err(e) = sup.bring_up().await {
        sup.set_state(AdapterState::Stopped);
        return Err(e);
    }
    sup.reset_ping();
    sup.set_state(AdapterState::Ready);
    tokio::spawn(sup.run());
    Ok(Client { cmd: cmd_tx, state: state_rx, shared })
}

/// The supervisor task: owns the connection, the in-flight table and the restart counter.
struct Sup<P: PortDescriptor> {
    launcher: Launcher<P>,
    pool: Option<Arc<HostPool>>,
    policy: RestartPolicy,
    health: HealthConfig,
    restore: Option<Arc<dyn Restore<P>>>,
    shared: Arc<Shared>,
    state: watch::Sender<AdapterState>,
    cmds: mpsc::UnboundedReceiver<Cmd<P>>,
    /// `Some` while an adapter is up (always, inside `run`'s main loop).
    conn: Option<Conn<P>>,
    pending: HashMap<RequestId, Pending<P>>,
    /// Latest revision sent per document, for dropping stale replies.
    latest_rev: HashMap<u64, u64>,
    ping_seq: u64,
    ping_awaiting: bool,
    ping_missed: u32,
    next_ping: Instant,
    /// Restart attempts counted against `policy.attempts`; reset after a quiet `window`.
    restarts_used: u32,
    last_loss: Option<Instant>,
}

enum Wake<P: PortDescriptor> {
    Cmd(Option<Cmd<P>>),
    Frame(Option<Result<Frame<P>, LinkError>>),
    Exited(String),
    Timer,
}

impl<P: PortDescriptor> Sup<P> {
    fn set_state(&self, s: AdapterState) {
        self.state.send_if_modified(|cur| {
            let changed = *cur != s;
            *cur = s;
            changed
        });
    }

    fn update_busy(&self) {
        if matches!(*self.state.borrow(), AdapterState::Ready | AdapterState::Busy) {
            self.set_state(if self.pending.is_empty() { AdapterState::Ready } else { AdapterState::Busy });
        }
    }

    fn reset_ping(&mut self) {
        self.ping_awaiting = false;
        self.ping_missed = 0;
        self.next_ping = Instant::now() + self.health.ping_every;
    }

    fn bump_rev(&mut self, rev: Option<Revision>) {
        if let Some(r) = rev {
            let latest = self.latest_rev.entry(r.doc).or_insert(r.rev);
            *latest = (*latest).max(r.rev);
        }
    }

    fn end(&self, why: String) {
        *self.shared.ended.lock().unwrap() = Some(why);
    }

    /// Spawn (or connect in process) and handshake. Leaves `self.conn` set on success.
    async fn bring_up(&mut self) -> Result<(), PortError> {
        self.set_state(AdapterState::Spawning);
        let mut conn = match &self.launcher {
            Launcher::Process(m) => spawn_process::<P>(m, self.pool.as_deref(), self.health.handshake_timeout).await?,
            Launcher::InProcess(make) => {
                let (host, adapter) = link::in_process::<P>();
                let handler = BoxedHandler(make());
                std::thread::Builder::new()
                    .name(format!("adapter-{}", P::NAME))
                    .spawn(move || {
                        if let Err(e) = adapter::serve(adapter, handler) {
                            tracing::warn!(port = P::NAME, "in-process adapter ended: {e}");
                        }
                    })
                    .map_err(|e| PortError::AdapterLost(format!("adapter thread: {e}")))?;
                Conn::new(host)
            }
            #[cfg(test)]
            Launcher::Fake(make) => Conn::new(make()),
        };
        self.set_state(AdapterState::Handshaking);
        match self.handshake(&mut conn).await {
            Ok(()) => {
                // The process at the end of the link: on Windows with a sandbox that is the
                // spawned child's AppContainer copy, which is what robustness tests must kill.
                self.shared.pid.store(conn.peer.or(conn.process.as_ref().map(|p| p.pid())).unwrap_or(0), Ordering::Relaxed);
                self.conn = Some(conn);
                Ok(())
            }
            Err(e) => {
                retire(conn, Duration::from_millis(200)).await;
                Err(e)
            }
        }
    }

    async fn handshake(&mut self, conn: &mut Conn<P>) -> Result<(), PortError> {
        let timeout = self.health.handshake_timeout;
        let first = tokio::select! {
            f = tokio::time::timeout(timeout, conn.link.rx.recv()) => f,
            s = wait_child(&mut conn.process) => return Err(PortError::AdapterLost(format!("{} before Hello", s))),
        };
        let hello = match first {
            Err(_) => return Err(PortError::AdapterLost(format!("no Hello from the {} adapter within {timeout:?}", P::NAME))),
            Ok(None) | Ok(Some(Err(_))) => return Err(PortError::AdapterLost(format!("{} adapter closed the link before Hello", P::NAME))),
            Ok(Some(Ok(Frame::Hello(h)))) => Ok(h),
            Ok(Some(Ok(other))) => Err(format!("expected Hello, got {}", frame_kind(&other))),
        };
        let checked = hello.and_then(|h| check_hello::<P>(&h, self.launcher.manifest(), conn.peer).map(|()| h));
        let hello = match checked {
            Ok(h) => h,
            Err(reason) => {
                let _ = conn.link.tx.send(Frame::Reject { reason: reason.clone() });
                return Err(PortError::Unsupported(format!("{} adapter rejected: {reason}", P::NAME)));
            }
        };
        let pool = match &self.pool {
            Some(p) => Some(pool_spec_for(p, conn)?),
            None => None,
        };
        conn.link.tx.send(Frame::Accept { pool }).map_err(|_| PortError::AdapterLost(format!("{} adapter closed the link", P::NAME)))?;
        *self.shared.hello.lock().unwrap() = Some(hello);
        Ok(())
    }

    fn next_wake(&self) -> Instant {
        self.pending.values().map(|p| p.due).fold(self.next_ping, Instant::min)
    }

    async fn run(mut self) {
        loop {
            let wake = self.next_wake();
            let conn = self.conn.as_mut().expect("adapter connected in the main loop");
            let ev = tokio::select! {
                biased;
                f = conn.link.rx.recv() => Wake::Frame(f),
                c = self.cmds.recv() => Wake::Cmd(c),
                s = wait_child(&mut conn.process) => Wake::Exited(s),
                _ = tokio::time::sleep_until(wake) => Wake::Timer,
            };
            let lost = match ev {
                Wake::Frame(Some(Ok(f))) => {
                    self.on_frame(f);
                    None
                }
                Wake::Frame(Some(Err(e))) => Some(format!("link: {e}")),
                Wake::Frame(None) => Some("link closed".to_string()),
                Wake::Exited(s) => Some(s),
                Wake::Cmd(None) => {
                    // Every client is gone: nobody can use the adapter any more.
                    self.stop(Duration::from_millis(200), "all clients dropped").await;
                    return;
                }
                Wake::Cmd(Some(Cmd::Shutdown { grace, done })) => {
                    self.stop(grace, "shut down").await;
                    let _ = done.send(());
                    return;
                }
                Wake::Cmd(Some(Cmd::Call { id, req, lane, rev, events, files, started, reply })) => {
                    self.send_call(id, req, lane, rev, events, files, started, reply);
                    None
                }
                Wake::Cmd(Some(Cmd::Cancel(id))) => {
                    if let Some(p) = self.pending.get_mut(&id) {
                        p.cancelled = true;
                        let _ = self.conn.as_ref().unwrap().link.tx.send(Frame::Cancel { id });
                    }
                    None
                }
                Wake::Timer => self.on_timer(),
            };
            if let Some(reason) = lost
                && !self.recover(reason).await
            {
                return;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn send_call(
        &mut self,
        id: RequestId,
        req: P::Request,
        lane: Lane,
        rev: Option<Revision>,
        events: Option<UnboundedSender<Event<P>>>,
        files: Vec<Arc<std::fs::File>>,
        started: Instant,
        reply: oneshot::Sender<Result<P::Reply, PortError>>,
    ) {
        let liveness = P::liveness(&req);
        self.bump_rev(rev);
        // A failed frame send means the link is down; its receiver reports that next. A failed
        // grant fails this call only.
        if let Err(e) = self.conn.as_ref().unwrap().send_request(id, lane, rev, req.clone(), &files) {
            let _ = reply.send(Err(e));
            return;
        }
        let due = Instant::now() + liveness_span(liveness);
        self.pending.insert(id, Pending { req, files, lane, rev, events, started, reply, liveness, due, retried: false, cancelled: false });
        self.update_busy();
    }

    fn on_frame(&mut self, f: Frame<P>) {
        match f {
            Frame::Pong { .. } => {
                self.ping_awaiting = false;
                self.ping_missed = 0;
            }
            Frame::Reply { id, rev, result } => {
                // Unknown ids: replies to requests already failed by a restart. Dropped.
                let Some(p) = self.pending.remove(&id) else { return };
                self.shared.latency.lock().unwrap().record(p.lane, p.started.elapsed());
                let stale = rev.or(p.rev).is_some_and(|r| self.latest_rev.get(&r.doc).is_some_and(|&latest| latest > r.rev));
                let _ = p.reply.send(if stale { Err(PortError::Cancelled) } else { result });
                self.update_busy();
            }
            Frame::Event { id, event } => {
                let Some(p) = self.pending.get_mut(&id) else { return };
                if let (Event::Progress { .. }, Liveness::Watchdog(w)) = (&event, p.liveness) {
                    p.due = Instant::now() + w;
                }
                if let Some(tx) = &p.events {
                    let _ = tx.send(event);
                }
            }
            other => tracing::warn!(port = P::NAME, "adapter sent an unexpected {} frame; ignored", frame_kind(&other)),
        }
    }

    /// Pings and liveness checks. Returns a loss reason, if any.
    fn on_timer(&mut self) -> Option<String> {
        let now = Instant::now();
        if let Some((id, p)) = self.pending.iter().find(|(_, p)| p.due <= now) {
            return Some(match p.liveness {
                Liveness::Deadline(d) => format!("request {} exceeded its {d:?} deadline", id.0),
                Liveness::Watchdog(d) => format!("request {} made no progress for {d:?}", id.0),
            });
        }
        if now >= self.next_ping {
            if self.ping_awaiting {
                self.ping_missed += 1;
                if self.ping_missed >= self.health.ping_misses {
                    return Some(format!("{} pings unanswered", self.ping_missed));
                }
            }
            self.ping_seq += 1;
            let _ = self.conn.as_ref().unwrap().link.tx.send(Frame::Ping { seq: self.ping_seq });
            self.ping_awaiting = true;
            self.next_ping = now + self.health.ping_every;
        }
        None
    }

    /// Kills the lost adapter and restarts it per policy: restore replay, then the idempotent
    /// in-flight requests once. Returns false when restarts are exhausted (state
    /// `Unavailable`; the task then ends and every call fails `AdapterLost`).
    async fn recover(&mut self, reason: String) -> bool {
        tracing::warn!(port = P::NAME, "adapter lost: {reason}");
        self.set_state(AdapterState::Lost);
        if let Some(conn) = self.conn.take() {
            kill(conn).await;
        }
        self.shared.pid.store(0, Ordering::Relaxed);

        let mut ids: Vec<RequestId> = self.pending.keys().copied().collect();
        ids.sort();
        let mut retry = Vec::new();
        for id in ids {
            let p = self.pending.remove(&id).unwrap();
            if p.cancelled {
                let _ = p.reply.send(Err(PortError::Cancelled));
            } else if !p.retried && P::idempotent(&p.req) {
                retry.push((id, p));
            } else {
                let _ = p.reply.send(Err(PortError::AdapterLost(reason.clone())));
            }
        }

        let now = Instant::now();
        if self.last_loss.is_some_and(|t| now.duration_since(t) >= self.policy.window) {
            self.restarts_used = 0;
        }
        self.last_loss = Some(now);

        let mut last = reason;
        loop {
            if self.restarts_used >= self.policy.attempts {
                let why =
                    format!("{} adapter unavailable: restarts exhausted ({} attempts); last error: {last}", P::NAME, self.policy.attempts);
                tracing::error!(port = P::NAME, "{why}");
                self.end(why.clone());
                for (_, p) in retry {
                    let _ = p.reply.send(Err(PortError::AdapterLost(why.clone())));
                }
                self.set_state(AdapterState::Unavailable);
                return false;
            }
            let wait = backoff(&self.policy, self.restarts_used);
            self.restarts_used += 1;
            self.shared.restarts.fetch_add(1, Ordering::Relaxed);
            self.set_state(AdapterState::Restarting);
            tokio::time::sleep(wait).await;
            if let Err(e) = self.bring_up().await {
                last = e.to_string();
                continue;
            }
            self.reset_ping();
            if let Err(e) = self.replay_restore().await {
                last = e;
                if let Some(conn) = self.conn.take() {
                    kill(conn).await;
                }
                continue;
            }
            let now = Instant::now();
            for (id, mut p) in retry {
                p.retried = true;
                p.due = now + liveness_span(p.liveness);
                if let Err(e) = self.conn.as_ref().unwrap().send_request(id, p.lane, p.rev, p.req.clone(), &p.files) {
                    let _ = p.reply.send(Err(e));
                    continue;
                }
                self.pending.insert(id, p);
            }
            self.set_state(AdapterState::Ready);
            self.update_busy();
            return true;
        }
    }

    /// Sends the `Restore` hook's requests one at a time, each under its own liveness rule.
    /// An engine error on one is logged and replay goes on; a loss fails the restart attempt.
    async fn replay_restore(&mut self) -> Result<(), String> {
        let Some(restore) = self.restore.clone() else { return Ok(()) };
        for Replay { rev, req, files } in restore.restore().await {
            let id = RequestId(self.shared.next_id.fetch_add(1, Ordering::Relaxed));
            self.bump_rev(rev);
            let liveness = P::liveness(&req);
            let conn = self.conn.as_mut().unwrap();
            if let Err(e) = conn.send_request(id, P::lane(&req), rev, req.clone(), &files) {
                tracing::warn!(port = P::NAME, request = id.0, "restore request not sent: {e}");
                restore.failed(&req, &e);
                continue;
            }
            let mut due = Instant::now() + liveness_span(liveness);
            loop {
                let f = tokio::select! {
                    f = conn.link.rx.recv() => f,
                    s = wait_child(&mut conn.process) => return Err(format!("{s} during restore")),
                    _ = tokio::time::sleep_until(due) => return Err(format!("restore request {} timed out", id.0)),
                };
                match f {
                    Some(Ok(Frame::Reply { id: rid, result, .. })) if rid == id => {
                        if let Err(e) = result {
                            tracing::warn!(port = P::NAME, request = id.0, "restore request failed: {e}");
                            restore.failed(&req, &e);
                        }
                        break;
                    }
                    Some(Ok(Frame::Event { id: eid, event: Event::Progress { .. } })) if eid == id => {
                        if let Liveness::Watchdog(w) = liveness {
                            due = Instant::now() + w;
                        }
                    }
                    Some(Ok(_)) => {}
                    Some(Err(e)) => return Err(format!("link: {e} during restore")),
                    None => return Err("link closed during restore".into()),
                }
            }
        }
        Ok(())
    }

    /// Drain and exit: `Shutdown`, wait up to `grace` (delivering replies), then kill.
    async fn stop(&mut self, grace: Duration, why: &str) {
        self.set_state(AdapterState::Draining);
        if let Some(mut conn) = self.conn.take() {
            let _ = conn.link.tx.send(Frame::Shutdown);
            let until = Instant::now() + grace;
            loop {
                tokio::select! {
                    f = conn.link.rx.recv() => match f {
                        Some(Ok(f)) => self.on_frame(f),
                        _ => break,
                    },
                    _ = wait_child(&mut conn.process) => break,
                    _ = tokio::time::sleep_until(until) => break,
                }
            }
            kill(conn).await;
        }
        let why = format!("{} adapter stopped: {why}", P::NAME);
        self.end(why.clone());
        for (_, p) in self.pending.drain() {
            let _ = p.reply.send(Err(PortError::AdapterLost(why.clone())));
        }
        self.shared.pid.store(0, Ordering::Relaxed);
        self.set_state(AdapterState::Stopped);
    }
}

/// Binds the socket, spawns the adapter in its sandbox and waits for it to connect.
/// `pool`: the shared pool, which a macOS child inherits as an fd (`pool.rs`).
async fn spawn_process<P: PortDescriptor>(m: &LoadedManifest, pool: Option<&HostPool>, timeout: Duration) -> Result<Conn<P>, PortError> {
    const { assert!(crate::descriptor::valid_prefix(P::RESOURCE_PREFIX), "bad PortDescriptor::RESOURCE_PREFIX") };
    check_manifest::<P>(m)?;
    let mf = &m.manifest;
    let policy = crate::sandbox::Policy::for_manifest(P::RESOURCE_PREFIX, m);
    let name = link::socket_name(P::RESOURCE_PREFIX, P::NAME);
    let listener = bind_for::<P>(&name, policy.as_ref()).await?;
    let mut processes = mf.limits.processes;
    // Windows: a sandboxed adapter relaunches itself into its AppContainer, so the job holds
    // two processes (sandbox_windows.rs).
    if cfg!(windows) && policy.is_some() && processes > 0 {
        processes += 1;
    }
    let args = AdapterArgs {
        socket: name,
        parent: std::process::id(),
        #[cfg(unix)]
        grants: Some(spawn::GRANT_FD),
        #[cfg(not(unix))]
        grants: None,
        sandbox: policy.as_ref().map(crate::sandbox::Policy::encode),
        extra: mf.args.clone(),
    };
    let spec = spawn::SpawnSpec {
        label: mf.id.clone(),
        prefix: P::RESOURCE_PREFIX.to_string(),
        program: m.program_path(),
        args: args.to_args(),
        memory_mb: mf.limits.memory_mb,
        processes,
        declared_network: mf.declared.network,
        declared_folders: mf.declared.folders.clone(),
        grant_channel: cfg!(unix),
        #[cfg(all(unix, not(target_os = "linux")))]
        pool_fd: pool.map(|p| p.inherit().0),
        #[cfg(any(windows, target_os = "linux"))]
        pool_fd: None,
        sandboxed: true,
    };
    #[cfg(any(windows, target_os = "linux"))]
    let _ = pool;
    let mut sp = spawn::spawn(&spec).map_err(|e| PortError::AdapterLost(format!("spawn {}: {e}", spec.program.display())))?;
    let pid = sp.pid();
    let mut process = Some(sp);
    let accepted = tokio::select! {
        // Only the child we spawned may connect (archive issue #72); on Windows also its own child,
        // the AppContainer copy.
        r = tokio::time::timeout(timeout, listener.accept_if(|peer| is_adapter(pid, peer))) => match r {
            Ok(Ok(link)) => Ok(link),
            Ok(Err(LinkError::Preamble(e))) => Err(PortError::Unsupported(format!("{} adapter rejected: {e}", mf.id))),
            Ok(Err(e)) => Err(PortError::AdapterLost(format!("{} adapter did not connect: {e}", mf.id))),
            Err(_) => Err(PortError::AdapterLost(format!("{} adapter did not connect within {timeout:?}", mf.id))),
        },
        s = wait_child(&mut process) => Err(PortError::AdapterLost(format!("{} {s} before connecting", mf.id))),
    };
    sp = process.take().unwrap();
    let (link, peer) = match accepted {
        Ok(l) => l,
        Err(e) => {
            sp.kill().await;
            return Err(e);
        }
    };
    let mut conn = Conn::new(link);
    conn.peer = Some(peer);
    #[cfg(unix)]
    if let Some(g) = sp.grants.take() {
        match crate::grant::GrantTx::socket(g) {
            Ok(tx) => conn.link.grants = tx,
            Err(e) => {
                sp.kill().await;
                return Err(PortError::AdapterLost(format!("{} grant channel: {e}", mf.id)));
            }
        }
    }
    #[cfg(windows)]
    match spawn::ProcessHandle::open(peer) {
        Ok(h) => {
            conn.link.grants = crate::grant::GrantTx::Process(h.raw());
            conn.peer_handle = Some(h);
        }
        Err(e) => {
            sp.kill().await;
            return Err(PortError::AdapterLost(format!("{} adapter process {peer}: {e}", mf.id)));
        }
    }
    conn.process = Some(sp);
    Ok(conn)
}

/// Whether the link peer `peer` is the adapter spawned as `child`.
fn is_adapter(child: u32, peer: u32) -> bool {
    #[cfg(windows)]
    if peer != child {
        return spawn::parent_pid(peer) == Some(child);
    }
    peer == child
}

/// Binds the link. Windows with a sandbox: the pipe's DACL also admits the adapter's
/// AppContainer, with a low mandatory label so the container may write to it.
async fn bind_for<P: PortDescriptor>(name: &str, policy: Option<&crate::sandbox::Policy>) -> Result<link::Listener<P>, PortError> {
    let lost = |e: String| PortError::AdapterLost(format!("listen on {name}: {e}"));
    #[cfg(windows)]
    if let Some(p) = policy {
        let sid = crate::sandbox::appcontainer_sid(&p.container).map_err(|e| lost(format!("AppContainer profile: {e}")))?;
        return link::Listener::<P>::bind_for_container(name, &sid).await.map_err(|e| lost(e.to_string()));
    }
    let _ = policy;
    link::Listener::<P>::bind(name).await.map_err(|e| lost(e.to_string()))
}

#[cfg(test)]
mod tests {
    //! Fake adapters over `link::in_process`, driven by hand from plain threads.

    use super::*;
    use crate::descriptor::Version;
    use crate::link::AdapterLink;
    use crate::manifest::{Declared, Limits, Manifest};
    use postcard_schema::Schema;
    use serde::{Deserialize, Serialize};
    use std::sync::atomic::AtomicUsize;

    struct T;

    // Timing headroom. Fake adapters are plain threads that compete for the CPU with every
    // other test on a shared CI runner, and hosted macOS and Windows runners have been seen
    // to leave a thread unscheduled for well over 150 ms. So every span that makes the host
    // declare the adapter lost is far longer than any stall seen; the tests that prove a span
    // fires pay its full length once. Waits for state use conditions, not sleeps.
    /// `Work` deadline.
    const DEADLINE: Duration = Duration::from_secs(1);
    /// `Batch` watchdog.
    const WATCHDOG: Duration = Duration::from_secs(1);
    /// Missed pongs before the adapter counts as lost: 25 x 20 ms = 500 ms of silence.
    const PING_MISSES: u32 = 25;
    /// Upper bound for a condition that should hold within milliseconds.
    const PATIENCE: Duration = Duration::from_secs(10);

    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Schema)]
    enum Req {
        Work { n: u64, idem: bool },
        Batch { n: u64 },
        Restore { n: u64 },
    }

    impl PortDescriptor for T {
        const NAME: &'static str = "test";
        const RESOURCE_PREFIX: &'static str = "test";
        const VERSION: Version = Version { major: 2, minor: 1, patch: 0 };
        const WIRE_CONSTS: &'static [u64] = &[];
        type Request = Req;
        type Reply = u64;
        type Event = String;

        fn lane(req: &Req) -> Lane {
            match req {
                Req::Batch { .. } => Lane::Batch,
                _ => Lane::Interactive,
            }
        }
        fn liveness(req: &Req) -> Liveness {
            match req {
                Req::Work { .. } => Liveness::Deadline(DEADLINE),
                Req::Batch { .. } => Liveness::Watchdog(WATCHDOG),
                Req::Restore { .. } => Liveness::Deadline(Duration::from_secs(1)),
            }
        }
        fn idempotent(req: &Req) -> bool {
            match req {
                Req::Work { idem, .. } => *idem,
                Req::Batch { .. } => false,
                Req::Restore { .. } => true,
            }
        }
        fn coalesce_key(_: &Req) -> Option<u64> {
            None
        }
    }

    fn good_hello() -> Hello {
        Hello {
            wire_version: WIRE_VERSION,
            port: "test".into(),
            port_version: Version { major: 2, minor: 5, patch: 9 },
            adapter: "fake".into(),
            adapter_version: "0.0.1".into(),
            engine: "none".into(),
            engine_version: "0".into(),
            engine_licence: "GPL-3.0-or-later".into(),
            capabilities: vec!["test.cap".into()],
            max_concurrency: 1,
            manifest_id: "hadal.adapter.test".into(),
            manifest_hash: 42,
            pid: 0,
        }
    }

    type Tx = UnboundedSender<Frame<T>>;
    /// Log of what fakes saw, for order checks.
    type Log = Arc<Mutex<Vec<String>>>;

    fn note(log: &Log, s: impl Into<String>) {
        log.lock().unwrap().push(s.into());
    }

    /// Sends `hello` and returns the host's answer (Accept or Reject), `None` if the link closed.
    fn send_hello(link: &mut AdapterLink<T>, hello: Hello) -> Option<Frame<T>> {
        link.tx.send(Frame::Hello(hello)).ok()?;
        link.rx.blocking_recv()?.ok()
    }

    /// Answers pings; hands every other frame to `f`. Returns on link close, `Shutdown`, or when
    /// `f` returns false.
    fn serve(mut link: AdapterLink<T>, mut f: impl FnMut(&Tx, Frame<T>) -> bool) {
        while let Some(Ok(frame)) = link.rx.blocking_recv() {
            match frame {
                Frame::Ping { seq } => {
                    let _ = link.tx.send(Frame::Pong { seq });
                }
                Frame::Shutdown => {
                    let _ = f(&link.tx, Frame::Shutdown);
                    return;
                }
                other => {
                    if !f(&link.tx, other) {
                        return;
                    }
                }
            }
        }
    }

    /// Replies `Work{n}` and `Restore{n}` with `n * 2` at once, echoing the revision.
    fn answer(tx: &Tx, frame: Frame<T>) -> bool {
        if let Frame::Request { id, rev, body, .. } = frame {
            let n = match body {
                Req::Work { n, .. } | Req::Batch { n } | Req::Restore { n } => n,
            };
            let _ = tx.send(Frame::Reply { id, rev, result: Ok(n * 2) });
        }
        true
    }

    /// Keeps the link open, reading and ignoring everything (no pongs): a hung process.
    fn silent(mut link: AdapterLink<T>) {
        while let Some(Ok(_)) = link.rx.blocking_recv() {}
    }

    /// A launcher whose `n`th (re)start runs `script(n, adapter end)` on a fresh thread.
    fn fake(script: impl Fn(usize, AdapterLink<T>) + Send + Sync + 'static) -> Launcher<T> {
        let script = Arc::new(script);
        let n = Arc::new(AtomicUsize::new(0));
        Launcher::Fake(Arc::new(move || {
            let (host, adapter) = link::in_process::<T>();
            let (s, g) = (script.clone(), n.fetch_add(1, Ordering::SeqCst));
            std::thread::spawn(move || s(g, adapter));
            host
        }))
    }

    fn health() -> HealthConfig {
        HealthConfig { ping_every: Duration::from_millis(20), ping_misses: PING_MISSES, handshake_timeout: Duration::from_secs(5) }
    }

    fn policy(attempts: u32) -> RestartPolicy {
        RestartPolicy {
            attempts,
            backoff_initial: Duration::from_millis(5),
            backoff_max: Duration::from_millis(20),
            window: Duration::from_secs(60),
        }
    }

    async fn start(l: Launcher<T>, p: RestartPolicy, r: Option<Arc<dyn Restore<T>>>) -> Result<Client<T>, PortError> {
        start_with(l, None, p, health(), r).await
    }

    async fn wait_state(c: &Client<T>, s: AdapterState) {
        let mut rx = c.state();
        tokio::time::timeout(PATIENCE, rx.wait_for(|x| *x == s))
            .await
            .unwrap_or_else(|_| panic!("state {s:?} not reached; now {:?}", *c.state().borrow()))
            .unwrap();
    }

    fn work(n: u64, idem: bool) -> Req {
        Req::Work { n, idem }
    }

    fn opts() -> CallOptions<T> {
        CallOptions::default()
    }

    fn rev(doc: u64, rev: u64) -> CallOptions<T> {
        CallOptions { rev: Some(Revision { doc, rev }), ..CallOptions::default() }
    }

    // ---- handshake -------------------------------------------------------------------------

    #[tokio::test]
    async fn handshake_accepts_and_calls_work() {
        let c = start(
            fake(|_, mut l| {
                assert!(matches!(send_hello(&mut l, good_hello()), Some(Frame::Accept { pool: None })));
                serve(l, answer);
            }),
            policy(3),
            None,
        )
        .await
        .unwrap();
        assert_eq!(*c.state().borrow(), AdapterState::Ready);
        assert_eq!(c.hello(), Some(good_hello()));
        assert_eq!(c.pid(), None);
        assert_eq!(c.call(work(21, false), opts()).await, Ok(42));
        assert_eq!(c.call(Req::Batch { n: 1 }, opts()).await, Ok(2));
        let report = c.latency_report();
        assert_eq!(report.len(), 2, "{report:?}");
        assert!(report[0].starts_with("test Interactive: n=1 p50="), "{report:?}");
        assert!(report[1].starts_with("test Batch: n=1 "), "{report:?}");
        assert_eq!(c.restarts(), 0);
    }

    #[tokio::test]
    async fn handshake_rejects_each_mismatch() {
        type Mutate = Box<dyn Fn(&mut Hello) + Send + Sync>;
        let cases: Vec<(Mutate, &str)> = vec![
            (Box::new(|h| h.wire_version += 1), "wire version"),
            (Box::new(|h| h.port = "other".into()), "implements port \"other\""),
            (Box::new(|h| h.port_version.major = 3), "host needs major 2"),
            (Box::new(|h| h.port_version.major = 1), "host needs major 2"),
        ];
        for (mutate, want) in cases {
            let (got_tx, mut got_rx) = mpsc::unbounded_channel();
            let mut hello = good_hello();
            mutate(&mut hello);
            let l = fake(move |_, mut l| {
                let _ = got_tx.send(send_hello(&mut l, hello.clone()));
            });
            let Err(PortError::Unsupported(msg)) = start(l, policy(3), None).await else { panic!("{want}: not rejected") };
            assert!(msg.contains(want), "{msg}");
            match got_rx.recv().await.unwrap() {
                Some(Frame::Reject { reason }) => assert!(reason.contains(want), "{reason}"),
                _ => panic!("{want}: adapter did not get Reject"),
            }
        }
    }

    #[test]
    fn manifest_echo_is_checked() {
        let m = LoadedManifest {
            manifest: Manifest {
                format: 1,
                id: "hadal.adapter.test".into(),
                adapter: "fake".into(),
                port: "test".into(),
                port_version: "2.0.0".into(),
                engine: "none".into(),
                engine_licence: "GPL-3.0-or-later".into(),
                program: "fake".into(),
                args: vec![],
                limits: Limits { memory_mb: 64, processes: 1 },
                declared: Declared { network: false, folders: vec![], gpu: false },
            },
            hash: 42,
            dir: ".".into(),
        };
        assert_eq!(check_hello::<T>(&good_hello(), Some(&m), None), Ok(()));
        let mut h = good_hello();
        h.manifest_id = "other".into();
        assert!(check_hello::<T>(&h, Some(&m), None).unwrap_err().contains("manifest id"));
        let mut h = good_hello();
        h.manifest_hash = 43;
        assert!(check_hello::<T>(&h, Some(&m), None).unwrap_err().contains("stale or edited manifest"));
        // In process there is no manifest to echo.
        assert_eq!(check_hello::<T>(&h, None, None), Ok(()));
        // A spawned adapter must report its own pid (archive issue #72).
        let h = good_hello();
        assert_eq!(check_hello::<T>(&h, Some(&m), Some(h.pid)), Ok(()));
        assert!(check_hello::<T>(&h, Some(&m), Some(h.pid + 1)).unwrap_err().contains("host spawned pid"));
        // Pre-spawn: the manifest must be for this port and major.
        assert_eq!(check_manifest::<T>(&m), Ok(()));
        let mut bad = m.clone();
        bad.manifest.port_version = "3.0.0".into();
        assert!(matches!(check_manifest::<T>(&bad), Err(PortError::Unsupported(_))));
        bad.manifest.port = "stub".into();
        assert!(matches!(check_manifest::<T>(&bad), Err(PortError::Unsupported(_))));
    }

    #[tokio::test]
    async fn handshake_timeout_and_early_close_are_adapter_lost() {
        // A short handshake timeout is safe here: the adapter never says Hello.
        let short = HealthConfig { handshake_timeout: Duration::from_millis(300), ..health() };
        let t = Instant::now();
        let r = start_with(fake(|_, l| silent(l)), None, policy(3), short, None).await;
        assert!(matches!(r, Err(PortError::AdapterLost(ref m)) if m.contains("no Hello")), "{:?}", r.err());
        assert!(t.elapsed() >= Duration::from_millis(300));
        let r = start(fake(|_, l| drop(l)), policy(3), None).await;
        assert!(matches!(r, Err(PortError::AdapterLost(ref m)) if m.contains("before Hello")), "{:?}", r.err());
        let r = start(
            fake(|_, l| {
                let _ = l.tx.send(Frame::Pong { seq: 1 });
                silent(l);
            }),
            policy(3),
            None,
        )
        .await;
        assert!(matches!(r, Err(PortError::Unsupported(ref m)) if m.contains("expected Hello, got Pong")), "{:?}", r.err());
    }

    // ---- health ----------------------------------------------------------------------------

    #[tokio::test]
    async fn ping_loss_marks_lost_and_restarts() {
        let c = start(
            fake(|g, mut l| {
                send_hello(&mut l, good_hello());
                if g == 0 { silent(l) } else { serve(l, answer) }
            }),
            policy(3),
            None,
        )
        .await
        .unwrap();
        let mut states = c.state();
        // PING_MISSES misses at 20 ms: lost after about 500 ms.
        tokio::time::timeout(PATIENCE, states.wait_for(|s| *s != AdapterState::Ready)).await.unwrap().unwrap();
        wait_state(&c, AdapterState::Ready).await;
        assert_eq!(c.restarts(), 1);
        assert_eq!(c.call(work(5, false), opts()).await, Ok(10));
        // The new adapter answers pings: no further restarts over several ping intervals.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(c.restarts(), 1);
    }

    #[tokio::test]
    async fn crash_detected_by_link_close() {
        let c = start(
            fake(|g, mut l| {
                send_hello(&mut l, good_hello());
                serve(l, move |tx, f| if g == 0 && matches!(f, Frame::Request { .. }) { false } else { answer(tx, f) });
            }),
            policy(3),
            None,
        )
        .await
        .unwrap();
        let r = c.call(work(1, false), opts()).await;
        assert!(matches!(r, Err(PortError::AdapterLost(ref m)) if m.contains("link")), "{r:?}");
        wait_state(&c, AdapterState::Ready).await;
        assert_eq!(c.call(work(1, false), opts()).await, Ok(2));
        assert_eq!(c.restarts(), 1);
    }

    /// Generation 0 hangs on `Work` but keeps answering pings (engine stuck, process fine).
    fn hang_first_gen(log: Log) -> Launcher<T> {
        fake(move |g, mut l| {
            send_hello(&mut l, good_hello());
            let log = log.clone();
            serve(l, move |tx, f| {
                if let Frame::Request { body, .. } = &f {
                    note(&log, format!("{g}:{body:?}"));
                    if g == 0 && matches!(body, Req::Work { .. }) {
                        return true;
                    }
                }
                answer(tx, f)
            });
        })
    }

    #[tokio::test]
    async fn deadline_kills_restarts_and_fails_non_idempotent() {
        let log = Log::default();
        let c = start(hang_first_gen(log.clone()), policy(3), None).await.unwrap();
        let t = Instant::now();
        let r = c.call(work(3, false), opts()).await;
        assert!(matches!(r, Err(PortError::AdapterLost(ref m)) if m.contains("deadline")), "{r:?}");
        assert!(t.elapsed() >= DEADLINE && t.elapsed() < DEADLINE + PATIENCE, "{:?}", t.elapsed());
        wait_state(&c, AdapterState::Ready).await;
        assert_eq!(c.restarts(), 1);
        assert_eq!(c.call(work(3, false), opts()).await, Ok(6));
        assert_eq!(*log.lock().unwrap(), ["0:Work { n: 3, idem: false }", "1:Work { n: 3, idem: false }"]);
    }

    struct Docs(Log);

    impl Restore<T> for Docs {
        fn failed(&self, req: &Req, error: &PortError) {
            note(&self.0, format!("failed {req:?}: {error}"));
        }

        fn restore(&self) -> BoxFuture<'_, Vec<Replay<T>>> {
            note(&self.0, "restore hook");
            Box::pin(async {
                vec![
                    Replay { rev: Some(Revision { doc: 1, rev: 9 }), req: Req::Restore { n: 1 }, files: vec![] },
                    Replay { rev: None, req: Req::Restore { n: 2 }, files: vec![] },
                ]
            })
        }
    }

    #[tokio::test]
    async fn deadline_retries_idempotent_after_restore_replay() {
        let log = Log::default();
        let c = start(hang_first_gen(log.clone()), policy(3), Some(Arc::new(Docs(log.clone())))).await.unwrap();
        assert_eq!(c.call(work(4, true), opts()).await, Ok(8));
        assert_eq!(c.restarts(), 1);
        assert_eq!(
            *log.lock().unwrap(),
            ["0:Work { n: 4, idem: true }", "restore hook", "1:Restore { n: 1 }", "1:Restore { n: 2 }", "1:Work { n: 4, idem: true }"]
        );
    }

    /// A replay the adapter refuses goes to the hook's `failed`; the restart still completes
    /// and later calls work.
    #[tokio::test]
    async fn refused_restore_replay_reaches_the_hook() {
        let log = Log::default();
        let l = log.clone();
        let launcher = fake(move |g, mut link| {
            send_hello(&mut link, good_hello());
            let log = l.clone();
            serve(link, move |tx, f| {
                if let Frame::Request { id, rev, body, .. } = &f {
                    note(&log, format!("{g}:{body:?}"));
                    match body {
                        Req::Work { .. } if g == 0 => return true,
                        Req::Restore { n: 2 } => {
                            let _ = tx.send(Frame::Reply { id: *id, rev: *rev, result: Err(PortError::EngineError("gone".into())) });
                            return true;
                        }
                        _ => {}
                    }
                }
                answer(tx, f)
            });
        });
        let c = start(launcher, policy(3), Some(Arc::new(Docs(log.clone())))).await.unwrap();
        assert_eq!(c.call(work(4, true), opts()).await, Ok(8));
        assert_eq!(c.restarts(), 1);
        let log = log.lock().unwrap().clone();
        assert!(log.contains(&"failed Restore { n: 2 }: engine error: gone".to_string()), "{log:?}");
        assert!(!log.iter().any(|l| l.starts_with("failed Restore { n: 1 }")), "{log:?}");
    }

    #[tokio::test]
    async fn retried_request_is_retried_only_once() {
        // Every generation hangs on Work: the retry is lost too and then fails.
        let c = start(
            fake(|_, mut l| {
                send_hello(&mut l, good_hello());
                serve(l, |tx, f| if matches!(f, Frame::Request { body: Req::Work { .. }, .. }) { true } else { answer(tx, f) });
            }),
            policy(5),
            None,
        )
        .await
        .unwrap();
        let r = c.call(work(1, true), opts()).await;
        assert!(matches!(r, Err(PortError::AdapterLost(_))), "{r:?}");
        wait_state(&c, AdapterState::Ready).await;
        assert_eq!(c.restarts(), 2);
    }

    #[tokio::test]
    async fn watchdog_is_reset_by_progress() {
        let c = start(
            fake(|_, mut l| {
                send_hello(&mut l, good_hello());
                serve(l, |tx, f| {
                    if let Frame::Request { id, rev, body: Req::Batch { n }, .. } = f {
                        // Work for 1.5 x the watchdog, progress every 25 ms. A tick has 40x
                        // headroom against the watchdog: with 150 ms (6x) a stalled runner
                        // thread still missed it on macOS.
                        let tx = tx.clone();
                        std::thread::spawn(move || {
                            let tick = Duration::from_millis(25);
                            let ticks = (WATCHDOG.as_millis() * 3 / 2 / tick.as_millis()) as u64;
                            for i in 0..ticks {
                                std::thread::sleep(tick);
                                if n > 0 {
                                    let _ = tx.send(Frame::Event { id, event: Event::Progress { done: i, total: ticks } });
                                }
                            }
                            let _ = tx.send(Frame::Event { id, event: Event::Port("done".into()) });
                            let _ = tx.send(Frame::Reply { id, rev, result: Ok(n) });
                        });
                        return true;
                    }
                    answer(tx, f)
                });
            }),
            policy(3),
            None,
        )
        .await
        .unwrap();
        let (etx, mut erx) = mpsc::unbounded_channel();
        let r = c.call(Req::Batch { n: 7 }, CallOptions { events: Some(etx), ..CallOptions::default() }).await;
        assert_eq!(r, Ok(7));
        assert_eq!(c.restarts(), 0);
        let mut progress = 0;
        let mut port = vec![];
        while let Ok(e) = erx.try_recv() {
            match e {
                Event::Progress { .. } => progress += 1,
                Event::Port(s) => port.push(s),
            }
        }
        assert_eq!((progress, port), (60, vec!["done".to_string()]));
        // Same work with no progress events: the watchdog fires.
        let r = c.call(Req::Batch { n: 0 }, opts()).await;
        assert!(matches!(r, Err(PortError::AdapterLost(ref m)) if m.contains("no progress")), "{r:?}");
        wait_state(&c, AdapterState::Ready).await;
        assert_eq!(c.restarts(), 1);
    }

    // ---- restart policy --------------------------------------------------------------------

    #[tokio::test]
    async fn restarts_exhausted_gives_unavailable_and_adapter_lost() {
        let c = start(
            fake(|g, mut l| {
                if g > 0 {
                    return; // every restart dies before Hello
                }
                send_hello(&mut l, good_hello());
                serve(l, |_, f| !matches!(f, Frame::Request { .. }));
            }),
            policy(2),
            None,
        )
        .await
        .unwrap();
        let r = c.call(work(1, true), opts()).await;
        assert!(matches!(r, Err(PortError::AdapterLost(ref m)) if m.contains("restarts exhausted")), "{r:?}");
        wait_state(&c, AdapterState::Unavailable).await;
        assert_eq!(c.restarts(), 2);
        assert!(c.ended().is_some_and(|why| why.contains("restarts exhausted")));
        let r = c.call(work(1, false), opts()).await;
        assert!(matches!(r, Err(PortError::AdapterLost(ref m)) if m.contains("restarts exhausted")), "{r:?}");
        // Shutdown after the end returns at once, not after the 60 s grace.
        tokio::time::timeout(PATIENCE, c.shutdown(Duration::from_secs(60))).await.unwrap();
    }

    #[tokio::test]
    async fn backoff_is_exponential_and_capped() {
        let p = RestartPolicy {
            attempts: 9,
            backoff_initial: Duration::from_millis(100),
            backoff_max: Duration::from_millis(500),
            window: Duration::from_secs(1),
        };
        let got: Vec<u64> = (0..5).map(|a| backoff(&p, a).as_millis() as u64).collect();
        assert_eq!(got, [100, 200, 400, 500, 500]);
        assert_eq!(backoff(&p, 40), Duration::from_millis(500));
    }

    #[tokio::test]
    async fn attempts_reset_after_quiet_window() {
        // Work{n: 0} crashes the adapter (drops the link).
        let crashy = || {
            fake(|_, mut l| {
                send_hello(&mut l, good_hello());
                serve(l, |tx, f| if matches!(f, Frame::Request { body: Req::Work { n: 0, .. }, .. }) { false } else { answer(tx, f) });
            })
        };
        // The window must outlast a restart and a call on a slow runner, or the third loss
        // below lands outside it and the attempt is granted again.
        let window = Duration::from_secs(1);
        let p = RestartPolicy { window, ..policy(1) };
        let c = start(crashy(), p, None).await.unwrap();
        assert!(c.call(work(0, false), opts()).await.is_err());
        wait_state(&c, AdapterState::Ready).await;
        // The loss was before Ready, so sleeping a full window is enough.
        tokio::time::sleep(window).await;
        // Quiet for longer than the window: allowed one more restart.
        assert!(c.call(work(0, false), opts()).await.is_err());
        wait_state(&c, AdapterState::Ready).await;
        assert_eq!(c.restarts(), 2);
        // A loss inside the window with the single attempt spent: unavailable.
        assert!(c.call(work(0, false), opts()).await.is_err());
        wait_state(&c, AdapterState::Unavailable).await;
        assert_eq!(c.restarts(), 2);
    }

    // ---- revisions and cancel --------------------------------------------------------------

    #[tokio::test]
    async fn stale_reply_is_dropped_as_cancelled() {
        let c = start(
            fake(|_, mut l| {
                send_hello(&mut l, good_hello());
                let mut held: Option<Frame<T>> = None;
                serve(l, move |tx, f| {
                    if let Frame::Request { id, rev, body: Req::Work { n, .. }, .. } = f {
                        let reply = Frame::Reply { id, rev, result: Ok(n) };
                        // Hold the first reply until the second request, then send them newest first.
                        match held.take() {
                            None => held = Some(reply),
                            Some(old) => {
                                let _ = tx.send(reply);
                                let _ = tx.send(old);
                            }
                        }
                    }
                    true
                });
            }),
            policy(3),
            None,
        )
        .await
        .unwrap();
        let (_, a) = c.start_call(work(1, false), rev(7, 1));
        let (_, b) = c.start_call(work(2, false), rev(7, 2));
        assert_eq!(b.await, Ok(2));
        assert_eq!(a.await, Err(PortError::Cancelled));
        // Another document is unaffected; a request without revision is never stale.
        let (_, x) = c.start_call(work(3, false), rev(8, 1));
        let (_, y) = c.start_call(work(4, false), opts());
        assert_eq!((y.await, x.await), (Ok(4), Ok(3)));
    }

    #[tokio::test]
    async fn cancel_sends_cancel_frame() {
        let (seen_tx, mut seen_rx) = mpsc::unbounded_channel();
        let c = start(
            fake(move |_, mut l| {
                send_hello(&mut l, good_hello());
                let seen = seen_tx.clone();
                serve(l, move |tx, f| {
                    if let Frame::Cancel { id } = f {
                        let _ = seen.send(id);
                        let _ = tx.send(Frame::Reply { id, rev: None, result: Err(PortError::Cancelled) });
                    }
                    true // requests are left running until cancelled
                });
            }),
            policy(3),
            None,
        )
        .await
        .unwrap();
        let (id, fut) = c.start_call(work(1, false), opts());
        let call = tokio::spawn(fut);
        wait_state(&c, AdapterState::Busy).await;
        c.cancel(id);
        assert_eq!(call.await.unwrap(), Err(PortError::Cancelled));
        assert_eq!(seen_rx.recv().await, Some(id));
        assert_eq!(*c.state().borrow(), AdapterState::Ready);
        // Unknown ids are ignored.
        c.cancel(RequestId(999_999));
        assert_eq!(c.restarts(), 0);
    }

    // ---- shutdown --------------------------------------------------------------------------

    #[tokio::test]
    async fn shutdown_drains_and_stops() {
        let log = Log::default();
        let l2 = log.clone();
        let c = start(
            fake(move |_, mut l| {
                send_hello(&mut l, good_hello());
                let log = l2.clone();
                serve(l, move |tx, f| {
                    if matches!(f, Frame::Shutdown) {
                        note(&log, "shutdown");
                    }
                    answer(tx, f)
                });
            }),
            policy(3),
            None,
        )
        .await
        .unwrap();
        assert_eq!(c.call(work(1, false), opts()).await, Ok(2));
        let t = Instant::now();
        c.shutdown(Duration::from_secs(60)).await;
        assert!(t.elapsed() < PATIENCE, "did not notice the adapter exit; waited out the grace");
        assert_eq!(*c.state().borrow(), AdapterState::Stopped);
        assert_eq!(*log.lock().unwrap(), ["shutdown"]);
        let r = c.call(work(1, false), opts()).await;
        assert!(matches!(r, Err(PortError::AdapterLost(ref m)) if m.contains("stopped")), "{r:?}");
    }

    #[tokio::test]
    async fn shutdown_kills_after_grace() {
        let c = start(
            fake(|_, mut l| {
                send_hello(&mut l, good_hello());
                // Answers pings but ignores Shutdown and keeps the link open.
                while let Some(Ok(f)) = l.rx.blocking_recv() {
                    if let Frame::Ping { seq } = f {
                        let _ = l.tx.send(Frame::Pong { seq });
                    }
                }
            }),
            policy(3),
            None,
        )
        .await
        .unwrap();
        let t = Instant::now();
        c.shutdown(Duration::from_millis(100)).await;
        assert!(t.elapsed() >= Duration::from_millis(100));
        assert_eq!(*c.state().borrow(), AdapterState::Stopped);
    }
}
