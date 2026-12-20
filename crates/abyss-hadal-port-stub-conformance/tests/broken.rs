// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Proves the shared cases can fail (issue #61): each test runs one case against a deliberately
//! broken in-process adapter and asserts the case reports `Fail` for the reason it exists.
//! A control test runs the same cases against the unbroken wrapper and expects `Pass`, so a
//! failure here comes from the fault, not from the wrapper or the in-process transport.
//!
//! The broken adapter wraps the real stub engine and changes one behaviour. The two
//! process-only cases (a real crash or fault would take the test process down) are run in
//! process with an adapter that corrupts committed tiles and then hangs past its deadline,
//! which the supervisor reports as `AdapterLost` just as it would a crash.
//!
//! Not covered here: "unknown message answered InvalidRequest" is answered by the harness
//! runtime, not the handler, so no harness-based adapter can break it. The runtime's reply is
//! covered by `port-harness/tests/transport_socket.rs` (`unknown_is_invalid_request`); the
//! case's handshake and keep-going checks are broken below. "stale revision dropped" cannot
//! fail either: the host drops stale replies itself (issue #89); a test pins that down.

use abyss_hadal_adapter_stub::StubEngine;
use abyss_hadal_port_stub::{DebugOp, Reply, Request, Stub};
use abyss_hadal_port_stub_conformance::StubFixtures;
use abyss_hadal_port_stub_conformance::launch::FAKE_MAJOR;
use port_harness::adapter::{Handler, RequestCtx};
use port_harness::conformance::{Env, Fixtures, Outcome, Session, Transport, shared_cases};
use port_harness::pool::{HostPool, Lease};
use port_harness::supervisor::Launch;
use port_harness::wire::Hello;
use port_harness::{BoxFuture, PortError};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    /// Behaves like the stub (control).
    None,
    /// Names another port in its handshake.
    WrongPort,
    /// Reports the right major even when told to report the wrong one.
    IgnoresFakeMajor,
    /// Sleeps through cancel and supersede, then answers `Done`.
    IgnoresCancel,
    /// The cheap request fails.
    QuickFails,
    /// Accepts a file it cannot decode.
    AcceptsMalformed,
    /// Answers a hung request at once with an error instead of hanging.
    AnswersHang,
    /// Keeps the writable view of every tile it rendered and, when asked to crash or to write
    /// through a read lease, scribbles over those (now committed) tiles, then hangs.
    ScribblesCommitted,
}

/// Past the stub's 2 s deadline for debug ops other than `HangWorker`.
const PAST_DEADLINE: Duration = Duration::from_millis(2500);

struct Broken {
    inner: StubEngine,
    fault: Fault,
    /// Slot -> address of the writable view the adapter rendered into.
    kept: Mutex<HashMap<u32, usize>>,
}

impl Broken {
    fn new(fault: Fault, fake_major: Option<u32>) -> Broken {
        Broken { inner: StubEngine::new(true, fake_major), fault, kept: Mutex::default() }
    }

    fn scribble(&self) {
        for &addr in self.kept.lock().unwrap().values() {
            // SAFETY: deliberately unsound, like the engine bug it models. `addr` is the
            // writable view the pool handed out for a render; the pool keeps it mapped for its
            // own life (the handler is inside a request, so the pool is alive). Writing it
            // after the host sealed the tile is the corruption the cases must catch.
            unsafe { std::ptr::write_bytes(addr as *mut u8, 0x5A, 64) };
        }
    }
}

impl Handler<Stub> for Broken {
    fn hello(&self) -> Hello {
        let mut h = self.inner.hello();
        if self.fault == Fault::WrongPort {
            h.port = "not-the-stub".into();
        }
        h
    }

    fn handle(&self, req: Request, ctx: &RequestCtx<'_, Stub>) -> Result<Reply, PortError> {
        match (&req, self.fault) {
            // Never delegated: in process these would abort or fault the test process.
            (Request::Debug(DebugOp::CrashNow | DebugOp::WriteToReadLease { .. }), f) => {
                if f == Fault::ScribblesCommitted {
                    self.scribble();
                    std::thread::sleep(PAST_DEADLINE);
                }
                Ok(Reply::Done)
            }
            (Request::RenderTile { out, .. }, Fault::ScribblesCommitted) => {
                let pool = ctx.pool.expect("the shared cases give a pool");
                let addr = pool.write(*out)?.as_mut_ptr() as usize;
                self.kept.lock().unwrap().insert(out.slot, addr);
                self.inner.handle(req, ctx)
            }
            (Request::Debug(DebugOp::Sleep { ms }), Fault::IgnoresCancel) => {
                std::thread::sleep(Duration::from_millis(*ms as u64));
                Ok(Reply::Done)
            }
            (Request::Debug(DebugOp::Sleep { ms: 0 }), Fault::QuickFails) => Err(PortError::EngineError("broken: quick fails".into())),
            (Request::Debug(DebugOp::HangWorker { .. }), Fault::AnswersHang) => Err(PortError::EngineError("broken: no hang".into())),
            (Request::Open { .. }, Fault::AcceptsMalformed) => match self.inner.handle(req, ctx) {
                Err(PortError::EngineError(_)) => Ok(Reply::Opened { doc: 999, width: 0, height: 0 }),
                other => other,
            },
            _ => self.inner.handle(req, ctx),
        }
    }
}

fn launch(fault: Fault, fake_major: Option<u32>) -> Launch<Stub> {
    Launch::InProcess(Arc::new(move || Box::new(Broken::new(fault, fake_major)) as Box<dyn Handler<Stub>>))
}

/// The stub fixtures, with the wrong-major launch going to the broken adapter.
struct BrokenFixtures {
    inner: StubFixtures,
    fault: Fault,
}

impl Fixtures<Stub> for BrokenFixtures {
    fn slow_request(&self) -> Request {
        self.inner.slow_request()
    }
    fn quick_request(&self) -> Request {
        self.inner.quick_request()
    }
    fn hang_request(&self) -> Request {
        self.inner.hang_request()
    }
    fn crash_request(&self) -> Request {
        self.inner.crash_request()
    }
    fn write_read_lease_request(&self, lease: Lease) -> Request {
        self.inner.write_read_lease_request(lease)
    }
    fn malformed_request(&self) -> (Request, Vec<Arc<std::fs::File>>) {
        self.inner.malformed_request()
    }
    fn wrong_major_launch(&self, _: Transport) -> Launch<Stub> {
        let major = if self.fault == Fault::IgnoresFakeMajor { None } else { Some(FAKE_MAJOR) };
        launch(self.fault, major)
    }
    fn new_pool(&self) -> Result<Option<Arc<HostPool>>, PortError> {
        self.inner.new_pool()
    }
    fn commit_tiles<'a>(&'a self, session: &'a Session<Stub>) -> BoxFuture<'a, Result<Vec<Lease>, PortError>> {
        self.inner.commit_tiles(session)
    }
}

/// Runs the shared case `name` in process against an adapter with `fault`. Process-only cases
/// run too: the broken adapter never really crashes.
async fn run_case(name: &str, fault: Fault) -> Outcome {
    let fixtures = Arc::new(BrokenFixtures { inner: StubFixtures::new().expect("fixture files"), fault });
    let cases = shared_cases::<Stub>(fixtures);
    let case = cases.iter().find(|c| c.name() == name).unwrap_or_else(|| panic!("no shared case {name:?}"));
    let env = Env { launch: Arc::new(move || launch(fault, None)), transport: Transport::InProcess };
    tokio::time::timeout(Duration::from_secs(60), case.run(&env)).await.unwrap_or_else(|_| panic!("{name} timed out"))
}

async fn assert_fails(name: &str, fault: Fault, why: &str) {
    match run_case(name, fault).await {
        Outcome::Fail(m) => assert!(m.contains(why), "{name} with {fault:?} failed for another reason: {m}"),
        other => panic!("{name} with {fault:?} gave {other:?}, expected Fail containing {why:?}"),
    }
}

const HANDSHAKE: &str = "handshake accepted";
const WRONG_MAJOR: &str = "major version mismatch rejected";
const UNKNOWN: &str = "unknown message answered InvalidRequest";
const CANCEL: &str = "cancel mid-operation";
const STALE: &str = "stale revision dropped";
const KILL: &str = "kill mid-write leaves committed tiles intact";
const READ_LEASE: &str = "write to a read lease faults, tile intact";
const MALFORMED: &str = "malformed input gives EngineError";
const DEADLINE: &str = "deadline exceeded gives AdapterLost and restart";
const ROUND_TRIPS: &str = "1000 small round trips";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn control_unbroken_wrapper_passes() {
    for name in [HANDSHAKE, WRONG_MAJOR, UNKNOWN, CANCEL, STALE, MALFORMED, DEADLINE] {
        assert_eq!(run_case(name, Fault::None).await, Outcome::Pass, "{name}");
    }
    assert!(matches!(run_case(ROUND_TRIPS, Fault::None).await, Outcome::Measured(_)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_port_in_hello_fails_the_handshake_cases() {
    assert_fails(HANDSHAKE, Fault::WrongPort, "implements port").await;
    assert_fails(UNKNOWN, Fault::WrongPort, "hello names port").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn accepting_the_wrong_major_fails() {
    assert_fails(WRONG_MAJOR, Fault::IgnoresFakeMajor, "was accepted").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ignoring_cancel_fails_the_cancel_case() {
    assert_fails(CANCEL, Fault::IgnoresCancel, "expected Cancelled").await;
}

/// Issue #89: the host turns the stale reply into `Cancelled` whatever the adapter does, so an
/// adapter that never stops superseded work still passes. Flip this when #89 is settled.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stale_revision_passes_even_when_the_adapter_ignores_cancel() {
    assert_eq!(run_case(STALE, Fault::IgnoresCancel).await, Outcome::Pass);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failing_quick_request_fails_keep_going_and_round_trips() {
    assert_fails(UNKNOWN, Fault::QuickFails, "did not keep going").await;
    assert_fails(ROUND_TRIPS, Fault::QuickFails, "quick fails").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn accepting_malformed_input_fails() {
    assert_fails(MALFORMED, Fault::AcceptsMalformed, "expected EngineError").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn answering_a_hang_fails_the_deadline_case() {
    assert_fails(DEADLINE, Fault::AnswersHang, "expected AdapterLost").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn not_crashing_fails_the_robustness_cases() {
    assert_fails(KILL, Fault::None, "expected AdapterLost").await;
    assert_fails(READ_LEASE, Fault::None, "expected AdapterLost").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scribbling_on_committed_tiles_fails_the_integrity_checks() {
    assert_fails(KILL, Fault::ScribblesCommitted, "changed").await;
    assert_fails(READ_LEASE, Fault::ScribblesCommitted, "changed").await;
}
