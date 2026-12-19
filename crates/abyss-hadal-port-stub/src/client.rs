// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Host side of the stub port: typed calls, the per-document committed tile table with
//! copy-on-write commit, and the `Restore` hook that replays `SetState` after a restart.
//! Slice 4.

use crate::{Stub, StubState};
use port_harness::PortError;
use port_harness::pool::{HostPool, Lease};
use port_harness::supervisor::Client;
use std::collections::BTreeMap;
use std::sync::Arc;

/// One open document as the host sees it: source, desired state, and committed tiles.
#[derive(Clone, Debug)]
pub struct StubDoc {
    pub doc: u64,
    pub source: String,
    pub width: u32,
    pub height: u32,
    pub state: StubState,
    pub rev: u64,
    /// `(tx, ty)` to a committed `Read` lease. Replaced atomically on commit.
    pub tiles: BTreeMap<(u32, u32), Lease>,
}

pub struct StubClient {
    pub client: Client<Stub>,
    pub pool: Arc<HostPool>,
}

impl StubClient {
    /// Starts the supervised adapter with a pool sized for `slots` tiles and wires `Restore`.
    pub async fn start(launch: port_harness::supervisor::Launch<Stub>, slots: u32) -> Result<StubClient, PortError> {
        let _ = (launch, slots);
        todo!("slice 4: stub port")
    }

    pub async fn open(&self, path: &str) -> Result<StubDoc, PortError> {
        let _ = path;
        todo!("slice 4: stub port")
    }

    /// Sends a delta, bumps the revision, and drops committed tiles (they are stale).
    pub async fn apply(&self, doc: &mut StubDoc, delta: crate::StubDelta) -> Result<(), PortError> {
        let _ = (doc, delta);
        todo!("slice 4: stub port")
    }

    /// Renders every tile not yet committed: lease, render, seal, swap in, release the old one.
    pub async fn render_all(&self, doc: &mut StubDoc) -> Result<(), PortError> {
        let _ = doc;
        todo!("slice 4: stub port")
    }

    /// The committed image as RGBA8 rows (for the viewport and tests).
    pub fn pixels(&self, doc: &StubDoc) -> Result<Vec<u8>, PortError> {
        let _ = doc;
        todo!("slice 4: stub port")
    }

    pub async fn export(&self, doc: &StubDoc, path: &str, sleep_ms: u32) -> Result<u64, PortError> {
        let _ = (doc, path, sleep_ms);
        todo!("slice 4: stub port")
    }
}
