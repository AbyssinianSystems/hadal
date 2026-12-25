// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Raster port conformance: the shared harness cases and the port's own. Any adapter for the port
//! has to pass them, so they check what the port promises and not how one engine does it. What an
//! adapter may leave out is gated by its declared capabilities.
//!
//! An adapter's own test passes its launchers to [`all_cases`] and
//! [`run`](port_harness::conformance::run); `tests/conformance.rs` does it for the
//! [`fake`] adapter. Pictures are compared with [`reference`], and generated: no fixtures live in
//! the repo.

mod cases;
pub mod fake;
mod pictures;
pub mod reference;
mod strokes;

use abyss_hadal_port_raster::{ColorSpace, DebugOp, Depth, DocSpec, Graph, RasterClient, RasterPort, Request};
use port_harness::conformance::{Case, Fixtures, Launcher, Session, Transport, shared_cases};
use port_harness::pool::{HostPool, Lease};
use port_harness::supervisor::Launch;
use port_harness::{BoxFuture, PortError};
use std::sync::Arc;

/// TEMPORARY: where the time goes, in ms: start, use_device, body, shutdown, reference.
pub static SPENT: [std::sync::atomic::AtomicU64; 5] = [const { std::sync::atomic::AtomicU64::new(0) }; 5];
pub(crate) fn spent(i: usize, t: std::time::Instant) {
    SPENT[i].fetch_add(t.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
}

struct RasterFixtures {
    wrong_major: Launcher<RasterPort>,
}

impl Fixtures<RasterPort> for RasterFixtures {
    fn slow_request(&self) -> Request {
        Request::Debug(DebugOp::Sleep { ms: 600 })
    }

    fn quick_request(&self) -> Request {
        Request::Debug(DebugOp::Sleep { ms: 0 })
    }

    fn hang_request(&self) -> Request {
        // Past the 500 ms deadline; finite, so a hung in-process worker thread ends.
        Request::Debug(DebugOp::HangWorker { ms: 3000 })
    }

    fn crash_request(&self) -> Request {
        Request::Debug(DebugOp::CrashNow)
    }

    fn write_read_lease_request(&self, lease: Lease) -> Request {
        Request::Debug(DebugOp::WriteToReadLease { lease })
    }

    /// The one input that comes from a user's file.
    fn malformed_request(&self) -> (Request, Vec<Arc<std::fs::File>>) {
        let color_space = ColorSpace::Icc(b"not a profile".to_vec());
        let spec = DocSpec { width: 1, height: 1, depth: Depth::U8, color_space };
        (Request::SetDocument { doc: u64::MAX, spec, graph: Graph::default() }, vec![])
    }

    fn wrong_major_launch(&self, transport: Transport) -> Launch<RasterPort> {
        (self.wrong_major)(transport)
    }

    fn new_pool(&self) -> Result<Option<Arc<HostPool>>, PortError> {
        RasterClient::new_pool().map(Some)
    }

    fn commit_tiles<'a>(&'a self, session: &'a Session<RasterPort>) -> BoxFuture<'a, Result<Vec<Lease>, PortError>> {
        Box::pin(async move {
            let pool = session.pool.clone().ok_or_else(|| PortError::InvalidRequest("session has no pool".into()))?;
            cases::commit_tiles(&RasterClient::attach(session.client.clone(), pool)).await
        })
    }
}

/// Shared cases plus the port's own. `wrong_major` launches the adapter so that it reports port
/// major 2. The shared cases need `DebugOp`s to work in the launch given to
/// [`run`](port_harness::conformance::run).
pub fn all_cases(wrong_major: Launcher<RasterPort>) -> Vec<Box<dyn Case<RasterPort>>> {
    let mut cases = shared_cases::<RasterPort>(Arc::new(RasterFixtures { wrong_major }));
    cases.extend(port_cases());
    cases
}

/// Only the port's own.
pub fn port_cases() -> Vec<Box<dyn Case<RasterPort>>> {
    cases::functional()
}
