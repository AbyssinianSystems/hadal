// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Unix sandbox, applied between fork and exec. On Linux: `RLIMIT_AS` from the manifest's memory
//! limit, and `PR_SET_PDEATHSIG(SIGKILL)` so the adapter dies with the host. The process limit
//! is declared only: `RLIMIT_NPROC` counts every process of the user, not this tree.
//!
//! On macOS the memory limit is declared only: the kernel does not enforce `RLIMIT_AS`, and
//! setting it below the address space an arm64 process reserves at start (the shared cache
//! alone is several GB) fails the spawn with `EINVAL`.
//!
//! Caveat: Linux sends the parent-death signal when the *thread* that forked exits. The
//! supervisor spawns from tokio worker threads, which live as long as the runtime; do not
//! spawn adapters from `spawn_blocking` threads, which are reaped when idle.
//!
//! Slice 2.

use super::SpawnSpec;
use std::io;

/// Nothing to clean up beyond the child itself (`kill_on_drop`).
pub(crate) struct Guard;

impl Guard {
    pub fn kill(&self) {}
}

pub(crate) fn configure(cmd: &mut tokio::process::Command, spec: &SpawnSpec, grant_fd: Option<i32>) {
    #[cfg(not(target_os = "macos"))]
    let memory = spec.memory_mb.saturating_mul(1024 * 1024);
    #[cfg(target_os = "macos")]
    let _ = spec;
    #[cfg(target_os = "linux")]
    // SAFETY: getpid is async-signal-safe and called before fork.
    let host = unsafe { libc::getpid() };
    let hook = move || -> io::Result<()> {
        // Runs in the forked child before exec: only async-signal-safe calls.
        // The grant channel (`grant.rs`) becomes fd GRANT_FD. dup2 clears close-on-exec on the
        // new fd; if the fd already is GRANT_FD, clear the flag by hand.
        if let Some(fd) = grant_fd {
            let target = super::GRANT_FD;
            // SAFETY: dup2 and fcntl are async-signal-safe; `fd` is open in the child (it was
            // open in the parent at fork).
            unsafe {
                if fd == target {
                    if libc::fcntl(fd, libc::F_SETFD, 0) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                } else if libc::dup2(fd, target) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
        }
        #[cfg(target_os = "linux")]
        // SAFETY: prctl, getppid and setrlimit are async-signal-safe.
        unsafe {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong, 0, 0, 0) != 0 {
                return Err(io::Error::last_os_error());
            }
            // The host may have died between fork and prctl.
            if libc::getppid() != host {
                libc::_exit(1);
            }
        }
        #[cfg(not(target_os = "macos"))]
        if memory > 0 {
            let lim = libc::rlimit { rlim_cur: memory as libc::rlim_t, rlim_max: memory as libc::rlim_t };
            // SAFETY: valid pointer to a local struct.
            if unsafe { libc::setrlimit(libc::RLIMIT_AS, &lim) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    };
    // SAFETY: the hook only makes async-signal-safe calls and allocates nothing.
    unsafe { cmd.pre_exec(hook) };
}

pub(crate) fn spawn(cmd: &mut tokio::process::Command, _spec: &SpawnSpec) -> io::Result<(tokio::process::Child, Guard)> {
    Ok((cmd.spawn()?, Guard))
}

/// Whether a process with this pid exists (any owner). For the temp dir sweep.
pub(crate) fn process_alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    if pid <= 0 {
        return false;
    }
    // SAFETY: signal 0 only checks; a positive pid names one process, never a group.
    unsafe { libc::kill(pid, 0) == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) }
}
