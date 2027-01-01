// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The suite fails adapters that are wrong, each in the case meant for it.

mod common;

use abyss_hadal_port_raster::{RasterPort, Reply, Request};
use abyss_hadal_port_raster_conformance::fake::{FakeEngine, Fault};
use abyss_hadal_port_raster_conformance::port_cases;
use port_harness::PortError;
use port_harness::adapter::{Handler, RequestCtx};
use port_harness::conformance::{Outcome, Transport, run};
use port_harness::device::DeviceReply;
use port_harness::supervisor::Launch;
use port_harness::wire::Hello;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// The case that must notice, and the step in it: failing earlier or by a timeout proves nothing.
fn caught_by(fault: Fault) -> (&'static str, &'static str) {
    match fault {
        Fault::SwappedOverlay => ("blend Overlay", "full opacity: tile"),
        Fault::IgnoresClip => ("clipping", "a clipped layer: tile"),
        Fault::IsolatesEveryGroup => ("groups, isolated and pass through", "pass through, with opacity and a mask: tile"),
        Fault::IgnoresMaskOutside => ("masks", "an empty mask that hides: tile"),
        Fault::BlurSeams => ("a blur crosses tiles and stops at its group", "radius 9: tile"),
        Fault::DirtyWithoutReach => ("edits under blurs report the spread", "one tile, under three blurs: tile"),
        Fault::DirtyWithoutOldPlace => ("edits report what they change", "moved: also where it was: tile"),
        Fault::KeepsHalfAnEdit => ("refused edits change nothing", "after a layer that does not exist: tile"),
        Fault::ClampsFloats => ("F32 colours outside 0 to 1", "Normal keeps them: tile"),
        Fault::GarbagePastTheEdge => ("one layer comes back as written", "without tiles: tile"),
        Fault::HidesWhatItLacks => ("what is not declared is Unsupported", "Divide returned Ok"),
        Fault::PreviewsSkipPixels => ("previews", "a fine pattern: level 1: tile"),
        Fault::KeepsRemovedTiles => ("edits report what they change", "added again: it starts empty: tile"),
        Fault::GpuDrifts => ("blend Normal", "on Pretend GPU: full opacity: tile"),
        Fault::IgnoresTheChoice => ("devices are listed and chosen", "it uses Device { id: \"cpu:0\""),
        Fault::IgnoresBlendIf => ("blend if", "the layer's brightness: tile"),
        Fault::AlwaysOver => ("composite BelowIn", "full opacity: tile"),
        Fault::MaskBackwards => ("combined masks", "Add: tile"),
        Fault::DirtyWithoutMaskReach => ("edits under masks that spread", "a tile below: tile"),
        Fault::OwnNoise => ("blend Dissolve", "full opacity: tile"),
        Fault::StrokesByRequest => ("strokes do not depend on how their points come", "soft and driven by pressure: in pieces"),
        Fault::KeepsACancelledStroke => ("strokes can be taken back", "cancelled: tile"),
        Fault::HidesPaintedTiles => ("strokes report what they change", "after the end: tile"),
        Fault::DirtyWithoutTheStroke => ("strokes report what they change", "after 6 points: old pixels stay"),
        Fault::EditsWhilePainting => ("an open stroke keeps edits out", "an edit while painting returned Ok"),
        Fault::IgnoresSampling => ("transformed layers", "twice the size, Linear: tile"),
        Fault::DirtyWithoutTransform => ("edits of transformed layers", "a tile: tile"),
        Fault::OnlyReplacesTheSelection => ("areas join the selection", "Add without a selection: ("),
        Fault::ShrinksFromTheCanvas => ("selections soften, grow and shrink", "shrunk by 1: (0, "),
        Fault::HidesSoftTiles => ("areas select what they cover", "a rectangle: ("),
        Fault::PaintsPastTheSelection => ("strokes stay inside the selection", "painting inside: ("),
        Fault::FillsPastTheSelection => ("fills stay inside the selection", "Paint at 0.6: ("),
        Fault::HidesALostDevice => ("a lost GPU is reported and the CPU takes over", "expected Lost"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_fault_is_noticed() {
    for fault in Fault::ALL {
        let (want, step) = caught_by(fault);
        let mut cases = port_cases();
        cases.retain(|c| c.name() == want);
        assert_eq!(cases.len(), 1, "no case is called {want:?}");
        let report = run(&cases, &(Arc::new(move |_| common::in_process(Some(fault), false)) as _), &[Transport::InProcess]).await;
        println!("{fault:?}: {}", report.to_text());
        match &report.cases[0].outcome {
            Outcome::Fail(why) if why.contains(step) => {}
            other => panic!("{fault:?}: {want:?} should fail at {step:?}, got {other:?}"),
        }
    }
}

/// The fake, without its GPU in the list.
struct WithoutGpu(FakeEngine);

impl Handler<RasterPort> for WithoutGpu {
    fn hello(&self) -> Hello {
        self.0.hello()
    }

    fn handle(&self, req: Request, ctx: &RequestCtx<'_, RasterPort>) -> Result<Reply, PortError> {
        let mut reply = self.0.handle(req, ctx)?;
        if let Reply::Device(DeviceReply::Devices { devices }) = &mut reply {
            devices.retain(|d| !d.kind.is_gpu());
        }
        Ok(reply)
    }
}

/// The cases share one list of devices, so one that lacks the GPU must not pass for all of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_gpu_missing_from_the_first_list_is_noticed() {
    let mut cases = port_cases();
    cases.retain(|c| ["masks", "clipping"].contains(&c.name()));
    let first = Arc::new(AtomicBool::new(true));
    let launch = move |_| {
        let first = first.clone();
        Launch::InProcess(Arc::new(move || -> Box<dyn Handler<RasterPort>> {
            let fake = FakeEngine::new(None, false);
            if first.swap(false, Ordering::Relaxed) { Box::new(WithoutGpu(fake)) } else { Box::new(fake) }
        }))
    };
    let report = run(&cases, &(Arc::new(launch) as _), &[Transport::InProcess]).await;
    assert_eq!(report.cases.len(), 2);
    for case in &report.cases {
        assert!(matches!(&case.outcome, Outcome::Fail(why) if why.contains("one adapter lists")), "{case:?}");
    }
}

/// How many adapters the cases called `names` start, in the order of the suite, and which of them pass.
/// The adapters run in process, whatever the cases are told.
async fn starts(names: &[&str], told: Transport, fault: Option<Fault>) -> (usize, Vec<bool>) {
    let mut cases = port_cases();
    cases.retain(|c| names.contains(&c.name()));
    assert_eq!(cases.len(), names.len(), "{names:?}");
    let started = Arc::new(AtomicUsize::new(0));
    let count = started.clone();
    let launch = move |_| {
        count.fetch_add(1, Ordering::Relaxed);
        common::in_process(fault, false)
    };
    let report = run(&cases, &(Arc::new(launch) as _), &[told]).await;
    println!("{}", report.to_text());
    let passed = report.cases.iter().map(|c| c.outcome == Outcome::Pass).collect();
    (started.load(Ordering::Relaxed), passed)
}

/// In process every case has a fresh adapter. Out of process they share one per device, but never one on
/// which a case has failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cases_run_on_fresh_and_on_used_adapters() {
    let names = ["masks", "clipping", "levels adjustment"];
    // One for the capabilities, one for the list of devices, and one per case for the CPU and the GPU.
    assert_eq!(starts(&names, Transport::InProcess, None).await, (2 + 3 * 2, vec![true; 3]));
    assert_eq!(starts(&names, Transport::Process, None).await, (2 + 2, vec![true; 3]));
    // "clipping" stops at the first device, whose adapter "levels adjustment" has to start again.
    assert_eq!(starts(&names, Transport::Process, Some(Fault::IgnoresClip)).await, (2 + 2 + 1, vec![true, false, true]));
}

/// The fake, noting which documents are open and how many there were at most.
struct CountsDocuments(FakeEngine, Arc<Mutex<(HashSet<u64>, usize)>>);

impl Handler<RasterPort> for CountsDocuments {
    fn hello(&self) -> Hello {
        self.0.hello()
    }

    fn handle(&self, req: Request, ctx: &RequestCtx<'_, RasterPort>) -> Result<Reply, PortError> {
        let mut count = self.1.lock().unwrap();
        match &req {
            Request::SetDocument { doc, .. } => drop(count.0.insert(*doc)),
            Request::Close { doc } => drop(count.0.remove(doc)),
            _ => {}
        }
        count.1 = count.1.max(count.0.len());
        drop(count);
        self.0.handle(req, ctx)
    }
}

/// Or they would share the cache of the adapter with the cases that follow.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cases_close_their_documents() {
    let mut cases = port_cases();
    cases.retain(|c| c.name().starts_with("composite"));
    assert!(cases.len() > 4);
    let open = Arc::<Mutex<(HashSet<u64>, usize)>>::default();
    let count = open.clone();
    let launch = move |_| {
        let count = count.clone();
        Launch::InProcess(Arc::new(move || {
            Box::new(CountsDocuments(FakeEngine::new(None, false), count.clone())) as Box<dyn Handler<RasterPort>>
        }))
    };
    let report = run(&cases, &(Arc::new(launch) as _), &[Transport::Process]).await;
    assert!(report.passed(), "{}", report.to_text());
    // One per device, and one more if a close is overtaken.
    let most = open.lock().unwrap().1;
    assert!((1..=3).contains(&most), "{most} documents were open at once");
}
