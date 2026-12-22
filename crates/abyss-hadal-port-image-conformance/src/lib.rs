// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Image codec port conformance: [`Fixtures`] for the shared cases, and the port's own cases. Any
//! adapter for the port has to pass them, so they check what the port promises and not how one
//! engine does it: what an adapter may refuse is gated by its declared capabilities.
//!
//! Fixture files are generated into a temp dir. No binary fixtures live in the repo.

mod cases;
pub mod launch;

pub use launch::launcher;

use abyss_hadal_port_image::{DebugOp, ImageClient, ImagePort, MAX_TILE_BYTES, Request, tiles};
use port_harness::conformance::{Case, Fixtures, Session, Transport, shared_cases};
use port_harness::pool::{HostPool, Lease};
use port_harness::supervisor::Launch;
use port_harness::{BoxFuture, PortDescriptor, PortError};
use std::path::PathBuf;
use std::sync::Arc;

/// Test image size: not a multiple of the tile edge, so edge tiles are partial.
pub const WIDTH: u32 = 300;
pub const HEIGHT: u32 = 270;
/// Pool slots per session; the test image has 2 x 2 tiles.
pub const SLOTS: u32 = 8;

/// Generated files for one run.
pub struct ImageFixtures {
    dir: tempfile::TempDir,
}

impl ImageFixtures {
    pub fn new() -> std::io::Result<ImageFixtures> {
        let fx = ImageFixtures { dir: tempfile::tempdir()? };
        std::fs::write(fx.path("image.png"), cases::reference_png())?;
        for (name, bytes) in cases::malformed_files() {
            std::fs::write(fx.path(name), bytes)?;
        }
        Ok(fx)
    }

    /// A path in the temp dir.
    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
}

impl Fixtures<ImagePort> for ImageFixtures {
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
        let name = "truncated.png";
        let file = std::fs::File::open(self.path(name)).map(Arc::new).expect("fixture written");
        (Request::Open { name: name.into(), file: port_harness::grant::FileRef(0) }, vec![file])
    }

    fn wrong_major_launch(&self, transport: Transport) -> Launch<ImagePort> {
        launch::launch(transport, true)
    }

    fn new_pool(&self) -> Result<Option<Arc<HostPool>>, PortError> {
        HostPool::create(ImagePort::RESOURCE_PREFIX, SLOTS, MAX_TILE_BYTES).map(|p| Some(Arc::new(p)))
    }

    fn commit_tiles<'a>(&'a self, session: &'a Session<ImagePort>) -> BoxFuture<'a, Result<Vec<Lease>, PortError>> {
        Box::pin(async move {
            let pool = session.pool.clone().ok_or_else(|| PortError::InvalidRequest("session has no pool".into()))?;
            let ic = ImageClient::attach(session.client.clone(), pool);
            let image = ic.open(&self.path("image.png")).await?;
            let mut leases = vec![];
            for (tx, ty) in tiles(image.info.width, image.info.height) {
                leases.push(ic.read_tile(&image, tx, ty).await?);
            }
            Ok(leases)
        })
    }
}

/// Shared cases plus the port's own.
pub fn all_cases() -> Vec<Box<dyn Case<ImagePort>>> {
    let fx = Arc::new(ImageFixtures::new().expect("generate fixture files in the temp dir"));
    let mut cases = shared_cases::<ImagePort>(fx.clone());
    cases.extend(cases::functional(fx));
    cases
}
