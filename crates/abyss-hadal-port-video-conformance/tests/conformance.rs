// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The suite passes on a correct adapter (the fake), out of process and in process.

mod common;

use abyss_hadal_port_video_conformance::all_cases;
use port_harness::conformance::{Transport, run};
use std::sync::Arc;

async fn passes(transport: Transport) {
    let cases = all_cases(Arc::new(|t| common::launch(t, true)));
    let report = run(&cases, &(Arc::new(|t| common::launch(t, false)) as _), &[transport]).await;
    println!("{}", report.to_text());
    assert!(report.passed(), "conformance failed:\n{}", report.to_text());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_fake_conforms_out_of_process() {
    passes(Transport::Process).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_fake_conforms_in_process() {
    passes(Transport::InProcess).await;
}
