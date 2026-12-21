// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Slice 3: lease lifecycle, generations, budget, and host/adapter views of the same bytes.

use port_harness::PortError;
use port_harness::pool::{Access, AdapterPool, HostPool, Lease};

const KIB: u64 = 1024;

#[test]
fn slot_size_rounds_up_to_mapping_granularity() {
    let pool = HostPool::create("test", 2, 100).unwrap();
    let spec = pool.spec();
    assert!(spec.slot_bytes >= 4 * KIB, "rounded to at least a page");
    assert_eq!(spec.slot_bytes % (4 * KIB), 0);
    #[cfg(windows)]
    assert_eq!(spec.slot_bytes, 64 * KIB, "Windows views start on 64 KiB");
    assert_eq!(spec.slots, 2);
}

#[test]
fn zero_sized_pool_is_refused() {
    assert!(matches!(HostPool::create("test", 0, 4096), Err(PortError::InvalidRequest(_))));
    assert!(matches!(HostPool::create("test", 1, 0), Err(PortError::InvalidRequest(_))));
}

#[test]
fn lease_lifecycle_and_generations() {
    let pool = HostPool::create("test", 1, 64 * KIB).unwrap();
    let w = pool.alloc_write().unwrap();
    assert_eq!(w.access, Access::Write);
    assert!(pool.is_current(w));

    pool.write(w).unwrap().fill(7);
    // A write lease is not readable, by host or anyone.
    assert!(matches!(pool.read(w), Err(PortError::InvalidRequest(_))));

    let r = pool.seal(w).unwrap();
    assert_eq!((r.slot, r.generation, r.access), (w.slot, w.generation, Access::Read));
    assert!(pool.is_current(r));
    assert!(!pool.is_current(w), "the write lease ends at seal");
    assert!(pool.write(w).is_err());
    assert!(matches!(pool.write(r), Err(PortError::InvalidRequest(_))));
    assert!(matches!(pool.seal(w), Err(PortError::InvalidRequest(_))));
    assert!(matches!(pool.seal(r), Err(PortError::InvalidRequest(_))));
    assert!(pool.read(r).unwrap().iter().all(|&b| b == 7));

    pool.release(r).unwrap();
    assert!(!pool.is_current(r));
    assert!(matches!(pool.read(r), Err(PortError::InvalidRequest(_))));
    assert!(matches!(pool.release(r), Err(PortError::InvalidRequest(_))), "double release");

    // The slot comes back with a new generation; the old leases stay stale.
    let w2 = pool.alloc_write().unwrap();
    assert_eq!(w2.slot, w.slot);
    assert_eq!(w2.generation, w.generation + 1);
    assert!(!pool.is_current(r));
    assert!(!pool.is_current(w));
    assert!(pool.is_current(w2));

    // Abandoned writes release too.
    pool.release(w2).unwrap();
    assert_eq!(pool.free_slots(), 1);
}

#[test]
fn forged_leases_are_refused() {
    let pool = HostPool::create("test", 2, 64 * KIB).unwrap();
    let never = Lease { slot: 0, generation: 0, access: Access::Read };
    assert!(!pool.is_current(never), "free slot is never current");
    let outside = Lease { slot: 9, generation: 0, access: Access::Write };
    assert!(!pool.is_current(outside));
    assert!(pool.write(outside).is_err());
    let w = pool.alloc_write().unwrap();
    let wrong_access = Lease { access: Access::Read, ..w };
    assert!(!pool.is_current(wrong_access));
    assert!(pool.release(wrong_access).is_err());
}

#[test]
fn budget_exhaustion_gives_resource_limit() {
    let pool = HostPool::create("test", 3, 64 * KIB).unwrap();
    let leases: Vec<_> = (0..3).map(|_| pool.alloc_write().unwrap()).collect();
    assert_eq!(pool.free_slots(), 0);
    assert!(matches!(pool.alloc_write(), Err(PortError::ResourceLimit(_))));
    pool.release(leases[1]).unwrap();
    assert_eq!(pool.free_slots(), 1);
    let again = pool.alloc_write().unwrap();
    assert_eq!(again.slot, leases[1].slot);
}

#[test]
fn host_and_adapter_mappings_share_bytes() {
    let pool = HostPool::create("test", 4, 64 * KIB).unwrap();
    let adapter = AdapterPool::open(&pool.spec()).unwrap();

    // Adapter writes a fresh slot, host sees it.
    let w = pool.alloc_write().unwrap();
    for (i, b) in adapter.write(w).unwrap().iter_mut().enumerate() {
        *b = (i % 251) as u8;
    }
    let r = pool.seal(w).unwrap();
    let host = pool.read(r).unwrap();
    assert!(host.iter().enumerate().all(|(i, &b)| b == (i % 251) as u8));

    // Host writes a slot, adapter reads it through its read-only view after seal.
    let w2 = pool.alloc_write().unwrap();
    pool.write(w2).unwrap().fill(0x3C);
    let r2 = pool.seal(w2).unwrap();
    assert!(adapter.read(r2).unwrap().iter().all(|&b| b == 0x3C));
}

#[test]
fn adapter_refuses_wrong_access_and_stale_leases() {
    let pool = HostPool::create("test", 2, 64 * KIB).unwrap();
    let adapter = AdapterPool::open(&pool.spec()).unwrap();
    let w = pool.alloc_write().unwrap();
    adapter.write(w).unwrap().fill(1);

    // Not sealed yet: the adapter cannot read it as committed.
    assert!(matches!(adapter.read(Lease { access: Access::Read, ..w }), Err(PortError::InvalidRequest(_))));

    let r = pool.seal(w).unwrap();
    assert!(adapter.read(r).is_ok());
    assert!(matches!(adapter.write(r), Err(PortError::InvalidRequest(_))), "write to a read lease");
    assert!(matches!(adapter.write(w), Err(PortError::InvalidRequest(_))), "write lease ended at seal");

    pool.release(r).unwrap();
    assert!(matches!(adapter.read(r), Err(PortError::InvalidRequest(_))), "stale after release");
    let w2 = pool.alloc_write().unwrap();
    assert_eq!(w2.slot, r.slot);
    assert!(adapter.read(r).is_err(), "old generation stays stale after reuse");
    assert!(adapter.write(w2).is_ok(), "the reused slot maps read-write for the new lease");
}

#[test]
fn adapter_refuses_a_mismatched_spec() {
    let pool = HostPool::create("test", 2, 64 * KIB).unwrap();
    let mut spec = pool.spec();
    spec.slots = 3;
    assert!(AdapterPool::open(&spec).is_err());
    let mut spec = pool.spec();
    spec.id.push_str("-nope");
    assert!(AdapterPool::open(&spec).is_err());
}

#[test]
fn pool_is_usable_from_many_threads() {
    let pool = std::sync::Arc::new(HostPool::create("test", 64, 64 * KIB).unwrap());
    let threads: Vec<_> = (0..8u8)
        .map(|t| {
            let pool = pool.clone();
            std::thread::spawn(move || {
                for _ in 0..200 {
                    let w = pool.alloc_write().unwrap();
                    pool.write(w).unwrap().fill(t);
                    let r = pool.seal(w).unwrap();
                    assert!(pool.read(r).unwrap().iter().all(|&b| b == t));
                    pool.release(r).unwrap();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(pool.free_slots(), 64);
}
