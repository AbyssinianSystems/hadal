// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Host side of the raster port.
//!
//! - The host owns the document: [`RasterDoc`] has the graph and every layer tile. The adapter's
//!   copy is a cache (design 2.1).
//! - A document whose adapter copy is gone or in doubt (a restart, a failed or abandoned edit) is
//!   sent again whole before its next call. A call that loses the adapter is repeated once.
//! - The device, and when to leave a GPU for the CPU, are the harness's: [`DeviceClient`].
//! - Shared memory only carries tiles across (ADR-029): a slot is free again as soon as its
//!   tile has been copied out.

use crate::{
    DocSpec, Graph, GraphDelta, LayerId, MAX_TILE_BYTES, Plane, RasterPort, Rect, Reply, Request, check_canvas_tile, check_tile_position,
};
use port_harness::device::{Device, DeviceChoice, DeviceReply, DeviceRequest, DeviceStatus};
use port_harness::device_client::{DeviceClient, DevicePort, Epoch, PendingReply};
use port_harness::pool::{HostPool, Lease};
use port_harness::supervisor::{CallOptions, Client, HealthConfig, Launch, RestartPolicy, Supervisor};
use port_harness::{PortDescriptor, PortError, Revision};
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// Tile slots in the shared pool: 16 MiB. Enough for the tiles in flight, whatever the size of
/// the documents.
const POOL_SLOTS: u32 = 16;
/// Tiles in flight at most, so half the slots stay free for whoever shares the pool.
const MAX_IN_FLIGHT: usize = POOL_SLOTS as usize / 2;

/// A plane's tiles by `(tx, ty)` in its own coordinates, each [`Plane::tile_bytes`] long.
pub type LayerTiles = BTreeMap<(i32, i32), Arc<[u8]>>;

/// One tile to write, or to clear with `None`.
pub type TileEdit = ((i32, i32), Option<Arc<[u8]>>);

/// A composited tile's `(tx, ty)` and its pixels ([`Plane::Pixels`] at the document's depth).
pub type RenderedTile = ((u32, u32), Arc<[u8]>);

/// An open document as the host has it. A clone is a snapshot to go back to: tiles are shared, not
/// copied, and the adapter is brought back in line on the next call.
#[derive(Clone, Debug)]
pub struct RasterDoc {
    id: u64,
    spec: DocSpec,
    graph: Graph,
    tiles: BTreeMap<(LayerId, Plane), LayerTiles>,
    /// Names this exact state among all clones.
    rev: u64,
    link: Arc<Mutex<Link>>,
}

/// What clones of a document share: they are one document to the adapter.
#[derive(Debug, Default)]
struct Link {
    /// The highest revision given out. Only ever rises: the host drops replies to older ones.
    last_rev: u64,
    /// The revision the adapter has, and since when. `None`: in doubt.
    held: Option<(u64, Epoch)>,
}

impl DevicePort for RasterPort {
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

impl RasterDoc {
    /// The id in this port's requests.
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn spec(&self) -> &DocSpec {
        &self.spec
    }

    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    /// The tiles of one plane. `None` if none was written.
    pub fn tiles(&self, layer: LayerId, plane: Plane) -> Option<&LayerTiles> {
        self.tiles.get(&(layer, plane))
    }

    pub fn size(&self) -> (u32, u32) {
        (self.spec.width, self.spec.height)
    }

    fn link(&self) -> MutexGuard<'_, Link> {
        // Plain numbers, so a poisoned lock is still usable.
        self.link.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Gives the document a revision no other state has, and puts the adapter's copy in doubt.
    /// Returns the epoch it was held in, if it was this state.
    fn renew(&mut self) -> Option<Epoch> {
        let mut link = self.link();
        let held = link.held.take().filter(|(rev, _)| *rev == self.rev);
        link.last_rev += 1;
        let rev = link.last_rev;
        drop(link);
        self.rev = rev;
        held.map(|(_, epoch)| epoch)
    }

    fn set_held(&self, epoch: Epoch) {
        let mut link = self.link();
        // Unless a clone has moved the adapter on.
        if link.last_rev == self.rev {
            link.held = Some((self.rev, epoch));
        }
    }

    fn whole(&self) -> Vec<Rect> {
        vec![[0, 0, self.spec.width, self.spec.height]]
    }

    fn options(&self) -> CallOptions<RasterPort> {
        CallOptions { rev: Some(Revision { doc: self.id, rev: self.rev }), ..CallOptions::default() }
    }
}

/// A tile to write: its layer, plane and position, and its bytes (`None` clears it).
type TileWrite = (LayerId, Plane, (i32, i32), Option<Arc<[u8]>>);

pub struct RasterClient {
    pub client: Client<RasterPort>,
    pub pool: Arc<HostPool>,
    device: DeviceClient<RasterPort>,
}

impl RasterClient {
    /// Starts the supervised adapter and its tile pool.
    pub async fn start(launch: Launch<RasterPort>) -> Result<RasterClient, PortError> {
        let pool = Self::new_pool()?;
        let client = Supervisor::start(launch, Some(pool.clone()), RestartPolicy::default(), HealthConfig::default(), None).await?;
        Ok(RasterClient::attach(client, pool))
    }

    /// Wraps a client someone else started with a pool from [`RasterClient::new_pool`].
    pub fn attach(client: Client<RasterPort>, pool: Arc<HostPool>) -> RasterClient {
        RasterClient { device: DeviceClient::new(client.clone()), client, pool }
    }

    pub fn new_pool() -> Result<Arc<HostPool>, PortError> {
        HostPool::create(RasterPort::RESOURCE_PREFIX, POOL_SLOTS, MAX_TILE_BYTES).map(Arc::new)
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

    /// Opens a document. Its layers have no tiles yet: see [`RasterClient::write_tiles`].
    pub async fn create(&self, spec: DocSpec, graph: Graph) -> Result<RasterDoc, PortError> {
        // Unique over every client, so two of them can share an adapter.
        static NEXT: AtomicU64 = AtomicU64::new(1);
        spec.validate()?;
        graph.validate()?;
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut doc = RasterDoc { id, spec, graph, tiles: BTreeMap::new(), rev: 0, link: Arc::default() };
        self.sync(&mut doc).await?;
        Ok(doc)
    }

    /// Edits the graph, all of `deltas` or none, and returns the canvas pixels to render again.
    /// Tiles of layers and masks that are gone are dropped.
    ///
    /// Edits the port forbids are refused here and leave `doc` alone. After any other error `doc`
    /// has the edit and the adapter may not: treat the whole canvas as changed. The caller either
    /// keeps the edit (the next call sends the document again) or goes back to a clone.
    pub async fn apply(&self, doc: &mut RasterDoc, deltas: Vec<GraphDelta>) -> Result<Vec<Rect>, PortError> {
        doc.graph = doc.graph.applied(&deltas)?;
        let RasterDoc { graph, tiles, .. } = doc;
        tiles.retain(|&(layer, plane), _| graph.has_plane(layer, plane));
        let Some(epoch) = self.begin_edit(doc) else { return self.resend(doc).await };
        let reply = self.device.start_call(Request::ApplyDelta { doc: doc.id, deltas }, doc.options()).await;
        self.end_edit(doc, epoch, reply.and_then(expect_applied)).await
    }

    /// Writes or clears tiles of one plane and returns the canvas pixels to render again. Errors
    /// as in [`RasterClient::apply`].
    pub async fn write_tiles(
        &self,
        doc: &mut RasterDoc,
        layer: LayerId,
        plane: Plane,
        edits: Vec<TileEdit>,
    ) -> Result<Vec<Rect>, PortError> {
        if !doc.graph.has_plane(layer, plane) {
            return Err(PortError::InvalidRequest(format!("{layer:?} has no {plane:?} plane")));
        }
        let want = plane.tile_bytes(doc.spec.depth);
        for ((tx, ty), tile) in &edits {
            check_tile_position(*tx, *ty)?;
            if let Some(t) = tile
                && t.len() != want
            {
                return Err(PortError::InvalidRequest(format!("tile ({tx}, {ty}) has {} bytes, expected {want}", t.len())));
            }
        }
        let tiles = doc.tiles.entry((layer, plane)).or_default();
        for (at, tile) in &edits {
            match tile {
                Some(t) => drop(tiles.insert(*at, t.clone())),
                None => drop(tiles.remove(at)),
            }
        }
        let Some(epoch) = self.begin_edit(doc) else { return self.resend(doc).await };
        let sent = self.send_tiles(doc, edits.into_iter().map(|(at, tile)| (layer, plane, at, tile)).collect()).await;
        self.end_edit(doc, epoch, sent).await
    }

    /// Composites `tiles` (`(tx, ty)` in the grid of `level`), several at a time. All or nothing.
    /// List the ones on screen first: they finish roughly in order.
    pub async fn render(&self, doc: &mut RasterDoc, level: u8, tiles: &[(u32, u32)]) -> Result<Vec<RenderedTile>, PortError> {
        check_tiles(doc, level, tiles)?;
        let mut losses = 0;
        loop {
            let epoch = self.sync(doc).await?;
            match self.render_once(doc, level, tiles).await {
                Err(e) if self.device.lost(epoch, &e) && self.device.may_repeat(&mut losses) => {}
                other => return other,
            }
        }
    }

    async fn render_once(&self, doc: &RasterDoc, level: u8, tiles: &[(u32, u32)]) -> Result<Vec<RenderedTile>, PortError> {
        let bytes = Plane::Pixels.tile_bytes(doc.spec.depth);
        let start = |&at: &_| self.request_render(doc, level, at);
        let end = |at, out, reply| {
            let tile = self.sealed(out, reply)?;
            let mut px: Arc<[u8]> = std::iter::repeat_n(0, bytes).collect();
            let read = self.pool.read_into(tile, Arc::get_mut(&mut px).expect("not shared yet"));
            self.release(tile);
            read.map(|_| (at, px))
        };
        self.pipeline(tiles.to_vec(), start, end).await
    }

    /// Composites one tile and leaves it in the pool as a committed read lease, which the caller
    /// releases. For tests that need one, so a lost adapter is not tried again;
    /// [`RasterClient::render`] is the usual way.
    pub async fn render_to_slot(&self, doc: &mut RasterDoc, level: u8, tile: (u32, u32)) -> Result<Lease, PortError> {
        check_tiles(doc, level, &[tile])?;
        self.sync(doc).await?;
        let (out, reply) = self.request_render(doc, level, tile)?;
        self.sealed(out, reply.await)
    }

    /// Drops the adapter's copy.
    pub async fn close(&self, doc: RasterDoc) -> Result<(), PortError> {
        expect_done(self.device.start_call(Request::Close { doc: doc.id }, CallOptions::default()).await?)
    }

    /// Marks the adapter's copy as in doubt until the edit is confirmed, so an edit whose future is
    /// dropped halfway is repaired too. `None` if the adapter needs the whole document anyway.
    fn begin_edit(&self, doc: &mut RasterDoc) -> Option<Epoch> {
        doc.renew().filter(|&epoch| self.device.still(epoch))
    }

    async fn end_edit(&self, doc: &mut RasterDoc, epoch: Epoch, edit: Result<Vec<Rect>, PortError>) -> Result<Vec<Rect>, PortError> {
        match edit {
            Ok(dirty) => {
                doc.set_held(epoch);
                Ok(dirty)
            }
            Err(e) if self.device.lost(epoch, &e) => self.resend(doc).await,
            Err(e) => Err(e),
        }
    }

    async fn resend(&self, doc: &mut RasterDoc) -> Result<Vec<Rect>, PortError> {
        self.sync(doc).await?;
        Ok(doc.whole())
    }

    /// Makes sure the adapter has `doc`, on a working device, and tries again if it goes down on
    /// the way. Returns the epoch that holds for.
    async fn sync(&self, doc: &mut RasterDoc) -> Result<Epoch, PortError> {
        let mut losses = 0;
        loop {
            let epoch = match self.device.ready().await {
                Ok(epoch) => epoch,
                Err(PortError::AdapterLost(_)) if self.device.may_repeat(&mut losses) => continue,
                Err(e) => return Err(e),
            };
            if doc.link().held == Some((doc.rev, epoch)) {
                return Ok(epoch);
            }
            doc.renew();
            match self.send_document(doc).await {
                Ok(()) => doc.set_held(epoch),
                Err(e) if self.device.lost(epoch, &e) && self.device.may_repeat(&mut losses) => {}
                Err(e) => return Err(e),
            }
        }
    }

    async fn send_document(&self, doc: &RasterDoc) -> Result<(), PortError> {
        let set = Request::SetDocument { doc: doc.id, spec: doc.spec.clone(), graph: doc.graph.clone() };
        expect_done(self.device.start_call(set, doc.options()).await?)?;
        let tiles =
            doc.tiles.iter().flat_map(|(&(layer, plane), tiles)| tiles.iter().map(move |(&at, t)| (layer, plane, at, Some(t.clone()))));
        self.send_tiles(doc, tiles.collect()).await.map(|_| ())
    }

    /// Returns every rect the tiles changed.
    async fn send_tiles(&self, doc: &RasterDoc, tiles: Vec<TileWrite>) -> Result<Vec<Rect>, PortError> {
        let dirty = self
            .pipeline(
                tiles,
                |(layer, plane, (tx, ty), bytes)| {
                    let tile = bytes.as_ref().map(|b| self.filled(b)).transpose()?;
                    let req = Request::WriteTile { doc: doc.id, layer: *layer, plane: *plane, tx: *tx, ty: *ty, tile };
                    Ok((tile, self.device.start_call(req, doc.options())))
                },
                |_, tile, reply| {
                    if let Some(t) = tile {
                        self.release(t);
                    }
                    expect_applied(reply?)
                },
            )
            .await?;
        Ok(dirty.into_iter().flatten().collect())
    }

    /// Starts a request per item, a few in flight at a time, and ends each in order. `end` runs for
    /// every request that was started, also after a failure: a slot is free again only once no
    /// request names it (design 3.4). The first error is the result.
    async fn pipeline<K, L, R>(
        &self,
        items: Vec<K>,
        start: impl Fn(&K) -> Result<(L, PendingReply<RasterPort>), PortError>,
        end: impl Fn(K, L, Result<Reply, PortError>) -> Result<R, PortError>,
    ) -> Result<Vec<R>, PortError> {
        // Two per worker: one running, one queued behind it.
        let workers = self.client.hello().map_or(1, |h| h.max_concurrency) as usize;
        let window = (workers * 2).clamp(1, MAX_IN_FLIGHT);
        let mut done = Vec::with_capacity(items.len());
        let mut items = items.into_iter();
        let mut in_flight = VecDeque::new();
        let mut failed = None;
        loop {
            while failed.is_none() && in_flight.len() < window {
                let Some(item) = items.next() else { break };
                match start(&item) {
                    Ok((lease, reply)) => in_flight.push_back((item, lease, reply)),
                    Err(e) => failed = Some(e),
                }
            }
            let Some((item, lease, reply)) = in_flight.pop_front() else { break };
            match end(item, lease, reply.await) {
                Ok(r) => done.push(r),
                Err(e) => failed = failed.or(Some(e)),
            }
        }
        failed.map_or(Ok(done), Err)
    }

    fn request_render(&self, doc: &RasterDoc, level: u8, (tx, ty): (u32, u32)) -> Result<(Lease, PendingReply<RasterPort>), PortError> {
        let out = self.pool.alloc_write()?;
        let req = Request::RenderTile { doc: doc.id, level, tx, ty, out };
        Ok((out, self.device.start_call(req, doc.options())))
    }

    /// Commits a rendered slot, or frees it if the render failed.
    fn sealed(&self, out: Lease, reply: Result<Reply, PortError>) -> Result<Lease, PortError> {
        let sealed = match reply {
            Ok(Reply::Rendered { out: got }) if got == out => self.pool.seal(out),
            Ok(other) => Err(unexpected(&other)),
            Err(e) => Err(e),
        };
        if sealed.is_err() {
            self.release(out);
        }
        sealed
    }

    /// A committed slot that starts with `bytes`.
    fn filled(&self, bytes: &[u8]) -> Result<Lease, PortError> {
        let out = self.pool.alloc_write()?;
        let sealed = self.pool.write(out).and_then(|buf| {
            buf[..bytes.len()].copy_from_slice(bytes);
            self.pool.seal(out)
        });
        if sealed.is_err() {
            self.release(out);
        }
        sealed
    }

    /// Frees a slot. If that fails the slot leaks until the pool goes: say so.
    fn release(&self, lease: Lease) {
        if let Err(e) = self.pool.release(lease) {
            tracing::warn!(slot = lease.slot, "raster pool slot leaked: {e}");
        }
    }
}

fn check_tiles(doc: &RasterDoc, level: u8, tiles: &[(u32, u32)]) -> Result<(), PortError> {
    tiles.iter().try_for_each(|&at| check_canvas_tile(doc.size(), level, at))
}

fn unexpected(reply: &Reply) -> PortError {
    PortError::EngineError(format!("the adapter sent the wrong kind of reply: {reply:?}"))
}

fn expect_done(reply: Reply) -> Result<(), PortError> {
    match reply {
        Reply::Done => Ok(()),
        other => Err(unexpected(&other)),
    }
}

fn expect_applied(reply: Reply) -> Result<Vec<Rect>, PortError> {
    match reply {
        Reply::Applied { dirty } => Ok(dirty),
        other => Err(unexpected(&other)),
    }
}
