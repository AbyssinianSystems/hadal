// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The conformance runner (3.9). The harness provides the runner and the shared protocol and
//! robustness cases; each port provides functional cases and the fixtures the shared cases
//! need. Comparisons use per-port tolerance metrics, never byte equality.
//!
//! Shared protocol cases: handshake accepted; major version mismatch rejected; unknown message
//! answered `InvalidRequest`; cancel mid-operation; stale revision dropped.
//! Shared robustness cases: kill mid-write leaves committed tiles intact; write to a read lease
//! faults without corrupting the tile; malformed input gives `EngineError`, not a crash;
//! deadline exceeded gives `AdapterLost` and a restart.
//!
//! Slice 5.

use crate::BoxFuture;
use crate::descriptor::PortDescriptor;
use crate::supervisor::{Client, Launch};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaseKind {
    Protocol,
    Robustness,
    Functional,
    Performance,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Pass,
    Fail(String),
    /// The adapter lacks a required capability.
    Skipped(String),
    /// Performance cases: measured, not gated in 0.1.
    Measured(String),
}

/// What a case gets: a way to start fresh adapters, and the transport under test.
pub struct Env<P: PortDescriptor> {
    pub launch: Arc<dyn Fn() -> Launch<P> + Send + Sync>,
    pub transport: Transport,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Process,
    InProcess,
}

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
    fn run<'a>(&'a self, env: &'a Env<P>) -> BoxFuture<'a, Outcome>;
}

/// Port-specific requests the shared cases drive. Implemented by each port's conformance crate.
pub trait Fixtures<P: PortDescriptor>: Send + Sync + 'static {
    /// A request that runs long enough to cancel (and to exceed `deadline` if the adapter is
    /// told to hang).
    fn slow_request(&self) -> P::Request;
    /// A request that makes the worker hang inside the "engine" (debug op).
    fn hang_request(&self) -> P::Request;
    /// A request that makes the adapter process exit abruptly (debug op).
    fn crash_request(&self) -> P::Request;
    /// A request that writes through a read lease (debug op); the adapter must fault.
    fn write_read_lease_request(&self, client: &Client<P>) -> BoxFuture<'_, P::Request>;
    /// A request with input the engine must refuse with `EngineError`.
    fn malformed_request(&self) -> P::Request;
    /// Launch for an adapter that reports `port_version.major + 1`, to check rejection.
    fn wrong_major_launch(&self) -> Launch<P>;
    /// Committed tiles to check after a crash: snapshot before, compare after.
    fn committed_snapshot<'a>(&'a self, client: &'a Client<P>) -> BoxFuture<'a, Vec<u8>>;
}

/// The shared protocol and robustness cases for port `P`.
pub fn shared_cases<P: PortDescriptor>(fixtures: Arc<dyn Fixtures<P>>) -> Vec<Box<dyn Case<P>>> {
    let _ = fixtures;
    todo!("slice 5: conformance")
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
    pub fn to_text(&self) -> String {
        todo!("slice 5: conformance")
    }
}

/// Runs every case on every transport in `transports`, one fresh adapter per case.
pub async fn run<P: PortDescriptor>(cases: &[Box<dyn Case<P>>], env: &Env<P>, transports: &[Transport]) -> Report {
    let _ = (cases, env, transports);
    todo!("slice 5: conformance")
}
