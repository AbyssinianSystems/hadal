// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Host side of the raster port.
//!
//! - The host owns the document: [`RasterDoc`] has the graph and every layer tile. The adapter's
//!   copy is a cache (design 2.1).
//! - A document whose adapter copy is gone or in doubt (a restart, a failed or abandoned edit) is
//!   sent again whole before its next call. A call that loses the adapter is repeated once.
//! - The device, and when to leave a GPU for the CPU, are the harness's: [`DeviceClient`].
//! - A stroke is not in the host's tiles until it ends. Until then the host keeps its points, and paints
//!   it again after the document was sent again.
//! - A selection and what a fill changes are worked out in the adapter. The host fetches the tiles at once.
//! - Shared memory only carries tiles across (ADR-029): a slot is free again as soon as its
//!   tile has been copied out.

use crate::{
    ColorSpace, Content, Depth, DocSpec, FillPaint, Graph, GraphDelta, ImageLease, Layer, LayerId, MAX_TILE_BYTES, Plane, RasterPort, Rect,
    Reply, Request, SelectStep, SelectionTiles, TILE, check_canvas_tile, check_fill, check_stroke, check_tile_position,
    selection_tile_bytes,
};
use brush_model::{Point, Setup};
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

/// Points sent together at most, so that no request takes long.
const POINTS_AT_ONCE: usize = 256;

/// An image for a brush: 8-bit grey, row by row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrushImage {
    pub width: u32,
    pub height: u32,
    pub px: Arc<[u8]>,
}

/// A stroke that has not ended.
#[derive(Clone, Debug)]
struct OpenStroke {
    /// Another one each time it is sent.
    id: u64,
    layer: LayerId,
    plane: Plane,
    setup: Setup,
    images: [Option<BrushImage>; 3],
    points: Vec<Point>,
}

/// An open document as the host has it. A clone is a snapshot to go back to: tiles are shared, not
/// copied, and the adapter is brought back in line on the next call.
#[derive(Clone, Debug)]
pub struct RasterDoc {
    id: u64,
    spec: DocSpec,
    graph: Graph,
    tiles: BTreeMap<(LayerId, Plane), LayerTiles>,
    stroke: Option<OpenStroke>,
    /// `None`: everything can be painted.
    selection: Option<SelectionTiles>,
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

    /// The selection. `None` if there is none, and everything can be painted.
    pub fn selection(&self) -> Option<&SelectionTiles> {
        self.selection.as_ref()
    }

    /// Whether a stroke is open.
    pub fn is_painting(&self) -> bool {
        self.stroke.is_some()
    }

    fn check_not_painting(&self) -> Result<(), PortError> {
        if self.is_painting() { Err(PortError::InvalidRequest("a stroke is open".into())) } else { Ok(()) }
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

/// What the adapter works out and the host then fetches.
enum Job {
    StrokeEnd,
    Fill(LayerId, Plane, FillPaint),
    Select(SelectStep),
}

/// What came of a [`Job`].
enum Fetched {
    Painted { dirty: Vec<Rect>, on: (LayerId, Plane), tiles: Vec<TileEdit> },
    Selected(SelectionTiles),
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
        let mut doc = RasterDoc { id, spec, graph, tiles: BTreeMap::new(), stroke: None, selection: None, rev: 0, link: Arc::default() };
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
        doc.check_not_painting()?;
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
        doc.check_not_painting()?;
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
        write_all(tiles, &edits);
        let Some(epoch) = self.begin_edit(doc) else { return self.resend(doc).await };
        let sent = self.send_tiles(doc, edits.into_iter().map(|(at, tile)| (layer, plane, at, tile)).collect()).await;
        self.end_edit(doc, epoch, sent).await
    }

    /// Starts a stroke, which [`RasterClient::render`] shows as it grows. Until it ends or is cancelled
    /// the document takes no other edit.
    ///
    /// A stroke the port forbids is refused here and leaves `doc` alone. After any other error, here or
    /// in the calls below, the stroke is gone and `doc` is as it was before: treat the whole canvas as
    /// changed. Only `AdapterLost` keeps it, and the next call tries again.
    pub async fn begin_stroke(
        &self,
        doc: &mut RasterDoc,
        layer: LayerId,
        plane: Plane,
        setup: Setup,
        images: [Option<BrushImage>; 3],
    ) -> Result<(), PortError> {
        doc.check_not_painting()?;
        check_stroke(&doc.graph, layer, plane, &setup, images.each_ref().map(|i| i.as_ref().map(|i| (i.width, i.height))))?;
        for i in images.iter().flatten() {
            if i.px.len() as u64 != u64::from(i.width) * u64::from(i.height) {
                return Err(PortError::InvalidRequest(format!("{} bytes for an image of {} x {}", i.px.len(), i.width, i.height)));
            }
        }
        doc.stroke = Some(OpenStroke { id: 0, layer, plane, setup, images, points: vec![] });
        let done = match self.begin_edit(doc) {
            None => self.resend(doc).await,
            Some(epoch) => {
                let sent = self.send_stroke(doc).await;
                self.end_edit(doc, epoch, sent).await
            }
        };
        or_drop_stroke(doc, done).map(|_| ())
    }

    /// Goes on with the stroke through `points` and returns the canvas pixels to render again.
    pub async fn add_points(&self, doc: &mut RasterDoc, points: &[Point]) -> Result<Vec<Rect>, PortError> {
        points.iter().try_for_each(Point::validate).map_err(PortError::InvalidRequest)?;
        doc.stroke.as_mut().ok_or_else(no_stroke)?.points.extend(points);
        let done = match self.begin_edit(doc) {
            None => self.resend(doc).await,
            Some(epoch) => {
                let sent = self.send_points(doc, points).await;
                self.end_edit(doc, epoch, sent).await
            }
        };
        or_drop_stroke(doc, done)
    }

    /// Ends the stroke: what it painted is now in the document's tiles. Returns the canvas pixels to
    /// render again.
    pub async fn end_stroke(&self, doc: &mut RasterDoc) -> Result<Vec<Rect>, PortError> {
        if !doc.is_painting() {
            return Err(no_stroke());
        }
        let done = self.fetch(doc, &Job::StrokeEnd).await;
        or_drop_stroke(doc, done)
    }

    /// Changes what is selected (`Request::Select`). The picture stays as it is.
    ///
    /// A step the port forbids is refused here. After any error `doc` has the selection it had.
    pub async fn select(&self, doc: &mut RasterDoc, step: SelectStep) -> Result<(), PortError> {
        doc.check_not_painting()?;
        step.validate()?;
        self.fetch(doc, &Job::Select(step)).await.map(|_| ())
    }

    /// Replaces the selection whole, as to go back to an earlier one. Only tiles that differ are sent. Errors
    /// as in [`RasterClient::apply`].
    pub async fn set_selection(&self, doc: &mut RasterDoc, selection: Option<SelectionTiles>) -> Result<(), PortError> {
        doc.check_not_painting()?;
        let bytes = selection_tile_bytes(doc.spec.depth);
        for (at, tile) in selection.iter().flatten() {
            check_canvas_tile(doc.size(), 0, *at)?;
            if tile.len() != bytes {
                return Err(PortError::InvalidRequest(format!("selection tile {at:?} has {} bytes, expected {bytes}", tile.len())));
            }
        }
        let before = std::mem::replace(&mut doc.selection, selection);
        let Some(epoch) = self.begin_edit(doc) else { return self.resend(doc).await.map(|_| ()) };
        let sent = self.send_selection(doc, before.as_ref()).await.map(|()| vec![]);
        self.end_edit(doc, epoch, sent).await.map(|_| ())
    }

    /// Puts a colour on a plane as far as it is selected, and returns the canvas pixels to render again.
    ///
    /// A fill the port forbids is refused here. After any error `doc` is as it was before.
    pub async fn fill(&self, doc: &mut RasterDoc, layer: LayerId, plane: Plane, paint: FillPaint) -> Result<Vec<Rect>, PortError> {
        doc.check_not_painting()?;
        check_fill(&doc.graph, doc.spec.depth, layer, plane, &paint)?;
        self.fetch(doc, &Job::Fill(layer, plane, paint)).await
    }

    /// Has the adapter do `job`, and takes over what came of it. Returns the canvas pixels to render again.
    async fn fetch(&self, doc: &mut RasterDoc, job: &Job) -> Result<Vec<Rect>, PortError> {
        let (mut losses, mut resent) = (0, false);
        loop {
            // In doubt until the tiles are here: they are nowhere else.
            let epoch = match self.begin_edit(doc) {
                Some(epoch) => epoch,
                None => {
                    resent = true;
                    let epoch = self.sync(doc).await?;
                    doc.renew();
                    epoch
                }
            };
            let dirty = match self.fetch_once(doc, job).await {
                Ok(Fetched::Painted { dirty, on, tiles }) => {
                    write_all(doc.tiles.entry(on).or_default(), &tiles);
                    doc.stroke = None;
                    dirty
                }
                Ok(Fetched::Selected(tiles)) => {
                    doc.selection = if matches!(job, Job::Select(SelectStep::Drop)) { None } else { Some(tiles) };
                    vec![]
                }
                Err(e) if self.device.lost(epoch, &e) && self.device.may_repeat(&mut losses) => continue,
                Err(e) => return Err(e),
            };
            doc.set_held(epoch);
            return Ok(if resent { doc.whole() } else { dirty });
        }
    }

    async fn fetch_once(&self, doc: &RasterDoc, job: &Job) -> Result<Fetched, PortError> {
        let id = doc.id;
        let (req, on) = match job {
            Job::StrokeEnd => {
                let stroke = doc.stroke.as_ref().ok_or_else(no_stroke)?;
                (Request::StrokeEnd { doc: id, stroke: stroke.id }, (stroke.layer, stroke.plane))
            }
            Job::Fill(layer, plane, paint) => (Request::Fill { doc: id, layer: *layer, plane: *plane, paint: *paint }, (*layer, *plane)),
            Job::Select(step) => return self.fetch_selection(doc, step).await.map(Fetched::Selected),
        };
        let (dirty, tiles) = match self.device.start_call(req, doc.options()).await? {
            Reply::Painted { dirty, tiles } => (dirty, tiles),
            other => return Err(unexpected(&other)),
        };
        let read = |&(tx, ty): &_, out| Request::ReadTile { doc: id, layer: on.0, plane: on.1, tx, ty, out };
        let tiles = self.fetch_tiles(doc, tiles, on.1.tile_bytes(doc.spec.depth), read).await?;
        Ok(Fetched::Painted { dirty, on, tiles })
    }

    async fn fetch_selection(&self, doc: &RasterDoc, step: &SelectStep) -> Result<SelectionTiles, PortError> {
        let select = Request::Select { doc: doc.id, step: step.clone() };
        let (full, partly) = match self.device.start_call(select, doc.options()).await? {
            Reply::Selected { full, partly } => (full, partly),
            other => return Err(unexpected(&other)),
        };
        let bytes = selection_tile_bytes(doc.spec.depth);
        let read = |&(tx, ty): &_, out| Request::ReadSelection { doc: doc.id, tx, ty, out };
        // The full ones are all the same, and mostly the most.
        let one = self.fetch_tiles(doc, full.first().copied().into_iter().collect(), bytes, read).await?;
        let whole = one.into_iter().find_map(|(_, tile)| tile);
        let partly = self.fetch_tiles(doc, partly, bytes, read).await?;
        let full = full.into_iter().filter_map(|at| Some((at, whole.clone()?)));
        Ok(full.chain(partly.into_iter().filter_map(|(at, tile)| Some((at, tile?)))).collect())
    }

    /// Copies tiles of `bytes` out of the adapter. `None`: it has no such tile.
    async fn fetch_tiles<K>(
        &self,
        doc: &RasterDoc,
        tiles: Vec<K>,
        bytes: usize,
        read: impl Fn(&K, Lease) -> Request,
    ) -> Result<Vec<(K, Option<Arc<[u8]>>)>, PortError> {
        let start = |at: &K| {
            let out = self.pool.alloc_write()?;
            Ok((out, self.device.start_call(read(at, out), doc.options())))
        };
        let end = |at, out, reply| match reply {
            Ok(Reply::Done) => {
                self.release(out);
                Ok((at, None))
            }
            reply => Ok((at, Some(self.fetched(out, reply, bytes)?))),
        };
        self.pipeline(tiles, start, end).await
    }

    /// Ends the stroke and leaves the document as it was before. Returns the canvas pixels to render
    /// again.
    pub async fn cancel_stroke(&self, doc: &mut RasterDoc) -> Result<Vec<Rect>, PortError> {
        let stroke = doc.stroke.take().ok_or_else(no_stroke)?.id;
        let Some(epoch) = self.begin_edit(doc) else { return self.resend(doc).await };
        let reply = self.device.start_call(Request::StrokeCancel { doc: doc.id, stroke }, doc.options()).await;
        self.end_edit(doc, epoch, reply.and_then(expect_applied)).await
    }

    /// Paints a whole stroke. Returns the canvas pixels to render again.
    pub async fn paint(
        &self,
        doc: &mut RasterDoc,
        layer: LayerId,
        plane: Plane,
        stroke: &brush_model::Stroke,
        images: [Option<BrushImage>; 3],
    ) -> Result<Vec<Rect>, PortError> {
        stroke.points.iter().try_for_each(Point::validate).map_err(PortError::InvalidRequest)?;
        self.begin_stroke(doc, layer, plane, stroke.setup.clone(), images).await?;
        let mut dirty = self.add_points(doc, &stroke.points).await?;
        dirty.extend(self.end_stroke(doc).await?);
        Ok(dirty)
    }

    /// The open stroke as far as it is.
    async fn send_stroke(&self, doc: &mut RasterDoc) -> Result<Vec<Rect>, PortError> {
        // Edits and resends each make a new revision.
        doc.stroke.iter_mut().for_each(|s| s.id = doc.rev);
        let Some(stroke) = &doc.stroke else { return Ok(vec![]) };
        let mut leases = [None; 3];
        let mut filled = Ok(());
        for (to, image) in leases.iter_mut().zip(&stroke.images) {
            if let Some(i) = image
                && filled.is_ok()
            {
                filled = self.filled(&i.px).map(|px| *to = Some(ImageLease { width: i.width, height: i.height, px }));
            }
        }
        let begun = match filled {
            Err(e) => Err(e),
            Ok(()) => {
                let (layer, plane, setup) = (stroke.layer, stroke.plane, stroke.setup.clone());
                let begin = Request::StrokeBegin { doc: doc.id, stroke: stroke.id, layer, plane, setup: Box::new(setup), images: leases };
                self.device.start_call(begin, doc.options()).await.and_then(expect_done)
            }
        };
        leases.into_iter().flatten().for_each(|i| self.release(i.px));
        begun?;
        self.send_points(doc, &stroke.points).await
    }

    /// One request after the other: their order counts.
    async fn send_points(&self, doc: &RasterDoc, points: &[Point]) -> Result<Vec<Rect>, PortError> {
        let stroke = doc.stroke.as_ref().ok_or_else(no_stroke)?.id;
        let mut dirty = vec![];
        for some in points.chunks(POINTS_AT_ONCE) {
            let add = Request::StrokeAdd { doc: doc.id, stroke, points: some.to_vec() };
            dirty.extend(expect_applied(self.device.start_call(add, doc.options()).await?)?);
        }
        Ok(dirty)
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
        self.pipeline(tiles.to_vec(), start, |at, out, reply| Ok((at, self.fetched(out, reply, bytes)?))).await
    }

    /// The first `bytes` of a slot the adapter has filled. Frees the slot.
    fn fetched(&self, out: Lease, reply: Result<Reply, PortError>, bytes: usize) -> Result<Arc<[u8]>, PortError> {
        let tile = self.sealed(out, reply)?;
        let mut px: Arc<[u8]> = std::iter::repeat_n(0, bytes).collect();
        let read = self.pool.read_into(tile, Arc::get_mut(&mut px).expect("not shared yet"));
        self.release(tile);
        read.map(|_| px)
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

    /// Paints on a document of its own and throws it away. An adapter compiles shaders when they are first
    /// needed, which takes a while on a GPU: after this it has them for the usual document and stroke.
    pub async fn warm_up(&self) -> Result<(), PortError> {
        let layer = Layer::new(LayerId(1), Content::pixels([0, 0]));
        let spec = DocSpec { width: TILE, height: TILE, depth: Depth::U8, color_space: ColorSpace::Srgb };
        let mut doc = self.create(spec, Graph { layers: vec![layer] }).await?;
        let painted = self.paint_and_take_back(&mut doc).await;
        painted.and(self.close(doc).await)
    }

    async fn paint_and_take_back(&self, doc: &mut RasterDoc) -> Result<(), PortError> {
        self.begin_stroke(doc, LayerId(1), Plane::Pixels, Setup::default(), [None, None, None]).await?;
        // Two points: one alone may paint nothing yet.
        let (near, far) = (TILE as f32 / 4.0, TILE as f32 / 2.0);
        self.add_points(doc, &[Point::new(near, near, 0.0), Point::new(far, far, 16.0)]).await?;
        self.render(doc, 0, &[(0, 0)]).await?;
        self.cancel_stroke(doc).await.map(|_| ())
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

    async fn send_document(&self, doc: &mut RasterDoc) -> Result<(), PortError> {
        let set = Request::SetDocument { doc: doc.id, spec: doc.spec.clone(), graph: doc.graph.clone() };
        expect_done(self.device.start_call(set, doc.options()).await?)?;
        let tiles =
            doc.tiles.iter().flat_map(|(&(layer, plane), tiles)| tiles.iter().map(move |(&at, t)| (layer, plane, at, Some(t.clone()))));
        self.send_tiles(doc, tiles.collect()).await?;
        self.send_selection(doc, None).await?;
        self.send_stroke(doc).await.map(|_| ())
    }

    /// Gives the adapter the document's selection in place of `before`, which it has.
    async fn send_selection(&self, doc: &RasterDoc, before: Option<&SelectionTiles>) -> Result<(), PortError> {
        let select = async |step| match self.device.start_call(Request::Select { doc: doc.id, step }, doc.options()).await? {
            Reply::Selected { .. } => Ok(()),
            other => Err(unexpected(&other)),
        };
        let Some(now) = &doc.selection else {
            return if before.is_some() { select(SelectStep::Drop).await } else { Ok(()) };
        };
        if before.is_none() {
            select(SelectStep::Nothing).await?;
        }
        let none = SelectionTiles::new();
        let before = before.unwrap_or(&none);
        let same = |at: &(u32, u32), tile: &Arc<[u8]>| before.get(at).is_some_and(|b| Arc::ptr_eq(b, tile) || b == tile);
        let new = now.iter().filter(|(at, tile)| !same(at, tile)).map(|(at, tile)| (*at, Some(tile.clone())));
        let gone = before.keys().filter(|at| !now.contains_key(at)).map(|at| (*at, None));
        let start = |((tx, ty), bytes): &((u32, u32), Option<Arc<[u8]>>)| {
            let tile = bytes.as_ref().map(|b| self.filled(b)).transpose()?;
            Ok((tile, self.device.start_call(Request::WriteSelection { doc: doc.id, tx: *tx, ty: *ty, tile }, doc.options())))
        };
        let end = |_, tile: Option<Lease>, reply: Result<Reply, PortError>| {
            tile.into_iter().for_each(|t| self.release(t));
            expect_done(reply?)
        };
        self.pipeline(new.chain(gone).collect(), start, end).await.map(|_| ())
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

fn write_all(tiles: &mut LayerTiles, edits: &[TileEdit]) {
    for (at, tile) in edits {
        match tile {
            Some(t) => drop(tiles.insert(*at, t.clone())),
            None => drop(tiles.remove(at)),
        }
    }
}

fn check_tiles(doc: &RasterDoc, level: u8, tiles: &[(u32, u32)]) -> Result<(), PortError> {
    tiles.iter().try_for_each(|&at| check_canvas_tile(doc.size(), level, at))
}

fn no_stroke() -> PortError {
    PortError::InvalidRequest("no stroke is open".into())
}

/// Goes back to before the stroke if the engine will not paint it: it would refuse it every time.
fn or_drop_stroke<T>(doc: &mut RasterDoc, done: Result<T, PortError>) -> Result<T, PortError> {
    if let Err(e) = &done
        && !matches!(e, PortError::AdapterLost(_))
    {
        doc.stroke = None;
        doc.renew();
    }
    done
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
