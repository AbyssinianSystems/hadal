// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Host side of the stub port: typed calls, which tiles of each document need rendering, and the
//! `Restore` hook that replays `SetState` after a restart. Slice 4.
//!
//! - The host owns the truth (design 2.1): each open document's source path, state and
//!   revision live in a shared table that the `Restore` hook replays as `SetState` after a
//!   restart, for the call that was in flight.
//! - A document the adapter may have forgotten (a restart, another device) is sent again as
//!   `SetState` before its next call. The device rules are the harness's: [`DeviceClient`].
//! - The shared pool only carries tiles across (ADR-029): each rendered tile is copied into the
//!   host's own memory and its slot goes back at once. So the pool's size does not depend on the
//!   documents, and pixels the host has survive a restart out of the adapter's reach.
//! - An edit marks only the tiles under the rects the adapter reports; [`StubClient::render`]
//!   renders the marked ones, several in flight at a time.
//! - The adapter never opens a path (archive issue #71): this side opens source files read-only and
//!   creates export temp files, and grants the handles with each call (`CallOptions::files`).
//!   Exports are committed (synced and renamed over the target) here once the adapter replies.

use crate::{Reply, Request, Stub, StubDelta, StubState, TILE_BYTES, apply_delta, tiles_under};
use port_harness::device::{Device, DeviceChoice, DeviceReply, DeviceRequest, DeviceStatus};
use port_harness::device_client::{DeviceClient, DevicePort, Epoch, PendingReply};
use port_harness::grant::FileRef;
use port_harness::pool::{HostPool, Lease};
use port_harness::supervisor::{CallOptions, Client, HealthConfig, Launch, Replay, RestartPolicy, Restore, Supervisor};
use port_harness::{BoxFuture, PortError, Revision};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

/// Tile slots in the shared pool: 4 MiB. Enough for the renders in flight ([`StubClient::render`]
/// keeps two per adapter worker), whatever the size of the documents.
const POOL_SLOTS: u32 = 16;

/// A tile's pixels in host memory (`TILE_BYTES` of RGBA8) and its `(tx, ty)`. Adapter output:
/// anything past the image edge may be garbage.
pub type RenderedTile = ((u32, u32), Arc<[u8]>);

/// One open document as the host sees it: source, desired state, and tiles to render.
#[derive(Clone, Debug)]
pub struct StubDoc {
    pub doc: u64,
    pub source: String,
    pub width: u32,
    pub height: u32,
    pub state: StubState,
    pub rev: u64,
    /// `(tx, ty)` of tiles whose last rendered pixels, if any, no longer match `state`.
    pub pending: BTreeSet<(u32, u32)>,
}

impl StubDoc {
    fn revision(&self) -> Option<Revision> {
        Some(Revision { doc: self.doc, rev: self.rev })
    }

    fn mark_all(&mut self) {
        self.pending = tiles_under(self.width, self.height, &[[0, 0, self.width, self.height]]);
    }
}

impl DevicePort for Stub {
    fn device_request(req: DeviceRequest) -> Request {
        Request::Device(req)
    }

    fn device_reply(reply: &Reply) -> Option<&DeviceReply> {
        match reply {
            Reply::Device(r) => Some(r),
            _ => None,
        }
    }
}

/// What it takes to send an open document again.
#[derive(Clone, Debug, PartialEq)]
struct Tracked {
    source: String,
    state: StubState,
    rev: u64,
    /// The epoch in which the adapter was last given the document. In any other it may have
    /// forgotten it (issue #53).
    held: Option<Epoch>,
}

type Tracker = Arc<Mutex<BTreeMap<u64, Tracked>>>;

fn lock(t: &Tracker) -> MutexGuard<'_, BTreeMap<u64, Tracked>> {
    // Entries are replaced whole, so a poisoned lock still holds a consistent table.
    t.lock().unwrap_or_else(|e| e.into_inner())
}

/// `SetState` for every open document, at its current revision, with its source granted
/// again. A source that can no longer be opened goes without a grant: the adapter answers an
/// error, the replay logs it, and the pixels the host already has stay usable.
fn restore_requests(docs: &BTreeMap<u64, Tracked>) -> Vec<Replay<Stub>> {
    docs.iter()
        .map(|(&doc, t)| Replay {
            rev: Some(Revision { doc, rev: t.rev }),
            req: Request::SetState { doc, source: t.source.clone(), file: FileRef(0), state: t.state.clone() },
            files: open_source(&t.source).ok().into_iter().collect(),
        })
        .collect()
}

/// Opens a source file read-only for granting.
fn open_source(path: &str) -> Result<Arc<std::fs::File>, PortError> {
    std::fs::File::open(path).map(Arc::new).map_err(|e| PortError::EngineError(format!("cannot read {path}: {e}")))
}

struct StubRestore(Tracker);

impl Restore<Stub> for StubRestore {
    fn restore(&self) -> BoxFuture<'_, Vec<Replay<Stub>>> {
        let requests = restore_requests(&lock(&self.0));
        Box::pin(async move { requests })
    }
}

/// A tile request on its way: the lease it writes into and its reply.
struct InFlight {
    tile: (u32, u32),
    out: Lease,
    reply: PendingReply<Stub>,
}

pub struct StubClient {
    pub client: Client<Stub>,
    pub pool: Arc<HostPool>,
    device: DeviceClient<Stub>,
    docs: Tracker,
}

impl StubClient {
    /// Starts the supervised adapter with its tile pool and wires `Restore`.
    pub async fn start(launch: Launch<Stub>) -> Result<StubClient, PortError> {
        let pool = Arc::new(HostPool::create(<Stub as port_harness::PortDescriptor>::RESOURCE_PREFIX, POOL_SLOTS, TILE_BYTES)?);
        let docs = Tracker::default();
        let restore: Arc<dyn Restore<Stub>> = Arc::new(StubRestore(docs.clone()));
        let client =
            Supervisor::start(launch, Some(pool.clone()), RestartPolicy::default(), HealthConfig::default(), Some(restore)).await?;
        Ok(StubClient { device: DeviceClient::new(client.clone()), client, pool, docs })
    }

    /// Wraps a client someone else started (conformance sessions). Nothing replays documents for a
    /// call that was in flight at a restart: that needs the `Restore` hook that only
    /// [`StubClient::start`] installs.
    pub fn attach(client: Client<Stub>, pool: Arc<HostPool>) -> StubClient {
        StubClient { device: DeviceClient::new(client.clone()), client, pool, docs: Tracker::default() }
    }

    /// [`DeviceClient::devices`].
    pub async fn devices(&self) -> Result<Vec<Device>, PortError> {
        self.device.devices().await
    }

    /// [`DeviceClient::use_device`]. Open documents follow on their next call.
    pub async fn use_device(&self, choice: DeviceChoice) -> Result<Device, PortError> {
        self.device.use_device(choice).await
    }

    /// [`DeviceClient::follow`]. Open documents follow on their next call.
    pub async fn follow_device(&self, choice: &DeviceChoice) -> Result<Device, PortError> {
        self.device.follow(choice).await
    }

    /// The device in use. `None` before the first document or choice.
    pub fn device(&self) -> Option<DeviceStatus> {
        self.device.status()
    }

    pub async fn open(&self, path: &str) -> Result<StubDoc, PortError> {
        let source = absolute(path)?;
        let mut losses = 0;
        let (epoch, reply) = loop {
            let epoch = self.device.ready().await?;
            let opts = CallOptions { files: vec![open_source(&source)?], ..CallOptions::default() };
            let reply = self.device.start_call(Request::Open { source: source.clone(), file: FileRef(0) }, opts).await;
            match reply {
                Err(e) if self.can_repeat(epoch, &e, &mut losses) => {}
                reply => break (epoch, reply?),
            }
        };
        match reply {
            Reply::Opened { doc, width, height } => {
                let state = StubState::default();
                lock(&self.docs).insert(doc, Tracked { source: source.clone(), state: state.clone(), rev: 0, held: Some(epoch) });
                let mut doc = StubDoc { doc, source, width, height, state, rev: 0, pending: BTreeSet::new() };
                doc.mark_all();
                Ok(doc)
            }
            other => Err(unexpected("Open", &other)),
        }
    }

    /// Sends a delta, bumps the revision, and marks the tiles it can change for rendering: those
    /// the adapter reports, or all of them if the call fails or had to restore the document.
    ///
    /// The host's state changes first (it is the truth): if the call fails, the next restart's
    /// `SetState` or a later delta brings the adapter back in line.
    pub async fn apply(&self, doc: &mut StubDoc, delta: StubDelta) -> Result<(), PortError> {
        doc.rev += 1;
        apply_delta(&mut doc.state, &delta);
        if let Some(t) = lock(&self.docs).get_mut(&doc.doc) {
            t.state = doc.state.clone();
            t.rev = doc.rev;
        }
        let applied = self.send_delta(doc, delta).await;
        match &applied {
            Ok(Some(dirty)) => doc.pending.extend(tiles_under(doc.width, doc.height, dirty)),
            Ok(None) | Err(_) => doc.mark_all(),
        }
        applied.map(|_| ())
    }

    /// The rects `delta` dirtied. `None` if the adapter had lost the document: it then got the
    /// whole state instead.
    async fn send_delta(&self, doc: &StubDoc, delta: StubDelta) -> Result<Option<Vec<[u32; 4]>>, PortError> {
        let (epoch, sent) = self.sync(doc).await?;
        if sent {
            return Ok(None);
        }
        let opts = CallOptions { rev: doc.revision(), ..CallOptions::default() };
        match self.device.start_call(Request::ApplyDelta { doc: doc.doc, delta }, opts).await {
            Ok(Reply::Applied { dirty }) => Ok(Some(dirty)),
            Ok(other) => Err(unexpected("ApplyDelta", &other)),
            // The state the host has already holds the delta.
            Err(e) if self.can_repeat(epoch, &e, &mut 0) => self.sync(doc).await.map(|_| None),
            Err(e) => Err(e),
        }
    }

    /// Whether to send the document again and repeat a call that failed with `e`: the adapter
    /// forgot the document under way. Not after the adapter went down, because the harness has
    /// repeated the call by then.
    fn can_repeat(&self, epoch: Epoch, e: &PortError, losses: &mut u32) -> bool {
        !matches!(e, PortError::AdapterLost(_)) && self.device.lost(epoch, e) && self.device.may_repeat(losses)
    }

    /// Makes sure the adapter has `doc`, on a working device: sends `SetState` with the host's
    /// state, and the source granted afresh, if it may have forgotten it. Returns the epoch that
    /// holds for, and whether it sent.
    async fn sync(&self, doc: &StubDoc) -> Result<(Epoch, bool), PortError> {
        let epoch = self.device.ready().await?;
        let state = match lock(&self.docs).get(&doc.doc) {
            Some(t) if t.held != Some(epoch) => t.state.clone(),
            _ => return Ok((epoch, false)),
        };
        let failed = |e: PortError| {
            PortError::EngineError(format!("document {} was not restored after the adapter restarted or changed device: {e}", doc.doc))
        };
        let file = open_source(&doc.source).map_err(failed)?;
        let opts = CallOptions { rev: doc.revision(), files: vec![file], ..CallOptions::default() };
        let req = Request::SetState { doc: doc.doc, source: doc.source.clone(), file: FileRef(0), state };
        expect_done("SetState", self.device.start_call(req, opts).await.map_err(failed)?).map_err(failed)?;
        if let Some(t) = lock(&self.docs).get_mut(&doc.doc) {
            t.held = Some(epoch);
        }
        Ok((epoch, true))
    }

    /// Renders the pending tiles and hands back their pixels. All or nothing: on an error every
    /// tile stays pending, so the next call renders them again.
    ///
    /// Two requests per adapter worker are in flight, so a worker that finishes a tile finds the
    /// next one queued instead of waiting for a round trip. Not more: each request's deadline
    /// also covers its time in the adapter's queue.
    pub async fn render(&self, doc: &mut StubDoc) -> Result<Vec<RenderedTile>, PortError> {
        let mut losses = 0;
        loop {
            let (epoch, _) = self.sync(doc).await?;
            match self.render_pending(doc).await {
                Err(e) if self.can_repeat(epoch, &e, &mut losses) => {}
                done => {
                    if done.is_ok() {
                        doc.pending.clear();
                    }
                    return done;
                }
            }
        }
    }

    async fn render_pending(&self, doc: &StubDoc) -> Result<Vec<RenderedTile>, PortError> {
        let workers = self.client.hello().map_or(1, |h| h.max_concurrency.max(1));
        let window = workers.saturating_mul(2).min(POOL_SLOTS) as usize;
        let mut todo = doc.pending.iter().copied();
        let mut in_flight = VecDeque::with_capacity(window);
        let mut done = Vec::with_capacity(doc.pending.len());
        let mut failed = None;
        loop {
            while failed.is_none() && in_flight.len() < window {
                let Some(tile) = todo.next() else { break };
                match self.request_tile(doc, tile) {
                    Ok(t) => in_flight.push_back(t),
                    Err(e) => failed = Some(e),
                }
            }
            // After a failure too: a slot goes back only once no request names it (design 3.4).
            let Some(next) = in_flight.pop_front() else { break };
            let tile = next.tile;
            match self.finish_tile(next).await.and_then(|lease| self.take_pixels(lease)) {
                Ok(px) => done.push((tile, px)),
                // The first failure is the cause; later ones usually follow from it.
                Err(e) => failed = failed.or(Some(e)),
            }
        }
        failed.map_or(Ok(done), Err)
    }

    /// Renders one tile and leaves it in the pool as a sealed `Read` lease, which the caller
    /// releases. For tests that need committed slots; [`StubClient::render`] is the usual way.
    pub async fn render_to_slot(&self, doc: &StubDoc, tile: (u32, u32)) -> Result<Lease, PortError> {
        self.sync(doc).await?;
        self.finish_tile(self.request_tile(doc, tile)?).await
    }

    fn request_tile(&self, doc: &StubDoc, tile: (u32, u32)) -> Result<InFlight, PortError> {
        let out = self.pool.alloc_write()?;
        let opts = CallOptions { rev: doc.revision(), ..CallOptions::default() };
        let reply = self.device.start_call(Request::RenderTile { doc: doc.doc, tx: tile.0, ty: tile.1, out }, opts);
        Ok(InFlight { tile, out, reply })
    }

    /// Waits for a tile and seals its slot, or frees the slot if the render failed.
    async fn finish_tile(&self, InFlight { out, reply, .. }: InFlight) -> Result<Lease, PortError> {
        let sealed = match reply.await {
            Ok(Reply::Rendered { out: got }) if got == out => self.pool.seal(out),
            Ok(other) => Err(unexpected("RenderTile", &other)),
            Err(e) => Err(e),
        };
        if sealed.is_err() {
            // The generation bumps, so a late adapter write through this lease is detectable.
            self.release(out);
        }
        sealed
    }

    /// Copies a sealed tile into host memory and frees its slot.
    fn take_pixels(&self, lease: Lease) -> Result<Arc<[u8]>, PortError> {
        let mut px: Arc<[u8]> = std::iter::repeat_n(0, TILE_BYTES as usize).collect();
        let read = self.pool.read_into(lease, Arc::get_mut(&mut px).expect("not shared yet"));
        self.release(lease);
        read.map(|_| px)
    }

    /// Frees a slot. If that fails the slot leaks until the pool goes; nothing else would show it.
    fn release(&self, lease: Lease) {
        if let Err(leak) = self.pool.release(lease) {
            tracing::warn!(slot = lease.slot, "pool slot leaked: {leak}");
        }
    }

    /// Exports the document with its current state. Returns the bytes written.
    ///
    /// The adapter writes into a temp file next to `path` through a granted handle; the file
    /// replaces `path` only after the adapter replies `Exported`, so a failed, cancelled or
    /// crashed export leaves the old file (or none) in place.
    pub async fn export(&self, doc: &StubDoc, path: &str, sleep_ms: u32) -> Result<u64, PortError> {
        let path = absolute(path)?;
        let cannot = |e: std::io::Error| PortError::EngineError(format!("cannot write {path}: {e}"));
        let mut losses = 0;
        loop {
            let (epoch, _) = self.sync(doc).await?;
            let pending = atomic_file::Pending::new(std::path::Path::new(&path)).map_err(cannot)?;
            let file = Arc::new(pending.file().try_clone().map_err(cannot)?);
            let opts = CallOptions { rev: doc.revision(), files: vec![file], ..CallOptions::default() };
            match self.device.start_call(Request::Export { doc: doc.doc, file: FileRef(0), sleep_ms }, opts).await {
                Ok(Reply::Exported { bytes }) => {
                    pending.commit().map_err(cannot)?;
                    return Ok(bytes);
                }
                Ok(other) => return Err(unexpected("Export", &other)),
                Err(e) if self.can_repeat(epoch, &e, &mut losses) => {}
                Err(e) => return Err(e),
            }
        }
    }

    /// Stops restoring the document and tells the adapter to drop it.
    pub async fn close(&self, doc: StubDoc) -> Result<(), PortError> {
        lock(&self.docs).remove(&doc.doc);
        expect_done("Close", self.device.start_call(Request::Close { doc: doc.doc }, CallOptions::default()).await?)
    }
}

fn absolute(path: &str) -> Result<String, PortError> {
    let abs = std::path::absolute(path).map_err(|e| PortError::InvalidRequest(format!("bad path {path:?}: {e}")))?;
    abs.into_os_string().into_string().map_err(|p| PortError::InvalidRequest(format!("path is not UTF-8: {p:?}")))
}

fn unexpected(call: &str, reply: &Reply) -> PortError {
    PortError::EngineError(format!("adapter answered {call} with {reply:?}"))
}

fn expect_done(call: &str, reply: Reply) -> Result<(), PortError> {
    match reply {
        Reply::Done => Ok(()),
        other => Err(unexpected(call, &other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_replays_set_state_per_doc() {
        let tracker = Tracker::default();
        let state = StubState { invert: true, tint: Some([1, 2, 3]) };
        lock(&tracker).insert(4, Tracked { source: "/a.hstb".into(), state: state.clone(), rev: 7, held: None });
        lock(&tracker).insert(9, Tracked { source: "/b.hstb".into(), state: StubState::default(), rev: 0, held: None });
        let restore = StubRestore(tracker);
        let reqs = block_on(restore.restore());
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[0].rev, Some(Revision { doc: 4, rev: 7 }));
        assert!(matches!(&reqs[0].req, Request::SetState { doc: 4, source, state: s, .. } if source == "/a.hstb" && *s == state));
        assert!(matches!(&reqs[1].req, Request::SetState { doc: 9, .. }));
        // The sources do not exist: no grant, and the adapter will answer an error.
        assert!(reqs[0].files.is_empty());
    }

    /// The restore future is ready at once; poll it on a current-thread runtime.
    fn block_on<T>(f: BoxFuture<'_, T>) -> T {
        tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(f)
    }

    #[test]
    fn absolute_paths() {
        let p = absolute("x.hstb").unwrap();
        assert!(std::path::Path::new(&p).is_absolute());
        assert!(p.ends_with("x.hstb"));
    }
}
