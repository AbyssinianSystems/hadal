// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Host side of the image codec port: typed calls over the supervised adapter. Knows no suite
//! types; `abyss-hadal-port-image-host` builds on it.
//!
//! - The adapter opens no path (ADR-014): this side opens the source read-only, or creates the
//!   temp file an encode goes to, and grants the handle.
//! - Nothing is replayed after a restart. Decoded pixels are only held between
//!   [`ImageClient::open`] and [`ImageClient::close`]; if the adapter goes down in between, the
//!   calls fail and the caller opens the file again.

use crate::{Depth, EncodeSpec, ImageInfo, ImagePort, MAX_TILE_BYTES, Reply, Request, tiles};
use port_harness::grant::FileRef;
use port_harness::pool::{HostPool, Lease};
use port_harness::supervisor::{CallOptions, Client, HealthConfig, Launch, RestartPolicy, Supervisor};
use port_harness::{PortDescriptor, PortError};
use std::path::Path;
use std::sync::Arc;

/// An image the adapter holds decoded. Give it back with [`ImageClient::close`].
#[derive(Debug)]
pub struct OpenImage {
    id: u64,
    pub info: ImageInfo,
}

pub struct ImageClient {
    pub client: Client<ImagePort>,
    pub pool: Arc<HostPool>,
}

impl ImageClient {
    /// Starts the supervised adapter with a pool of `slots` tiles. Each call holds at most one
    /// slot beyond the leases the caller keeps.
    pub async fn start(launch: Launch<ImagePort>, slots: u32) -> Result<ImageClient, PortError> {
        let pool = Arc::new(HostPool::create(ImagePort::RESOURCE_PREFIX, slots, MAX_TILE_BYTES)?);
        let client = Supervisor::start(launch, Some(pool.clone()), RestartPolicy::default(), HealthConfig::default(), None).await?;
        Ok(ImageClient { client, pool })
    }

    /// Wraps a client someone else started (conformance sessions).
    pub fn attach(client: Client<ImagePort>, pool: Arc<HostPool>) -> ImageClient {
        ImageClient { client, pool }
    }

    /// Decodes `path` in the adapter.
    pub async fn open(&self, path: &Path) -> Result<OpenImage, PortError> {
        let file = std::fs::File::open(path).map_err(|e| PortError::EngineError(format!("cannot read the file: {e}")))?;
        let req = Request::Open { name: path.display().to_string(), file: FileRef(0) };
        match self.client.call(req, grant(file)).await? {
            Reply::Opened { image, info } => Ok(OpenImage { id: image, info }),
            other => Err(unexpected("Open", &other)),
        }
    }

    /// What the image at `path` is, without decoding it.
    pub async fn probe(&self, path: &Path) -> Result<ImageInfo, PortError> {
        let file = std::fs::File::open(path).map_err(|e| PortError::EngineError(format!("cannot read the file: {e}")))?;
        match self.client.call(Request::Probe { file: FileRef(0) }, grant(file)).await? {
            Reply::Probed { info } => Ok(info),
            other => Err(unexpected("Probe", &other)),
        }
    }

    /// Reads one tile into a committed host-owned tile. The caller releases the lease, or takes
    /// the bytes with [`ImageClient::take`].
    pub async fn read_tile(&self, image: &OpenImage, tx: u32, ty: u32) -> Result<Lease, PortError> {
        let out = self.pool.alloc_write()?;
        let read = match self.client.call(Request::ReadTile { image: image.id, tx, ty, out }, CallOptions::default()).await {
            Ok(Reply::TileRead { out: got }) if got == out => self.pool.seal(out),
            Ok(other) => Err(unexpected("ReadTile", &other)),
            Err(e) => Err(e),
        };
        if read.is_err() {
            self.release(out);
        }
        read
    }

    /// Copies a tile's bytes out ([`Depth::tile_bytes`] of them) and releases its lease.
    pub fn take(&self, tile: Lease, depth: Depth) -> Result<Vec<u8>, PortError> {
        let bytes = self.pool.read(tile);
        self.release(tile);
        let mut bytes = bytes?;
        bytes.truncate(depth.tile_bytes());
        Ok(bytes)
    }

    /// Drops the adapter's pixels for `image`.
    pub async fn close(&self, image: OpenImage) -> Result<(), PortError> {
        expect_done("Close", self.client.call(Request::Close { image: image.id }, CallOptions::default()).await?)
    }

    /// Writes an image file. `fill(tx, ty, tile)` supplies each RGBA tile at the spec's depth
    /// ([`Depth::tile_bytes`] long, zeroed). Returns the bytes written.
    ///
    /// The adapter writes into a temp file next to `path`, which replaces `path` only once the
    /// encode has succeeded: a failure leaves the old file (or none) in place.
    pub async fn encode(
        &self,
        path: &Path,
        spec: EncodeSpec,
        mut fill: impl FnMut(u32, u32, &mut [u8]) -> Result<(), PortError>,
    ) -> Result<u64, PortError> {
        let (width, height, depth) = (spec.width, spec.height, spec.depth);
        let encode = match self.client.call(Request::BeginEncode { spec }, CallOptions::default()).await? {
            Reply::EncodeStarted { encode } => encode,
            other => return Err(unexpected("BeginEncode", &other)),
        };
        for (tx, ty) in tiles(width, height) {
            if let Err(e) = self.write_tile(encode, tx, ty, depth, &mut fill).await {
                // The error that matters is `e`; an adapter that is gone holds nothing to abort.
                let _ = self.client.call(Request::AbortEncode { encode }, CallOptions::default()).await;
                return Err(e);
            }
        }
        let cannot = |e: std::io::Error| PortError::EngineError(format!("cannot write {}: {e}", path.display()));
        let target = std::path::absolute(path).map_err(cannot)?;
        let granted = atomic_file::Pending::new(&target).and_then(|p| Ok((p.file().try_clone()?, p)));
        let (file, pending) = match granted {
            Ok(g) => g,
            Err(e) => {
                let _ = self.client.call(Request::AbortEncode { encode }, CallOptions::default()).await;
                return Err(cannot(e));
            }
        };
        match self.client.call(Request::FinishEncode { encode, file: FileRef(0) }, grant(file)).await? {
            Reply::Encoded { bytes } => {
                pending.commit().map_err(cannot)?;
                Ok(bytes)
            }
            other => Err(unexpected("FinishEncode", &other)),
        }
    }

    async fn write_tile(
        &self,
        encode: u64,
        tx: u32,
        ty: u32,
        depth: Depth,
        fill: &mut impl FnMut(u32, u32, &mut [u8]) -> Result<(), PortError>,
    ) -> Result<(), PortError> {
        let out = self.pool.alloc_write()?;
        let filled = self.pool.write(out).and_then(|buf| {
            let buf = &mut buf[..depth.tile_bytes()];
            buf.fill(0);
            fill(tx, ty, buf)
        });
        let tile = match filled.and_then(|()| self.pool.seal(out)) {
            Ok(t) => t,
            Err(e) => {
                self.release(out);
                return Err(e);
            }
        };
        let reply = self.client.call(Request::WriteTile { encode, tx, ty, tile }, CallOptions::default()).await;
        self.release(tile);
        expect_done("WriteTile", reply?)
    }

    /// Frees a slot. If that fails the slot leaks until the pool goes: say so.
    fn release(&self, lease: Lease) {
        if let Err(e) = self.pool.release(lease) {
            tracing::warn!(slot = lease.slot, "image pool slot leaked: {e}");
        }
    }
}

fn grant(file: std::fs::File) -> CallOptions<ImagePort> {
    CallOptions { files: vec![Arc::new(file)], ..CallOptions::default() }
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
