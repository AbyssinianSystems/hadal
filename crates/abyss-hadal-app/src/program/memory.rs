// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What an app's program does with memory it no longer uses.

#![allow(unsafe_code)]

/// Has the allocator keep freed memory for the next tiles.
///
/// A brush move takes and frees a few tiles of 256 KiB. glibc gives blocks of that size back to the system
/// at once, which then clears every page again for the next move: 0.3 ms a move on a desktop CPU.
/// Other allocators are left as they are.
pub(super) fn keep() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        const MIB: libc::c_int = 1 << 20;
        // SAFETY: sets two numbers of the allocator, which it guards with its own lock.
        let set = unsafe { libc::mallopt(libc::M_MMAP_THRESHOLD, 4 * MIB) & libc::mallopt(libc::M_TRIM_THRESHOLD, 64 * MIB) };
        if set == 0 {
            tracing::debug!("the allocator took no settings");
        }
    }
}

#[cfg(all(test, target_os = "linux", target_env = "gnu"))]
mod tests {
    /// Page faults of this thread so far that needed no disk.
    fn faults() -> i64 {
        // SAFETY: all zeros is a valid `rusage`, which the call fills in.
        unsafe {
            let mut used: libc::rusage = std::mem::zeroed();
            assert_eq!(libc::getrusage(libc::RUSAGE_THREAD, &mut used), 0);
            used.ru_minflt
        }
    }

    #[test]
    fn the_tiles_of_the_next_move_reuse_the_memory_of_the_last() {
        super::keep();
        // On a thread of its own, as the ones that read tiles are.
        let work = || {
            let paint = || drop(std::hint::black_box((0..6).map(|_| vec![7u8; 256 * 1024]).collect::<Vec<_>>()));
            paint();
            let before = faults();
            (0..100).for_each(|_| paint());
            faults() - before
        };
        let faults = std::thread::spawn(work).join().unwrap();
        // More than 10,000 when each move starts with new pages.
        assert!(faults < 400, "{faults} page faults");
    }
}
