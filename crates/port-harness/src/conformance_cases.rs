// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The shared cases (3.9). Each one starts its own adapters from the [`Env`] it gets.

use super::{Case, CaseKind, Env, Fixtures, Outcome, SHUTDOWN_GRACE, Session, start_session, test_restart_policy};
use crate::BoxFuture;
use crate::adapter::{AdapterArgs, Handler, RequestCtx};
use crate::descriptor::PortDescriptor;
use crate::error::PortError;
use crate::link::{self, HostLink, LinkError, Listener};
use crate::supervisor::{CallOptions, Client, HealthConfig, Launch, Supervisor};
use crate::wire::{Frame, Hello, RequestId, Revision};
use std::sync::Arc;
use std::time::{Duration, Instant};

type Body<P> = for<'a> fn(&'a dyn Fixtures<P>, &'a Env<P>) -> BoxFuture<'a, Outcome>;

struct Shared<P: PortDescriptor> {
    name: &'static str,
    kind: CaseKind,
    process_only: bool,
    fixtures: Arc<dyn Fixtures<P>>,
    body: Body<P>,
}

impl<P: PortDescriptor> Case<P> for Shared<P> {
    fn name(&self) -> &str {
        self.name
    }
    fn kind(&self) -> CaseKind {
        self.kind
    }
    fn process_only(&self) -> bool {
        self.process_only
    }
    fn run<'a>(&'a self, env: &'a Env<P>) -> BoxFuture<'a, Outcome> {
        (self.body)(self.fixtures.as_ref(), env)
    }
}

pub(super) fn all<P: PortDescriptor>(fixtures: Arc<dyn Fixtures<P>>) -> Vec<Box<dyn Case<P>>> {
    use CaseKind::*;
    let table: [(&'static str, CaseKind, bool, Body<P>); 10] = [
        ("handshake accepted", Protocol, false, handshake::<P>),
        ("major version mismatch rejected", Protocol, false, wrong_major::<P>),
        ("unknown message answered InvalidRequest", Protocol, false, unknown_message::<P>),
        ("cancel mid-operation", Protocol, false, cancel::<P>),
        ("stale revision dropped", Protocol, false, stale_revision::<P>),
        ("kill mid-write leaves committed tiles intact", Robustness, true, kill_mid_write::<P>),
        ("write to a read lease faults, tile intact", Robustness, true, write_read_lease::<P>),
        ("malformed input gives EngineError", Robustness, false, malformed::<P>),
        ("deadline exceeded gives AdapterLost and restart", Robustness, false, deadline::<P>),
        ("1000 small round trips", Performance, false, round_trips::<P>),
    ];
    table
        .into_iter()
        .map(|(name, kind, process_only, body)| {
            Box::new(Shared { name, kind, process_only, fixtures: fixtures.clone(), body }) as Box<dyn Case<P>>
        })
        .collect()
}

/// Runs `f` against a fresh session and always shuts it down.
macro_rules! with_session {
    ($env:expr, $fx:expr, |$s:ident| $body:block) => {{
        let $s = start_session($env, $fx).await?;
        let r: Result<(), String> = async { $body }.await;
        $s.close().await;
        r
    }};
}

fn handshake<'a, P: PortDescriptor>(fx: &'a dyn Fixtures<P>, env: &'a Env<P>) -> BoxFuture<'a, Outcome> {
    Box::pin(async move {
        Outcome::from_result(
            async {
                with_session!(env, fx, |s| {
                    let hello = s.client.hello().ok_or("no handshake recorded after start")?;
                    check_hello::<P>(&hello)
                })
            }
            .await,
        )
    })
}

fn check_hello<P: PortDescriptor>(hello: &Hello) -> Result<(), String> {
    if hello.port != P::NAME {
        return Err(format!("hello names port {:?}, expected {:?}", hello.port, P::NAME));
    }
    if hello.port_version.major != P::VERSION.major {
        return Err(format!("hello reports major {}, expected {}", hello.port_version.major, P::VERSION.major));
    }
    Ok(())
}

fn wrong_major<'a, P: PortDescriptor>(fx: &'a dyn Fixtures<P>, env: &'a Env<P>) -> BoxFuture<'a, Outcome> {
    Box::pin(async move {
        let started =
            Supervisor::start(fx.wrong_major_launch(env.transport), None, test_restart_policy(), HealthConfig::default(), None).await;
        Outcome::from_result(match started {
            Ok(c) => {
                c.shutdown(SHUTDOWN_GRACE).await;
                Err("an adapter reporting the wrong port major was accepted".into())
            }
            Err(e) => {
                let msg = e.to_string();
                let lower = msg.to_lowercase();
                if lower.contains("major") || lower.contains("version") {
                    Ok(())
                } else {
                    Err(format!("rejected, but the error does not say why (no \"major\" or \"version\"): {msg}"))
                }
            }
        })
    })
}

/// Drives a raw link (no supervisor): the `Client` cannot send `Frame::Unknown`.
fn unknown_message<'a, P: PortDescriptor>(fx: &'a dyn Fixtures<P>, env: &'a Env<P>) -> BoxFuture<'a, Outcome> {
    Box::pin(async move { Outcome::from_result(unknown_message_inner(fx, env).await) })
}

async fn unknown_message_inner<P: PortDescriptor>(fx: &dyn Fixtures<P>, env: &Env<P>) -> Result<(), String> {
    let mut raw = RawAdapter::connect((env.launch)()).await?;
    let r = async {
        let hello = match raw.recv().await? {
            Frame::Hello(h) => h,
            other => return Err(format!("expected Hello first, got {}", frame_name(&other))),
        };
        check_hello::<P>(&hello)?;
        raw.send(Frame::Accept { pool: None })?;

        let unknown = RequestId(u64::MAX - 1);
        raw.send(Frame::Unknown { id: unknown })?;
        match raw.reply_for(unknown).await? {
            Err(PortError::InvalidRequest(_)) => {}
            other => return Err(format!("unknown frame answered {other:?}, expected InvalidRequest")),
        }

        let q = fx.quick_request();
        let id = RequestId(u64::MAX - 2);
        raw.send(Frame::Request { id, lane: P::lane(&q), rev: None, body: q, files: vec![] })?;
        match raw.reply_for(id).await? {
            Ok(_) => Ok(()),
            Err(e) => Err(format!("adapter did not keep going after the unknown frame: {e}")),
        }
    }
    .await;
    raw.close().await;
    r
}

fn cancel<'a, P: PortDescriptor>(fx: &'a dyn Fixtures<P>, env: &'a Env<P>) -> BoxFuture<'a, Outcome> {
    Box::pin(async move {
        Outcome::from_result(
            async {
                with_session!(env, fx, |s| {
                    let (id, fut) = s.client.start_call(fx.slow_request(), CallOptions::default());
                    let call = tokio::spawn(fut);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    s.client.cancel(id);
                    match tokio::time::timeout(Duration::from_secs(10), call).await {
                        Ok(Ok(Err(PortError::Cancelled))) => Ok(()),
                        Ok(Ok(other)) => Err(format!("cancelled call returned {other:?}, expected Cancelled")),
                        Ok(Err(join)) => Err(format!("call task failed: {join}")),
                        Err(_) => Err("cancelled call did not return within 10 s".into()),
                    }
                })
            }
            .await,
        )
    })
}

fn stale_revision<'a, P: PortDescriptor>(fx: &'a dyn Fixtures<P>, env: &'a Env<P>) -> BoxFuture<'a, Outcome> {
    Box::pin(async move {
        Outcome::from_result(
            async {
                with_session!(env, fx, |s| {
                    let doc = 0x5717_e000;
                    let older_opts = CallOptions { rev: Some(Revision { doc, rev: 1 }), ..CallOptions::default() };
                    let (_, older) = s.client.start_call(fx.slow_request(), older_opts);
                    let older = tokio::spawn(older);
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    let newer_opts = CallOptions { rev: Some(Revision { doc, rev: 2 }), ..CallOptions::default() };
                    let newer = s.client.call(fx.slow_request(), newer_opts).await;
                    let older = tokio::time::timeout(Duration::from_secs(10), older).await;
                    match older {
                        Ok(Ok(Err(PortError::Cancelled))) => {}
                        Ok(Ok(other)) => return Err(format!("older revision returned {other:?}, expected Cancelled")),
                        Ok(Err(join)) => return Err(format!("older call task failed: {join}")),
                        Err(_) => return Err("older call did not return within 10 s".into()),
                    }
                    newer.map(|_| ()).map_err(|e| format!("newer revision failed: {e}"))
                })
            }
            .await,
        )
    })
}

/// Commits tiles and copies their bytes, for comparison after the adapter is broken.
async fn snapshot<P: PortDescriptor>(fx: &dyn Fixtures<P>, s: &Session<P>) -> Result<Vec<(crate::pool::Lease, Vec<u8>)>, String> {
    let pool = s.pool.as_ref().ok_or("fixtures give no pool; the port must provide one for this case")?;
    let leases = fx.commit_tiles(s).await.map_err(|e| format!("commit tiles: {e}"))?;
    if leases.is_empty() {
        return Err("commit_tiles returned no leases".into());
    }
    leases.into_iter().map(|l| pool.read(l).map(|b| (l, b)).map_err(|e| format!("read committed tile: {e}"))).collect()
}

/// Committed memory is compared byte for byte: this checks integrity, not engine output.
fn check_intact<P: PortDescriptor>(s: &Session<P>, before: &[(crate::pool::Lease, Vec<u8>)]) -> Result<(), String> {
    let pool = s.pool.as_ref().expect("checked in snapshot");
    for (lease, bytes) in before {
        if !pool.is_current(*lease) {
            return Err(format!("committed lease {lease:?} went stale"));
        }
        let now = pool.read(*lease).map_err(|e| format!("read committed tile after: {e}"))?;
        if &now != bytes {
            let diff = now.iter().zip(bytes).filter(|(a, b)| a != b).count();
            return Err(format!("committed tile {lease:?} changed: {diff} bytes differ"));
        }
    }
    Ok(())
}

async fn wait_restarts<P: PortDescriptor>(c: &Client<P>, more_than: u32, within: Duration) -> Result<(), String> {
    let t0 = Instant::now();
    while c.restarts() <= more_than {
        if t0.elapsed() > within {
            return Err(format!("no restart within {} s (restarts = {})", within.as_secs(), c.restarts()));
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(())
}

async fn still_answers<P: PortDescriptor>(fx: &dyn Fixtures<P>, c: &Client<P>) -> Result<(), String> {
    c.call(fx.quick_request(), CallOptions::default()).await.map(|_| ()).map_err(|e| format!("adapter does not answer afterwards: {e}"))
}

fn kill_mid_write<'a, P: PortDescriptor>(fx: &'a dyn Fixtures<P>, env: &'a Env<P>) -> BoxFuture<'a, Outcome> {
    Box::pin(async move {
        Outcome::from_result(
            async {
                with_session!(env, fx, |s| {
                    let before = snapshot(fx, &s).await?;
                    let restarts = s.client.restarts();
                    match s.client.call(fx.crash_request(), CallOptions::default()).await {
                        Err(PortError::AdapterLost(_)) => {}
                        other => return Err(format!("crash request returned {other:?}, expected AdapterLost")),
                    }
                    check_intact(&s, &before)?;
                    wait_restarts(&s.client, restarts, Duration::from_secs(10)).await?;
                    still_answers(fx, &s.client).await?;
                    check_intact(&s, &before)
                })
            }
            .await,
        )
    })
}

fn write_read_lease<'a, P: PortDescriptor>(fx: &'a dyn Fixtures<P>, env: &'a Env<P>) -> BoxFuture<'a, Outcome> {
    Box::pin(async move {
        Outcome::from_result(
            async {
                with_session!(env, fx, |s| {
                    let before = snapshot(fx, &s).await?;
                    let target = before[0].0;
                    match s.client.call(fx.write_read_lease_request(target), CallOptions::default()).await {
                        Err(PortError::AdapterLost(_)) => {}
                        other => {
                            return Err(format!("write through a read lease returned {other:?}, expected AdapterLost (a fault)"));
                        }
                    }
                    check_intact(&s, &before)
                })
            }
            .await,
        )
    })
}

fn malformed<'a, P: PortDescriptor>(fx: &'a dyn Fixtures<P>, env: &'a Env<P>) -> BoxFuture<'a, Outcome> {
    Box::pin(async move {
        Outcome::from_result(
            async {
                with_session!(env, fx, |s| {
                    let (req, files) = fx.malformed_request();
                    match s.client.call(req, CallOptions { files, ..CallOptions::default() }).await {
                        Err(PortError::EngineError(_)) => {}
                        other => return Err(format!("malformed input returned {other:?}, expected EngineError")),
                    }
                    still_answers(fx, &s.client).await?;
                    match s.client.restarts() {
                        0 => Ok(()),
                        n => Err(format!("malformed input cost {n} restart(s); it must not crash the adapter")),
                    }
                })
            }
            .await,
        )
    })
}

fn deadline<'a, P: PortDescriptor>(fx: &'a dyn Fixtures<P>, env: &'a Env<P>) -> BoxFuture<'a, Outcome> {
    Box::pin(async move {
        Outcome::from_result(
            async {
                with_session!(env, fx, |s| {
                    let req = fx.hang_request();
                    let idempotent = P::idempotent(&req);
                    let restarts = s.client.restarts();
                    match s.client.call(req, CallOptions::default()).await {
                        Err(PortError::AdapterLost(_)) => {}
                        Ok(_) if idempotent => {}
                        other => {
                            let want = if idempotent { "AdapterLost or a successful retry" } else { "AdapterLost" };
                            return Err(format!("hung request returned {other:?}, expected {want}"));
                        }
                    }
                    wait_restarts(&s.client, restarts, Duration::from_secs(10)).await?;
                    still_answers(fx, &s.client).await
                })
            }
            .await,
        )
    })
}

const ROUND_TRIPS: usize = 1000;

fn round_trips<'a, P: PortDescriptor>(fx: &'a dyn Fixtures<P>, env: &'a Env<P>) -> BoxFuture<'a, Outcome> {
    Box::pin(async move {
        let s = match start_session(env, fx).await {
            Ok(s) => s,
            Err(e) => return Outcome::Fail(e),
        };
        let r = async {
            for _ in 0..20 {
                still_answers(fx, &s.client).await?;
            }
            let mut times = Vec::with_capacity(ROUND_TRIPS);
            for i in 0..ROUND_TRIPS {
                let t0 = Instant::now();
                s.client.call(fx.quick_request(), CallOptions::default()).await.map_err(|e| format!("round trip {i}: {e}"))?;
                times.push(t0.elapsed());
            }
            Ok::<_, String>(summarize(&mut times))
        }
        .await;
        s.close().await;
        match r {
            Ok(text) => Outcome::Measured(text),
            Err(e) => Outcome::Fail(e),
        }
    })
}

/// `1000 round trips: p50 X us, p99 Y us, max Z us`.
pub(super) fn summarize(times: &mut [Duration]) -> String {
    times.sort();
    let n = times.len();
    if n == 0 {
        return "0 round trips".into();
    }
    let at = |q: usize| times[((n * q) / 100).min(n - 1)].as_micros();
    format!("{n} round trips: p50 {} us, p99 {} us, max {} us", at(50), at(99), times[n - 1].as_micros())
}

/// An adapter reached over a link without the supervisor, for frames the `Client` never sends.
struct RawAdapter<P: PortDescriptor> {
    link: HostLink<P>,
    child: Option<tokio::process::Child>,
    // Kept alive until the adapter has connected and the case is done.
    _listener: Option<Listener<P>>,
    thread: Option<std::thread::JoinHandle<Result<(), String>>>,
}

const RAW_WAIT: Duration = Duration::from_secs(5);

impl<P: PortDescriptor> RawAdapter<P> {
    async fn connect(launch: Launch<P>) -> Result<RawAdapter<P>, String> {
        match launch {
            Launch::InProcess(factory) => {
                let (host, adapter) = link::in_process::<P>();
                let handler = BoxedHandler(factory());
                let thread = std::thread::spawn(move || crate::adapter::serve(adapter, handler));
                Ok(RawAdapter { link: host, child: None, _listener: None, thread: Some(thread) })
            }
            Launch::Process(manifest) => {
                let name = link::socket_name(P::NAME);
                let listener = Listener::<P>::bind(&name).await.map_err(|e| format!("bind {name}: {e}"))?;
                let args =
                    AdapterArgs { socket: name, parent: std::process::id(), extra: manifest.manifest.args.clone(), ..Default::default() };
                let mut child = tokio::process::Command::new(manifest.program_path())
                    .args(args.to_args())
                    .stdin(std::process::Stdio::null())
                    .kill_on_drop(true)
                    .spawn()
                    .map_err(|e| format!("spawn {}: {e}", manifest.program_path().display()))?;
                let link = match tokio::time::timeout(RAW_WAIT, listener.accept()).await {
                    Ok(Ok(l)) => l,
                    Ok(Err(e)) => {
                        let _ = child.kill().await;
                        return Err(format!("accept: {e}"));
                    }
                    Err(_) => {
                        let _ = child.kill().await;
                        return Err("adapter did not connect within 5 s".into());
                    }
                };
                Ok(RawAdapter { link, child: Some(child), _listener: Some(listener), thread: None })
            }
        }
    }

    fn send(&self, f: Frame<P>) -> Result<(), String> {
        self.link.tx.send(f).map_err(|_| "link closed while sending".to_string())
    }

    /// Next frame other than `Ping`, `Pong` and `Event`.
    async fn recv(&mut self) -> Result<Frame<P>, String> {
        loop {
            let f = match tokio::time::timeout(RAW_WAIT, self.link.rx.recv()).await {
                Err(_) => return Err("no frame from the adapter within 5 s".into()),
                Ok(None) => return Err(LinkError::Closed.to_string()),
                Ok(Some(Err(e))) => return Err(format!("link: {e}")),
                Ok(Some(Ok(f))) => f,
            };
            match f {
                Frame::Ping { seq } => {
                    let _ = self.link.tx.send(Frame::Pong { seq });
                }
                Frame::Pong { .. } | Frame::Event { .. } => {}
                other => return Ok(other),
            }
        }
    }

    async fn reply_for(&mut self, id: RequestId) -> Result<Result<P::Reply, PortError>, String> {
        loop {
            match self.recv().await? {
                Frame::Reply { id: got, result, .. } if got == id => return Ok(result),
                Frame::Reply { .. } => {}
                other => return Err(format!("expected a reply, got {}", frame_name(&other))),
            }
        }
    }

    async fn close(mut self) {
        let _ = self.link.tx.send(Frame::Shutdown);
        if let Some(mut child) = self.child.take()
            && tokio::time::timeout(SHUTDOWN_GRACE, child.wait()).await.is_err()
        {
            let _ = child.kill().await;
        }
        if let Some(t) = self.thread.take() {
            // The in-process adapter exits on Shutdown; do not block the runtime waiting for it.
            drop(self.link);
            let _ = tokio::task::spawn_blocking(move || t.join()).await;
        }
    }
}

fn frame_name<P: PortDescriptor>(f: &Frame<P>) -> &'static str {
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

/// `serve` wants a sized handler; `Launch::InProcess` gives a boxed one.
struct BoxedHandler<P: PortDescriptor>(Box<dyn Handler<P>>);

impl<P: PortDescriptor> Handler<P> for BoxedHandler<P> {
    fn hello(&self) -> Hello {
        self.0.hello()
    }
    fn handle(&self, req: P::Request, ctx: &RequestCtx<'_, P>) -> Result<P::Reply, PortError> {
        self.0.handle(req, ctx)
    }
}
