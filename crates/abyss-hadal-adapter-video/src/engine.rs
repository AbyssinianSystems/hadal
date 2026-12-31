// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The adapter's side of the port: checks requests, holds the open files and timelines, and hands the work on.

use crate::export::{export, has_h264};
use crate::media::Media;
use crate::scene::{Scene, Tools};
use crate::{MANIFEST, MANIFEST_DEBUG, MANIFEST_FAKE_MAJOR};
use abyss_hadal_port_video::{
    ClipId, DebugOp, MAX_LEVEL, MAX_SAMPLES, Reply, Request, SoundCodec, SourceId, Timeline, VideoCodec, VideoPort, level_size,
    rows_per_slot, slots_for,
};
use port_harness::adapter::{AdapterArgs, Handler, RequestCtx};
use port_harness::pool::{Access, AdapterPool, Lease};
use port_harness::wire::Hello;
use port_harness::{PortDescriptor, PortError, Version, fnv1a64};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

/// Requests that run at once. Playback asks for the next pictures while one is drawn, and for sound.
const WORKERS: u32 = 5;
/// Exports that run at once. The other workers stay free for the user.
const EXPORTS: usize = 2;
/// Granularity of `DebugOp::Sleep`.
const CHUNK_MS: u32 = 50;

#[derive(Default)]
struct State {
    files: HashMap<SourceId, Arc<Media>>,
    timelines: HashMap<u64, Arc<Scene>>,
}

/// Something that was just asked for: what comes after it will be asked for soon.
enum Seen {
    Pictures(Arc<Scene>, u64, Vec<ClipId>),
    Sound(Arc<Scene>, u64),
}

pub struct VideoEngine {
    debug: bool,
    major: Option<u32>,
    state: Mutex<State>,
    tools: Arc<Tools>,
    /// To the thread that gets the next clips ready. It starts with the first picture: the sandbox needs
    /// the adapter to have a single thread until then.
    ahead: OnceLock<Mutex<Sender<Seen>>>,
    exports: AtomicUsize,
}

fn invalid<T>(why: impl Into<String>) -> Result<T, PortError> {
    Err(PortError::InvalidRequest(why.into()))
}

impl VideoEngine {
    pub fn new(debug: bool, major: Option<u32>) -> VideoEngine {
        crate::media::quiet();
        VideoEngine { debug, major, state: Mutex::default(), tools: Arc::default(), ahead: OnceLock::new(), exports: AtomicUsize::new(0) }
    }

    /// The arguments must be exactly those of one of the manifests.
    pub fn from_args(args: &AdapterArgs) -> Result<VideoEngine, String> {
        match args.extra.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            [] => Ok(VideoEngine::new(false, None)),
            ["--debug-ops"] => Ok(VideoEngine::new(true, None)),
            ["--fake-major", "2"] => Ok(VideoEngine::new(false, Some(2))),
            _ => Err(format!("unknown arguments {:?}; use --debug-ops or --fake-major 2", args.extra)),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Entries are replaced whole, so a poisoned lock is still usable.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn scene(&self, state: &State, id: u64, timeline: Timeline) -> Result<Arc<Scene>, PortError> {
        timeline.validate()?;
        timeline.check_sources(|id| state.files.get(&id).map(|m| (m.video.is_some(), m.sound.is_some())))?;
        let media = timeline.clips().filter_map(|c| Some((c.source, state.files.get(&c.source)?.clone()))).collect();
        Ok(Arc::new(Scene { id, timeline, media, gone: AtomicBool::new(false) }))
    }

    fn scene_of(&self, doc: u64) -> Result<Arc<Scene>, PortError> {
        self.state().timelines.get(&doc).cloned().ok_or_else(|| PortError::InvalidRequest(format!("there is no timeline {doc}")))
    }

    fn close_file(&self, source: SourceId) -> Result<Reply, PortError> {
        let mut state = self.state();
        if state.timelines.values().any(|s| s.media.contains_key(&source)) {
            return invalid(format!("file {} is on a timeline", source.0));
        }
        let file = state.files.remove(&source);
        drop(state);
        if let Some(file) = file {
            self.tools.pictures.close_file(&file);
            self.tools.sounds.close_file(&file);
        }
        Ok(Reply::Done)
    }

    fn set_timeline(&self, doc: u64, timeline: Timeline) -> Result<Reply, PortError> {
        let mut state = self.state();
        let scene = self.scene(&state, doc, timeline)?;
        if let Some(old) = state.timelines.insert(doc, scene.clone()) {
            old.gone.store(true, Ordering::Release);
        }
        drop(state);
        let clips: HashSet<_> = scene.timeline.clips().map(|c| c.id).collect();
        self.tools.pictures.keep(doc, &clips);
        self.tools.sounds.keep(doc, &clips);
        Ok(Reply::Done)
    }

    fn seen(&self, seen: Seen) {
        let ahead = self.ahead.get_or_init(|| {
            let (tx, rx) = channel();
            let tools = self.tools.clone();
            let started = std::thread::Builder::new().name("video-ahead".into()).spawn(move || get_ready(&rx, &tools));
            if let Err(e) = started {
                eprintln!("clips are not made ready ahead of time: {e}");
            }
            Mutex::new(tx)
        });
        // Without the thread everything still works, with a wait at cuts.
        let _ = ahead.lock().unwrap_or_else(|e| e.into_inner()).send(seen);
    }

    fn export(
        &self,
        req: (Timeline, abyss_hadal_port_video::ExportSpec),
        file: std::fs::File,
        ctx: &RequestCtx<'_, VideoPort>,
    ) -> Result<Reply, PortError> {
        // From the far end, so that it never is the id of a timeline.
        static NEXT: AtomicU64 = AtomicU64::new(u64::MAX);
        struct Running<'a>(&'a VideoEngine, u64);
        impl Drop for Running<'_> {
            fn drop(&mut self) {
                self.0.exports.fetch_sub(1, Ordering::AcqRel);
                self.0.tools.pictures.close_timeline(self.1);
                self.0.tools.sounds.close_timeline(self.1);
            }
        }
        let (timeline, spec) = req;
        let id = NEXT.fetch_sub(1, Ordering::Relaxed);
        let scene = {
            let state = self.state();
            let scene = self.scene(&state, id, timeline)?;
            spec.validate(&scene.timeline)?;
            scene
        };
        let before = self.exports.fetch_add(1, Ordering::AcqRel);
        let _running = Running(self, id);
        if before >= EXPORTS {
            return Err(PortError::ResourceLimit(format!("{EXPORTS} exports are already running")));
        }
        let bytes = export(&scene, &self.tools, &spec, file, |done| ctx.progress(done, spec.frames), &|| ctx.cancelled())?;
        Ok(Reply::Exported { bytes })
    }
}

/// Gets ready what comes after the newest of what was seen. Ends with the engine.
fn get_ready(rx: &Receiver<Seen>, tools: &Tools) {
    while let Ok(first) = rx.recv() {
        let (mut pictures, mut sound) = (None, None);
        for seen in std::iter::once(first).chain(rx.try_iter()) {
            match seen {
                Seen::Pictures(..) => pictures = Some(seen),
                Seen::Sound(..) => sound = Some(seen),
            }
        }
        for seen in pictures.into_iter().chain(sound) {
            // A file that brings a decoder to panic must not end this for all others.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match &seen {
                Seen::Pictures(scene, frame, showing) => scene.prepare_pictures(tools, *frame, showing),
                Seen::Sound(scene, sample) => scene.prepare_sound(tools, *sample),
            }));
        }
    }
}

fn pool<'a>(ctx: &RequestCtx<'a, VideoPort>) -> Result<&'a AdapterPool, PortError> {
    ctx.pool.ok_or_else(|| PortError::InvalidRequest("no shared pool: the host sent none in Accept".into()))
}

fn slot<'a>(ctx: &RequestCtx<'a, VideoPort>, lease: Lease) -> Result<&'a mut [u8], PortError> {
    if lease.access != Access::Write {
        return invalid(format!("{lease:?} is not a write lease"));
    }
    pool(ctx)?.write(lease)
}

fn debug(op: DebugOp, ctx: &RequestCtx<'_, VideoPort>) -> Result<Reply, PortError> {
    match op {
        DebugOp::CrashNow => std::process::abort(),
        DebugOp::HangWorker { ms } => std::thread::sleep(Duration::from_millis(ms.into())),
        DebugOp::WriteToReadLease { lease } => {
            pool(ctx)?.debug_write_through_read_lease(lease);
            return Err(PortError::EngineError("write through a read lease did not fault".into()));
        }
        DebugOp::Sleep { ms } => {
            let mut done = 0;
            while done < ms {
                if ctx.cancelled() {
                    return Err(PortError::Cancelled);
                }
                let step = CHUNK_MS.min(ms - done);
                std::thread::sleep(Duration::from_millis(step.into()));
                done += step;
                ctx.progress(done.into(), ms.into());
            }
        }
    }
    Ok(Reply::Done)
}

impl Handler<VideoPort> for VideoEngine {
    fn hello(&self) -> Hello {
        let mut capabilities = vec![SoundCodec::Aac.capability().to_string()];
        if has_h264() {
            capabilities.push(VideoCodec::H264.capability().into());
        }
        if self.debug {
            capabilities.push("debug.ops".into());
        }
        let manifest = if self.major.is_some() {
            MANIFEST_FAKE_MAJOR
        } else if self.debug {
            MANIFEST_DEBUG
        } else {
            MANIFEST
        };
        Hello {
            // Filled in by the runtime.
            wire_version: 0,
            port: VideoPort::NAME.into(),
            port_version: Version { major: self.major.unwrap_or(VideoPort::VERSION.major), ..VideoPort::VERSION },
            adapter: "hadal-adapter-video".into(),
            adapter_version: env!("CARGO_PKG_VERSION").into(),
            engine: "ffmpeg".into(),
            engine_version: crate::media::version(),
            engine_licence: "GPL-2.0-or-later".into(),
            capabilities,
            max_concurrency: WORKERS,
            manifest_id: "hadal.adapter.video".into(),
            manifest_hash: fnv1a64(manifest),
            // Filled in by the runtime.
            pid: 0,
        }
    }

    fn handle(&self, req: Request, ctx: &RequestCtx<'_, VideoPort>) -> Result<Reply, PortError> {
        let stop = || ctx.cancelled();
        match req {
            Request::OpenSource { source, file, .. } => {
                let media = Arc::new(Media::open(ctx.file(file)?)?);
                let info = media.info.clone();
                self.state().files.insert(source, media);
                Ok(Reply::Opened { info })
            }
            Request::CloseSource { source } => self.close_file(source),
            Request::SetTimeline { doc, timeline } => self.set_timeline(doc, timeline),
            Request::RenderFrame { doc, frame, level, scrub, out } => {
                if level > MAX_LEVEL {
                    return invalid(format!("level {level} is past {MAX_LEVEL}"));
                }
                let scene = self.scene_of(doc)?;
                let size = level_size((scene.timeline.width, scene.timeline.height), level);
                if out.len() != slots_for(size) as usize {
                    return invalid(format!("{} slots for a picture of {size:?}", out.len()));
                }
                let (canvas, showing) = scene.draw(&self.tools, frame, level, &stop)?;
                let per_slot = (rows_per_slot(size.0) * size.0 * 4) as usize;
                for (part, lease) in canvas.px.chunks(per_slot).zip(out) {
                    slot(ctx, lease)?[..part.len()].copy_from_slice(part);
                }
                // While the user drags the playhead nobody knows what comes next.
                if !scrub {
                    self.seen(Seen::Pictures(scene, frame, showing));
                }
                Ok(Reply::Rendered)
            }
            Request::RenderSound { doc, first, samples, out } => {
                if samples == 0 || samples > MAX_SAMPLES || first.checked_add(samples.into()).is_none_or(|end| end > i64::MAX as u64 >> 8) {
                    return invalid(format!("{samples} samples from {first}"));
                }
                let scene = self.scene_of(doc)?;
                let sound = scene.mix(&self.tools, first, samples as usize, &stop)?;
                let to = &mut slot(ctx, out)?[..sound.len() * 8];
                to.as_chunks_mut::<4>().0.iter_mut().zip(sound.as_flattened()).for_each(|(b, v)| *b = v.to_ne_bytes());
                self.seen(Seen::Sound(scene, first + u64::from(samples)));
                Ok(Reply::Rendered)
            }
            Request::Export { timeline, spec, file } => self.export((timeline, spec), ctx.file(file)?, ctx),
            Request::Close { doc } => {
                if let Some(old) = self.state().timelines.remove(&doc) {
                    old.gone.store(true, Ordering::Release);
                }
                self.tools.pictures.close_timeline(doc);
                self.tools.sounds.close_timeline(doc);
                Ok(Reply::Done)
            }
            Request::Debug(_) if !self.debug => Err(PortError::Unsupported("debug operations are off".into())),
            Request::Debug(op) => debug(op, ctx),
        }
    }
}
