// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The conformance runner (3.9). The harness provides the runner and the shared protocol and
//! robustness cases; each port provides functional cases and the fixtures the shared cases
//! need. Comparisons use per-port tolerance metrics, never byte equality.
//!
//! Shared protocol cases: handshake accepted; major version mismatch rejected; unknown message
//! answered `InvalidRequest`; cancel mid-operation.
//! Dropping the reply to a stale revision is the host's job, not the adapter's, so it is not a
//! case here: the supervisor's own test covers it (ADR-017).
//! Shared robustness cases: kill mid-write leaves committed tiles intact; write to a read lease
//! faults without corrupting the tile; malformed input gives `EngineError`, not a crash;
//! deadline exceeded gives `AdapterLost` and a restart.
//! Shared performance case: 1,000 small round trips, p50 and p99 per transport (measured, not
//! gated in 0.1).
//!
//! The runner never aborts on a bad case: a case that panics or exceeds [`Case::timeout`] is
//! reported as `Fail`. A case that blocks its thread without ever yielding to tokio cannot be
//! timed out; cases must stay async.
//!
//! Slice 5.

use crate::BoxFuture;
use crate::descriptor::PortDescriptor;
use crate::pool::{HostPool, Lease};
use crate::supervisor::{Client, HealthConfig, Launch, RestartPolicy, Supervisor};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

#[path = "conformance_cases.rs"]
mod cases;
#[path = "conformance_launch.rs"]
mod launch;

pub use launch::AdapterBinary;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaseKind {
    Protocol,
    Robustness,
    Functional,
    Performance,
}

impl CaseKind {
    fn label(self) -> &'static str {
        match self {
            CaseKind::Protocol => "protocol",
            CaseKind::Robustness => "robustness",
            CaseKind::Functional => "functional",
            CaseKind::Performance => "performance",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Pass,
    Fail(String),
    /// The adapter lacks a required capability, or the case does not apply to this transport.
    Skipped(String),
    /// Performance cases: measured, not gated in 0.1.
    Measured(String),
}

impl Outcome {
    /// `Ok(())` is `Pass`, `Err(reason)` is `Fail(reason)`.
    pub fn from_result(r: Result<(), String>) -> Outcome {
        match r {
            Ok(()) => Outcome::Pass,
            Err(e) => Outcome::Fail(e),
        }
    }
}

/// What a case gets: a way to start fresh adapters, and the transport under test.
pub struct Env<P: PortDescriptor> {
    pub launch: Arc<dyn Fn() -> Launch<P> + Send + Sync>,
    pub transport: Transport,
}

/// Builds a launch for a transport. [`run`] turns it into one [`Env`] per transport.
pub type Launcher<P> = Arc<dyn Fn(Transport) -> Launch<P> + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Process,
    InProcess,
}

impl Transport {
    fn label(self) -> &'static str {
        match self {
            Transport::Process => "process",
            Transport::InProcess => "in-process",
        }
    }
}

/// Default per-case time limit.
pub const CASE_TIMEOUT: Duration = Duration::from_secs(30);

pub trait Case<P: PortDescriptor>: Send + Sync {
    fn name(&self) -> &str;
    fn kind(&self) -> CaseKind;
    /// Capabilities the adapter must declare, else `Skipped`.
    fn requires(&self) -> &[&str] {
        &[]
    }
    /// Robustness cases that kill processes run only with `Transport::Process`.
    fn process_only(&self) -> bool {
        false
    }
    /// Past this the runner abandons the case and reports `Fail`.
    fn timeout(&self) -> Duration {
        CASE_TIMEOUT
    }
    fn run<'a>(&'a self, env: &'a Env<P>) -> BoxFuture<'a, Outcome>;
}

/// A started adapter as the shared cases see it: the client, and the pool it was given.
pub struct Session<P: PortDescriptor> {
    pub client: Client<P>,
    pub pool: Option<Arc<HostPool>>,
}

/// Port-specific requests the shared cases drive. Implemented by each port's conformance crate.
pub trait Fixtures<P: PortDescriptor>: Send + Sync + 'static {
    /// A request that runs long enough to cancel (a few hundred ms), reporting progress.
    fn slow_request(&self) -> P::Request;
    /// A cheap request that succeeds: liveness checks and the latency measurement.
    fn quick_request(&self) -> P::Request;
    /// A request that makes the worker hang inside the "engine" past its deadline (debug op).
    fn hang_request(&self) -> P::Request;
    /// A request that makes the adapter process exit abruptly (debug op).
    fn crash_request(&self) -> P::Request;
    /// A request that writes through the committed `Read` lease `lease` (debug op); the
    /// adapter must fault.
    fn write_read_lease_request(&self, lease: Lease) -> P::Request;
    /// A request with input the engine must refuse with `EngineError`, and the files it
    /// grants (`CallOptions::files`): adapters read user files only through grants.
    fn malformed_request(&self) -> (P::Request, Vec<std::sync::Arc<std::fs::File>>);
    /// Launch, on `transport`, of an adapter that reports `port_version.major + 1`.
    fn wrong_major_launch(&self, transport: Transport) -> Launch<P>;
    /// A fresh pool for one session, if the port uses one.
    fn new_pool(&self) -> Result<Option<Arc<HostPool>>, crate::PortError> {
        Ok(None)
    }
    /// Commits some tiles through `session` and returns their `Read` leases. The robustness
    /// cases snapshot these, break the adapter, and check the bytes are unchanged.
    fn commit_tiles<'a>(&'a self, session: &'a Session<P>) -> BoxFuture<'a, Result<Vec<Lease>, crate::PortError>>;
}

/// The shared protocol, robustness and performance cases for port `P`.
pub fn shared_cases<P: PortDescriptor>(fixtures: Arc<dyn Fixtures<P>>) -> Vec<Box<dyn Case<P>>> {
    cases::all(fixtures)
}

/// Restart policy the shared cases use: quick backoff so restarts fit in a case's time.
pub fn test_restart_policy() -> RestartPolicy {
    RestartPolicy {
        attempts: 3,
        backoff_initial: Duration::from_millis(50),
        backoff_max: Duration::from_millis(500),
        window: Duration::from_secs(60),
    }
}

/// Grace for `Client::shutdown` at the end of a case.
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

/// Starts a supervised adapter from `env` with a fresh pool from `fixtures`.
pub async fn start_session<P: PortDescriptor>(env: &Env<P>, fixtures: &dyn Fixtures<P>) -> Result<Session<P>, String> {
    let pool = fixtures.new_pool().map_err(|e| format!("pool: {e}"))?;
    let client = Supervisor::start((env.launch)(), pool.clone(), test_restart_policy(), HealthConfig::default(), None)
        .await
        .map_err(|e| format!("start: {e}"))?;
    Ok(Session { client, pool })
}

impl<P: PortDescriptor> Session<P> {
    pub async fn close(self) {
        self.client.shutdown(SHUTDOWN_GRACE).await;
    }
}

#[derive(Clone, Debug)]
pub struct CaseReport {
    pub name: String,
    pub kind: CaseKind,
    pub transport: Transport,
    pub outcome: Outcome,
    pub elapsed: Duration,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub cases: Vec<CaseReport>,
}

impl Report {
    pub fn passed(&self) -> bool {
        self.cases.iter().all(|c| !matches!(c.outcome, Outcome::Fail(_)))
    }

    /// One line per case plus totals, for test output and CI logs.
    ///
    /// `STATUS  kind  transport  name  elapsed  [detail]`, columns padded, then
    /// `N runs: a passed, b failed, c skipped, d measured`.
    pub fn to_text(&self) -> String {
        let name_w = self.cases.iter().map(|c| c.name.len()).max().unwrap_or(0);
        let mut out = String::new();
        let (mut pass, mut fail, mut skip, mut meas) = (0, 0, 0, 0);
        for c in &self.cases {
            let (status, detail) = match &c.outcome {
                Outcome::Pass => {
                    pass += 1;
                    ("PASS", "")
                }
                Outcome::Fail(d) => {
                    fail += 1;
                    ("FAIL", d.as_str())
                }
                Outcome::Skipped(d) => {
                    skip += 1;
                    ("SKIP", d.as_str())
                }
                Outcome::Measured(d) => {
                    meas += 1;
                    ("MEAS", d.as_str())
                }
            };
            let line = format!(
                "{status}  {:<11}  {:<10}  {:<name_w$}  {:>8}",
                c.kind.label(),
                c.transport.label(),
                c.name,
                format_elapsed(c.elapsed),
            );
            out.push_str(&line);
            if !detail.is_empty() {
                out.push_str("  ");
                out.push_str(detail);
            }
            out.push('\n');
        }
        out.push_str(&format!("{} runs: {pass} passed, {fail} failed, {skip} skipped, {meas} measured\n", self.cases.len()));
        out
    }
}

fn format_elapsed(d: Duration) -> String {
    let ms = d.as_secs_f64() * 1000.0;
    if ms < 10.0 { format!("{ms:.1} ms") } else { format!("{:.0} ms", ms) }
}

/// Runs every case on every transport in `transports`. Each case starts its own adapters
/// from the [`Env`] it gets, so every case sees a fresh one.
///
/// Capabilities for `Case::requires` come from one extra adapter started per transport (only
/// if some case requires any), read from its `Hello`.
pub async fn run<P: PortDescriptor>(cases: &[Box<dyn Case<P>>], launcher: &Launcher<P>, transports: &[Transport]) -> Report {
    run_with(cases, launcher, transports, |env| Box::pin(capabilities(env))).await
}

async fn capabilities<P: PortDescriptor>(env: &Env<P>) -> Result<Vec<String>, String> {
    let client = Supervisor::start((env.launch)(), None, test_restart_policy(), HealthConfig::default(), None)
        .await
        .map_err(|e| format!("start: {e}"))?;
    let caps = client.hello().map(|h| h.capabilities).ok_or("no handshake after start")?;
    client.shutdown(SHUTDOWN_GRACE).await;
    Ok(caps)
}

/// [`run`] with the capability lookup injected, so the runner is testable without adapters.
async fn run_with<P, F>(cases: &[Box<dyn Case<P>>], launcher: &Launcher<P>, transports: &[Transport], caps: F) -> Report
where
    P: PortDescriptor,
    F: for<'e> Fn(&'e Env<P>) -> BoxFuture<'e, Result<Vec<String>, String>>,
{
    let mut report = Report::default();
    for &transport in transports {
        let l = launcher.clone();
        let env = Env { launch: Arc::new(move || l(transport)), transport };
        let mut cached_caps: Option<Result<Vec<String>, String>> = None;
        for case in cases {
            let t0 = Instant::now();
            let outcome = if case.process_only() && transport != Transport::Process {
                Outcome::Skipped("process only: it kills or faults the adapter process".into())
            } else {
                let missing = if case.requires().is_empty() {
                    Ok(Vec::new())
                } else {
                    if cached_caps.is_none() {
                        let looked_up = guarded(caps(&env), CASE_TIMEOUT).await.and_then(|r| r);
                        cached_caps = Some(looked_up);
                    }
                    match cached_caps.as_ref().expect("set above") {
                        Ok(have) => Ok(case.requires().iter().filter(|r| !have.iter().any(|h| h == *r)).map(|r| r.to_string()).collect()),
                        Err(e) => Err(format!("capability lookup failed: {e}")),
                    }
                };
                match missing {
                    Err(e) => Outcome::Fail(e),
                    Ok(m) if !m.is_empty() => Outcome::Skipped(format!("missing capability: {}", m.join(", "))),
                    Ok(_) => guarded(case.run(&env), case.timeout()).await.unwrap_or_else(Outcome::Fail),
                }
            };
            report.cases.push(CaseReport { name: case.name().to_string(), kind: case.kind(), transport, outcome, elapsed: t0.elapsed() });
        }
    }
    report
}

/// Awaits `fut` under `limit`, turning a panic or a timeout into `Err`.
async fn guarded<T>(fut: BoxFuture<'_, T>, limit: Duration) -> Result<T, String> {
    match tokio::time::timeout(limit, CatchUnwind(fut)).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(panic)) => Err(format!("panicked: {panic}")),
        Err(_) => Err(format!("timed out after {} s", limit.as_secs_f64())),
    }
}

/// Polls the inner future inside `catch_unwind`. The cases are borrowed, so they cannot move
/// into `tokio::spawn`; this catches their panics in place instead.
struct CatchUnwind<F>(F);

impl<F: Future + Unpin> Future for CatchUnwind<F> {
    type Output = Result<F::Output, String>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let inner = &mut self.0;
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Pin::new(inner).poll(cx))) {
            Ok(Poll::Ready(v)) => Poll::Ready(Ok(v)),
            Ok(Poll::Pending) => Poll::Pending,
            Err(payload) => Poll::Ready(Err(panic_message(payload.as_ref()))),
        }
    }
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".into()
    }
}

#[cfg(test)]
#[path = "conformance_tests.rs"]
mod tests;
