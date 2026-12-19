// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! End to end: every shared and stub case, out of process and in process.

use abyss_hadal_port_stub_conformance::{all_cases, launcher};
use port_harness::conformance::{Transport, run};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs slices 1-4; run at integration"]
async fn stub_port_conforms_on_both_transports() {
    let cases = all_cases();
    let report = run(&cases, &launcher(), &[Transport::Process, Transport::InProcess]).await;
    println!("{}", report.to_text());
    assert!(report.passed(), "conformance failed:\n{}", report.to_text());
}
