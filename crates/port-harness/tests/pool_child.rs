// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Slice 3: a child process opens the pool by its spec and writes through a read-only lease.
//! The write must kill the child and leave the host's committed bytes intact.
//!
//! The test binary spawns itself with `HADAL_POOL_CHILD` set and runs only this test, which
//! then acts as the child (the pattern from spike 2).

#![allow(unsafe_code)]

use port_harness::pool::{Access, AdapterPool, HostPool, Lease, PoolSpec};
use std::process::Command;
use std::time::{Duration, Instant};

const CHILD_ENV: &str = "HADAL_POOL_CHILD";
const TEST_NAME: &str = "write_through_read_lease_kills_child_and_keeps_bytes";

fn child_main(arg: &str) -> ! {
    // id|slot_bytes|slots|slot|generation
    let f: Vec<&str> = arg.split('|').collect();
    let spec = PoolSpec { id: f[0].to_string(), slot_bytes: f[1].parse().unwrap(), slots: f[2].parse().unwrap() };
    let lease = Lease { slot: f[3].parse().unwrap(), generation: f[4].parse().unwrap(), access: Access::Read };
    let pool = AdapterPool::open(&spec).expect("child opens pool");
    // Prove the mapping works before faulting: the committed bytes are visible.
    assert!(pool.read(lease).unwrap().iter().all(|&b| b == 0x5A));
    assert!(pool.write(lease).is_err(), "safe API refuses the write");
    pool.debug_write_through_read_lease(lease);
    unreachable!("debug_write_through_read_lease returned");
}

#[test]
fn write_through_read_lease_kills_child_and_keeps_bytes() {
    if let Ok(arg) = std::env::var(CHILD_ENV) {
        child_main(&arg);
    }

    let pool = HostPool::create("test", 4, 256 * 1024).unwrap();
    let w = pool.alloc_write().unwrap();
    pool.write(w).unwrap().fill(0x5A);
    let r = pool.seal(w).unwrap();
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args([TEST_NAME, "--exact", "--nocapture", "--test-threads=1"]);
    // macOS: the pool has no name; the child inherits its fd, as an adapter does.
    #[cfg(all(unix, not(target_os = "linux")))]
    let spec = {
        use std::os::unix::process::CommandExt;
        let (fd, spec) = pool.inherit();
        let target = port_harness::pool::POOL_FD;
        // SAFETY: dup2 and fcntl are async-signal-safe; `fd` is open in the child at fork. dup2
        // clears close-on-exec, except when `fd` already is the target.
        unsafe {
            cmd.pre_exec(move || {
                let r = if fd == target { libc::fcntl(fd, libc::F_SETFD, 0) } else { libc::dup2(fd, target) };
                if r < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
            });
        }
        spec
    };
    #[cfg(not(all(unix, not(target_os = "linux"))))]
    let spec = pool.spec();
    let arg = format!("{}|{}|{}|{}|{}", spec.id, spec.slot_bytes, spec.slots, r.slot, r.generation);
    let mut child = cmd.env(CHILD_ENV, arg).spawn().expect("spawn child");
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("child did not exit");
        }
        std::thread::sleep(Duration::from_millis(20));
    };

    #[cfg(windows)]
    assert_eq!(status.code(), Some(0xC000_0005_u32 as i32), "child should die of an access violation, got {status:?}");
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        let sig = status.signal();
        assert!(sig == Some(libc::SIGSEGV) || sig == Some(libc::SIGBUS), "child should die of SIGSEGV/SIGBUS, got {status:?}");
    }

    assert!(pool.is_current(r));
    assert!(pool.read(r).unwrap().iter().all(|&b| b == 0x5A), "committed bytes changed");
}
