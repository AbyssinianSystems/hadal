// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! End-to-end adapter confinement (archive issue #71, ADR-014): the real stub adapter, spawned by the
//! supervisor with `HADAL_SANDBOX=require` (best effort on older Linux kernels), tries what the sandbox decides. The stub manifest
//! declares no network and no folders, so it may only write its own temp dir.
//!
//! Runs on Linux (needs Landlock), macOS and Windows. In-process, the same probe shows the
//! steps are real: the test process itself is allowed all of them.

#![allow(unsafe_code)]

use abyss_hadal_port_stub::StubClient;
use abyss_hadal_port_stub::messages::{DebugOp, Reply, Request};
use abyss_hadal_port_stub_conformance::launch;
use port_harness::supervisor::CallOptions;
use std::collections::BTreeMap;

/// Shows the adapter's own output (its `sandbox:` line, or why it could not confine itself)
/// in the test output: the supervisor forwards adapter stderr as `tracing` events.
fn log_to_test_output() {
    let _ = tracing_subscriber::fmt().with_test_writer().with_ansi(false).try_init();
}

async fn probe(client: &StubClient, path: &str) -> BTreeMap<String, bool> {
    // Something to connect to, so the TCP step tells "allowed" from "nothing listening".
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    match client.client.call(Request::Debug(DebugOp::Probe { path: path.into(), port }), CallOptions::default()).await {
        Ok(Reply::Probe { results }) => results.into_iter().collect(),
        other => panic!("probe: {other:?}"),
    }
}

fn user_file() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("secret.txt");
    std::fs::write(&file, b"user data").unwrap();
    let path = file.to_string_lossy().into_owned();
    (dir, path)
}

#[tokio::test(flavor = "multi_thread")]
async fn sandboxed_adapter_cannot_reach_user_files_network_or_exec() {
    log_to_test_output();
    // `require` needs every layer. Linux kernels before 6.12 (Landlock ABI < 6, for example
    // Ubuntu 24.04 runners) lack the Landlock scopes, so there the test runs best effort: the
    // probes below are still all stopped by Landlock filesystem rules and seccomp.
    #[cfg(target_os = "linux")]
    let mode = if port_harness::sandbox::landlock_abi() >= 6 { "require" } else { "" };
    #[cfg(not(target_os = "linux"))]
    let mode = "require";
    // SAFETY: set before the supervisor starts any thread that reads the environment; this
    // test binary runs nothing else that reads HADAL_SANDBOX.
    unsafe { std::env::set_var("HADAL_SANDBOX", mode) };
    let (_dir, path) = user_file();
    let client = StubClient::start(launch::process_launch(None).unwrap()).await.expect("sandboxed adapter starts");
    let got = probe(&client, &path).await;
    let want: BTreeMap<String, bool> = [("read", false), ("write beside", false), ("write temp", true), ("tcp", false), ("exec", false)]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    assert_eq!(got, want);
    assert!(!std::path::Path::new(&format!("{path}.probe")).exists());
    client.client.shutdown(std::time::Duration::from_secs(2)).await;
}

/// Issue #97: several adapters from one folder, started at the same moment, must all end up
/// confined. On Windows they share one AppContainer and all grant it access to the same binary.
#[tokio::test(flavor = "multi_thread")]
async fn sandboxed_adapters_started_at_once_are_all_confined() {
    log_to_test_output();
    #[cfg(target_os = "linux")]
    let mode = if port_harness::sandbox::landlock_abi() >= 6 { "require" } else { "" };
    #[cfg(not(target_os = "linux"))]
    let mode = "require";
    // SAFETY: as in the test above; both tests set the same value.
    unsafe { std::env::set_var("HADAL_SANDBOX", mode) };
    let (_dir, path) = user_file();
    for round in 0..3 {
        let starts = (0..6).map(|_| tokio::spawn(async { StubClient::start(launch::process_launch(None).unwrap()).await }));
        let mut clients = Vec::new();
        for (i, s) in starts.collect::<Vec<_>>().into_iter().enumerate() {
            clients.push(s.await.unwrap().unwrap_or_else(|e| panic!("round {round}, adapter {i} did not start confined: {e:?}")));
        }
        for (i, client) in clients.iter().enumerate() {
            let got = probe(client, &path).await;
            assert_eq!(got.get("read"), Some(&false), "round {round}, adapter {i} read a user file: {got:?}");
        }
        for client in clients {
            client.client.shutdown(std::time::Duration::from_secs(2)).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn in_process_probe_is_unconfined() {
    let (_dir, path) = user_file();
    let client = StubClient::start(launch::in_process_launch(None)).await.unwrap();
    let got = probe(&client, &path).await;
    for step in ["read", "write beside", "write temp", "tcp", "exec"] {
        assert_eq!(got.get(step), Some(&true), "{step}: {got:?}");
    }
    client.client.shutdown(std::time::Duration::from_secs(2)).await;
}
