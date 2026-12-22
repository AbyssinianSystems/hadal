// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! An image near the stub's file limit, against the real adapter process with its shipped memory
//! limit. Files over 16.7 MP used to fail with "pool exhausted", and earlier still on Linux,
//! where the adapter ran out of memory reading them (issue #43).

use abyss_hadal_port_stub::{StubClient, StubDelta, copy_tile};
use abyss_hadal_port_stub_conformance::launch;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_33_mp_image_opens_edits_and_exports() {
    let dir = std::env::temp_dir().join(format!("hadal-stub-large-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (src, out) = (dir.join("in.hstb"), dir.join("out.hstb"));
    let (w, h) = (7000u32, 4700u32);
    // One value per 1000-pixel block, so a misplaced tile shows.
    let block = |i: usize| (i / 1000 % 251) as u8;
    let rgba: Vec<u8> = (0..(w * h) as usize).flat_map(|i| [block(i), 0, 0, 255]).collect();
    abyss_hadal_adapter_stub::write_stub_file(&src, w, h, &rgba).unwrap();
    drop(rgba);

    let sc = StubClient::start(launch::process_launch(None).unwrap()).await.unwrap();
    let mut doc = sc.open(src.to_str().unwrap()).await.unwrap();
    sc.apply(&mut doc, StubDelta::Invert(true)).await.unwrap();
    let mut shown = vec![0u8; (w * h * 4) as usize];
    for (at, px) in sc.render(&mut doc).await.unwrap() {
        copy_tile(w, h, at, &px, &mut shown);
    }
    assert!(shown.as_chunks::<4>().0.iter().enumerate().all(|(i, p)| *p == [255 - block(i), 255, 255, 255]));
    sc.export(&doc, out.to_str().unwrap(), 0).await.unwrap();
    assert!(std::fs::read(&out).unwrap()[12..] == shown, "the export is what was rendered");
    assert_eq!(sc.client.restarts(), 0);
    sc.client.shutdown(std::time::Duration::from_secs(1)).await;
    let _ = std::fs::remove_dir_all(&dir);
}
