// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Host side of the video port.
//!
//! - The host owns every timeline and keeps every media file open; the adapter's copy is a cache (design
//!   2.1). After a restart the [`Restore`] hook sends all of it again, before any other call goes out.
//! - The adapter opens no path. Files are opened here, read-only, and granted as handles. The handle is
//!   kept, so a file that is moved or replaced meanwhile stays the one that was opened.
//! - Edits of a timeline and the requests about it go out in the order they were made, also when the
//!   caller drops an edit's future. An answer older than the newest edit ends as `Cancelled`.
//! - Shared memory only carries pictures and sound across (ADR-029): slots are free again as soon as the
//!   answer has been copied out. A caller that drops a future does not leak them: each call runs in a
//!   task of its own to its end.

use crate::{
    ExportSpec, MAX_LEVEL, MAX_SAMPLES, Reply, Request, SLOT_BYTES, SourceId, SourceInfo, Timeline, VideoPort, level_size, rows_per_slot,
    slots_for,
};
use port_harness::grant::FileRef;
use port_harness::pool::{HostPool, Lease};
use port_harness::supervisor::{CallOptions, Client, HealthConfig, Launch, Replay, RestartPolicy, Restore, Supervisor};
use port_harness::wire::Event;
use port_harness::{BoxFuture, PortDescriptor, PortError, Revision};
use std::collections::BTreeMap;
use std::fs::File;
use std::future::Future;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::{RwLock, Semaphore};

/// Slots in the shared pool: 80 MiB. The largest picture takes 32, one of 1920 x 1080 takes 4.
const POOL_SLOTS: u32 = 40;

/// An open media file. Clones name the same one; it stays open until [`VideoClient::close_source`].
#[derive(Clone, Debug)]
pub struct Source {
    pub id: SourceId,
    pub info: SourceInfo,
}

/// A timeline the adapter has. Only [`VideoClient::set_timeline`] changes it.
#[derive(Debug)]
pub struct VideoDoc {
    id: u64,
    /// Held for writing while an edit is on its way.
    order: Arc<RwLock<()>>,
    /// The number of the newest call to [`VideoClient::scrub`].
    scrub: Arc<AtomicU64>,
}

impl VideoDoc {
    /// The id in this port's requests.
    pub fn id(&self) -> u64 {
        self.id
    }
}

/// A finished picture: RGBA, 8 bits each, alpha always 255, rows top to bottom without gaps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub px: Vec<u8>,
}

struct OpenSource {
    name: String,
    file: Arc<File>,
    info: SourceInfo,
}

struct Tracked {
    timeline: Timeline,
    rev: u64,
}

/// What it takes to send everything again.
#[derive(Default)]
struct Truth {
    sources: BTreeMap<SourceId, OpenSource>,
    docs: BTreeMap<u64, Tracked>,
}

impl Truth {
    fn check_sources(&self, timeline: &Timeline) -> Result<(), PortError> {
        timeline.check_sources(|id| self.sources.get(&id).map(|s| (s.info.video.is_some(), s.info.sound.is_some())))
    }

    fn revision(&self, doc: u64) -> Option<Revision> {
        self.docs.get(&doc).map(|d| Revision { doc, rev: d.rev })
    }
}

#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Truth>>);

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Truth> {
        // Entries are replaced whole, so a poisoned lock still holds a consistent table.
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Restore<VideoPort> for Shared {
    fn restore(&self) -> BoxFuture<'_, Vec<Replay<VideoPort>>> {
        let truth = self.lock();
        let sources = truth.sources.iter().map(|(&source, s)| Replay {
            rev: None,
            req: Request::OpenSource { source, name: s.name.clone(), file: FileRef(0) },
            files: vec![s.file.clone()],
        });
        let docs = truth.docs.iter().map(|(&doc, d)| Replay {
            rev: Some(Revision { doc, rev: d.rev }),
            req: Request::SetTimeline { doc, timeline: d.timeline.clone() },
            files: vec![],
        });
        let all = sources.chain(docs).collect();
        Box::pin(async move { all })
    }

    fn failed(&self, req: &Request, error: &PortError) {
        // What needs it fails from here on, and says that it is not open.
        match req {
            Request::OpenSource { name, .. } => tracing::warn!("{name} did not open again after the video engine restarted: {error}"),
            _ => tracing::warn!("a timeline did not come back after the video engine restarted: {error}"),
        }
    }
}

/// Cheap to clone; all clones talk to the same adapter.
#[derive(Clone)]
pub struct VideoClient {
    pub client: Client<VideoPort>,
    pub pool: Arc<HostPool>,
    /// One permit per slot, so that calls wait for slots in turn and do not fail for lack of them.
    slots: Arc<Semaphore>,
    truth: Shared,
}

impl VideoClient {
    /// Starts the supervised adapter with its pool.
    pub async fn start(launch: Launch<VideoPort>) -> Result<VideoClient, PortError> {
        let pool = Self::new_pool()?;
        let truth = Shared::default();
        let restore = Arc::new(truth.clone()) as Arc<dyn Restore<VideoPort>>;
        let client =
            Supervisor::start(launch, Some(pool.clone()), RestartPolicy::default(), HealthConfig::default(), Some(restore)).await?;
        Ok(VideoClient { client, pool, slots: Arc::new(Semaphore::new(POOL_SLOTS as usize)), truth })
    }

    /// Wraps a client someone else started with a pool from [`VideoClient::new_pool`] (conformance
    /// sessions). Nothing is sent again after a restart: only [`VideoClient::start`] installs that hook.
    pub fn attach(client: Client<VideoPort>, pool: Arc<HostPool>) -> VideoClient {
        VideoClient { client, pool, slots: Arc::new(Semaphore::new(POOL_SLOTS as usize)), truth: Shared::default() }
    }

    pub fn new_pool() -> Result<Arc<HostPool>, PortError> {
        HostPool::create(VideoPort::RESOURCE_PREFIX, POOL_SLOTS, SLOT_BYTES).map(Arc::new)
    }

    /// Opens a media file for use on timelines.
    pub async fn open(&self, path: &Path) -> Result<Source, PortError> {
        // Unique over every client, so two of them can share an adapter.
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let name = path.display().to_string();
        let file = File::open(path).map(Arc::new).map_err(|e| PortError::EngineError(format!("cannot read {name}: {e}")))?;
        let source = SourceId(NEXT.fetch_add(1, Ordering::Relaxed));
        let this = self.clone();
        finish(async move {
            let req = Request::OpenSource { source, name: name.clone(), file: FileRef(0) };
            let opts = CallOptions { files: vec![file.clone()], ..CallOptions::default() };
            match this.client.call(req, opts).await? {
                Reply::Opened { info } => {
                    this.truth.lock().sources.insert(source, OpenSource { name, file, info: info.clone() });
                    Ok(Source { id: source, info })
                }
                other => Err(unexpected(&other)),
            }
        })
        .await
    }

    /// Closes a file. Refused while a timeline uses it.
    pub async fn close_source(&self, source: SourceId) -> Result<(), PortError> {
        let this = self.clone();
        finish(async move {
            let used = this.truth.lock().docs.values().any(|d| d.timeline.clips().any(|c| c.source == source));
            if used {
                return Err(PortError::InvalidRequest(format!("file {} is on a timeline", source.0)));
            }
            expect_done(this.client.call(Request::CloseSource { source }, CallOptions::default()).await?)?;
            this.truth.lock().sources.remove(&source);
            Ok(())
        })
        .await
    }

    /// Opens a timeline.
    pub async fn create(&self, timeline: Timeline) -> Result<VideoDoc, PortError> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let doc = VideoDoc { id: NEXT.fetch_add(1, Ordering::Relaxed), order: Arc::default(), scrub: Arc::default() };
        self.set_timeline(&doc, timeline).await?;
        Ok(doc)
    }

    /// Replaces the timeline: every edit goes through here. If it is refused, the old one stays. After
    /// `AdapterLost` the new one stays, for when the adapter is back.
    pub async fn set_timeline(&self, doc: &VideoDoc, timeline: Timeline) -> Result<(), PortError> {
        timeline.validate()?;
        let (this, id) = (self.clone(), doc.id);
        let edit = doc.order.clone().write_owned().await;
        finish(async move {
            let _edit = edit;
            let (old, rev) = {
                let mut truth = this.truth.lock();
                truth.check_sources(&timeline)?;
                let rev = truth.docs.get(&id).map_or(1, |d| d.rev + 1);
                (truth.docs.insert(id, Tracked { timeline: timeline.clone(), rev }).map(|d| d.timeline), rev)
            };
            let restarts = this.client.restarts();
            let set = |timeline, rev| {
                let opts = CallOptions { rev: Some(Revision { doc: id, rev }), ..CallOptions::default() };
                this.client.call(Request::SetTimeline { doc: id, timeline }, opts)
            };
            let done = set(timeline, rev).await.and_then(expect_done);
            if matches!(&done, Err(e) if !matches!(e, PortError::AdapterLost(_))) {
                {
                    let mut truth = this.truth.lock();
                    match old.clone() {
                        Some(timeline) => drop(truth.docs.insert(id, Tracked { timeline, rev: rev + 1 })),
                        None => drop(truth.docs.remove(&id)),
                    }
                }
                // An adapter that restarted on the way was given only the refused one.
                if let Some(old) = old
                    && this.client.restarts() != restarts
                {
                    set(old, rev + 1).await.and_then(expect_done)?;
                }
            }
            done
        })
        .await
    }

    /// The timeline as the host has it.
    pub fn timeline(&self, doc: &VideoDoc) -> Option<Timeline> {
        self.truth.lock().docs.get(&doc.id).map(|d| d.timeline.clone())
    }

    /// The picture of `frame` at 1/2^`level` of the size. For playback ask for frames in order, some of
    /// them ahead.
    pub async fn picture(&self, doc: &VideoDoc, frame: u64, level: u8) -> Result<Picture, PortError> {
        self.render(doc, frame, level, None).await
    }

    /// The same while the user drags the playhead: a newer call replaces those still waiting, which end
    /// as `Cancelled`.
    pub async fn scrub(&self, doc: &VideoDoc, frame: u64, level: u8) -> Result<Picture, PortError> {
        self.render(doc, frame, level, Some(doc.scrub.fetch_add(1, Ordering::Relaxed) + 1)).await
    }

    async fn render(&self, doc: &VideoDoc, frame: u64, level: u8, scrub: Option<u64>) -> Result<Picture, PortError> {
        if level > MAX_LEVEL {
            return Err(PortError::InvalidRequest(format!("level {level} is past {MAX_LEVEL}")));
        }
        let (this, id, order, newest) = (self.clone(), doc.id, doc.order.clone(), doc.scrub.clone());
        finish(async move {
            loop {
                let size = this.size(id, level, &order).await?;
                let _permits = this.permits(slots_for(size)).await?;
                let out = this.leases(slots_for(size))?;
                let call = {
                    // From here to the send no edit can come between.
                    let _now = order.read().await;
                    let truth = this.truth.lock();
                    // An edit while this waited for slots may have changed the size of the canvas.
                    let same = truth.docs.get(&id).is_some_and(|d| level_size((d.timeline.width, d.timeline.height), level) == size);
                    let opts = CallOptions { rev: truth.revision(id), ..CallOptions::default() };
                    // Under the lock, so an older call never goes out after a newer one and replaces it.
                    let replaced = scrub.is_some_and(|n| n != newest.load(Ordering::Relaxed));
                    let req = Request::RenderFrame { doc: id, frame, level, scrub: scrub.is_some(), out: out.clone() };
                    if replaced {
                        Err(true)
                    } else if same {
                        Ok(this.client.start_call(req, opts).1)
                    } else {
                        Err(false)
                    }
                };
                let call = match call {
                    Ok(call) => call,
                    Err(replaced) => {
                        out.into_iter().for_each(|l| this.release(l));
                        if replaced {
                            return Err(PortError::Cancelled);
                        }
                        continue;
                    }
                };
                let row = size.0 as usize * 4;
                let px = this.take(call.await, out, row * rows_per_slot(size.0) as usize, row * size.1 as usize)?;
                return Ok(Picture { width: size.0, height: size.1, px });
            }
        })
        .await
    }

    async fn size(&self, id: u64, level: u8, order: &RwLock<()>) -> Result<(u32, u32), PortError> {
        let _now = order.read().await;
        let truth = self.truth.lock();
        let t = &truth.docs.get(&id).ok_or_else(|| PortError::InvalidRequest("the timeline is closed".into()))?.timeline;
        Ok(level_size((t.width, t.height), level))
    }

    /// `samples` sound samples from sample `first`: left and right in turn, not clamped.
    pub async fn sound(&self, doc: &VideoDoc, first: u64, samples: u32) -> Result<Vec<f32>, PortError> {
        if samples == 0 || samples > MAX_SAMPLES {
            return Err(PortError::InvalidRequest(format!("{samples} samples are not from 1 to {MAX_SAMPLES}")));
        }
        let (this, id, order) = (self.clone(), doc.id, doc.order.clone());
        finish(async move {
            let _permit = this.permits(1).await?;
            let out = this.pool.alloc_write()?;
            let call = {
                let _now = order.read().await;
                let opts = CallOptions { rev: this.truth.lock().revision(id), ..CallOptions::default() };
                this.client.start_call(Request::RenderSound { doc: id, first, samples, out }, opts).1
            };
            let bytes = this.take(call.await, vec![out], samples as usize * 8, samples as usize * 8)?;
            Ok(bytes.as_chunks::<4>().0.iter().map(|b| f32::from_ne_bytes(*b)).collect())
        })
        .await
    }

    /// Writes part of the timeline, as it is now, to an MP4 file. Returns its size.
    ///
    /// It goes into a temp file next to `path`, which replaces `path` only when all of it is written.
    /// `events` gets the progress, in frames. Dropping the future cancels the export.
    pub async fn export(
        &self,
        doc: &VideoDoc,
        path: &Path,
        spec: ExportSpec,
        events: Option<UnboundedSender<Event<VideoPort>>>,
    ) -> Result<u64, PortError> {
        let timeline = {
            let _now = doc.order.read().await;
            self.timeline(doc).ok_or_else(|| PortError::InvalidRequest("the timeline is closed".into()))?
        };
        spec.validate(&timeline)?;
        let shown = path.display().to_string();
        let cannot = move |e: std::io::Error| PortError::EngineError(format!("cannot write {shown}: {e}"));
        let target = std::path::absolute(path).map_err(&cannot)?;
        let pending = atomic_file::Pending::new(&target).map_err(&cannot)?;
        let file = Arc::new(pending.file().try_clone().map_err(&cannot)?);
        let req = Request::Export { timeline, spec, file: FileRef(0) };
        let (id, call) = self.client.start_call(req, CallOptions { events, files: vec![file], ..CallOptions::default() });
        let mut cancel = CancelOnDrop { client: self.client.clone(), id: Some(id) };
        let done = finish(async move {
            // Windows removes the temp file only once the adapter has let go of it, so also a cancelled
            // export is waited for.
            match call.await? {
                Reply::Exported { bytes } => pending.commit().map_err(cannot).map(|()| bytes),
                other => Err(unexpected(&other)),
            }
        })
        .await;
        cancel.id = None;
        done
    }

    /// Drops a timeline.
    pub async fn close(&self, doc: VideoDoc) -> Result<(), PortError> {
        let this = self.clone();
        let edit = doc.order.clone().write_owned().await;
        finish(async move {
            let _edit = edit;
            this.truth.lock().docs.remove(&doc.id);
            expect_done(this.client.call(Request::Close { doc: doc.id }, CallOptions::default()).await?)
        })
        .await
    }

    async fn permits(&self, slots: u32) -> Result<tokio::sync::SemaphorePermit<'_>, PortError> {
        self.slots.acquire_many(slots).await.map_err(|_| PortError::AdapterLost("the client is gone".into()))
    }

    fn leases(&self, slots: u32) -> Result<Vec<Lease>, PortError> {
        let mut out = vec![];
        for _ in 0..slots {
            match self.pool.alloc_write() {
                Ok(l) => out.push(l),
                Err(e) => {
                    out.into_iter().for_each(|l| self.release(l));
                    return Err(e);
                }
            }
        }
        Ok(out)
    }

    /// Copies `bytes` out of the slots, `per_slot` from each, and frees them.
    fn take(&self, reply: Result<Reply, PortError>, slots: Vec<Lease>, per_slot: usize, bytes: usize) -> Result<Vec<u8>, PortError> {
        let mut done = match reply {
            Ok(Reply::Rendered) => Ok(vec![0; bytes]),
            Ok(other) => Err(unexpected(&other)),
            Err(e) => Err(e),
        };
        for (i, written) in slots.into_iter().enumerate() {
            let sealed = if done.is_ok() { self.pool.seal(written) } else { Ok(written) };
            let read = match (&mut done, &sealed) {
                (Ok(px), Ok(slot)) => {
                    let end = bytes.min((i + 1) * per_slot);
                    self.pool.read_into(*slot, &mut px[i * per_slot..end]).map(|_| ())
                }
                (_, Err(e)) => Err(e.clone()),
                (Err(_), _) => Ok(()),
            };
            if let Err(e) = read {
                done = Err(e);
            }
            self.release(sealed.unwrap_or(written));
        }
        done
    }

    /// Frees a slot. If that fails the slot leaks until the pool goes: say so.
    fn release(&self, lease: Lease) {
        if let Err(e) = self.pool.release(lease) {
            tracing::warn!(slot = lease.slot, "video pool slot leaked: {e}");
        }
    }
}

struct CancelOnDrop {
    client: Client<VideoPort>,
    id: Option<port_harness::wire::RequestId>,
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            self.client.cancel(id);
        }
    }
}

/// Runs `work` to its end even if the caller stops waiting.
async fn finish<T: Send + 'static>(work: impl Future<Output = Result<T, PortError>> + Send + 'static) -> Result<T, PortError> {
    match tokio::spawn(work).await {
        Ok(done) => done,
        Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
        Err(_) => Err(PortError::AdapterLost("the runtime is shutting down".into())),
    }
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
