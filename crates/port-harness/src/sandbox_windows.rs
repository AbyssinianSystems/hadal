// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Windows confinement: an AppContainer. A process enters one only at creation, through a
//! `PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES` attribute that `std` and tokio cannot pass on
//! stable Rust. So the host spawns the adapter as before (job object, scrubbed environment,
//! piped output), and the adapter's first act is [`relaunch_confined`]: it starts a copy of
//! itself, same arguments, inside the container, with its own stdout and stderr inherited, and
//! waits for it. The outer copy is a few dozen lines of our own code that never reads a frame
//! or a file. Both copies are in the job, so the host's kill and kill-on-close reach both.
//!
//! The host then accepts the link from the inner copy (the spawned child's child), opens it
//! for `PROCESS_DUP_HANDLE` and duplicates the pool section and file grants into it.
//!
//! The container gets:
//! - no capabilities, so no network, unless the manifest declares network (`internetClient`);
//! - read and execute on the adapter binary and its folder, read on declared folders, through
//!   explicit ACEs for the container SID (persistent on those objects, idempotent; folder ACEs
//!   are inherited);
//! - modify on its private temp dir, plus a low mandatory label there;
//! - the link pipe through its DACL and a low mandatory label (`link.rs`).
//!
//! Cloud sessions cannot run this. It has run in CI and on a real Windows 11 machine
//! (`docs/phase-0b-notes.md`, "Windows sandbox run").

use super::{Policy, Report};
use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::process::ExitCode;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, HANDLE, HANDLE_FLAG_INHERIT, LocalFree, S_OK, SetHandleInformation, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW,
    SDDL_REVISION_1, SE_FILE_OBJECT, SetEntriesInAclW, SetNamedSecurityInfoW, TRUSTEE_IS_SID, TRUSTEE_IS_WELL_KNOWN_GROUP, TRUSTEE_W,
};
use windows_sys::Win32::Security::Isolation::{CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName};
use windows_sys::Win32::Security::{
    ACL, CreateWellKnownSid, DACL_SECURITY_INFORMATION, FreeSid, GetSecurityDescriptorSacl, GetTokenInformation,
    LABEL_SECURITY_INFORMATION, NO_INHERITANCE, PSECURITY_DESCRIPTOR, PSID, SECURITY_CAPABILITIES, SECURITY_MAX_SID_SIZE,
    SID_AND_ATTRIBUTES, SUB_CONTAINERS_AND_OBJECTS_INHERIT, TOKEN_QUERY, TokenIsAppContainer, WinCapabilityInternetClientSid,
};
use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE};
use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
use windows_sys::Win32::System::Environment::GetCommandLineW;
use windows_sys::Win32::System::SystemServices::SE_GROUP_ENABLED;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateMutexW, CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
    GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcessToken,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, PROCESS_INFORMATION, ReleaseMutex,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
};

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

/// Whether this process runs in an AppContainer.
pub(crate) fn in_appcontainer() -> bool {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: plain token query on our own process; the handle is closed below.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut is: u32 = 0;
        let mut len = 0u32;
        let ok = GetTokenInformation(token, TokenIsAppContainer, (&raw mut is).cast(), 4, &mut len);
        CloseHandle(token);
        ok != 0 && is != 0
    }
}

/// An owned SID from `CreateAppContainerProfile` / `Derive...` (freed with `FreeSid`).
struct ContainerSid(PSID);

impl Drop for ContainerSid {
    fn drop(&mut self) {
        // SAFETY: the SID came from the AppContainer APIs, which document FreeSid.
        unsafe { FreeSid(self.0) };
    }
}

fn hresult(hr: i32, what: &str) -> io::Error {
    io::Error::other(format!("{what}: HRESULT 0x{:08x}", hr as u32))
}

/// A named mutex held across processes while one of them sets a container up (issue #97).
/// Adapters and hosts that start at the same moment share one container and one adapter
/// folder: without this, a second caller could get the container's SID while the first was
/// still creating the profile, and two callers could each rewrite a file's DACL from the same
/// starting copy.
struct SetupLock(HANDLE);

/// How long to wait for another process's setup. It takes milliseconds; past this something
/// is stuck, and failing is better than hanging every adapter start.
const SETUP_LOCK_MS: u32 = 30_000;

impl SetupLock {
    fn hold(what: &str) -> io::Result<SetupLock> {
        // `Local\`: this logon session. `what` is a container name (letters, digits, `.`, `-`, `_`)
        // or a fixed word, so it holds no backslash.
        let name = wide(OsStr::new(&format!("Local\\hadal-sandbox-setup-{what}")));
        // SAFETY: NUL-terminated name, default security; the handle is closed in `drop`.
        let h = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `h` is a valid mutex handle. An abandoned mutex (its holder died) is ours.
        match unsafe { WaitForSingleObject(h, SETUP_LOCK_MS) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(SetupLock(h)),
            _ => {
                // SAFETY: valid handle, not owned by this thread.
                unsafe { CloseHandle(h) };
                Err(io::Error::other(format!("another process held the sandbox setup lock {what} for {} s", SETUP_LOCK_MS / 1000)))
            }
        }
    }
}

impl Drop for SetupLock {
    fn drop(&mut self) {
        // SAFETY: this thread owns the mutex (`hold` waited on it) and the handle is valid.
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

/// Creates the profile, or derives its SID if it exists. Serialised across processes, so a
/// caller never gets the SID of a profile another process is still creating.
fn container(name: &str) -> io::Result<ContainerSid> {
    let _setup = SetupLock::hold(name)?;
    let n = wide(OsStr::new(name));
    let desc = wide(OsStr::new("Hadal engine adapter sandbox"));
    let mut sid: PSID = std::ptr::null_mut();
    // SAFETY: NUL-terminated strings; no capabilities; `sid` receives an owned SID.
    let hr = unsafe { CreateAppContainerProfile(n.as_ptr(), n.as_ptr(), desc.as_ptr(), std::ptr::null(), 0, &mut sid) };
    if hr == S_OK {
        return Ok(ContainerSid(sid));
    }
    // HRESULT_FROM_WIN32(ERROR_ALREADY_EXISTS) and anything else: try deriving.
    // SAFETY: as above.
    let hr2 = unsafe { DeriveAppContainerSidFromAppContainerName(n.as_ptr(), &mut sid) };
    if hr2 == S_OK {
        return Ok(ContainerSid(sid));
    }
    Err(hresult(hr, "CreateAppContainerProfile"))
}

fn sid_string(sid: PSID) -> io::Result<String> {
    let mut s: windows_sys::core::PWSTR = std::ptr::null_mut();
    // SAFETY: valid SID; `s` receives a LocalAlloc'd string freed below.
    unsafe {
        if ConvertSidToStringSidW(sid, &mut s) == 0 {
            return Err(io::Error::last_os_error());
        }
        let len = (0..).take_while(|&i| *s.add(i) != 0).count();
        let out = String::from_utf16_lossy(std::slice::from_raw_parts(s, len));
        LocalFree(s.cast());
        Ok(out)
    }
}

/// The container's SID as a string, creating the profile if needed. The host puts it in the
/// link pipe's DACL before spawning.
pub(crate) fn appcontainer_sid(name: &str) -> io::Result<String> {
    let sid = container(name)?;
    sid_string(sid.0)
}

/// Adds an allow ACE for `sid` with `rights` to the object at `path`. With `inherit`, a
/// folder's ACE also reaches everything below it.
fn grant(path: &Path, sid: PSID, rights: u32, inherit: bool) -> io::Result<()> {
    grant_inner(path, sid, rights, inherit)
        .map_err(|e| io::Error::new(e.kind(), format!("grant container access to {}: {e}", path.display())))
}

fn grant_inner(path: &Path, sid: PSID, rights: u32, inherit: bool) -> io::Result<()> {
    let inherit = if inherit && path.is_dir() { SUB_CONTAINERS_AND_OBJECTS_INHERIT } else { NO_INHERITANCE };
    let p = wide(path.as_os_str());
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: NUL-terminated path; out pointers to locals; `sd` freed with LocalFree, which
    // also frees `dacl` (it points into `sd`).
    unsafe {
        let e = GetNamedSecurityInfoW(
            p.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut sd,
        );
        if e != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(e as i32));
        }
        let ea = EXPLICIT_ACCESS_W {
            grfAccessPermissions: rights,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: inherit,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: std::ptr::null_mut(),
                MultipleTrusteeOperation: 0,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
                ptstrName: sid.cast(),
            },
        };
        let mut new_dacl: *mut ACL = std::ptr::null_mut();
        let e = SetEntriesInAclW(1, &ea, dacl, &mut new_dacl);
        if e != ERROR_SUCCESS {
            LocalFree(sd);
            return Err(io::Error::from_raw_os_error(e as i32));
        }
        let e = SetNamedSecurityInfoW(
            p.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            new_dacl,
            std::ptr::null(),
        );
        LocalFree(new_dacl.cast());
        LocalFree(sd);
        if e != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(e as i32));
        }
    }
    Ok(())
}

/// Gives `dir` (and what is created in it) a low mandatory label, so the container's low
/// integrity token may write there. Lowering a label needs no privilege.
fn low_label(dir: &Path) -> io::Result<()> {
    let p = wide(dir.as_os_str());
    let sddl = wide(OsStr::new("S:(ML;OICI;NW;;;LW)"));
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: NUL-terminated strings; `sd` is freed with LocalFree; `sacl` points into it.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut present = 0;
        let mut defaulted = 0;
        let mut sacl: *mut ACL = std::ptr::null_mut();
        if GetSecurityDescriptorSacl(sd, &mut present, &mut sacl, &mut defaulted) == 0 {
            let e = io::Error::last_os_error();
            LocalFree(sd);
            return Err(e);
        }
        let e = SetNamedSecurityInfoW(
            p.as_ptr(),
            SE_FILE_OBJECT,
            LABEL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
            sacl,
        );
        LocalFree(sd);
        if e != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(e as i32));
        }
    }
    Ok(())
}

/// Runs this adapter again inside its AppContainer and returns its exit code. `None` when
/// this process already is the confined copy, or when confinement failed under best effort
/// (the caller then runs unconfined and `lockdown` reports it).
pub(crate) fn relaunch_confined(policy: &Policy) -> Option<ExitCode> {
    if in_appcontainer() {
        return None;
    }
    match relaunch(policy) {
        Ok(code) => Some(code),
        Err(e) if policy.require => {
            eprintln!("port-harness: AppContainer relaunch failed: {e} (HADAL_SANDBOX=require)");
            Some(ExitCode::FAILURE)
        }
        Err(e) => {
            eprintln!("port-harness: AppContainer relaunch failed, running unconfined: {e}");
            None
        }
    }
}

/// `CreateProcessW` with AppContainer security capabilities builds the container's own
/// environment from the profile variables and fails with `ERROR_ENVVAR_NOT_FOUND` (203) when
/// they are missing, which they are: the host scrubs the adapter's environment (`spawn.rs`).
/// Put them back for the confined copy. They are folder paths, not secrets; inside the
/// container Windows points them at the container's own folders.
fn restore_profile_env() {
    let vars = [("USERPROFILE", dirs::home_dir()), ("LOCALAPPDATA", dirs::data_local_dir()), ("APPDATA", dirs::data_dir())];
    for (name, dir) in vars {
        if std::env::var_os(name).is_none()
            && let Some(dir) = dir
        {
            // SAFETY: the outer copy is single-threaded here (adapter_main runs this first).
            unsafe { std::env::set_var(name, dir) };
        }
    }
}

fn relaunch(policy: &Policy) -> io::Result<ExitCode> {
    restore_profile_env();
    let sid = container(&policy.container)?;
    let exe = std::env::current_exe()?;
    let dir = exe.parent().ok_or_else(|| io::Error::other("adapter binary has no folder"))?.to_path_buf();
    {
        // Each grant reads a DACL, adds an entry and writes it back. Adapters starting at once
        // share a folder (and, with one manifest, the binary), whatever their containers, so
        // one lock for all of them: only one process rewrites DACLs at a time.
        let _setup = SetupLock::hold("grants")?;
        grant(&exe, sid.0, FILE_GENERIC_READ | FILE_GENERIC_EXECUTE, false)?;
        // The binary's folder only, not inherited: it can be a whole cargo target dir.
        grant(&dir, sid.0, FILE_GENERIC_READ | FILE_GENERIC_EXECUTE, false)?;
        for f in &policy.read {
            grant(f, sid.0, FILE_GENERIC_READ, true)?;
        }
        if let Some(dir) = &policy.scratch {
            grant(dir, sid.0, FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE, true)?;
            low_label(dir).map_err(|e| io::Error::new(e.kind(), format!("low label on {}: {e}", dir.display())))?;
        }
    }

    // Capabilities: internetClient only if the network is declared.
    let mut cap_buf = [0u8; SECURITY_MAX_SID_SIZE as usize];
    let mut caps: Vec<SID_AND_ATTRIBUTES> = Vec::new();
    if policy.network {
        let mut len = SECURITY_MAX_SID_SIZE;
        // SAFETY: buffer of SECURITY_MAX_SID_SIZE bytes, its size passed in `len`.
        if unsafe { CreateWellKnownSid(WinCapabilityInternetClientSid, std::ptr::null_mut(), cap_buf.as_mut_ptr().cast(), &mut len) } == 0 {
            return Err(io::Error::last_os_error());
        }
        caps.push(SID_AND_ATTRIBUTES { Sid: cap_buf.as_mut_ptr().cast(), Attributes: SE_GROUP_ENABLED as u32 });
    }
    let sc = SECURITY_CAPABILITIES {
        AppContainerSid: sid.0,
        Capabilities: if caps.is_empty() { std::ptr::null_mut() } else { caps.as_mut_ptr() },
        CapabilityCount: caps.len() as u32,
        Reserved: 0,
    };

    // Inherit exactly the three std handles (host pipes for stdout and stderr, NUL for stdin).
    // SAFETY: GetStdHandle and SetHandleInformation on our own std handles.
    let mut handles: Vec<HANDLE> = unsafe {
        [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
            .iter()
            .map(|&h| GetStdHandle(h))
            .filter(|h| !h.is_null() && *h as isize != -1)
            .collect()
    };
    handles.dedup();
    for &h in &handles {
        // SAFETY: valid handle from GetStdHandle.
        unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
    }

    // SAFETY: the attribute list is sized by the first call, initialised by the second,
    // updated with pointers to `sc` and `handles`, which outlive CreateProcessW, and deleted
    // before return.
    unsafe {
        let mut size = 0usize;
        InitializeProcThreadAttributeList(std::ptr::null_mut(), 2, 0, &mut size);
        let mut buf = vec![0u8; size];
        let list = buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
        if InitializeProcThreadAttributeList(list, 2, 0, &mut size) == 0 {
            return Err(io::Error::last_os_error());
        }
        let cleanup = |list| DeleteProcThreadAttributeList(list);
        if UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
            (&raw const sc).cast(),
            std::mem::size_of::<SECURITY_CAPABILITIES>(),
            std::ptr::null_mut(),
            std::ptr::null(),
        ) == 0
        {
            let e = io::Error::last_os_error();
            cleanup(list);
            return Err(e);
        }
        if !handles.is_empty()
            && UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_ptr().cast(),
                handles.len() * std::mem::size_of::<HANDLE>(),
                std::ptr::null_mut(),
                std::ptr::null(),
            ) == 0
        {
            let e = io::Error::last_os_error();
            cleanup(list);
            return Err(e);
        }
        let mut si: STARTUPINFOEXW = std::mem::zeroed();
        si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = GetStdHandle(STD_INPUT_HANDLE);
        si.StartupInfo.hStdOutput = GetStdHandle(STD_OUTPUT_HANDLE);
        si.StartupInfo.hStdError = GetStdHandle(STD_ERROR_HANDLE);
        si.lpAttributeList = list;
        let app = wide(exe.as_os_str());
        // CreateProcessW may write to the command line buffer: copy it.
        let cl = GetCommandLineW();
        let cl_len = (0..).take_while(|&i| *cl.add(i) != 0).count();
        let mut cmdline: Vec<u16> = std::slice::from_raw_parts(cl, cl_len).iter().copied().chain(Some(0)).collect();
        let cwd = wide(dir.as_os_str());
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let ok = CreateProcessW(
            app.as_ptr(),
            cmdline.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW,
            std::ptr::null(),
            cwd.as_ptr(),
            &si.StartupInfo,
            &mut pi,
        );
        let err = io::Error::last_os_error();
        cleanup(list);
        drop(buf);
        if ok == 0 {
            return Err(io::Error::new(err.kind(), format!("CreateProcessW into the AppContainer: {err}")));
        }
        CloseHandle(pi.hThread);
        let w = WaitForSingleObject(pi.hProcess, INFINITE);
        let mut code = 1u32;
        if w == WAIT_OBJECT_0 {
            GetExitCodeProcess(pi.hProcess, &mut code);
        }
        CloseHandle(pi.hProcess);
        Ok(ExitCode::from(code.min(255) as u8))
    }
}

pub(super) fn lockdown(policy: &Policy) -> Result<Report, String> {
    let mut report = Report::default();
    if in_appcontainer() {
        report.applied.push(format!(
            "AppContainer {} (read-only: {}, scratch: {}, network: {})",
            policy.container,
            policy.read.len(),
            policy.scratch.is_some(),
            if policy.network { "internetClient" } else { "none" }
        ));
    } else {
        report.missing(policy, "AppContainer (relaunch failed): adapter runs with the user's rights".into())?;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Security::Isolation::DeleteAppContainerProfile;

    /// Removes the test profile when the test ends, pass or fail.
    struct Profile(String);

    impl Drop for Profile {
        fn drop(&mut self) {
            let n = wide(OsStr::new(&self.0));
            // SAFETY: NUL-terminated name; deleting a profile that is absent is not an error.
            unsafe { DeleteAppContainerProfile(n.as_ptr()) };
        }
    }

    /// Issue #97: adapters that start at the same moment all ask for the same container. The
    /// first one creates the profile; the others must not get its SID back before the profile
    /// is complete, or `CreateProcessW` into it fails with "file not found". Every caller must
    /// see the container's folder once `container` returns.
    #[test]
    fn container_is_complete_for_every_concurrent_caller() {
        const CALLERS: usize = 12;
        let packages = dirs::data_local_dir().expect("LOCALAPPDATA").join("Packages");
        for round in 0..5 {
            let name = format!("hadal.test.race.{}.{round}", std::process::id());
            let _cleanup = Profile(name.clone());
            let start = std::sync::Barrier::new(CALLERS);
            let missing: Vec<String> = std::thread::scope(|s| {
                let callers: Vec<_> = (0..CALLERS)
                    .map(|i| {
                        let (name, start, packages) = (&name, &start, &packages);
                        s.spawn(move || {
                            start.wait();
                            let sid = container(name).unwrap_or_else(|e| panic!("caller {i}: {e}"));
                            let sid = sid_string(sid.0).unwrap();
                            let folder = packages.join(name).join("AC");
                            (!folder.is_dir()).then(|| format!("caller {i} got {sid} before {} existed", folder.display()))
                        })
                    })
                    .collect();
                callers.into_iter().filter_map(|c| c.join().unwrap()).collect()
            });
            assert!(missing.is_empty(), "round {round}: {missing:?}");
        }
    }
}
