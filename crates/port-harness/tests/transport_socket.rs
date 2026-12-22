// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Slice 1: codec, socket and in-process links, adapter runtime. Every behaviour test runs over
//! both transports.

use port_harness::adapter::{AdapterArgs, Handler, RequestCtx, serve};
use port_harness::descriptor::Liveness;
use port_harness::link::{Listener, connect, in_process, socket_name};
use port_harness::wire::{self, Event};
use port_harness::{Frame, Hello, HostLink, Lane, LinkError, PortDescriptor, PortError, RequestId, Revision, Version};
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Schema)]
enum Req {
    Echo(u64),
    /// Blocks the worker until the test opens the gate (a stuck C call).
    Hold,
    /// Loops until `ctx.cancelled()`.
    WaitCancel,
    Preview {
        key: u64,
        v: u64,
    },
    Panic,
}

#[derive(Debug)]
struct T;
impl PortDescriptor for T {
    const NAME: &'static str = "test";
    const RESOURCE_PREFIX: &'static str = "test";
    const VERSION: Version = Version { major: 1, minor: 0, patch: 0 };
    const WIRE_CONSTS: &'static [u64] = &[256];
    type Request = Req;
    type Reply = u64;
    type Event = String;
    fn lane(_: &Req) -> Lane {
        Lane::Background
    }
    fn liveness(_: &Req) -> Liveness {
        Liveness::Deadline(Duration::from_secs(5))
    }
    fn idempotent(_: &Req) -> bool {
        true
    }
    fn coalesce_key(req: &Req) -> Option<u64> {
        match req {
            Req::Preview { key, .. } => Some(*key),
            _ => None,
        }
    }
}

/// Same messages, one constant differs: a stale adapter binary.
#[derive(Debug)]
struct Stale;
impl PortDescriptor for Stale {
    const NAME: &'static str = "test";
    const RESOURCE_PREFIX: &'static str = "test";
    const VERSION: Version = T::VERSION;
    const WIRE_CONSTS: &'static [u64] = &[128];
    type Request = Req;
    type Reply = u64;
    type Event = String;
    fn lane(r: &Req) -> Lane {
        T::lane(r)
    }
    fn liveness(r: &Req) -> Liveness {
        T::liveness(r)
    }
    fn idempotent(r: &Req) -> bool {
        T::idempotent(r)
    }
    fn coalesce_key(r: &Req) -> Option<u64> {
        T::coalesce_key(r)
    }
}

#[derive(Default)]
struct Ctl {
    started: AtomicU32,
    open: AtomicBool,
    saw_cancel: AtomicBool,
}

struct TestHandler {
    ctl: Arc<Ctl>,
    workers: u32,
}

impl Handler<T> for TestHandler {
    fn hello(&self) -> Hello {
        Hello {
            wire_version: 0,
            port: T::NAME.into(),
            port_version: T::VERSION,
            adapter: "test-adapter".into(),
            adapter_version: "0".into(),
            engine: "none".into(),
            engine_version: "0".into(),
            engine_licence: "GPL-3.0-or-later".into(),
            capabilities: vec![],
            max_concurrency: self.workers,
            manifest_id: "test".into(),
            manifest_hash: 0,
            pid: 0,
        }
    }

    fn handle(&self, req: Req, ctx: &RequestCtx<'_, T>) -> Result<u64, PortError> {
        match req {
            Req::Echo(v) => {
                ctx.progress(1, 1);
                ctx.event(format!("echo {v}"));
                Ok(v)
            }
            Req::Hold => {
                self.ctl.started.fetch_add(1, Ordering::SeqCst);
                while !self.ctl.open.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Ok(0)
            }
            Req::WaitCancel => {
                self.ctl.started.fetch_add(1, Ordering::SeqCst);
                let t = Instant::now();
                while t.elapsed() < Duration::from_secs(10) {
                    if ctx.cancelled() {
                        self.ctl.saw_cancel.store(true, Ordering::SeqCst);
                        return Err(PortError::Cancelled);
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                Ok(0)
            }
            Req::Preview { v, .. } => Ok(v),
            Req::Panic => panic!("boom"),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Mode {
    Socket,
    InProcess,
}
const MODES: [Mode; 2] = [Mode::Socket, Mode::InProcess];

type Served = std::thread::JoinHandle<Result<(), String>>;

/// Starts an adapter on a thread over `mode` and returns the host end (handshake not done).
async fn start(mode: Mode, workers: u32) -> (HostLink<T>, Served, Arc<Ctl>) {
    let ctl = Arc::new(Ctl::default());
    let h = TestHandler { ctl: ctl.clone(), workers };
    match mode {
        Mode::Socket => {
            let name = socket_name(T::RESOURCE_PREFIX, T::NAME);
            let listener = Listener::<T>::bind(&name).await.expect("bind");
            let served = std::thread::spawn(move || serve(connect::<T>(&name).map_err(|e| e.to_string())?, h));
            // The adapter thread is in this process, so the kernel reports our own pid.
            let host = tokio::time::timeout(Duration::from_secs(5), listener.accept_from(std::process::id()))
                .await
                .expect("accept timed out")
                .expect("accept");
            (host, served, ctl)
        }
        Mode::InProcess => {
            let (host, adapter) = in_process::<T>();
            (host, std::thread::spawn(move || serve(adapter, h)), ctl)
        }
    }
}

async fn recv(link: &mut HostLink<T>) -> Frame<T> {
    match tokio::time::timeout(Duration::from_secs(5), link.rx.recv()).await {
        Ok(Some(Ok(f))) => f,
        other => panic!("expected a frame, got {other:?}"),
    }
}

/// Next reply, skipping events.
async fn reply(link: &mut HostLink<T>) -> (u64, Result<u64, PortError>) {
    loop {
        match recv(link).await {
            Frame::Reply { id, result, .. } => return (id.0, result),
            Frame::Event { .. } => {}
            other => panic!("expected a reply, got {other:?}"),
        }
    }
}

async fn ready(mode: Mode, workers: u32) -> (HostLink<T>, Served, Arc<Ctl>) {
    let (mut link, served, ctl) = start(mode, workers).await;
    match recv(&mut link).await {
        Frame::Hello(h) => {
            assert_eq!(h.wire_version, wire::WIRE_VERSION);
            assert_eq!(h.pid, std::process::id());
            assert_eq!(h.max_concurrency, workers);
        }
        other => panic!("expected Hello, got {other:?}"),
    }
    link.tx.send(Frame::Accept { pool: None }).unwrap();
    (link, served, ctl)
}

fn request(link: &HostLink<T>, id: u64, lane: Lane, body: Req) {
    link.tx.send(Frame::Request { id: RequestId(id), lane, rev: Some(Revision { doc: 1, rev: id }), body, files: vec![] }).unwrap();
}

/// The reader handles frames in order, so once this Pong is back every earlier request is queued.
async fn barrier(link: &mut HostLink<T>) {
    link.tx.send(Frame::Ping { seq: u64::MAX }).unwrap();
    loop {
        match recv(link).await {
            Frame::Pong { seq: u64::MAX } => return,
            Frame::Reply { result: Err(PortError::Cancelled), .. } => panic!("barrier: unexpected Cancelled reply"),
            Frame::Event { .. } => {}
            other => panic!("barrier: unexpected {other:?}"),
        }
    }
}

async fn wait_started(ctl: &Ctl, n: u32) {
    let t = Instant::now();
    while ctl.started.load(Ordering::SeqCst) < n {
        assert!(t.elapsed() < Duration::from_secs(5), "handler did not start");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

async fn join(served: Served) -> Result<(), String> {
    tokio::time::timeout(Duration::from_secs(5), tokio::task::spawn_blocking(move || served.join().expect("serve panicked")))
        .await
        .expect("serve did not return")
        .unwrap()
}

async fn shutdown(link: HostLink<T>, served: Served) {
    link.tx.send(Frame::Shutdown).unwrap();
    assert_eq!(join(served).await, Ok(()));
}

#[test]
fn codec_round_trip() {
    let frames: Vec<Frame<T>> = vec![
        Frame::Ping { seq: 7 },
        Frame::Request {
            id: RequestId(3),
            lane: Lane::Interactive,
            rev: Some(Revision { doc: 1, rev: 2 }),
            body: Req::Preview { key: 9, v: 10 },
            files: vec![3, 4],
        },
        Frame::Reply { id: RequestId(3), rev: None, result: Err(PortError::EngineError("x".into())) },
        Frame::Event { id: RequestId(3), event: Event::Port("hi".into()) },
        Frame::Shutdown,
        Frame::Unknown { id: RequestId(u64::MAX) },
    ];
    for f in frames {
        let bytes = wire::encode(&f).unwrap();
        let n = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
        assert_eq!(n, bytes.len() - 4);
        let back = wire::decode::<T>(&bytes[4..]).unwrap();
        assert_eq!(format!("{f:?}"), format!("{back:?}"));
    }
    // Trailing bytes and truncation are errors.
    let mut bytes = wire::encode::<T>(&Frame::Ping { seq: 1 }).unwrap();
    bytes.push(0);
    assert!(wire::decode::<T>(&bytes[4..]).is_err());
    let bytes =
        wire::encode::<T>(&Frame::Request { id: RequestId(1), lane: Lane::Batch, rev: None, body: Req::Echo(1 << 40), files: vec![] })
            .unwrap();
    assert!(wire::decode::<T>(&bytes[4..bytes.len() - 1]).is_err());
}

#[test]
fn args_parse() {
    let a = AdapterArgs {
        socket: "hadal-1-stub-0".into(),
        parent: 42,
        grants: Some(3),
        sandbox: Some("v1".into()),
        extra: vec!["--fast".into(), "x".into()],
    };
    assert_eq!(AdapterArgs::parse(a.to_args()).unwrap(), a);
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let b = AdapterArgs::parse(s(&["a", "--parent=7", "b", "--socket=n"])).unwrap();
    assert_eq!(b, AdapterArgs { socket: "n".into(), parent: 7, grants: None, sandbox: None, extra: s(&["a", "b"]) });
    assert!(AdapterArgs::parse(s(&["--socket", "n", "--parent", "1", "--grants", "x"])).is_err());
    assert!(AdapterArgs::parse(s(&["--socket", "n"])).is_err());
    assert!(AdapterArgs::parse(s(&["--parent", "1"])).is_err());
    assert!(AdapterArgs::parse(s(&["--socket", "n", "--parent", "x"])).is_err());
    assert!(AdapterArgs::parse(s(&["--socket", "n", "--parent", "1", "--socket", "m"])).is_err());
    assert!(AdapterArgs::parse(s(&["--socket", "n", "--parent"])).is_err());
}

/// Archive issue #72: a connection from any process but the expected one is dropped before it sees a
/// byte, and the host keeps waiting.
#[tokio::test(flavor = "multi_thread")]
async fn accept_from_refuses_other_pids() {
    let name = socket_name(T::RESOURCE_PREFIX, T::NAME);
    let listener = Listener::<T>::bind(&name).await.unwrap();
    let n = name.clone();
    let impostor = std::thread::spawn(move || connect::<T>(&n).map(|_| ()));
    // Nobody else is this process, so the wait never ends.
    let not_us = std::process::id().wrapping_add(1);
    assert!(tokio::time::timeout(Duration::from_millis(500), listener.accept_from(not_us)).await.is_err());
    // The impostor never got the host's preamble.
    assert!(matches!(impostor.join().unwrap(), Err(LinkError::Closed | LinkError::Io(_))));
}

#[test]
fn socket_names_are_unique() {
    let a = socket_name("test", "stub");
    let b = socket_name("test", "stub");
    assert_ne!(a, b);
    assert!(a.starts_with(&format!("test-{}-stub-", std::process::id())));
    assert!(!socket_name("test", "a/b c").contains(['/', ' ']));
}

#[tokio::test(flavor = "multi_thread")]
async fn preamble_mismatch_closes() {
    let name = socket_name(T::RESOURCE_PREFIX, T::NAME);
    let listener = Listener::<T>::bind(&name).await.unwrap();
    let adapter = std::thread::spawn(move || connect::<Stale>(&name).map(|_| ()));
    let host = tokio::time::timeout(Duration::from_secs(5), listener.accept()).await.unwrap();
    assert!(matches!(host, Err(LinkError::Preamble(ref m)) if m.contains("schema")), "host: {:?}", host.err());
    let adapter = tokio::task::spawn_blocking(move || adapter.join().unwrap()).await.unwrap();
    assert!(matches!(adapter, Err(LinkError::Preamble(_))), "adapter: {adapter:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn request_reply_and_events() {
    for mode in MODES {
        let (mut link, served, _) = ready(mode, 2).await;
        request(&link, 1, Lane::Interactive, Req::Echo(41));
        match recv(&mut link).await {
            Frame::Event { id, event: Event::Progress { done: 1, total: 1 } } => assert_eq!(id, RequestId(1)),
            other => panic!("{mode:?}: expected progress, got {other:?}"),
        }
        match recv(&mut link).await {
            Frame::Event { event: Event::Port(s), .. } => assert_eq!(s, "echo 41"),
            other => panic!("{mode:?}: expected port event, got {other:?}"),
        }
        match recv(&mut link).await {
            Frame::Reply { id, rev, result } => {
                assert_eq!(id, RequestId(1));
                assert_eq!(rev, Some(Revision { doc: 1, rev: 1 }), "{mode:?}: rev echoed");
                assert_eq!(result, Ok(41));
            }
            other => panic!("{mode:?}: expected reply, got {other:?}"),
        }
        // A panicking handler fails its request, not the adapter.
        request(&link, 2, Lane::Background, Req::Panic);
        assert!(matches!(reply(&mut link).await, (2, Err(PortError::EngineError(_)))));
        request(&link, 3, Lane::Background, Req::Echo(3));
        assert_eq!(reply(&mut link).await, (3, Ok(3)));
        shutdown(link, served).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn reject_ends_serve() {
    for mode in MODES {
        let (mut link, served, _) = start(mode, 1).await;
        assert!(matches!(recv(&mut link).await, Frame::Hello(_)));
        link.tx.send(Frame::Reject { reason: "manifest hash differs".into() }).unwrap();
        assert_eq!(join(served).await, Err("manifest hash differs".into()), "{mode:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn ping_while_worker_blocked() {
    for mode in MODES {
        let (mut link, served, ctl) = ready(mode, 1).await;
        request(&link, 1, Lane::Background, Req::Hold);
        wait_started(&ctl, 1).await;
        let t = Instant::now();
        link.tx.send(Frame::Ping { seq: 42 }).unwrap();
        match recv(&mut link).await {
            Frame::Pong { seq } => assert_eq!(seq, 42),
            other => panic!("{mode:?}: expected Pong, got {other:?}"),
        }
        // The worker is held until opened below, so any bound proves the pong did not wait for it.
        assert!(t.elapsed() < Duration::from_secs(4), "{mode:?}: pong took {:?}", t.elapsed());
        ctl.open.store(true, Ordering::SeqCst);
        assert_eq!(reply(&mut link).await, (1, Ok(0)));
        shutdown(link, served).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_running_and_queued() {
    for mode in MODES {
        let (mut link, served, ctl) = ready(mode, 1).await;
        request(&link, 1, Lane::Background, Req::WaitCancel);
        wait_started(&ctl, 1).await;
        link.tx.send(Frame::Cancel { id: RequestId(1) }).unwrap();
        assert_eq!(reply(&mut link).await, (1, Err(PortError::Cancelled)));
        assert!(ctl.saw_cancel.load(Ordering::SeqCst), "{mode:?}: ctx.cancelled() not observed");

        // A queued request is answered at once, without running.
        request(&link, 2, Lane::Background, Req::Hold);
        wait_started(&ctl, 2).await;
        request(&link, 3, Lane::Background, Req::Echo(3));
        link.tx.send(Frame::Cancel { id: RequestId(3) }).unwrap();
        assert_eq!(reply(&mut link).await, (3, Err(PortError::Cancelled)));
        // Cancel for an unknown id is ignored.
        link.tx.send(Frame::Cancel { id: RequestId(999) }).unwrap();
        ctl.open.store(true, Ordering::SeqCst);
        assert_eq!(reply(&mut link).await, (2, Ok(0)));
        shutdown(link, served).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_is_invalid_request() {
    for mode in MODES {
        let (mut link, served, _) = ready(mode, 1).await;
        link.tx.send(Frame::Unknown { id: RequestId(99) }).unwrap();
        assert!(matches!(reply(&mut link).await, (99, Err(PortError::InvalidRequest(_)))), "{mode:?}");
        // And the adapter keeps going.
        request(&link, 1, Lane::Background, Req::Echo(1));
        assert_eq!(reply(&mut link).await, (1, Ok(1)));
        shutdown(link, served).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn coalescing_drops_older_queued() {
    for mode in MODES {
        let (mut link, served, ctl) = ready(mode, 1).await;
        request(&link, 1, Lane::Background, Req::Hold);
        wait_started(&ctl, 1).await;
        request(&link, 2, Lane::Interactive, Req::Preview { key: 7, v: 1 });
        request(&link, 3, Lane::Background, Req::Echo(30));
        request(&link, 4, Lane::Interactive, Req::Preview { key: 7, v: 2 });
        request(&link, 5, Lane::Interactive, Req::Preview { key: 8, v: 5 });
        // The superseded preview is answered before the worker is free.
        assert_eq!(reply(&mut link).await, (2, Err(PortError::Cancelled)), "{mode:?}");
        barrier(&mut link).await;
        ctl.open.store(true, Ordering::SeqCst);
        let mut got = Vec::new();
        for _ in 0..4 {
            got.push(reply(&mut link).await);
        }
        assert_eq!(got, vec![(1, Ok(0)), (4, Ok(2)), (5, Ok(5)), (3, Ok(30))], "{mode:?}");
        shutdown(link, served).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn interactive_jumps_queue() {
    for mode in MODES {
        let (mut link, served, ctl) = ready(mode, 1).await;
        request(&link, 1, Lane::Background, Req::Hold);
        wait_started(&ctl, 1).await;
        request(&link, 2, Lane::Batch, Req::Echo(2));
        request(&link, 3, Lane::Background, Req::Echo(3));
        request(&link, 4, Lane::Interactive, Req::Echo(4));
        request(&link, 5, Lane::Background, Req::Echo(5));
        request(&link, 6, Lane::Interactive, Req::Echo(6));
        barrier(&mut link).await;
        ctl.open.store(true, Ordering::SeqCst);
        let mut order = Vec::new();
        for _ in 0..6 {
            order.push(reply(&mut link).await.0);
        }
        assert_eq!(order, vec![1, 4, 6, 3, 5, 2], "{mode:?}");
        shutdown(link, served).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_drains() {
    for mode in MODES {
        let (mut link, served, ctl) = ready(mode, 1).await;
        request(&link, 1, Lane::Background, Req::Hold);
        wait_started(&ctl, 1).await;
        request(&link, 2, Lane::Background, Req::Echo(2));
        link.tx.send(Frame::Shutdown).unwrap();
        // Still answering pings while draining; new work is refused.
        link.tx.send(Frame::Ping { seq: 1 }).unwrap();
        assert!(matches!(recv(&mut link).await, Frame::Pong { seq: 1 }), "{mode:?}");
        request(&link, 3, Lane::Interactive, Req::Echo(3));
        assert_eq!(reply(&mut link).await, (3, Err(PortError::Cancelled)));
        assert!(!served.is_finished());
        ctl.open.store(true, Ordering::SeqCst);
        assert_eq!(reply(&mut link).await, (1, Ok(0)));
        assert_eq!(reply(&mut link).await, (2, Ok(2)));
        assert_eq!(join(served).await, Ok(()), "{mode:?}");
        // Once `serve` returns the adapter's sending side must close, so the host sees the link
        // end without dropping its own half (a lingering sender once held shutdown for the
        // whole grace period). Over a socket the stream ends when the adapter process exits
        // (`adapter_main`); named pipes cannot half-close while the reader thread holds them.
        if !matches!(mode, Mode::InProcess) {
            continue;
        }
        let end = tokio::time::timeout(Duration::from_secs(5), link.rx.recv()).await;
        assert!(matches!(end, Ok(None | Some(Err(_)))), "{mode:?}: link still open after serve returned: {end:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrency_runs_in_parallel() {
    for mode in MODES {
        let (mut link, served, ctl) = ready(mode, 3).await;
        for id in 1..=3 {
            request(&link, id, Lane::Background, Req::Hold);
        }
        wait_started(&ctl, 3).await;
        ctl.open.store(true, Ordering::SeqCst);
        let mut ids: Vec<u64> = Vec::new();
        for _ in 0..3 {
            ids.push(reply(&mut link).await.0);
        }
        ids.sort();
        assert_eq!(ids, vec![1, 2, 3], "{mode:?}");
        shutdown(link, served).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn host_drop_ends_serve() {
    for mode in MODES {
        let (link, served, ctl) = ready(mode, 1).await;
        request(&link, 1, Lane::Background, Req::WaitCancel);
        wait_started(&ctl, 1).await;
        drop(link);
        // The running request sees the cancel flag; serve reports the lost link.
        let r = join(served).await;
        assert!(matches!(&r, Err(m) if m.contains("link")), "{mode:?}: {r:?}");
        assert!(ctl.saw_cancel.load(Ordering::SeqCst), "{mode:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn adapter_close_gives_one_err_then_end() {
    use interprocess::local_socket::traits::Stream as _;
    use interprocess::local_socket::{GenericNamespaced, Stream, ToNsName};
    use std::io::{Read, Write};
    let name = socket_name(T::RESOURCE_PREFIX, T::NAME);
    let listener = Listener::<T>::bind(&name).await.unwrap();
    let n2 = name.clone();
    // A raw adapter: preamble, one frame, then the process "dies" (stream dropped).
    let raw = std::thread::spawn(move || {
        let mut s = Stream::connect(n2.as_str().to_ns_name::<GenericNamespaced>().unwrap()).unwrap();
        s.write_all(&wire::preamble::<T>()).unwrap();
        let mut got = [0u8; wire::PREAMBLE_LEN];
        s.read_exact(&mut got).unwrap();
        s.write_all(&wire::encode::<T>(&Frame::Pong { seq: 5 }).unwrap()).unwrap();
    });
    let mut link = listener.accept().await.unwrap();
    raw.join().unwrap();
    assert!(matches!(recv(&mut link).await, Frame::Pong { seq: 5 }));
    let e = tokio::time::timeout(Duration::from_secs(5), link.rx.recv()).await.unwrap();
    assert!(matches!(e, Some(Err(LinkError::Closed))), "{e:?}");
    let end = tokio::time::timeout(Duration::from_secs(5), link.rx.recv()).await.unwrap();
    assert!(end.is_none(), "{end:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn oversized_length_is_decode_error() {
    use interprocess::local_socket::traits::Stream as _;
    use interprocess::local_socket::{GenericNamespaced, Stream, ToNsName};
    use std::io::{Read, Write};
    let name = socket_name(T::RESOURCE_PREFIX, T::NAME);
    let listener = Listener::<T>::bind(&name).await.unwrap();
    let n2 = name.clone();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let raw = std::thread::spawn(move || {
        let mut s = Stream::connect(n2.as_str().to_ns_name::<GenericNamespaced>().unwrap()).unwrap();
        s.write_all(&wire::preamble::<T>()).unwrap();
        let mut got = [0u8; wire::PREAMBLE_LEN];
        s.read_exact(&mut got).unwrap();
        s.write_all(&u32::MAX.to_le_bytes()).unwrap();
        // Keep the stream open until the host has looked.
        let _ = done_rx.recv_timeout(Duration::from_secs(5));
    });
    let mut link = listener.accept().await.unwrap();
    let e = tokio::time::timeout(Duration::from_secs(5), link.rx.recv()).await.unwrap();
    assert!(matches!(e, Some(Err(LinkError::Decode(_)))), "{e:?}");
    assert!(tokio::time::timeout(Duration::from_secs(5), link.rx.recv()).await.unwrap().is_none());
    done_tx.send(()).unwrap();
    raw.join().unwrap();
}

fn percentile(sorted: &[Duration], p: f64) -> Duration {
    sorted[((sorted.len() as f64 - 1.0) * p).round() as usize]
}

/// Not a benchmark: a smoke check that a ping round trip stays far below a frame. Run with
/// `--release -- --nocapture latency` for numbers worth quoting.
#[tokio::test(flavor = "multi_thread")]
async fn latency_pings() {
    for mode in MODES {
        let (mut link, served, _) = ready(mode, 1).await;
        let mut ping = Vec::with_capacity(1000);
        for seq in 0..1000 {
            let t = Instant::now();
            link.tx.send(Frame::Ping { seq }).unwrap();
            match recv(&mut link).await {
                Frame::Pong { seq: s } => assert_eq!(s, seq),
                other => panic!("{other:?}"),
            }
            ping.push(t.elapsed());
        }
        let mut req = Vec::with_capacity(1000);
        for id in 0..1000 {
            let t = Instant::now();
            request(&link, id, Lane::Interactive, Req::Preview { key: id, v: id });
            assert_eq!(reply(&mut link).await, (id, Ok(id)));
            req.push(t.elapsed());
        }
        ping.sort();
        req.sort();
        println!(
            "{mode:?}: ping p50 {:?} p99 {:?} max {:?}; request p50 {:?} p99 {:?} max {:?}",
            percentile(&ping, 0.5),
            percentile(&ping, 0.99),
            ping[ping.len() - 1],
            percentile(&req, 0.5),
            percentile(&req, 0.99),
            req[req.len() - 1],
        );
        // Lots of headroom on a normal run (p99 is well under 1 ms), but an instrumented build
        // or a stalled runner can blow it: `HADAL_LOOSE_TIMING=1` prints without asserting.
        if std::env::var_os("HADAL_LOOSE_TIMING").is_none() {
            assert!(percentile(&ping, 0.99) < Duration::from_millis(50), "{mode:?}");
            assert!(percentile(&req, 0.99) < Duration::from_millis(50), "{mode:?}");
        }
        shutdown(link, served).await;
    }
}
