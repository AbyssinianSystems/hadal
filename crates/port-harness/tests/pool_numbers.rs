// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Slice 3: throughput and mapping cost for 1,530 slots of 256 KiB (about the tile count of a
//! 100 MP image, `design-engine-ports.md` 2.3). Printed, not asserted. Run with
//! `--release --nocapture` for meaningful numbers.

use port_harness::pool::{AdapterPool, HostPool};
use std::time::Instant;

const SLOTS: u32 = 1530;
const SLOT_BYTES: u64 = 256 * 1024;

fn gbps(bytes: u64, secs: f64) -> f64 {
    bytes as f64 / secs / 1e9
}

#[test]
fn numbers_1530_slots_of_256_kib() {
    let t = Instant::now();
    let pool = HostPool::create("test", SLOTS, SLOT_BYTES).unwrap();
    let create = t.elapsed();
    let total = u64::from(SLOTS) * pool.spec().slot_bytes;

    // First touch: page faults plus the fill.
    let t = Instant::now();
    let mut leases = Vec::with_capacity(SLOTS as usize);
    for i in 0..SLOTS {
        let w = pool.alloc_write().unwrap();
        pool.write(w).unwrap().fill(i as u8);
        leases.push(pool.seal(w).unwrap());
    }
    let first_write = t.elapsed();

    let t = Instant::now();
    let adapter = AdapterPool::open(&pool.spec()).unwrap();
    let open = t.elapsed();

    // Map every slot read-only (first use maps; the view is cached).
    let t = Instant::now();
    for &r in &leases {
        adapter.read(r).unwrap();
    }
    let map_ro = t.elapsed();

    // Adapter reads every byte through its read-only views.
    let t = Instant::now();
    let mut sum = 0u64;
    for &r in &leases {
        sum += adapter.read(r).unwrap().iter().map(|&b| u64::from(b)).sum::<u64>();
    }
    let read = t.elapsed();
    std::hint::black_box(sum);

    // Release all, then rewrite into warm pages through the adapter's read-write views.
    for r in leases.drain(..) {
        pool.release(r).unwrap();
    }
    let writes: Vec<_> = (0..SLOTS).map(|_| pool.alloc_write().unwrap()).collect();
    let t = Instant::now();
    for &w in &writes {
        adapter.write(w).unwrap();
    }
    let map_rw = t.elapsed();
    let t = Instant::now();
    for &w in &writes {
        adapter.write(w).unwrap().fill(0xEE);
    }
    let warm_write = t.elapsed();
    // Second pass on the same views: page tables populated, so this is memory bandwidth.
    let t = Instant::now();
    for &w in &writes {
        adapter.write(w).unwrap().fill(0xEF);
    }
    let hot_write = t.elapsed();

    let mb = total as f64 / (1024.0 * 1024.0);
    println!("pool: {SLOTS} slots x {} KiB = {mb:.0} MiB", pool.spec().slot_bytes / 1024);
    println!("  create region + host map     {create:?}");
    println!("  host first-touch write+seal  {first_write:?} ({:.1} GB/s)", gbps(total, first_write.as_secs_f64()));
    println!("  adapter open (header map)    {open:?}");
    println!("  adapter map {SLOTS} RO views   {map_ro:?} ({:.1} us/view)", map_ro.as_secs_f64() * 1e6 / f64::from(SLOTS));
    println!("  adapter read all             {read:?} ({:.1} GB/s)", gbps(total, read.as_secs_f64()));
    println!("  adapter map {SLOTS} RW views   {map_rw:?} ({:.1} us/view)", map_rw.as_secs_f64() * 1e6 / f64::from(SLOTS));
    println!("  adapter write via new views  {warm_write:?} ({:.1} GB/s)", gbps(total, warm_write.as_secs_f64()));
    println!("  adapter hot write all        {hot_write:?} ({:.1} GB/s)", gbps(total, hot_write.as_secs_f64()));
}
