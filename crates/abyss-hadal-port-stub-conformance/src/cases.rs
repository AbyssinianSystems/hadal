// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The stub port's functional cases. Each starts its own adapter through `StubClient`.
//! Pixel comparisons use [`reference::within`] (max channel delta), never byte equality.

use crate::reference::{self, Image};
use crate::{SLOTS, StubFixtures, TINT, TOLERANCE};
use abyss_hadal_port_stub::{DebugOp, Reply, Request, Stub, StubClient, StubDelta, StubDoc, StubState, TILE};
use port_harness::conformance::{Case, CaseKind, Env, Outcome, SHUTDOWN_GRACE};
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
            let sc = match StubClient::start((env.launch)(), SLOTS).await {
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
    let table: [(&'static str, &'static [&'static str], Body); 8] = [
        ("open gives size", &[], open_gives_size),
        ("render all tiles", &[], render_all_tiles),
        ("invert matches reference", &[], invert),
        ("tint in linear light", &[], tint),
        ("delta then re-render", &[], delta_then_rerender),
        ("export round trip", &[], export_round_trip),
        ("malformed file is EngineError", &[], malformed_file),
        ("debug sleep reports progress", &["debug.ops"], sleep_progress),
    ];
    table
        .into_iter()
        .map(|(name, requires, body)| Box::new(Functional { name, requires, fx: fx.clone(), body }) as Box<dyn Case<Stub>>)
        .collect()
}

fn err(what: &str) -> impl Fn(PortError) -> String + '_ {
    move |e| format!("{what}: {e}")
}

async fn open(fx: &StubFixtures, sc: &StubClient) -> Result<StubDoc, String> {
    let doc = sc.open(&fx.image_path()).await.map_err(err("open"))?;
    if (doc.width, doc.height) != (fx.image.width, fx.image.height) {
        return Err(format!("opened {}x{}, file is {}x{}", doc.width, doc.height, fx.image.width, fx.image.height));
    }
    Ok(doc)
}

/// Renders every tile and compares the committed image with the reference for `doc.state`.
async fn render_and_check(fx: &StubFixtures, sc: &StubClient, doc: &mut StubDoc) -> Result<Vec<u8>, String> {
    sc.render_all(doc).await.map_err(err("render_all"))?;
    let want_tiles = (doc.width.div_ceil(TILE) * doc.height.div_ceil(TILE)) as usize;
    if doc.tiles.len() != want_tiles {
        return Err(format!("{} tiles committed, expected {want_tiles}", doc.tiles.len()));
    }
    let got = sc.pixels(doc).map_err(err("pixels"))?;
    let want = reference::render(&fx.image, &doc.state);
    reference::within(&got, &want.rgba, doc.width, TOLERANCE).map_err(|e| format!("state {:?}: {e}", doc.state))?;
    Ok(got)
}

fn open_gives_size<'a>(fx: &'a StubFixtures, sc: &'a StubClient) -> BoxFuture<'a, Result<(), String>> {
    Box::pin(async move {
        let doc = open(fx, sc).await?;
        if doc.state != StubState::default() {
            return Err(format!("new document has state {:?}, expected default", doc.state));
        }
        Ok(())
    })
}

fn render_all_tiles<'a>(fx: &'a StubFixtures, sc: &'a StubClient) -> BoxFuture<'a, Result<(), String>> {
    Box::pin(async move {
        let mut doc = open(fx, sc).await?;
        render_and_check(fx, sc, &mut doc).await.map(|_| ())
    })
}

fn invert<'a>(fx: &'a StubFixtures, sc: &'a StubClient) -> BoxFuture<'a, Result<(), String>> {
    Box::pin(async move {
        let mut doc = open(fx, sc).await?;
        sc.apply(&mut doc, StubDelta::Invert(true)).await.map_err(err("apply invert"))?;
        render_and_check(fx, sc, &mut doc).await.map(|_| ())
    })
}

fn tint<'a>(fx: &'a StubFixtures, sc: &'a StubClient) -> BoxFuture<'a, Result<(), String>> {
    Box::pin(async move {
        let mut doc = open(fx, sc).await?;
        sc.apply(&mut doc, StubDelta::Tint(Some(TINT))).await.map_err(err("apply tint"))?;
        render_and_check(fx, sc, &mut doc).await.map(|_| ())
    })
}

fn delta_then_rerender<'a>(fx: &'a StubFixtures, sc: &'a StubClient) -> BoxFuture<'a, Result<(), String>> {
    Box::pin(async move {
        let mut doc = open(fx, sc).await?;
        sc.apply(&mut doc, StubDelta::Invert(true)).await.map_err(err("apply invert"))?;
        render_and_check(fx, sc, &mut doc).await?;
        let rev = doc.rev;
        sc.apply(&mut doc, StubDelta::Tint(Some(TINT))).await.map_err(err("apply tint"))?;
        if doc.rev <= rev {
            return Err(format!("revision did not advance on delta ({rev} -> {})", doc.rev));
        }
        if !doc.tiles.is_empty() {
            return Err(format!("{} stale tiles still committed after a delta", doc.tiles.len()));
        }
        render_and_check(fx, sc, &mut doc).await?;
        sc.apply(&mut doc, StubDelta::Invert(false)).await.map_err(err("apply invert off"))?;
        render_and_check(fx, sc, &mut doc).await.map(|_| ())
    })
}

fn export_round_trip<'a>(fx: &'a StubFixtures, sc: &'a StubClient) -> BoxFuture<'a, Result<(), String>> {
    Box::pin(async move {
        let mut doc = open(fx, sc).await?;
        sc.apply(&mut doc, StubDelta::Invert(true)).await.map_err(err("apply invert"))?;
        sc.apply(&mut doc, StubDelta::Tint(Some(TINT))).await.map_err(err("apply tint"))?;
        let rendered = render_and_check(fx, sc, &mut doc).await?;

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

        let mut back = sc.open(&out).await.map_err(err("reopen export"))?;
        sc.render_all(&mut back).await.map_err(err("render reopened"))?;
        let again = sc.pixels(&back).map_err(err("pixels reopened"))?;
        reference::within(&again, &rendered, doc.width, TOLERANCE).map_err(|e| format!("reopened vs render: {e}"))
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
