// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Stub port conformance: `Fixtures` for the shared cases, the stub's functional cases
//! (open, set_state, delta, render tolerance, export round trip, malformed file), and launches
//! for out-of-process (built `hadal-adapter-stub` plus a test manifest with `--debug-ops`) and
//! in-process runs. Slice 5.
//!
//! Fixture files are generated procedurally into a per-run temp dir, removed when the last
//! case holding the fixtures is dropped. No binary fixtures live in the repo.

mod cases;
pub mod launch;
pub mod reference;

pub use launch::launcher;

use abyss_hadal_port_stub::{DebugOp, Request, Stub, StubClient, TILE, TILE_BYTES, tile_grid};
use port_harness::BoxFuture;
use port_harness::PortError;
use port_harness::conformance::{Case, Fixtures, Session, Transport, shared_cases};
use port_harness::pool::{HostPool, Lease};
use port_harness::supervisor::Launch;
use reference::Image;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

/// Max per-channel delta allowed between adapter output and the CPU reference.
pub const TOLERANCE: u8 = 1;
/// Tint used by the functional cases (sRGB).
pub const TINT: [u8; 3] = [255, 96, 24];
/// Test image size: 3 x 2 tiles, and not a multiple of the tile edge, so edge tiles are partial.
pub const WIDTH: u32 = 2 * TILE + 22;
pub const HEIGHT: u32 = TILE + 26;
/// Pool slots per session of the shared cases, which keep every tile of the image committed.
const SLOTS: u32 = 16;

/// Generated files for one run, in a temp dir removed on drop.
pub struct StubFixtures {
    dir: PathBuf,
    pub image: Image,
}

static RUN: AtomicU32 = AtomicU32::new(0);

impl StubFixtures {
    pub fn new() -> std::io::Result<StubFixtures> {
        let dir =
            std::env::temp_dir().join(format!("hadal-stub-conformance-{}-{}", std::process::id(), RUN.fetch_add(1, Ordering::SeqCst)));
        std::fs::create_dir_all(&dir)?;
        let image = reference::generate(WIDTH, HEIGHT);
        std::fs::write(dir.join("image.hstb"), reference::encode(&image))?;
        for (name, bytes) in reference::malformed_files() {
            std::fs::write(dir.join(format!("malformed-{name}.hstb")), bytes)?;
        }
        Ok(StubFixtures { dir, image })
    }

    pub fn image_path(&self) -> String {
        path_str(&self.dir.join("image.hstb"))
    }

    pub fn malformed_paths(&self) -> Vec<(&'static str, String)> {
        reference::malformed_files()
            .into_iter()
            .map(|(name, _)| (name, path_str(&self.dir.join(format!("malformed-{name}.hstb")))))
            .collect()
    }

    /// A fresh path in the temp dir for outputs.
    pub fn out_path(&self, name: &str) -> String {
        path_str(&self.dir.join(format!("out-{}-{name}", RUN.fetch_add(1, Ordering::SeqCst))))
    }
}

impl Drop for StubFixtures {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn path_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

impl Fixtures<Stub> for StubFixtures {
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
        let path = self.malformed_paths().into_iter().find(|(n, _)| *n == "truncated").expect("listed").1;
        let file = std::fs::File::open(&path).map(Arc::new).expect("fixture written");
        (Request::Open { source: path, file: port_harness::grant::FileRef(0) }, vec![file])
    }

    fn wrong_major_launch(&self, transport: Transport) -> Launch<Stub> {
        launch::launch(transport, Some(launch::FAKE_MAJOR))
    }

    fn new_pool(&self) -> Result<Option<Arc<HostPool>>, PortError> {
        HostPool::create(<Stub as port_harness::PortDescriptor>::RESOURCE_PREFIX, SLOTS, TILE_BYTES).map(|p| Some(Arc::new(p)))
    }

    fn commit_tiles<'a>(&'a self, session: &'a Session<Stub>) -> BoxFuture<'a, Result<Vec<Lease>, PortError>> {
        Box::pin(async move {
            let pool = session.pool.clone().ok_or_else(|| PortError::InvalidRequest("session has no pool".into()))?;
            let sc = StubClient::attach(session.client.clone(), pool);
            let doc = sc.open(&self.image_path()).await?;
            let (cols, rows) = tile_grid(doc.width, doc.height);
            let mut leases = vec![];
            for tile in (0..rows).flat_map(|ty| (0..cols).map(move |tx| (tx, ty))) {
                leases.push(sc.render_to_slot(&doc, tile).await?);
            }
            Ok(leases)
        })
    }
}

/// Fixtures for the shared cases, with freshly generated files.
pub fn fixtures() -> Arc<dyn Fixtures<Stub>> {
    stub_fixtures()
}

fn stub_fixtures() -> Arc<StubFixtures> {
    Arc::new(StubFixtures::new().expect("generate stub fixture files in the temp dir"))
}

/// Shared cases plus the stub's own.
pub fn all_cases() -> Vec<Box<dyn Case<Stub>>> {
    let fx = stub_fixtures();
    let mut cases = shared_cases::<Stub>(fx.clone());
    cases.extend(cases::functional(fx));
    cases
}

#[cfg(test)]
mod tests {
    use super::*;
    use port_harness::conformance::CaseKind;

    #[test]
    fn fixture_files_are_generated_and_cleaned_up() {
        let fx = StubFixtures::new().unwrap();
        let dir = fx.dir.clone();
        let img = reference::decode(&std::fs::read(fx.image_path()).unwrap()).unwrap();
        assert_eq!((img.width, img.height), (WIDTH, HEIGHT));
        assert_eq!(fx.malformed_paths().len(), 4);
        for (_, p) in fx.malformed_paths() {
            assert!(Path::new(&p).is_file());
        }
        drop(fx);
        assert!(!dir.exists());
    }

    #[test]
    fn all_cases_lists_shared_and_functional() {
        let cases = all_cases();
        let names: Vec<&str> = cases.iter().map(|c| c.name()).collect();
        assert_eq!(cases.iter().filter(|c| c.kind() == CaseKind::Functional).count(), 10, "{names:?}");
        assert_eq!(cases.len(), 19, "{names:?}");
        let mut unique = names.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), names.len(), "duplicate case names");
        let gated: Vec<&str> = cases.iter().filter(|c| !c.requires().is_empty()).map(|c| c.name()).collect();
        assert_eq!(gated, ["debug sleep reports progress", "a lost GPU is reported and the CPU takes over"]);
    }
}
