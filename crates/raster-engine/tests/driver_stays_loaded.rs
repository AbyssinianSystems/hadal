// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The GPU's driver is loaded once per process. In a file of its own, since a GPU that another test holds
//! would keep the driver loaded too.
//!
//! With no GPU the test passes, unless `HADAL_REQUIRE_GPU=1` (CI sets it).
#![cfg(all(target_os = "linux", feature = "wgpu"))]

use raster_engine::gpu::adapters;
use std::collections::BTreeSet;

/// The libraries this process has loaded.
fn libraries() -> BTreeSet<String> {
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
    maps.lines().filter_map(|l| l.split_whitespace().nth(5)).filter(|p| p.contains(".so")).map(String::from).collect()
}

#[test]
fn the_driver_stays_loaded_between_listings() {
    let found = adapters();
    if found.is_empty() {
        assert!(std::env::var("HADAL_REQUIRE_GPU").as_deref() != Ok("1"), "no GPU");
        return eprintln!("SKIPPED: no GPU");
    }
    let (names, loaded): (Vec<String>, _) = (found.iter().map(|a| a.name.clone()).collect(), libraries());
    eprintln!("GPUs: {names:?}");
    drop(found);
    let gone: Vec<String> = loaded.difference(&libraries()).cloned().collect();
    assert!(gone.is_empty(), "unloaded after the listing: {gone:?}");
    // NVIDIA's driver used to be missing after about 20.
    for n in 2..=60 {
        let again: Vec<String> = adapters().into_iter().map(|a| a.name).collect();
        assert_eq!(again, names, "listing {n}");
    }
}
