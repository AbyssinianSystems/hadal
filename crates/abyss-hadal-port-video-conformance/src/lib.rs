// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Video port conformance: the shared harness cases and the port's own. Any adapter for the port has to
//! pass them, so they check what the port promises and not how one engine does it.
//!
//! An adapter's own test passes its launchers to [`all_cases`] and [`run`](port_harness::conformance::run);
//! `tests/conformance.rs` does it for the [`fake`] adapter. The [`films`] are generated: no media files live
//! in the repo.

mod cases;
pub mod fake;
pub mod films;
pub mod h264;
pub mod mov;
pub mod reference;

use abyss_hadal_port_video::{DebugOp, Request, SourceId, VideoClient, VideoPort};
use cases::Files;
use port_harness::conformance::{Case, Fixtures, Launcher, Session, Transport, shared_cases};
use port_harness::grant::FileRef;
use port_harness::pool::{HostPool, Lease};
use port_harness::supervisor::Launch;
use port_harness::{BoxFuture, PortError};
use std::sync::Arc;

struct VideoFixtures {
    wrong_major: Launcher<VideoPort>,
    files: Arc<Files>,
}

impl Fixtures<VideoPort> for VideoFixtures {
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

    fn malformed_request(&self) -> (Request, Vec<Arc<std::fs::File>>) {
        let name = "no-index.mov";
        let file = std::fs::File::open(self.files.path(name)).map(Arc::new).expect("written with the other files");
        (Request::OpenSource { source: SourceId(u64::MAX), name: name.into(), file: FileRef(0) }, vec![file])
    }

    fn wrong_major_launch(&self, transport: Transport) -> Launch<VideoPort> {
        (self.wrong_major)(transport)
    }

    fn new_pool(&self) -> Result<Option<Arc<HostPool>>, PortError> {
        VideoClient::new_pool().map(Some)
    }

    fn commit_tiles<'a>(&'a self, session: &'a Session<VideoPort>) -> BoxFuture<'a, Result<Vec<Lease>, PortError>> {
        Box::pin(async move {
            let pool = session.pool.clone().ok_or_else(|| PortError::InvalidRequest("session has no pool".into()))?;
            cases::commit_picture(&self.files, &VideoClient::attach(session.client.clone(), pool)).await
        })
    }
}

/// Shared cases plus the port's own. `wrong_major` launches the adapter so that it reports port
/// major 2. The shared cases need `DebugOp`s to work in the launch given to
/// [`run`](port_harness::conformance::run).
pub fn all_cases(wrong_major: Launcher<VideoPort>) -> Vec<Box<dyn Case<VideoPort>>> {
    let files = Arc::new(Files::new().expect("write the test films to the temp dir"));
    let mut cases = shared_cases::<VideoPort>(Arc::new(VideoFixtures { wrong_major, files: files.clone() }));
    cases.extend(cases::functional(files));
    cases
}

/// Only the port's own.
pub fn port_cases() -> Vec<Box<dyn Case<VideoPort>>> {
    cases::functional(Arc::new(Files::new().expect("write the test films to the temp dir")))
}
