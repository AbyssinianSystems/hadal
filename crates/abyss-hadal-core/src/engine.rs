// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The stub engine behind the stub port (`design-engine-ports.md` 2.2, 3.13).
//!
//! The workspace owns the truth (each document's `StubState`); the adapter is a rebuildable
//! cache. After every command the shell calls [`Engine::sync`], which brings the adapter to the
//! workspace's desired state:
//! - documents whose source is a stub file (`.hstb`) and that the engine does not hold yet are
//!   opened, rendered, and get pixels;
//! - documents whose state changed (an edit, undo or redo) get the difference as deltas and are
//!   re-rendered;
//! - documents the workspace closed are closed in the engine.
//!
//! So undo, redo and recipes need no engine code of their own. The adapter starts on first use,
//! out of process by default. Calls block the caller; stub work takes milliseconds.

use crate::workspace::{DocId, Image, StubState, Workspace};
use abyss_hadal_port_stub::{StubClient, StubDelta, StubDoc};
use port_harness::manifest::LoadedManifest;
use port_harness::supervisor::Launch;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Stub file extension. Other files open without an engine.
pub const STUB_EXT: &str = "hstb";

/// Tile slots in the shared pool (16 KiB each: 64 MiB). Re-rendering holds old and new tiles at
/// once, so the largest stub image is about half this many tiles (8 megapixels).
const POOL_SLOTS: u32 = 4096;

/// How the shell starts the stub adapter.
#[derive(Clone, Default)]
pub enum EngineLaunch {
    /// No engine: opening a stub file fails with a clear error.
    #[default]
    Off,
    /// Out of process, from this manifest (the binary sits next to it).
    Manifest(PathBuf),
    /// Any launch, built fresh on each start. Tests use the in-process adapter here (the
    /// `design-engine-ports.md` 3.6 testing exception).
    Custom(Arc<dyn Fn() -> Launch<abyss_hadal_port_stub::Stub> + Send + Sync>),
}

impl std::fmt::Debug for EngineLaunch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EngineLaunch::Off => write!(f, "Off"),
            EngineLaunch::Manifest(p) => write!(f, "Manifest({})", p.display()),
            EngineLaunch::Custom(_) => write!(f, "Custom"),
        }
    }
}

struct Running {
    rt: tokio::runtime::Runtime,
    client: StubClient,
}

struct Synced {
    doc: StubDoc,
    /// The state the engine has, as the workspace spells it.
    state: StubState,
}

pub(crate) struct Engine {
    launch: EngineLaunch,
    running: Option<Running>,
    docs: BTreeMap<DocId, Synced>,
}

pub(crate) fn is_stub_file(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case(STUB_EXT))
}

fn wire_state(s: &StubState) -> abyss_hadal_port_stub::StubState {
    abyss_hadal_port_stub::StubState { invert: s.invert, tint: s.tint.map(|c| [c.r, c.g, c.b]) }
}

impl Engine {
    pub fn new(launch: EngineLaunch) -> Engine {
        Engine { launch, running: None, docs: BTreeMap::new() }
    }

    fn running(&mut self) -> Result<&Running, String> {
        if self.running.is_none() {
            let launch = match &self.launch {
                EngineLaunch::Off => return Err("no stub engine configured".into()),
                EngineLaunch::Manifest(p) => {
                    Launch::Process(Box::new(LoadedManifest::load(p).map_err(|e| format!("stub engine manifest: {e}"))?))
                }
                EngineLaunch::Custom(f) => f(),
            };
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("hadal-engine")
                .enable_all()
                .build()
                .map_err(|e| format!("engine runtime: {e}"))?;
            let client = block(&rt, StubClient::start(launch, POOL_SLOTS)).map_err(|e| format!("stub engine: {e}"))?;
            self.running = Some(Running { rt, client });
        }
        Ok(self.running.as_ref().expect("just set"))
    }

    /// Brings the engine to the workspace's desired state. On a failed open the document is
    /// removed again, so a file the engine refuses never shows as open.
    pub fn sync(&mut self, ws: &mut Workspace) -> Result<(), String> {
        // Closed documents.
        let gone: Vec<DocId> = self.docs.keys().copied().filter(|id| ws.doc(*id).is_none()).collect();
        for id in gone {
            let s = self.docs.remove(&id).expect("listed");
            if let Some(r) = &self.running {
                let _ = block(&r.rt, r.client.close(s.doc));
            }
        }
        // New stub documents.
        let new: Vec<(DocId, PathBuf, StubState)> = ws
            .docs
            .iter()
            .filter(|d| is_stub_file(&d.source) && !self.docs.contains_key(&d.id))
            .map(|d| (d.id, d.source.clone(), d.stub.clone()))
            .collect();
        for (id, source, state) in new {
            if let Err(e) = self.open(ws, id, &source, &state) {
                remove_doc(ws, id);
                return Err(format!("{}: {e}", source.display()));
            }
        }
        // Changed state.
        let changed: Vec<(DocId, StubState)> =
            ws.docs.iter().filter_map(|d| self.docs.get(&d.id).filter(|s| s.state != d.stub).map(|_| (d.id, d.stub.clone()))).collect();
        for (id, want) in changed {
            self.update(ws, id, &want)?;
        }
        Ok(())
    }

    fn open(&mut self, ws: &mut Workspace, id: DocId, source: &Path, state: &StubState) -> Result<(), String> {
        let r = self.running()?;
        let source = source.to_str().ok_or("path is not valid UTF-8")?;
        let mut doc = block(&r.rt, r.client.open(source)).map_err(|e| e.to_string())?;
        let mut synced = StubState::default();
        if *state != synced {
            // Reopened from a recipe or command file with state already set.
            for delta in deltas(&synced, state) {
                block(&r.rt, r.client.apply(&mut doc, delta)).map_err(|e| e.to_string())?;
            }
            synced = state.clone();
        }
        let img = render(r, &mut doc)?;
        set_image(ws, id, img, doc.width, doc.height);
        self.docs.insert(id, Synced { doc, state: synced });
        Ok(())
    }

    fn update(&mut self, ws: &mut Workspace, id: DocId, want: &StubState) -> Result<(), String> {
        self.running()?;
        let r = self.running.as_ref().expect("running");
        let s = self.docs.get_mut(&id).expect("synced doc");
        for delta in deltas(&s.state, want) {
            block(&r.rt, r.client.apply(&mut s.doc, delta)).map_err(|e| format!("stub engine: {e}"))?;
        }
        s.state = want.clone();
        let img = render(r, &mut s.doc)?;
        let (w, h) = (s.doc.width, s.doc.height);
        set_image(ws, id, img, w, h);
        Ok(())
    }

    /// Writes `id`'s rendered image as a stub file. Returns the bytes written.
    pub fn export(&mut self, ws: &mut Workspace, id: DocId, path: &Path) -> Result<u64, String> {
        self.sync(ws)?;
        let r = self.running.as_ref().ok_or("export needs a stub document (.hstb); this one has no engine")?;
        let s = self.docs.get(&id).ok_or("export needs a stub document (.hstb); this one has no engine")?;
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let abs = std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let p = abs.to_str().ok_or("path is not valid UTF-8")?;
        block(&r.rt, r.client.export(&s.doc, p, 0)).map_err(|e| format!("stub engine: {e}"))
    }

    /// Restarts so far, for the status bar and tests.
    pub fn restarts(&self) -> u32 {
        self.running.as_ref().map_or(0, |r| r.client.client.restarts())
    }

    /// The adapter process id, `None` before first use or in process.
    pub fn pid(&self) -> Option<u32> {
        self.running.as_ref().and_then(|r| r.client.client.pid())
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if let Some(r) = self.running.take() {
            block(&r.rt, r.client.client.shutdown(std::time::Duration::from_secs(1)));
            r.rt.shutdown_timeout(std::time::Duration::from_secs(1));
        }
    }
}

/// Deltas that take the engine from `have` to `want`.
fn deltas(have: &StubState, want: &StubState) -> Vec<StubDelta> {
    let (have, want) = (wire_state(have), wire_state(want));
    let mut out = vec![];
    if have.invert != want.invert {
        out.push(StubDelta::Invert(want.invert));
    }
    if have.tint != want.tint {
        out.push(StubDelta::Tint(want.tint));
    }
    out
}

fn render(r: &Running, doc: &mut StubDoc) -> Result<Vec<u8>, String> {
    block(&r.rt, r.client.render_all(doc)).map_err(|e| format!("stub engine: {e}"))?;
    r.client.pixels(doc).map_err(|e| format!("stub engine: {e}"))
}

fn set_image(ws: &mut Workspace, id: DocId, rgba: Vec<u8>, width: u32, height: u32) {
    let image = Image::new(ws.next_image_id(), gpu_canvas::Pyramid::from_rgba8(width, height, &rgba));
    if let Some(d) = ws.doc_mut(id) {
        d.image = Some(image);
    }
}

fn remove_doc(ws: &mut Workspace, id: DocId) {
    if let Some(i) = ws.docs.iter().position(|d| d.id == id) {
        ws.docs.remove(i);
        if ws.active == Some(id) {
            ws.active = ws.docs.get(i.min(ws.docs.len().saturating_sub(1))).map(|d| d.id);
        }
    }
}

/// Runs `fut` to completion on `rt`, also when the caller is itself inside a tokio runtime
/// (where `block_on` would panic): then it runs on a scoped helper thread.
fn block<F: std::future::Future + Send>(rt: &tokio::runtime::Runtime, fut: F) -> F::Output
where
    F::Output: Send,
{
    if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::scope(|s| s.spawn(|| rt.block_on(fut)).join().expect("engine call panicked"))
    } else {
        rt.block_on(fut)
    }
}
