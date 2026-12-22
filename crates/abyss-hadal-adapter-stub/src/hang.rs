// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `DebugOp::HangProcess`: freeze every thread of this process, the runtime's ping reader
//! included, so the host sees pings stop and must kill the adapter.
//!
//! How: the process suspends itself through the OS, not through a lock, so it does not depend
//! on the adapter runtime's internals.
//! - Windows: `NtSuspendProcess` on the current-process pseudo-handle suspends all threads,
//!   the caller too. Undocumented but stable since XP; Process Explorer and debuggers use it.
//! - Unix: `SIGSTOP` to our own pid stops every thread; it cannot be caught or ignored.
//!
//! A suspended or stopped process can still be killed (job object close, `SIGKILL`). If
//! something resumes it, the calling thread parks for good.
//!
//! The only `unsafe` in this crate: two FFI calls with no pointers passed in.

#![allow(unsafe_code)]

#[cfg(windows)]
pub fn suspend_process() -> ! {
    #[link(name = "ntdll", kind = "raw-dylib")]
    unsafe extern "system" {
        fn NtSuspendProcess(process: *mut core::ffi::c_void) -> i32;
    }
    // `GetCurrentProcess()` is the constant pseudo-handle -1.
    let current = -1isize as *mut core::ffi::c_void;
    // SAFETY: plain syscall wrapper; the pseudo-handle is always valid for this process.
    let status = unsafe { NtSuspendProcess(current) };
    if status != 0 {
        eprintln!("hadal-adapter-stub: NtSuspendProcess failed with NTSTATUS {status:#x}; parking this thread only");
    }
    park_forever()
}

#[cfg(unix)]
pub fn suspend_process() -> ! {
    // SAFETY: getpid and kill have no memory-safety preconditions.
    let rc = unsafe { libc::kill(libc::getpid(), libc::SIGSTOP) };
    if rc != 0 {
        eprintln!("hadal-adapter-stub: SIGSTOP to self failed: {}; parking this thread only", std::io::Error::last_os_error());
    }
    park_forever()
}

fn park_forever() -> ! {
    loop {
        std::thread::park();
    }
}
