// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Host side of the stub port: typed calls, the per-document committed tile table with
//! copy-on-write commit, and the `Restore` hook that replays `SetState` after a restart.
//! Slice 4.
//!
//! - The host owns the truth (design 2.1): each open document's source path, state and
//!   revision live in a shared table that the `Restore` hook replays as `SetState` after a
//!   restart. Committed tiles live in the host pool and survive the restart untouched.
//! - The adapter never opens a path (archive issue #71): this side opens source files read-only and
//!   creates export temp files, and grants the handles with each call (`CallOptions::files`).
//!   Exports are committed (synced and renamed over the target) here once the adapter replies.

use crate::{Reply, Request, Stub, StubDelta, StubState, TILE, TILE_BYTES, apply_delta, tile_grid};
use port_harness::grant::FileRef;
use port_harness::pool::{HostPool, Lease};
use port_harness::supervisor::{CallOptions, Client, HealthConfig, Launch, Replay, RestartPolicy, Restore, Supervisor};
use port_harness::{BoxFuture, PortError, Revision};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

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

impl StubDoc {
    fn revision(&self) -> Option<Revision> {
        Some(Revision { doc: self.doc, rev: self.rev })
    }
}

/// What `Restore` needs per open document.
#[derive(Clone, Debug, PartialEq)]
struct Tracked {
    source: String,
    state: StubState,
    rev: u64,
    /// Why the last restart's `SetState` for this document failed, if it did: the adapter no
    /// longer holds it, so the next call re-sends `SetState` first (issue #53).
    lost: Option<String>,
}

type Tracker = Arc<Mutex<BTreeMap<u64, Tracked>>>;

fn lock(t: &Tracker) -> MutexGuard<'_, BTreeMap<u64, Tracked>> {
    // Entries are replaced whole, so a poisoned lock still holds a consistent table.
    t.lock().unwrap_or_else(|e| e.into_inner())
}

/// `SetState` for every open document, at its current revision, with its source granted
/// again. A source that can no longer be opened goes without a grant: the adapter answers an
/// error, the replay logs it and reports it to [`StubRestore::failed`], and the document's
/// committed tiles stay usable.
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
        let mut docs = lock(&self.0);
        // A new adapter: every document gets a fresh try.
        docs.values_mut().for_each(|t| t.lost = None);
        let requests = restore_requests(&docs);
        Box::pin(async move { requests })
    }

    fn failed(&self, req: &Request, error: &PortError) {
        if let Request::SetState { doc, .. } = req
            && let Some(t) = lock(&self.0).get_mut(doc)
        {
            t.lost = Some(error.to_string());
        }
    }
}

pub struct StubClient {
    pub client: Client<Stub>,
    pub pool: Arc<HostPool>,
    docs: Tracker,
}

impl StubClient {
    /// Starts the supervised adapter with a pool sized for `slots` tiles and wires `Restore`.
    /// `slots` must cover every committed tile of every open document plus the in-flight
    /// renders (the adapter's `max_concurrency`); 0.1 has no eviction (3.14).
    pub async fn start(launch: Launch<Stub>, slots: u32) -> Result<StubClient, PortError> {
        let pool = Arc::new(HostPool::create(<Stub as port_harness::PortDescriptor>::RESOURCE_PREFIX, slots, TILE_BYTES)?);
        let docs = Tracker::default();
        let restore: Arc<dyn Restore<Stub>> = Arc::new(StubRestore(docs.clone()));
        let client =
            Supervisor::start(launch, Some(pool.clone()), RestartPolicy::default(), HealthConfig::default(), Some(restore)).await?;
        Ok(StubClient { client, pool, docs })
    }

    /// Wraps a client someone else started (conformance sessions). Documents opened here are
    /// tracked, but nothing replays them after a restart: that needs the `Restore` hook that
    /// only [`StubClient::start`] installs.
    pub fn attach(client: Client<Stub>, pool: Arc<HostPool>) -> StubClient {
        StubClient { client, pool, docs: Tracker::default() }
    }

    pub async fn open(&self, path: &str) -> Result<StubDoc, PortError> {
        let source = absolute(path)?;
        let opts = CallOptions { files: vec![open_source(&source)?], ..CallOptions::default() };
        match self.client.call(Request::Open { source: source.clone(), file: FileRef(0) }, opts).await? {
            Reply::Opened { doc, width, height } => {
                let state = StubState::default();
                lock(&self.docs).insert(doc, Tracked { source: source.clone(), state: state.clone(), rev: 0, lost: None });
                Ok(StubDoc { doc, source, width, height, state, rev: 0, tiles: BTreeMap::new() })
            }
            other => Err(unexpected("Open", &other)),
        }
    }

    /// Sends a delta, bumps the revision, and drops committed tiles (they are stale).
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
        let released = self.release_tiles(doc);
        // A document the last restart could not restore gets the whole state instead.
        if self.restore_if_lost(doc).await? {
            return released;
        }
        let opts = CallOptions { rev: doc.revision(), ..CallOptions::default() };
        expect_done("ApplyDelta", self.client.call(Request::ApplyDelta { doc: doc.doc, delta }, opts).await?)?;
        released
    }

    /// If the last restart could not restore `doc` (its `SetState` replay failed), sends
    /// `SetState` again now, with the host's state and the source granted afresh. Returns
    /// whether it did. A failure names the original restore error, so a later "unknown
    /// document" from the adapter does not look unrelated.
    async fn restore_if_lost(&self, doc: &StubDoc) -> Result<bool, PortError> {
        let Some((why, state)) = lock(&self.docs).get(&doc.doc).and_then(|t| Some((t.lost.clone()?, t.state.clone()))) else {
            return Ok(false);
        };
        let failed = |e: PortError| {
            PortError::EngineError(format!("document {} was not restored after the adapter restarted ({why}); retry failed: {e}", doc.doc))
        };
        let file = open_source(&doc.source).map_err(failed)?;
        let opts = CallOptions { rev: doc.revision(), files: vec![file], ..CallOptions::default() };
        let req = Request::SetState { doc: doc.doc, source: doc.source.clone(), file: FileRef(0), state };
        expect_done("SetState", self.client.call(req, opts).await.map_err(failed)?).map_err(failed)?;
        if let Some(t) = lock(&self.docs).get_mut(&doc.doc) {
            t.lost = None;
        }
        Ok(true)
    }

    /// Renders every tile not yet committed: lease, render, seal, swap in, release the old one.
    pub async fn render_all(&self, doc: &mut StubDoc) -> Result<(), PortError> {
        self.restore_if_lost(doc).await?;
        for (tx, ty) in missing_tiles(doc.width, doc.height, &doc.tiles) {
            let out = self.pool.alloc_write()?;
            let committed = match self.render_tile(doc, tx, ty, out).await {
                Ok(read) => read,
                Err(e) => {
                    // Abandoned write: free it. Its generation bumps, so a late adapter write
                    // through this lease is detectable. If even that fails the slot leaks
                    // until the pool goes; say so, since the render error alone hides it.
                    if let Err(leak) = self.pool.release(out) {
                        tracing::warn!(doc = doc.doc, slot = out.slot, "pool slot leaked after a failed render: {leak}");
                    }
                    return Err(e);
                }
            };
            if let Some(old) = doc.tiles.insert((tx, ty), committed) {
                self.pool.release(old)?;
            }
        }
        Ok(())
    }

    async fn render_tile(&self, doc: &StubDoc, tx: u32, ty: u32, out: Lease) -> Result<Lease, PortError> {
        let opts = CallOptions { rev: doc.revision(), ..CallOptions::default() };
        match self.client.call(Request::RenderTile { doc: doc.doc, tx, ty, out }, opts).await? {
            Reply::Rendered { out: got } if got == out => self.pool.seal(out),
            other => Err(unexpected("RenderTile", &other)),
        }
    }

    /// The committed image as RGBA8 rows (for the viewport and tests). `InvalidRequest` if a
    /// tile is not rendered (call `render_all` first).
    pub fn pixels(&self, doc: &StubDoc) -> Result<Vec<u8>, PortError> {
        assemble(doc.width, doc.height, |tx, ty| match doc.tiles.get(&(tx, ty)) {
            Some(&lease) => self.pool.read(lease),
            None => Err(PortError::InvalidRequest(format!("tile ({tx}, {ty}) of doc {} is not rendered", doc.doc))),
        })
    }

    /// Exports the document with its current state. Returns the bytes written.
    ///
    /// The adapter writes into a temp file next to `path` through a granted handle; the file
    /// replaces `path` only after the adapter replies `Exported`, so a failed, cancelled or
    /// crashed export leaves the old file (or none) in place.
    pub async fn export(&self, doc: &StubDoc, path: &str, sleep_ms: u32) -> Result<u64, PortError> {
        self.restore_if_lost(doc).await?;
        let path = absolute(path)?;
        let cannot = |e: std::io::Error| PortError::EngineError(format!("cannot write {path}: {e}"));
        let pending = atomic_file::Pending::new(std::path::Path::new(&path)).map_err(cannot)?;
        let file = Arc::new(pending.file().try_clone().map_err(cannot)?);
        let opts = CallOptions { rev: doc.revision(), files: vec![file], ..CallOptions::default() };
        match self.client.call(Request::Export { doc: doc.doc, file: FileRef(0), sleep_ms }, opts).await? {
            Reply::Exported { bytes } => {
                pending.commit().map_err(cannot)?;
                Ok(bytes)
            }
            other => Err(unexpected("Export", &other)),
        }
    }

    /// Releases the document's tiles, stops restoring it, and tells the adapter to drop it.
    pub async fn close(&self, mut doc: StubDoc) -> Result<(), PortError> {
        lock(&self.docs).remove(&doc.doc);
        let released = self.release_tiles(&mut doc);
        expect_done("Close", self.client.call(Request::Close { doc: doc.doc }, CallOptions::default()).await?)?;
        released
    }

    /// Releases every committed tile; returns the first failure after trying all.
    fn release_tiles(&self, doc: &mut StubDoc) -> Result<(), PortError> {
        let mut result = Ok(());
        for (_, lease) in std::mem::take(&mut doc.tiles) {
            if let Err(e) = self.pool.release(lease) {
                result = result.and(Err(e));
            }
        }
        result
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

/// Tiles of the grid not in `committed`, row by row.
fn missing_tiles(width: u32, height: u32, committed: &BTreeMap<(u32, u32), Lease>) -> Vec<(u32, u32)> {
    let (cols, rows) = tile_grid(width, height);
    (0..rows).flat_map(|ty| (0..cols).map(move |tx| (tx, ty))).filter(|t| !committed.contains_key(t)).collect()
}

/// RGBA8 rows of a `width` x `height` image from its tiles (edge tiles cropped).
fn assemble<B: AsRef<[u8]>>(width: u32, height: u32, mut tile: impl FnMut(u32, u32) -> Result<B, PortError>) -> Result<Vec<u8>, PortError> {
    let (w, h, t) = (width as usize, height as usize, TILE as usize);
    let mut out = vec![0u8; w * h * 4];
    let (cols, rows) = tile_grid(width, height);
    for ty in 0..rows {
        for tx in 0..cols {
            let bytes = tile(tx, ty)?;
            let bytes = bytes.as_ref();
            if (bytes.len() as u64) < TILE_BYTES {
                return Err(PortError::InvalidRequest(format!("tile ({tx}, {ty}) is {} bytes, needs {TILE_BYTES}", bytes.len())));
            }
            let (x0, y0) = (tx as usize * t, ty as usize * t);
            let cw = t.min(w - x0);
            for r in 0..t.min(h - y0) {
                let d = ((y0 + r) * w + x0) * 4;
                out[d..d + cw * 4].copy_from_slice(&bytes[r * t * 4..(r * t + cw) * 4]);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use port_harness::pool::Access;

    fn lease(slot: u32) -> Lease {
        Lease { slot, generation: 1, access: Access::Read }
    }

    #[test]
    fn missing_tiles_skips_committed() {
        let mut committed = BTreeMap::new();
        assert_eq!(missing_tiles(130, 65, &committed).len(), 6);
        committed.insert((1, 0), lease(0));
        committed.insert((2, 1), lease(1));
        assert_eq!(missing_tiles(130, 65, &committed), vec![(0, 0), (2, 0), (0, 1), (1, 1)]);
        assert!(missing_tiles(0, 0, &committed).is_empty());
    }

    #[test]
    fn assemble_crops_edge_tiles() {
        let (w, h) = (70u32, 65u32);
        // Tile (tx, ty) pixel (x, y) is [tx, ty, x, y]; padding beyond the image is garbage
        // (0xEE) and must not leak into the output.
        let tiles: BTreeMap<(u32, u32), Vec<u8>> = (0..2)
            .flat_map(|ty| (0..2).map(move |tx| (tx, ty)))
            .map(|(tx, ty)| {
                let mut b = vec![0xEE; TILE_BYTES as usize + 8];
                for y in 0..TILE {
                    for x in 0..TILE {
                        if tx * TILE + x < w && ty * TILE + y < h {
                            let i = ((y * TILE + x) * 4) as usize;
                            b[i..i + 4].copy_from_slice(&[tx as u8, ty as u8, x as u8, y as u8]);
                        }
                    }
                }
                ((tx, ty), b)
            })
            .collect();
        let out = assemble(w, h, |tx, ty| Ok(tiles[&(tx, ty)].as_slice())).unwrap();
        assert_eq!(out.len(), (w * h * 4) as usize);
        let px = |x: u32, y: u32| -> [u8; 4] { out[((y * w + x) * 4) as usize..][..4].try_into().unwrap() };
        assert_eq!(px(0, 0), [0, 0, 0, 0]);
        assert_eq!(px(63, 63), [0, 0, 63, 63]);
        assert_eq!(px(64, 0), [1, 0, 0, 0]);
        assert_eq!(px(69, 64), [1, 1, 5, 0]);
        assert_eq!(px(3, 64), [0, 1, 3, 0]);
        assert!(!out.contains(&0xEE));
    }

    #[test]
    fn assemble_reports_missing_and_short_tiles() {
        let r = assemble(10, 10, |_, _| Err::<&[u8], _>(PortError::InvalidRequest("missing".into())));
        assert_eq!(r, Err(PortError::InvalidRequest("missing".into())));
        let short = [0u8; 4];
        assert!(matches!(assemble(10, 10, |_, _| Ok(&short[..])), Err(PortError::InvalidRequest(_))));
    }

    #[test]
    fn restore_replays_set_state_per_doc() {
        let tracker = Tracker::default();
        let state = StubState { invert: true, tint: Some([1, 2, 3]) };
        lock(&tracker).insert(4, Tracked { source: "/a.hstb".into(), state: state.clone(), rev: 7, lost: None });
        lock(&tracker).insert(9, Tracked { source: "/b.hstb".into(), state: StubState::default(), rev: 0, lost: None });
        let restore = StubRestore(tracker);
        let reqs = block_on(restore.restore());
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[0].rev, Some(Revision { doc: 4, rev: 7 }));
        assert!(matches!(&reqs[0].req, Request::SetState { doc: 4, source, state: s, .. } if source == "/a.hstb" && *s == state));
        assert!(matches!(&reqs[1].req, Request::SetState { doc: 9, .. }));
        // The sources do not exist: no grant, and the adapter will answer an error.
        assert!(reqs[0].files.is_empty());
    }

    #[test]
    fn failed_replay_marks_the_document_until_the_next_restart() {
        let tracker = Tracker::default();
        lock(&tracker).insert(4, Tracked { source: "/a.hstb".into(), state: StubState::default(), rev: 1, lost: None });
        let restore = StubRestore(tracker.clone());
        let reqs = block_on(restore.restore());
        restore.failed(&reqs[0].req, &PortError::EngineError("cannot read /a.hstb".into()));
        assert_eq!(lock(&tracker)[&4].lost.as_deref(), Some("engine error: cannot read /a.hstb"));
        // Not a SetState, or another document: ignored.
        restore.failed(&Request::Close { doc: 4 }, &PortError::Cancelled);
        restore.failed(
            &Request::SetState { doc: 99, source: "/x".into(), file: FileRef(0), state: StubState::default() },
            &PortError::Cancelled,
        );
        assert_eq!(lock(&tracker)[&4].lost.as_deref(), Some("engine error: cannot read /a.hstb"));
        // The next restart tries again from clean.
        block_on(restore.restore());
        assert_eq!(lock(&tracker)[&4].lost, None);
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
