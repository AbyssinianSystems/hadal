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
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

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
async fn starts(names: &[&str], fault: Option<Fault>) -> (usize, Vec<bool>) {
    let mut cases = port_cases();
    cases.retain(|c| names.contains(&c.name()));
    assert_eq!(cases.len(), names.len(), "{names:?}");
    let started = Arc::new(AtomicUsize::new(0));
    let count = started.clone();
    let launch = move |_| {
        count.fetch_add(1, Ordering::Relaxed);
        common::in_process(fault, false)
    };
    let report = run(&cases, &(Arc::new(launch) as _), &[Transport::InProcess]).await;
    println!("{}", report.to_text());
    let passed = report.cases.iter().map(|c| c.outcome == Outcome::Pass).collect();
    (started.load(Ordering::Relaxed), passed)
}

/// Cases share an adapter per device, but never one on which a case has failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_case_does_not_pass_its_adapter_on() {
    let names = ["masks", "clipping", "levels adjustment"];
    // One for the capabilities, one for the list of devices, and one each for the CPU and the GPU.
    assert_eq!(starts(&names, None).await, (4, vec![true; 3]));
    // "clipping" stops at the first device, whose adapter "levels adjustment" has to start again.
    assert_eq!(starts(&names, Some(Fault::IgnoresClip)).await, (5, vec![true, false, true]));
}
