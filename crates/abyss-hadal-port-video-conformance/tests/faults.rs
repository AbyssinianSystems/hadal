// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The suite fails adapters that are wrong, each in the case meant for it.

mod common;

use abyss_hadal_port_video_conformance::fake::Fault;
use abyss_hadal_port_video_conformance::port_cases;
use port_harness::conformance::{Outcome, Transport, run};
use std::sync::Arc;

/// The case that must notice, and the step in it: failing earlier or by a timeout proves nothing.
fn caught_by(fault: Fault) -> (&'static str, &'static str) {
    match fault {
        Fault::ShowsInStoredOrder => ("a clip plays in order", "the clip: frame 1: pixel"),
        Fault::StartsMidGroup => ("jumps land on the exact picture", "back and forth: frame"),
        Fault::IgnoresTheEditList => ("a clip plays in order", "the clip: frame 0"),
        Fault::TakesTheNearest => ("files of other frame rates", "25 a second: frame"),
        Fault::AssumesEvenPictures => ("files of other frame rates", "unevenly spaced: frame"),
        Fault::HoldsTheLast => ("a clip plays in order", "past the file and past the timeline: frame 60"),
        Fault::IgnoresTheTurn => ("turned pictures", "upright in the middle: frame 0: pixel"),
        Fault::AlwaysBt709 => ("colour matrices and ranges", "bt601: frame 0: pixel"),
        Fault::IgnoresTheRange => ("colour matrices and ranges", "full: frame 0: pixel"),
        Fault::GuessesBt709 => ("colour matrices and ranges", "untagged: frame 0: pixel"),
        Fault::FadesEarly => ("crossfades", "pictures: frame 13: pixel"),
        Fault::CutsSound => ("crossfades", "sound: sample"),
        Fault::TracksUpsideDown => ("tracks", "the upper track covers the lower: frame 5: pixel"),
        Fault::BarsHide => ("tracks", "the lower one shows beside a wide picture: frame"),
        Fault::PreviewsCrop => ("previews", "level 1: frame 0: pixel"),
        Fault::FillsOneSlot => ("a large canvas", "1920 x 1080: frame 2: pixel"),
        Fault::OneClipPerFile => ("one file in several places at once", "a crossfade with itself: frame 10: pixel"),
        Fault::RoundsTheRate => ("a timeline of 30000/1001 frames a second", "at the start: frame"),
        Fault::SoundLate => ("a clip plays in order", "the clip: sample 0 "),
        Fault::MonoOnTheLeft => ("sound of other kinds", "one channel at 44,100: sample 0 "),
        Fault::ClampsSound => ("loud sound is not clamped", "six tracks: sample 0 "),
        Fault::KeepsOldClips => ("an edit shows in the next picture", "trimmed: frame 0: pixel"),
        Fault::ScrubsRoughly => ("scrubbing", "an answer: frame"),
        Fault::KeepsRefused => ("refused requests change nothing", "after a file that is not open: frame"),
        Fault::StandsIn => ("damaged files give an error, not another picture", "near the end: frame 29: pixel"),
        Fault::SilentWhenDamaged => ("damaged files give an error, not another picture", "missing sound returned Ok"),
        Fault::OpensAnything => ("files that cannot be opened", "empty.mov returned Ok"),
        Fault::ClosesFilesInUse => ("files in use stay open", "closing a file in use returned Ok"),
        Fault::ExportsOneLess => ("exports", "all of it: the file has the pictures"),
        Fault::ExportsFromTheStart => ("exports", "a part: the export: frame 0: pixel"),
        Fault::ExportsSoundLate => ("exports", "all of it: the export: the sound from sample 0 is off"),
        Fault::ExportsUntagged => ("exports", "all of it: the export does not say that it is BT.709"),
    }
}

/// Every fault with a remainder of `part` by 4, so that the tests run side by side.
async fn noticed(part: usize) {
    for fault in Fault::ALL.into_iter().skip(part).step_by(4) {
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn faults_are_noticed_1() {
    noticed(0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn faults_are_noticed_2() {
    noticed(1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn faults_are_noticed_3() {
    noticed(2).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn faults_are_noticed_4() {
    noticed(3).await;
}
