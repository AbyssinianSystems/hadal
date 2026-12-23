// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The stub port's functional cases. Each starts its own adapter through `StubClient`.
//! Pixel comparisons use [`reference::within`] (max channel delta), never byte equality.

use crate::reference::{self, Image};
use crate::{StubFixtures, TINT, TOLERANCE};
use abyss_hadal_port_stub::{DebugOp, Reply, Request, Stub, StubClient, StubDelta, StubDoc, StubState, copy_tile, tile_grid};
use port_harness::conformance::{Case, CaseKind, Env, Outcome, SHUTDOWN_GRACE};
use port_harness::device::{Device, DeviceChoice};
use port_harness::supervisor::CallOptions;
use port_harness::wire::Event;
use port_harness::{BoxFuture, PortError};
use std::sync::Arc;

type Body = for<'a> fn(&'a StubFixtures, &'a StubClient) -> BoxFuture<'a, Result<(), String>>;

struct Functional {
    name: &'static str,
    requires: &'static [&'static str],
    fx: Arc<StubFixtures>,
    body: Body,
}

impl Case<Stub> for Functional {
    fn name(&self) -> &str {
        self.name
    }
    fn kind(&self) -> CaseKind {
        CaseKind::Functional
    }
    fn requires(&self) -> &[&str] {
        self.requires
    }
    fn run<'a>(&'a self, env: &'a Env<Stub>) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            let sc = match StubClient::start((env.launch)()).await {
                Ok(sc) => sc,
                Err(e) => return Outcome::Fail(format!("start: {e}")),
            };
            let r = (self.body)(&self.fx, &sc).await;
            sc.client.shutdown(SHUTDOWN_GRACE).await;
            Outcome::from_result(r)
        })
    }
}

pub(crate) fn functional(fx: Arc<StubFixtures>) -> Vec<Box<dyn Case<Stub>>> {
    let table: [(&'static str, &'static [&'static str], Body); 10] = [
        ("open gives size", &[], open_gives_size),
        ("render all tiles", &[], render_all_tiles),
        ("invert matches reference", &[], invert),
        ("tint in linear light", &[], tint),
        ("delta then re-render", &[], delta_then_rerender),
        ("export round trip", &[], export_round_trip),
        ("malformed file is EngineError", &[], malformed_file),
        ("debug sleep reports progress", &["debug.ops"], sleep_progress),
        ("devices are listed and chosen", &[], choose_devices),
        ("a lost GPU is reported and the CPU takes over", &["debug.ops"], lose_devices),
    ];
    table
        .into_iter()
        .map(|(name, requires, body)| Box::new(Functional { name, requires, fx: fx.clone(), body }) as Box<dyn Case<Stub>>)
        .collect()
}

fn err(what: &str) -> impl Fn(PortError) -> String + '_ {
    move |e| format!("{what}: {e}")
}

/// An open document and its pixels as a host keeps them: only the tiles rendered again change.
/// So a dirty report that misses changed pixels leaves old ones here, and the compare fails.
struct Shown {
    doc: StubDoc,
    rgba: Vec<u8>,
}

async fn open(fx: &StubFixtures, sc: &StubClient) -> Result<Shown, String> {
    let shown = open_path(sc, &fx.image_path()).await?;
    let doc = &shown.doc;
    if (doc.width, doc.height) != (fx.image.width, fx.image.height) {
        return Err(format!("opened {}x{}, file is {}x{}", doc.width, doc.height, fx.image.width, fx.image.height));
    }
    let (cols, rows) = tile_grid(doc.width, doc.height);
    if doc.pending.len() != (cols * rows) as usize {
        return Err(format!("{} tiles to render after open, expected {cols}x{rows}", doc.pending.len()));
    }
    Ok(shown)
}

async fn open_path(sc: &StubClient, path: &str) -> Result<Shown, String> {
    let doc = sc.open(path).await.map_err(err("open"))?;
    let rgba = vec![0; doc.width as usize * doc.height as usize * 4];
    Ok(Shown { doc, rgba })
}

async fn render(sc: &StubClient, s: &mut Shown) -> Result<(), String> {
    for (at, px) in sc.render(&mut s.doc).await.map_err(err("render"))? {
        copy_tile(s.doc.width, s.doc.height, at, &px, &mut s.rgba);
    }
    if !s.doc.pending.is_empty() {
        return Err(format!("{} tiles still pending after a render", s.doc.pending.len()));
    }
    Ok(())
}

/// Renders what is pending and compares the whole image with the reference for its state.
async fn render_and_check(fx: &StubFixtures, sc: &StubClient, s: &mut Shown) -> Result<(), String> {
    render(sc, s).await?;
    let want = reference::render(&fx.image, &s.doc.state);
    reference::within(&s.rgba, &want.rgba, want.width, TOLERANCE).map_err(|e| format!("state {:?}: {e}", s.doc.state))
}

fn open_gives_size<'a>(fx: &'a StubFixtures, sc: &'a StubClient) -> BoxFuture<'a, Result<(), String>> {
    Box::pin(async move {
        let doc = open(fx, sc).await?.doc;
        if doc.state != StubState::default() {
            return Err(format!("new document has state {:?}, expected default", doc.state));
        }
        Ok(())
    })
}

fn render_all_tiles<'a>(fx: &'a StubFixtures, sc: &'a StubClient) -> BoxFuture<'a, Result<(), String>> {
    Box::pin(async move {
        let mut doc = open(fx, sc).await?;
        render_and_check(fx, sc, &mut doc).await
    })
}

fn invert<'a>(fx: &'a StubFixtures, sc: &'a StubClient) -> BoxFuture<'a, Result<(), String>> {
    Box::pin(async move {
        let mut doc = open(fx, sc).await?;
        sc.apply(&mut doc.doc, StubDelta::Invert(true)).await.map_err(err("apply invert"))?;
        render_and_check(fx, sc, &mut doc).await
    })
}

fn tint<'a>(fx: &'a StubFixtures, sc: &'a StubClient) -> BoxFuture<'a, Result<(), String>> {
    Box::pin(async move {
        let mut doc = open(fx, sc).await?;
        sc.apply(&mut doc.doc, StubDelta::Tint(Some(TINT))).await.map_err(err("apply tint"))?;
        render_and_check(fx, sc, &mut doc).await
    })
}

fn delta_then_rerender<'a>(fx: &'a StubFixtures, sc: &'a StubClient) -> BoxFuture<'a, Result<(), String>> {
    Box::pin(async move {
        let mut doc = open(fx, sc).await?;
        sc.apply(&mut doc.doc, StubDelta::Invert(true)).await.map_err(err("apply invert"))?;
        render_and_check(fx, sc, &mut doc).await?;
        let rev = doc.doc.rev;
        sc.apply(&mut doc.doc, StubDelta::Tint(Some(TINT))).await.map_err(err("apply tint"))?;
        if doc.doc.rev <= rev {
            return Err(format!("revision did not advance on delta ({rev} -> {})", doc.doc.rev));
        }
        render_and_check(fx, sc, &mut doc).await?;
        sc.apply(&mut doc.doc, StubDelta::Invert(false)).await.map_err(err("apply invert off"))?;
        render_and_check(fx, sc, &mut doc).await
    })
}

fn export_round_trip<'a>(fx: &'a StubFixtures, sc: &'a StubClient) -> BoxFuture<'a, Result<(), String>> {
    Box::pin(async move {
        let mut doc = open(fx, sc).await?;
        sc.apply(&mut doc.doc, StubDelta::Invert(true)).await.map_err(err("apply invert"))?;
        sc.apply(&mut doc.doc, StubDelta::Tint(Some(TINT))).await.map_err(err("apply tint"))?;
        render_and_check(fx, sc, &mut doc).await?;
        let Shown { doc, rgba: rendered } = doc;

        let out = fx.out_path("export.hstb");
        // Long enough to need progress events under the 1 s watchdog.
        let bytes = sc.export(&doc, &out, 1500).await.map_err(err("export"))?;
        let file = std::fs::read(&out).map_err(|e| format!("read export: {e}"))?;
        if bytes != file.len() as u64 {
            return Err(format!("export reported {bytes} bytes, file has {}", file.len()));
        }
        // Independent decoder: the file format itself, not just the adapter's reading of it.
        let decoded: Image = reference::decode(&file).map_err(|e| format!("decode export: {e}"))?;
        if (decoded.width, decoded.height) != (doc.width, doc.height) {
            return Err(format!("export is {}x{}, document {}x{}", decoded.width, decoded.height, doc.width, doc.height));
        }
        reference::within(&decoded.rgba, &rendered, doc.width, TOLERANCE).map_err(|e| format!("export vs render: {e}"))?;

        let mut back = open_path(sc, &out).await.map_err(|e| format!("reopen export: {e}"))?;
        render(sc, &mut back).await?;
        reference::within(&back.rgba, &rendered, doc.width, TOLERANCE).map_err(|e| format!("reopened vs render: {e}"))
    })
}

fn malformed_file<'a>(fx: &'a StubFixtures, sc: &'a StubClient) -> BoxFuture<'a, Result<(), String>> {
    Box::pin(async move {
        for (name, path) in fx.malformed_paths() {
            match sc.open(&path).await {
                Err(PortError::EngineError(_)) => {}
                other => return Err(format!("{name}: open returned {other:?}, expected EngineError")),
            }
        }
        // Still serving, and not by a restart.
        open(fx, sc).await?;
        match sc.client.restarts() {
            0 => Ok(()),
            n => Err(format!("malformed files cost {n} restart(s)")),
        }
    })
}

fn sleep_progress<'a>(_fx: &'a StubFixtures, sc: &'a StubClient) -> BoxFuture<'a, Result<(), String>> {
    Box::pin(async move {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let opts = CallOptions { events: Some(tx), ..CallOptions::default() };
        match sc.client.call(Request::Debug(DebugOp::Sleep { ms: 300 }), opts).await {
            Ok(Reply::Done) => {}
            other => return Err(format!("sleep returned {other:?}, expected Done")),
        }
        let mut progress = 0;
        while let Ok(e) = rx.try_recv() {
            if matches!(e, Event::Progress { .. }) {
                progress += 1;
            }
        }
        if progress == 0 { Err("no progress events during a 300 ms sleep".into()) } else { Ok(()) }
    })
}

/// The choice that names `device`.
fn choose(device: &Device) -> DeviceChoice {
    DeviceChoice::parse(&device.id, None).expect("a listed device has a valid id")
}

/// Marks everything to render, so the picture comes from the device in use.
async fn check_again(fx: &StubFixtures, sc: &StubClient, s: &mut Shown) -> Result<(), String> {
    let (cols, rows) = tile_grid(s.doc.width, s.doc.height);
    s.doc.pending = (0..rows).flat_map(|ty| (0..cols).map(move |tx| (tx, ty))).collect();
    render_and_check(fx, sc, s).await
}

fn choose_devices<'a>(fx: &'a StubFixtures, sc: &'a StubClient) -> BoxFuture<'a, Result<(), String>> {
    Box::pin(async move {
        let devices = sc.devices().await.map_err(err("list devices"))?;
        if !devices.iter().any(|d| !d.kind.is_gpu()) || devices.iter().any(|d| !d.has_valid_id() || d.name.is_empty()) {
            return Err(format!("expected a CPU, and valid ids and names: {devices:?}"));
        }
        let mut s = open(fx, sc).await?;
        sc.apply(&mut s.doc, StubDelta::Invert(true)).await.map_err(err("apply invert"))?;
        for device in &devices {
            let got = sc.use_device(choose(device)).await.map_err(err("use a device"))?;
            if got != *device {
                return Err(format!("chose {device:?}, it uses {got:?}"));
            }
            check_again(fx, sc, &mut s).await.map_err(|e| format!("on {}: {e}", device.name))?;
        }
        let one = DeviceChoice::Cpu { id: None, threads: Some(1) };
        sc.use_device(one).await.map_err(err("one CPU thread"))?;
        check_again(fx, sc, &mut s).await.map_err(|e| format!("on one thread: {e}"))?;

        // Refused: the device in use stays, and so does the document.
        let nowhere = DeviceChoice::Gpu { id: Device::gpu_id(0, 0, u32::MAX) };
        match sc.use_device(nowhere.clone()).await {
            Err(PortError::InvalidRequest(_)) => {}
            other => return Err(format!("an unknown GPU gave {other:?}, expected InvalidRequest")),
        }
        check_again(fx, sc, &mut s).await.map_err(|e| format!("after a refusal: {e}"))?;

        // The setting names a device this machine lacks: Automatic, and it says so.
        let auto = sc.use_device(DeviceChoice::Auto).await.map_err(err("automatic"))?;
        sc.use_device(DeviceChoice::CPU).await.map_err(err("the CPU"))?;
        let got = sc.follow_device(&nowhere).await.map_err(err("follow a missing device"))?;
        let why = sc.device().and_then(|d| d.fell_back).unwrap_or_default();
        if got != auto || !why.contains("is not on this machine") {
            return Err(format!("a missing device gave {got:?} ({why:?}), expected {auto:?}"));
        }
        Ok(())
    })
}

fn lose_devices<'a>(fx: &'a StubFixtures, sc: &'a StubClient) -> BoxFuture<'a, Result<(), String>> {
    Box::pin(async move {
        let devices = sc.devices().await.map_err(err("list devices"))?;
        let mut s = open(fx, sc).await?;
        for gpu in devices.iter().filter(|d| d.kind.is_gpu()) {
            sc.use_device(choose(gpu)).await.map_err(err("use a GPU"))?;
            check_again(fx, sc, &mut s).await?;
            sc.client.call(Request::Debug(DebugOp::LoseDevice), CallOptions::default()).await.map_err(err("lose the device"))?;
            check_again(fx, sc, &mut s).await.map_err(|e| format!("after the loss: {e}"))?;
            match sc.device() {
                Some(d) if !d.device.kind.is_gpu() && d.fell_back.is_some() => {}
                other => return Err(format!("expected the CPU and a reason, got {other:?}")),
            }
        }
        Ok(())
    })
}
