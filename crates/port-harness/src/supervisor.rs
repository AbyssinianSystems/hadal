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
//! Slice 2.

use crate::BoxFuture;
use crate::adapter::Handler;
use crate::descriptor::{Lane, PortDescriptor};
use crate::error::PortError;
use crate::manifest::LoadedManifest;
use crate::pool::HostPool;
use crate::wire::{Event, Hello, RequestId, Revision};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc::UnboundedSender, watch};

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
    fn restore(&self) -> BoxFuture<'_, Vec<(Option<Revision>, P::Request)>>;
}

pub struct CallOptions<P: PortDescriptor> {
    pub rev: Option<Revision>,
    /// Overrides `PortDescriptor::lane`.
    pub lane: Option<Lane>,
    /// Progress and port events for this call.
    pub events: Option<UnboundedSender<Event<P>>>,
}

impl<P: PortDescriptor> Default for CallOptions<P> {
    fn default() -> Self {
        CallOptions { rev: None, lane: None, events: None }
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
        let _ = (launch, pool, policy, health, restore);
        todo!("slice 2: supervisor")
    }
}

/// Cheap to clone; all clones talk to the same supervised adapter.
pub struct Client<P: PortDescriptor> {
    _p: std::marker::PhantomData<P>,
}

impl<P: PortDescriptor> Clone for Client<P> {
    fn clone(&self) -> Self {
        Client { _p: std::marker::PhantomData }
    }
}

impl<P: PortDescriptor> Client<P> {
    /// Sends one request and waits for its reply, under the port's liveness rule. A reply for
    /// an older revision than the latest sent for that document is dropped and the call
    /// returns `Cancelled`.
    pub async fn call(&self, req: P::Request, opts: CallOptions<P>) -> Result<P::Reply, PortError> {
        let _ = (req, opts);
        todo!("slice 2: supervisor")
    }

    /// Starts a call and returns its id at once, for `cancel`.
    pub fn start_call(&self, req: P::Request, opts: CallOptions<P>) -> (RequestId, BoxFuture<'static, Result<P::Reply, PortError>>) {
        let _ = (req, opts);
        todo!("slice 2: supervisor")
    }

    pub fn cancel(&self, id: RequestId) {
        let _ = id;
        todo!("slice 2: supervisor")
    }

    /// The adapter's last accepted handshake (capabilities, engine and licence).
    pub fn hello(&self) -> Option<Hello> {
        todo!("slice 2: supervisor")
    }

    pub fn state(&self) -> watch::Receiver<AdapterState> {
        todo!("slice 2: supervisor")
    }

    /// Number of restarts so far.
    pub fn restarts(&self) -> u32 {
        todo!("slice 2: supervisor")
    }

    /// The child's pid, for robustness tests that kill it. `None` in process.
    pub fn pid(&self) -> Option<u32> {
        todo!("slice 2: supervisor")
    }

    /// Asks the adapter to drain and exit; waits up to `grace`, then kills.
    pub async fn shutdown(&self, grace: Duration) {
        let _ = grace;
        todo!("slice 2: supervisor")
    }

    /// Per-lane latency percentiles so far, as text lines for the log.
    pub fn latency_report(&self) -> Vec<String> {
        todo!("slice 2: supervisor")
    }
}
