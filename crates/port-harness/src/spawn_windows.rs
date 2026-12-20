// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Windows sandbox: a job object per adapter with kill-on-close, a per-process memory limit and
//! an active process limit. The child is created suspended, put in the job, then resumed, so
//! it cannot start anything outside the job first. The job handle is not inheritable and lives
//! only in the host: when the host exits or crashes, the OS closes it and kills the adapter.
//!
//! Slice 2.

use super::SpawnSpec;
use std::io;
use std::ptr;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME};

/// Owns the job handle. Dropping it closes the handle, which kills every process in the job.
pub(crate) struct Guard {
    job: HANDLE,
}

// SAFETY: a job handle is a kernel handle value; it may be used and closed from any thread.
unsafe impl Send for Guard {}
unsafe impl Sync for Guard {}

impl Guard {
    pub fn kill(&self) {
        // SAFETY: `job` is a valid job handle owned by this guard until drop.
        unsafe { TerminateJobObject(self.job, 1) };
    }
}

/// How long dropping a [`Guard`] waits for the job's processes to finish exiting.
const EXIT_WAIT: Duration = Duration::from_secs(2);

impl Guard {
    /// Processes in the job that have not finished exiting; `None` if the query fails.
    fn active_processes(&self) -> Option<u32> {
        // SAFETY: plain-old-data struct, filled by the query below.
        let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: `job` is valid until drop; buffer of the exact size for this information class.
        let ok = unsafe {
            QueryInformationJobObject(
                self.job,
                JobObjectBasicAccountingInformation,
                (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                ptr::null_mut(),
            )
        };
        (ok != 0).then_some(info.ActiveProcesses)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        // Termination is asynchronous: the direct child can be reaped while a grandchild is
        // still exiting and holding handles, among them its working dir, which is the
        // adapter's temp dir. Removing that dir then fails. So terminate the job and wait,
        // bounded, until no process in it is left before closing the handle.
        self.kill();
        let until = Instant::now() + EXIT_WAIT;
        let mut nap = Duration::from_millis(1);
        while self.active_processes().is_some_and(|n| n > 0) {
            if Instant::now() >= until {
                tracing::warn!("adapter job still has processes after {EXIT_WAIT:?}; closing it anyway");
                break;
            }
            std::thread::sleep(nap);
            nap = (nap * 2).min(Duration::from_millis(20));
        }
        // SAFETY: closed exactly once; kill-on-close covers anything still in the job.
        unsafe { CloseHandle(self.job) };
    }
}

/// No console window for console adapters started from a GUI host.
pub(crate) fn configure(cmd: &mut tokio::process::Command, _spec: &SpawnSpec, _grant_fd: Option<i32>) {
    cmd.creation_flags(CREATE_NO_WINDOW);
}

fn job_for(spec: &SpawnSpec) -> io::Result<Guard> {
    // SAFETY: null attributes (handle not inheritable) and no name.
    let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    if job.is_null() {
        return Err(io::Error::last_os_error());
    }
    let guard = Guard { job };
    // SAFETY: plain-old-data struct; all-zero is a valid "no limits" value.
    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if spec.memory_mb > 0 {
        info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        info.ProcessMemoryLimit = usize::try_from(spec.memory_mb.saturating_mul(1024 * 1024)).unwrap_or(usize::MAX);
    }
    if spec.processes > 0 {
        info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        info.BasicLimitInformation.ActiveProcessLimit = spec.processes;
    }
    // SAFETY: `info` is the struct this information class expects, with its exact size.
    let ok = unsafe {
        SetInformationJobObject(
            guard.job,
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(guard)
}

/// Resumes every thread of `pid` (a process created suspended has just its main thread).
fn resume_process(pid: u32) -> io::Result<()> {
    // SAFETY: snapshot of all threads; closed below.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snap == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let mut resumed = 0;
    let mut entry = THREADENTRY32 { dwSize: std::mem::size_of::<THREADENTRY32>() as u32, ..unsafe { std::mem::zeroed() } };
    // SAFETY: `entry.dwSize` is set as the API requires; `snap` is valid.
    let mut more = unsafe { Thread32First(snap, &mut entry) } != 0;
    while more {
        if entry.th32OwnerProcessID == pid {
            // SAFETY: thread id from the snapshot; handle closed right after use.
            let t = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
            if !t.is_null() {
                unsafe {
                    if ResumeThread(t) != u32::MAX {
                        resumed += 1;
                    }
                    CloseHandle(t);
                }
            }
        }
        // SAFETY: as above.
        more = unsafe { Thread32Next(snap, &mut entry) } != 0;
    }
    // SAFETY: closed once.
    unsafe { CloseHandle(snap) };
    if resumed == 0 { Err(io::Error::other(format!("no thread of process {pid} could be resumed"))) } else { Ok(()) }
}

pub(crate) fn spawn(cmd: &mut tokio::process::Command, spec: &SpawnSpec) -> io::Result<(tokio::process::Child, Guard)> {
    let guard = job_for(spec)?;
    cmd.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
    // On any error below, dropping `child` (kill_on_drop) and `guard` (kill-on-close) kills it.
    let child = cmd.spawn()?;
    let handle = child.raw_handle().ok_or_else(|| io::Error::other("child has no process handle"))?;
    let pid = child.id().ok_or_else(|| io::Error::other("child has no pid"))?;
    // SAFETY: both handles are valid; the process is suspended and not yet in any job of ours.
    if unsafe { AssignProcessToJobObject(guard.job, handle as HANDLE) } == 0 {
        return Err(io::Error::last_os_error());
    }
    resume_process(pid)?;
    Ok((child, guard))
}

#[cfg(test)]
pub(crate) fn in_job(guard: &Guard, child: &tokio::process::Child) -> bool {
    use windows_sys::Win32::System::JobObjects::IsProcessInJob;
    let mut r = 0;
    // SAFETY: valid handles; `r` is a BOOL out parameter.
    unsafe { IsProcessInJob(child.raw_handle().unwrap() as HANDLE, guard.job, &mut r) };
    r != 0
}

/// `(process memory limit in bytes, active process limit, kill on close)`.
#[cfg(test)]
pub(crate) fn limits(guard: &Guard) -> (usize, u32, bool) {
    use windows_sys::Win32::System::JobObjects::QueryInformationJobObject;
    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: buffer of the exact size for this information class.
    let ok = unsafe {
        QueryInformationJobObject(
            guard.job,
            JobObjectExtendedLimitInformation,
            (&mut info as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ptr::null_mut(),
        )
    };
    assert_ne!(ok, 0);
    let b = info.BasicLimitInformation;
    (info.ProcessMemoryLimit, b.ActiveProcessLimit, b.LimitFlags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE != 0)
}

/// Whether a process with this pid is running. For the temp dir sweep. A process we may not
/// open counts as alive.
pub(crate) fn process_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, GetLastError, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: plain Win32 calls; the handle is closed before returning.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code) != 0;
        CloseHandle(h);
        !ok || code == STILL_ACTIVE as u32
    }
}

/// The parent pid of `pid`, from a process snapshot. For accepting a sandboxed adapter, which
/// is the spawned child's child (`sandbox_windows.rs`).
pub(crate) fn parent_pid(pid: u32) -> Option<u32> {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
    // SAFETY: snapshot of all processes; closed below.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..unsafe { std::mem::zeroed() } };
    let mut found = None;
    // SAFETY: `entry.dwSize` is set as the API requires; `snap` is valid.
    let mut more = unsafe { Process32FirstW(snap, &mut entry) } != 0;
    while more {
        if entry.th32ProcessID == pid {
            found = Some(entry.th32ParentProcessID);
            break;
        }
        // SAFETY: as above.
        more = unsafe { Process32NextW(snap, &mut entry) } != 0;
    }
    // SAFETY: closed once.
    unsafe { CloseHandle(snap) };
    found
}

/// An owned process handle with `PROCESS_DUP_HANDLE`, for duplicating the pool section and
/// file grants into the adapter.
pub(crate) struct ProcessHandle(HANDLE);

// SAFETY: a process handle is a kernel handle value, usable from any thread.
unsafe impl Send for ProcessHandle {}
unsafe impl Sync for ProcessHandle {}

impl ProcessHandle {
    pub(crate) fn open(pid: u32) -> io::Result<ProcessHandle> {
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_DUP_HANDLE};
        // SAFETY: plain OpenProcess; the handle is owned by the returned value.
        let h = unsafe { OpenProcess(PROCESS_DUP_HANDLE, 0, pid) };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(ProcessHandle(h))
    }

    pub(crate) fn raw(&self) -> isize {
        self.0 as isize
    }
}

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        // SAFETY: owned, closed once.
        unsafe { CloseHandle(self.0) };
    }
}
