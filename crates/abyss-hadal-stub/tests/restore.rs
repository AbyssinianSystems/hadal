// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! A restart whose `SetState` replay fails (the source went missing) leaves the document
//! marked, and the next call restores it instead of failing on a document the adapter no
//! longer holds (issue #53). In-process adapter (design-engine-ports.md 3.6 testing exception).

use abyss_hadal_port_stub::{DebugOp, Request, Stub, StubClient, StubDelta};
use port_harness::adapter::Handler;
use port_harness::supervisor::{CallOptions, Launch};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_restore_is_repaired_on_next_use() {
    let dir = std::env::temp_dir().join(format!("hadal-stub-restore-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("in.hstb");
    abyss_hadal_adapter_stub::write_stub_file(&src, 4, 4, &[9u8; 4 * 4 * 4]).unwrap();
    let launch = Launch::InProcess(Arc::new(|| Box::new(abyss_hadal_adapter_stub::StubEngine::new(true, None)) as Box<dyn Handler<Stub>>));
    let c = StubClient::start(launch, 64).await.unwrap();
    let mut doc = c.open(src.to_str().unwrap()).await.unwrap();
    c.render_all(&mut doc).await.unwrap();

    // Hide the source, then hang a worker past its deadline: the adapter restarts and its
    // `SetState` replay cannot read the file.
    let hidden = dir.join("hidden.hstb");
    std::fs::rename(&src, &hidden).unwrap();
    let r = c.client.call(Request::Debug(DebugOp::HangWorker { ms: 3000 }), CallOptions::default()).await;
    assert!(r.is_err(), "{r:?}");
    let t = Instant::now();
    while c.client.restarts() == 0 || *c.client.state().borrow() != port_harness::supervisor::AdapterState::Ready {
        assert!(t.elapsed() < Duration::from_secs(10), "no restart");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Still missing: the error names the failed restore, not an unknown document.
    let e = c.apply(&mut doc, StubDelta::Invert(true)).await.unwrap_err().to_string();
    assert!(e.contains("was not restored after the adapter restarted"), "{e}");

    // Back again: the next call restores the document and the edit lands.
    std::fs::rename(&hidden, &src).unwrap();
    c.apply(&mut doc, StubDelta::Invert(true)).await.unwrap();
    c.render_all(&mut doc).await.unwrap();
    let px = c.pixels(&doc).unwrap();
    assert_eq!(&px[..4], &[246, 246, 246, 9], "inverted after the repair");
    let _ = std::fs::remove_dir_all(&dir);
}
