// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The suite fails adapters that are wrong, each in the case meant for it.

mod common;

use abyss_hadal_port_raster_conformance::fake::Fault;
use abyss_hadal_port_raster_conformance::port_cases;
use port_harness::conformance::{Outcome, Transport, run};
use std::sync::Arc;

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
