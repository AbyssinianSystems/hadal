// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The stub engine behind the stub port (`design-engine-ports.md` 2.2, 3.13).
//!
//! The documents own the truth (each stub document's `StubState`); the adapter is a rebuildable
//! cache. After every command the shell calls [`StubEngine::sync`], which brings the adapter to
//! the documents' desired state:
//! - stub documents the engine does not hold yet are opened, rendered, and get pixels;
//! - documents whose state changed (an edit, undo or redo) get the difference as deltas, and the
//!   tiles the adapter reports as dirty are rendered again into the same image (ADR-029);
//! - documents the shell closed are closed in the engine;
//! - a document whose source moved (a save, ADR-056) is closed and opened again from the new place.
//!
//! So undo, redo and recipes need no engine code of their own. The adapter starts on first use,
//! out of process by default. Calls block, but the shell runs this engine on its own worker
//! thread (ADR-012), so they never block the window.

use crate::StubState;
use abyss_hadal_app::{Device, DeviceChoice, DocId, EngineDocs, EngineHealth, EngineState, ExportTo, PortEngine, Pyramid};
use abyss_hadal_port_stub::{Stub, StubClient, StubDelta, StubDoc};
use port_harness::PortDescriptor;
use port_harness::manifest::LoadedManifest;
use port_harness::runtime::SharedRuntime;
use port_harness::supervisor::{AdapterState, Launch};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

// Rendered tiles go into the document's pyramid whole.
const _: () = assert!(abyss_hadal_port_stub::TILE == gpu_canvas::TILE);

/// How the shell starts the stub adapter.
#[derive(Clone)]
pub enum EngineLaunch {
    /// No engine, and why: opening a stub file fails with that reason.
    Off(String),
    /// Out of process, from this manifest (the binary sits next to it).
    Manifest(PathBuf),
    /// Any launch, built fresh on each start. Tests use the in-process adapter here (the
    /// `design-engine-ports.md` 3.6 testing exception).
    Custom(Arc<dyn Fn() -> Launch<Stub> + Send + Sync>),
}

impl Default for EngineLaunch {
    fn default() -> EngineLaunch {
        EngineLaunch::Off("none configured".into())
    }
}

impl std::fmt::Debug for EngineLaunch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EngineLaunch::Off(why) => write!(f, "Off({why})"),
            EngineLaunch::Manifest(p) => write!(f, "Manifest({})", p.display()),
            EngineLaunch::Custom(_) => write!(f, "Custom"),
        }
    }
}

struct Running {
    rt: SharedRuntime,
    client: StubClient,
}

struct Synced {
    /// The source as the shell names it.
    source: PathBuf,
    doc: StubDoc,
    /// The state the engine has, as the app spells it. `None` after a failed delta: it may have
    /// either state, so the next sync sends all of it.
    state: Option<StubState>,
    /// The document's pixels. The shell gets snapshots, which share the tiles.
    pixels: Pyramid,
}

/// The stub port's engine: the stub app's [`PortEngine`].
pub struct StubEngine {
    launch: EngineLaunch,
    running: Option<Running>,
    docs: BTreeMap<DocId, Synced>,
    /// Documents the engine has opened at least once. One of these that cannot be opened again
    /// after the adapter was replaced stays open in the shell: only a first open is refused.
    opened: BTreeSet<DocId>,
    /// Restarts by adapters this engine has already replaced.
    restarts_before: u32,
    /// Why the adapter last went down for good or could not start.
    last_loss: Option<String>,
    /// The user's device setting, and whether the running adapter has been told.
    device: DeviceChoice,
    device_set: bool,
}

fn wire_state(s: &StubState) -> abyss_hadal_port_stub::StubState {
    abyss_hadal_port_stub::StubState { invert: s.invert, tint: s.tint.map(|c| [c.r, c.g, c.b]) }
}

impl StubEngine {
    pub fn new(launch: EngineLaunch) -> StubEngine {
        StubEngine {
            launch,
            running: None,
            docs: BTreeMap::new(),
            opened: BTreeSet::new(),
            restarts_before: 0,
            last_loss: None,
            device: DeviceChoice::CPU,
            device_set: false,
        }
    }

    fn running(&mut self) -> Result<&Running, String> {
        if self.running.is_none() {
            let started = self.start();
            if let Err(why) = &started {
                self.last_loss = Some(why.clone());
            }
            self.running = Some(started?);
            self.device_set = false;
        }
        let r = self.running.as_ref().expect("just set");
        if !self.device_set {
            block(&r.rt, r.client.follow_device(&self.device)).map_err(|e| format!("stub engine: {e}"))?;
            self.device_set = true;
        }
        Ok(r)
    }

    fn start(&self) -> Result<Running, String> {
        let launch = match &self.launch {
            EngineLaunch::Off(why) => return Err(format!("no stub engine: {why}")),
            EngineLaunch::Manifest(p) => {
                Launch::Process(Box::new(LoadedManifest::load(p).map_err(|e| format!("stub engine manifest: {e}"))?))
            }
            EngineLaunch::Custom(f) => f(),
        };
        let rt = SharedRuntime::get().map_err(|e| format!("engine runtime: {e}"))?;
        let client = block(&rt, StubClient::start(launch)).map_err(|e| format!("stub engine: {e}"))?;
        Ok(Running { rt, client })
    }

    /// Lets go of an adapter whose supervisor has ended (restarts exhausted), so the next use
    /// starts a new one with a fresh restart budget (issue #52). The new adapter holds nothing:
    /// every document is opened in it again from its source and current state.
    fn drop_if_ended(&mut self) {
        // `ended` is set before the supervisor answers the calls it fails, so it is already
        // there when the failed request's rollback syncs again. The state watch turns
        // `Unavailable` a moment later and would lose that race.
        let ended = self.running.as_ref().and_then(|r| {
            let state = *r.client.client.state().borrow();
            let stopped = matches!(state, AdapterState::Unavailable | AdapterState::Stopped);
            r.client.client.ended().or_else(|| stopped.then(|| "stub adapter stopped".to_string()))
        });
        let Some(why) = ended else { return };
        let r = self.running.take().expect("checked above");
        tracing::warn!(port = Stub::NAME, documents = self.docs.len(), "replacing the stub adapter: {why}");
        self.restarts_before += r.client.client.restarts();
        self.last_loss = Some(why);
        self.docs.clear();
    }

    fn open(&mut self, docs: &mut EngineDocs<StubState>, id: DocId, source: &Path, state: &StubState) -> Result<(), String> {
        let r = self.running()?;
        let path = source.to_path_buf();
        let source = source.to_str().ok_or("path is not valid UTF-8")?;
        let mut doc = block(&r.rt, r.client.open(source)).map_err(|e| e.to_string())?;
        // Reopened from a recipe or command file with state already set.
        for delta in deltas(Some(&StubState::default()), state) {
            block(&r.rt, r.client.apply(&mut doc, delta)).map_err(|e| e.to_string())?;
        }
        let mut tiles = block(&r.rt, r.client.render(&mut doc)).map_err(|e| format!("stub engine: {e}"))?;
        tiles.sort_unstable_by_key(|&((tx, ty), _)| (ty, tx));
        let pixels = Pyramid::from_shared_tiles(doc.width, doc.height, tiles.into_iter().map(|(_, px)| px));
        docs.set_pixels(id, pixels.snapshot());
        self.docs.insert(id, Synced { source: path, doc, state: Some(state.clone()), pixels });
        self.opened.insert(id);
        Ok(())
    }

    fn update(&mut self, docs: &mut EngineDocs<StubState>, id: DocId, want: &StubState) -> Result<(), String> {
        self.running()?;
        let r = self.running.as_ref().expect("running");
        let s = self.docs.get_mut(&id).expect("synced doc");
        let have = s.state.take();
        for delta in deltas(have.as_ref(), want) {
            block(&r.rt, r.client.apply(&mut s.doc, delta)).map_err(|e| format!("stub engine: {e}"))?;
        }
        s.state = Some(want.clone());
        let tiles = block(&r.rt, r.client.render(&mut s.doc)).map_err(|e| format!("stub engine: {e}"))?;
        if !tiles.is_empty() {
            s.pixels.replace_tiles(tiles);
            docs.edit_pixels(id, s.pixels.snapshot());
        }
        Ok(())
    }
}

impl PortEngine<StubState> for StubEngine {
    fn port(&self) -> &'static str {
        Stub::NAME
    }

    /// Brings the engine to the documents' desired state. On a failed open the document is
    /// refused, so a file the engine cannot open never shows as open.
    fn sync(&mut self, docs: &mut EngineDocs<StubState>) -> Result<(), String> {
        self.drop_if_ended();
        if self.running.is_some() {
            // Moves to a device chosen since.
            self.running()?;
        }
        self.opened.retain(|id| docs.get(*id).is_some());
        // Closed documents, and those to open again from another source.
        let held = |id, s: &Synced| docs.get(id).is_some_and(|d| d.source() == s.source);
        let gone: Vec<DocId> = self.docs.iter().filter(|(id, s)| !held(**id, s)).map(|(id, _)| *id).collect();
        for id in gone {
            let s = self.docs.remove(&id).expect("listed");
            let engine_doc = s.doc.doc;
            if let Some(r) = &self.running
                && let Err(e) = block(&r.rt, r.client.close(s.doc))
            {
                // The adapter may keep the document and its pool tiles; nothing else will retry.
                tracing::warn!(doc = id.0, engine_doc, "stub engine could not close the document: {e}");
            }
        }
        // New stub documents.
        let new: Vec<(DocId, PathBuf, StubState)> = docs
            .iter()
            .filter(|d| !self.docs.contains_key(&d.id()))
            .map(|d| (d.id(), d.source().to_path_buf(), d.state().clone()))
            .collect();
        for (id, source, state) in new {
            if let Err(e) = self.open(docs, id, &source, &state) {
                // A document the engine held before stays open with its edits: the engine is
                // what failed, not the file.
                if !self.opened.contains(&id) {
                    docs.refuse(id);
                }
                return Err(format!("{}: {e}", source.display()));
            }
        }
        // Changed state, or tiles an earlier sync failed to render.
        let changed: Vec<(DocId, StubState)> = docs
            .iter()
            .filter_map(|d| {
                let want = d.state();
                self.docs
                    .get(&d.id())
                    .filter(|s| s.state.as_ref() != Some(want) || !s.doc.pending.is_empty())
                    .map(|_| (d.id(), want.clone()))
            })
            .collect();
        for (id, want) in changed {
            self.update(docs, id, &want)?;
        }
        Ok(())
    }

    /// Writes `id`'s rendered image as a stub file. Returns the bytes written.
    fn export(&mut self, id: DocId, to: &mut ExportTo) -> Result<u64, String> {
        let path = to.path();
        const NO: &str = "export needs a stub document (.hstb) the stub engine holds";
        let r = self.running.as_ref().ok_or(NO)?;
        let s = self.docs.get(&id).ok_or(NO)?;
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let abs = std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let p = abs.to_str().ok_or("path is not valid UTF-8")?;
        block(&r.rt, r.client.export(&s.doc, p, 0)).map_err(|e| format!("stub engine: {e}"))
    }

    fn version(&mut self) -> Result<String, String> {
        self.drop_if_ended();
        self.running()?;
        self.health().version.ok_or_else(|| "the stub adapter gave no version".into())
    }

    fn has_devices(&self) -> bool {
        true
    }

    fn set_device(&mut self, choice: &DeviceChoice) {
        self.device = choice.clone();
        self.device_set = false;
    }

    fn devices(&mut self) -> Result<Vec<Device>, String> {
        self.drop_if_ended();
        let r = self.running()?;
        block(&r.rt, r.client.devices()).map_err(|e| format!("stub engine: {e}"))
    }

    fn health(&self) -> EngineHealth {
        let Some(r) = &self.running else {
            // Never started, or it could not start (the reason is the last loss).
            let state = if self.last_loss.is_some() { EngineState::Down } else { EngineState::NotStarted };
            return EngineHealth { state, restarts: self.restarts_before, last_loss: self.last_loss.clone(), ..EngineHealth::default() };
        };
        let c = &r.client.client;
        let ended = c.ended();
        let down = ended.is_some() || matches!(*c.state().borrow(), AdapterState::Unavailable | AdapterState::Stopped);
        EngineHealth {
            state: if down { EngineState::Down } else { EngineState::Up },
            pid: c.pid(),
            restarts: self.restarts_before + c.restarts(),
            last_loss: ended.or_else(|| self.last_loss.clone()),
            version: c.hello().map(|h| format!("{} {} (engine {} {})", h.adapter, h.adapter_version, h.engine, h.engine_version)),
            device: r.client.device(),
        }
    }
}

impl Drop for StubEngine {
    fn drop(&mut self) {
        if let Some(r) = self.running.take() {
            block(&r.rt, r.client.client.shutdown(std::time::Duration::from_secs(1)));
        }
    }
}

/// Deltas that take the engine from `have` (`None`: unknown) to `want`.
fn deltas(have: Option<&StubState>, want: &StubState) -> Vec<StubDelta> {
    let (have, want) = (have.map(wire_state), wire_state(want));
    let mut out = vec![];
    if have.as_ref().is_none_or(|h| h.invert != want.invert) {
        out.push(StubDelta::Invert(want.invert));
    }
    if have.as_ref().is_none_or(|h| h.tint != want.tint) {
        out.push(StubDelta::Tint(want.tint));
    }
    out
}

/// Runs `fut` to completion on `rt`, also when the caller is itself inside a tokio runtime
/// (where `block_on` would panic): then it runs on a scoped helper thread.
fn block<F: std::future::Future + Send>(rt: &SharedRuntime, fut: F) -> F::Output
where
    F::Output: Send,
{
    if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::scope(|s| s.spawn(|| rt.block_on(fut)).join().expect("engine call panicked"))
    } else {
        rt.block_on(fut)
    }
}
