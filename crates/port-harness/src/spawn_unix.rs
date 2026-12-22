// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Unix sandbox, applied between fork and exec. On Linux: `RLIMIT_AS` from the manifest's memory
//! limit, and `PR_SET_PDEATHSIG(SIGKILL)` so the adapter dies with the host. The process limit
//! is declared only: `RLIMIT_NPROC` counts every process of the user, not this tree.
//!
//! On macOS the kernel does not enforce `RLIMIT_AS`, and setting it below the address space an
//! arm64 process reserves at start (the shared cache alone is several GB) fails the spawn with
//! `EINVAL`. Instead a watchdog task samples the adapter's physical footprint (what Activity
//! Monitor shows as Memory) every [`MEMORY_POLL`] and kills it once it is over the limit (#11).
//! It is a sampled cap, not a hard one: an adapter can overshoot between samples, by as much as
//! it allocates in one interval.
//!
//! Linux sends the parent-death signal when the *thread* that forked exits, not the process
//! (#59). So every adapter is forked from one spawner thread that lives as long as the process,
//! whatever thread asked: a short-lived helper, a `spawn_blocking` thread or a runtime's
//! block_on caller can all start adapters safely.
//!
//! Slice 2.

use super::SpawnSpec;
use std::io;

/// Nothing to clean up beyond the child itself (`kill_on_drop`), and on macOS the memory
/// watchdog, stopped with the guard.
pub(crate) struct Guard {
    #[cfg(target_os = "macos")]
    watchdog: Option<tokio::task::AbortHandle>,
}

impl Guard {
    pub fn kill(&self) {
        // Stop sampling before the child is reaped, so the watchdog never looks at a reused pid.
        #[cfg(target_os = "macos")]
        if let Some(w) = &self.watchdog {
            w.abort();
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.kill();
    }
}

pub(crate) fn configure(cmd: &mut tokio::process::Command, spec: &SpawnSpec, grant_fd: Option<i32>) {
    #[cfg(not(target_os = "macos"))]
    let memory = spec.memory_mb.saturating_mul(1024 * 1024);
    #[cfg(target_os = "macos")]
    let _ = spec;
    // `RLIMIT_AS` counts reserved address space, and glibc reserves 64 MB for each thread's own
    // malloc arena: an adapter's eight threads would spend 450 MB of a 512 MB limit on nothing.
    // Two arenas are enough: engines take their large blocks straight from mmap.
    #[cfg(target_os = "linux")]
    if memory > 0 {
        cmd.env("MALLOC_ARENA_MAX", "2");
    }
    #[cfg(target_os = "linux")]
    // SAFETY: getpid is async-signal-safe and called before fork.
    let host = unsafe { libc::getpid() };
    // The grant channel (`grant.rs`) becomes fd GRANT_FD; on macOS the shared pool becomes
    // POOL_FD (`pool.rs`).
    #[cfg(not(target_os = "linux"))]
    let pool = spec.pool_fd.map(|fd| (fd, crate::pool::POOL_FD));
    #[cfg(target_os = "linux")]
    let pool = None;
    let fds = [grant_fd.map(|fd| (fd, super::GRANT_FD)), pool];
    let hook = move || -> io::Result<()> {
        // Runs in the forked child before exec: only async-signal-safe calls.
        inherit(&fds)?;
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

/// Gives the child each `(source, target)` fd as `target`, inheritable. Runs between fork and
/// exec: only async-signal-safe calls, no allocation. Every source moves to a high fd first, so
/// one source sitting on another's target (the pool fd may be 3) is never clobbered.
fn inherit(fds: &[Option<(i32, i32)>; 2]) -> io::Result<()> {
    const HIGH: i32 = 64;
    let mut moved = [-1; 2];
    for (i, (src, _)) in fds.iter().enumerate().filter_map(|(i, f)| f.map(|f| (i, f))) {
        // SAFETY: fcntl is async-signal-safe; `src` is open in the child (open in the parent at
        // fork). The copy is close-on-exec; dup2 below makes an inheritable one.
        let fd = unsafe { libc::fcntl(src, libc::F_DUPFD_CLOEXEC, HIGH) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        moved[i] = fd;
    }
    for (i, f) in fds.iter().enumerate() {
        if let Some((_, target)) = f {
            // SAFETY: dup2 and close are async-signal-safe; `moved[i]` is the copy made above,
            // never equal to `target` (it is at least HIGH). dup2 clears close-on-exec.
            unsafe {
                if libc::dup2(moved[i], *target) < 0 {
                    return Err(io::Error::last_os_error());
                }
                libc::close(moved[i]);
            }
        }
    }
    Ok(())
}

pub(crate) fn spawn(cmd: &mut tokio::process::Command, spec: &SpawnSpec) -> io::Result<(tokio::process::Child, Guard)> {
    #[cfg(target_os = "linux")]
    let child = spawner::spawn(cmd)?;
    #[cfg(not(target_os = "linux"))]
    let child = cmd.spawn()?;
    #[cfg(target_os = "macos")]
    let guard = Guard { watchdog: memory::watch(&child, spec) };
    #[cfg(not(target_os = "macos"))]
    let (guard, _) = (Guard {}, spec);
    Ok((child, guard))
}

/// Linux: the one thread adapters are forked from (see the module docs).
#[cfg(target_os = "linux")]
mod spawner {
    use std::io;
    use std::sync::mpsc::{Sender, channel};
    use std::sync::{Mutex, OnceLock};

    type Task = Box<dyn FnOnce() + Send>;

    fn queue() -> &'static Mutex<Sender<Task>> {
        static QUEUE: OnceLock<Mutex<Sender<Task>>> = OnceLock::new();
        QUEUE.get_or_init(|| {
            let (tx, rx) = channel::<Task>();
            // Never joined: it must outlive every adapter, so it lives as long as the process.
            std::thread::Builder::new()
                .name("hadal-adapter-spawner".into())
                .spawn(move || {
                    for task in rx {
                        task();
                    }
                })
                .expect("cannot start the adapter spawner thread");
            Mutex::new(tx)
        })
    }

    /// Runs `cmd.spawn()` on the spawner thread, inside the caller's tokio runtime (the child
    /// registers with its process driver), and waits for it. Fork and exec take microseconds, so
    /// blocking the caller that long is fine. Must be called inside a tokio runtime.
    pub(super) fn spawn(cmd: &mut tokio::process::Command) -> io::Result<tokio::process::Child> {
        let handle = tokio::runtime::Handle::current();
        // The spawner needs an owned command; the caller never uses `cmd` after spawning.
        let mut owned = std::mem::replace(cmd, tokio::process::Command::new("/"));
        let (tx, rx) = channel();
        let task: Task = Box::new(move || {
            let _rt = handle.enter();
            let _ = tx.send(owned.spawn());
        });
        queue().lock().unwrap_or_else(|e| e.into_inner()).send(task).map_err(|_| io::Error::other("adapter spawner thread is gone"))?;
        rx.recv().map_err(|_| io::Error::other("adapter spawner thread dropped the spawn"))?
    }
}

/// How often the macOS memory watchdog samples the adapter.
#[cfg(target_os = "macos")]
pub(crate) const MEMORY_POLL: std::time::Duration = std::time::Duration::from_millis(250);

#[cfg(target_os = "macos")]
mod memory {
    use super::{MEMORY_POLL, SpawnSpec};

    /// The process's physical footprint in bytes, or `None` once it is gone.
    pub(super) fn footprint(pid: libc::pid_t) -> Option<u64> {
        // SAFETY: rusage_info_v2 is plain old data that proc_pid_rusage fills for this flavor.
        let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
        // SAFETY: the buffer is a valid rusage_info_v2, the size RUSAGE_INFO_V2 writes.
        let r = unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, &mut info as *mut _ as *mut libc::rusage_info_t) };
        (r == 0).then_some(info.ri_phys_footprint)
    }

    /// Who `pid` is now: its parent and start time. Set once at spawn and compared before every
    /// kill, so a pid the kernel reused after the child was reaped is never killed.
    fn identity(pid: libc::pid_t) -> Option<(u32, u64, u64)> {
        // SAFETY: proc_bsdinfo is plain old data that proc_pidinfo fills for this flavor.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: the buffer is a valid proc_bsdinfo of `size` bytes.
        let r = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, &mut info as *mut _ as *mut libc::c_void, size) };
        (r == size).then_some((info.pbi_ppid, info.pbi_start_tvsec, info.pbi_start_tvusec))
    }

    /// Starts sampling `child` when the spec sets a memory limit. The task ends when the child
    /// is gone, kills it once it is over the limit, and is aborted with the spawn guard.
    pub(super) fn watch(child: &tokio::process::Child, spec: &SpawnSpec) -> Option<tokio::task::AbortHandle> {
        let limit = spec.memory_mb.checked_mul(1024 * 1024).filter(|&l| l > 0)?;
        let pid = libc::pid_t::try_from(child.id()?).ok()?;
        let label = spec.label.clone();
        // Taken now, while the child is certainly ours and unreaped.
        let me = identity(pid)?;
        let task = tokio::spawn(async move {
            let mut tick = tokio::time::interval(MEMORY_POLL);
            loop {
                tick.tick().await;
                let Some(bytes) = footprint(pid) else { return };
                if bytes > limit {
                    // The child may have exited and been reaped since spawn, and its pid reused.
                    if identity(pid) != Some(me) {
                        return;
                    }
                    tracing::warn!(
                        adapter = %label,
                        pid,
                        footprint_mb = bytes / (1024 * 1024),
                        limit_mb = limit / (1024 * 1024),
                        "adapter is over its memory limit; killing it"
                    );
                    // SAFETY: kill with a positive pid names one process, checked above to be the
                    // child (a tiny race remains between the check and the kill).
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                    return;
                }
            }
        });
        Some(task.abort_handle())
    }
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
