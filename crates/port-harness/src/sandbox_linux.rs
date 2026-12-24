// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Linux confinement: `no_new_privs`, Landlock, then a seccomp filter. Raw syscalls, no
//! crate: the Landlock ABI is three calls and two structs, and the seccomp filter is a short
//! hand-written classic BPF program, both easier to audit here than through a dependency.
//!
//! Order matters: Landlock first (it needs `landlock_*` syscalls, which the filter does not
//! block, but keeping it first makes that obvious), then seccomp.

use super::{Policy, Report};
use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

// Same numbers on every architecture (added after the syscall table unification).
const SYS_LANDLOCK_CREATE_RULESET: libc::c_long = 444;
const SYS_LANDLOCK_ADD_RULE: libc::c_long = 445;
const SYS_LANDLOCK_RESTRICT_SELF: libc::c_long = 446;
const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1;
const LANDLOCK_RULE_PATH_BENEATH: u32 = 1;

// Filesystem access rights (include/uapi/linux/landlock.h).
const FS_EXECUTE: u64 = 1 << 0;
const FS_WRITE_FILE: u64 = 1 << 1;
const FS_READ_FILE: u64 = 1 << 2;
const FS_READ_DIR: u64 = 1 << 3;
/// Every right ABI 1 knows (bits 0..=12).
const FS_ABI1: u64 = (1 << 13) - 1;
const FS_REFER: u64 = 1 << 13; // ABI 2
const FS_TRUNCATE: u64 = 1 << 14; // ABI 3
const FS_IOCTL_DEV: u64 = 1 << 15; // ABI 5
const NET_BIND_TCP: u64 = 1 << 0; // ABI 4
const NET_CONNECT_TCP: u64 = 1 << 1; // ABI 4
const SCOPE_ABSTRACT_UNIX_SOCKET: u64 = 1 << 0; // ABI 6
const SCOPE_SIGNAL: u64 = 1 << 1; // ABI 6

#[repr(C)]
struct RulesetAttr {
    handled_access_fs: u64,
    handled_access_net: u64,
    scoped: u64,
}

#[repr(C, packed)]
struct PathBeneathAttr {
    allowed_access: u64,
    parent_fd: i32,
}

/// The kernel's Landlock ABI version, 0 when Landlock is off or missing.
pub fn landlock_abi() -> u32 {
    // SAFETY: the documented version query: null attr, size 0.
    let v = unsafe { libc::syscall(SYS_LANDLOCK_CREATE_RULESET, std::ptr::null::<RulesetAttr>(), 0usize, LANDLOCK_CREATE_RULESET_VERSION) };
    if v < 0 { 0 } else { v as u32 }
}

fn handled_fs(abi: u32) -> u64 {
    let mut fs = FS_ABI1;
    if abi >= 2 {
        fs |= FS_REFER;
    }
    if abi >= 3 {
        fs |= FS_TRUNCATE;
    }
    if abi >= 5 {
        fs |= FS_IOCTL_DEV;
    }
    fs
}

fn threads() -> io::Result<u32> {
    let status = std::fs::read_to_string("/proc/self/status")?;
    status
        .lines()
        .find_map(|l| l.strip_prefix("Threads:"))
        .and_then(|v| v.trim().parse().ok())
        .ok_or_else(|| io::Error::other("no Threads: line in /proc/self/status"))
}

pub(super) fn lockdown(policy: &Policy) -> Result<Report, String> {
    let mut report = Report::default();
    // Landlock and seccomp confine the calling thread and threads it starts later. An older
    // thread would stay unconfined and could be hijacked from a confined one.
    match threads() {
        Ok(1) => {}
        Ok(n) => return Err(format!("the adapter has {n} threads at lockdown; it must have one")),
        Err(e) => return Err(format!("cannot count threads: {e}")),
    }
    // SAFETY: prctl with integer arguments only.
    if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
        return Err(format!("no_new_privs: {}", io::Error::last_os_error()));
    }
    report.applied.push("no_new_privs".into());
    landlock(policy, &mut report)?;
    seccomp(policy)?;
    report.applied.push(if policy.network { "seccomp" } else { "seccomp (no network sockets)" }.into());
    Ok(report)
}

fn landlock(policy: &Policy, report: &mut Report) -> Result<(), String> {
    let abi = landlock_abi();
    if abi == 0 {
        return report.missing(policy, "Landlock (kernel has it off or too old): filesystem not confined".into());
    }
    let fs = handled_fs(abi);
    let net = if abi >= 4 && !policy.network { NET_BIND_TCP | NET_CONNECT_TCP } else { 0 };
    let scoped = if abi >= 6 { SCOPE_ABSTRACT_UNIX_SOCKET | SCOPE_SIGNAL } else { 0 };
    let attr = RulesetAttr { handled_access_fs: fs, handled_access_net: net, scoped };
    // SAFETY: valid attr pointer and its exact size.
    let fd = unsafe { libc::syscall(SYS_LANDLOCK_CREATE_RULESET, &attr, std::mem::size_of::<RulesetAttr>(), 0u32) };
    if fd < 0 {
        return Err(format!("landlock_create_ruleset: {}", io::Error::last_os_error()));
    }
    // SAFETY: the kernel just returned this fd to us.
    let ruleset = unsafe { OwnedFd::from_raw_fd(fd as i32) };
    for dir in &policy.read {
        add_rule(&ruleset, dir, (FS_READ_FILE | FS_READ_DIR) & fs).map_err(|e| format!("landlock rule for {}: {e}", dir.display()))?;
    }
    if let Some(dir) = &policy.scratch {
        // Everything but execute (and device ioctls) inside the private temp dir.
        add_rule(&ruleset, dir, fs & !FS_EXECUTE & !FS_IOCTL_DEV).map_err(|e| format!("landlock rule for {}: {e}", dir.display()))?;
    }
    if policy.gpu {
        gpu_rules(&ruleset, fs)?;
    }
    // SAFETY: a ruleset fd we own; flags 0.
    if unsafe { libc::syscall(SYS_LANDLOCK_RESTRICT_SELF, ruleset.as_raw_fd(), 0u32) } != 0 {
        return Err(format!("landlock_restrict_self: {}", io::Error::last_os_error()));
    }
    report.applied.push(format!(
        "Landlock ABI {abi} (read-only: {}, scratch: {}, gpu: {})",
        policy.read.len(),
        policy.scratch.is_some(),
        policy.gpu
    ));
    if abi < 4 && !policy.network {
        report.missing(policy, format!("Landlock network rules (ABI {abi} < 4; seccomp still blocks network sockets)"))?;
    }
    if abi < 6 {
        report.missing(policy, format!("Landlock scopes for abstract sockets and signals (ABI {abi} < 6)"))?;
    }
    Ok(())
}

/// What a Vulkan driver reads: its libraries, the loader's driver list, driver settings, and what
/// the kernel says about the card.
const GPU_READ: &[&str] = &[
    "/usr/lib",
    "/usr/lib32",
    "/usr/lib64",
    "/lib",
    "/lib64",
    "/etc/ld.so.cache",
    "/usr/share/vulkan",
    "/etc/vulkan",
    "/usr/share/drirc.d",
    "/etc/drirc",
    "/usr/share/libdrm",
    "/usr/share/nvidia",
    // NVIDIA's driver reads it while it loads, also for Vulkan, and hides the card if it cannot.
    "/usr/share/glvnd/egl_vendor.d",
    "/proc/driver/nvidia",
    "/sys/dev/char",
    "/sys/devices",
];

/// The GPU's device files: open DRM drivers, then NVIDIA's own, then WSL. Named one by one, so the
/// rest of `/dev` stays closed.
fn gpu_devices() -> Vec<std::path::PathBuf> {
    let mut found = vec!["/dev/dri".into(), "/dev/dxg".into()];
    let names = std::fs::read_dir("/dev").into_iter().flatten().flatten();
    found.extend(names.filter(|e| e.file_name().to_string_lossy().starts_with("nvidia")).map(|e| e.path()));
    found
}

/// Paths a system does not have are skipped: no machine has all of them.
fn gpu_rules(ruleset: &OwnedFd, fs: u64) -> Result<(), String> {
    let read = GPU_READ.iter().map(|p| (std::path::PathBuf::from(p), FS_READ_FILE | FS_READ_DIR));
    let devices = gpu_devices().into_iter().map(|p| (p, FS_READ_FILE | FS_READ_DIR | FS_WRITE_FILE | FS_IOCTL_DEV));
    for (path, mut access) in read.chain(devices) {
        match path.metadata() {
            Ok(m) if m.is_dir() => {}
            // The kernel refuses folder rights on a file.
            Ok(_) => access &= !FS_READ_DIR,
            Err(_) => continue,
        }
        add_rule(ruleset, &path, access & fs).map_err(|e| format!("landlock rule for {}: {e}", path.display()))?;
    }
    Ok(())
}

fn add_rule(ruleset: &OwnedFd, dir: &std::path::Path, access: u64) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c = CString::new(dir.as_os_str().as_bytes())?;
    // SAFETY: NUL-terminated path; O_PATH opens without read rights, for the rule only.
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the fd was just opened.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let rule = PathBeneathAttr { allowed_access: access & !FS_EXECUTE, parent_fd: fd.as_raw_fd() };
    // SAFETY: valid rule pointer; ruleset and parent fds are open.
    if unsafe { libc::syscall(SYS_LANDLOCK_ADD_RULE, ruleset.as_raw_fd(), LANDLOCK_RULE_PATH_BENEATH, &rule, 0u32) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_arch = "x86_64")]
const AUDIT_ARCH: u32 = 0xC000_003E;
#[cfg(target_arch = "aarch64")]
const AUDIT_ARCH: u32 = 0xC000_00B7;

/// Syscalls an adapter never needs once running, refused with `EPERM`. Not a full allow
/// list (that would break on every libc update); Landlock does the filesystem, this closes the
/// kernel attack surface and escape routes Landlock does not cover.
fn denied() -> Vec<libc::c_long> {
    vec![
        libc::SYS_execve,
        libc::SYS_execveat,
        libc::SYS_ptrace,
        libc::SYS_process_vm_readv,
        libc::SYS_process_vm_writev,
        libc::SYS_mount,
        libc::SYS_umount2,
        libc::SYS_pivot_root,
        libc::SYS_chroot,
        libc::SYS_unshare,
        libc::SYS_setns,
        libc::SYS_bpf,
        libc::SYS_perf_event_open,
        libc::SYS_userfaultfd,
        libc::SYS_keyctl,
        libc::SYS_add_key,
        libc::SYS_request_key,
        libc::SYS_io_uring_setup,
        libc::SYS_io_uring_enter,
        libc::SYS_io_uring_register,
        libc::SYS_kexec_load,
        libc::SYS_init_module,
        libc::SYS_finit_module,
        libc::SYS_delete_module,
        libc::SYS_open_by_handle_at,
        libc::SYS_name_to_handle_at,
        libc::SYS_fanotify_init,
        libc::SYS_pidfd_getfd,
    ]
}

fn stmt(code: u32, k: u32) -> libc::sock_filter {
    libc::sock_filter { code: code as u16, jt: 0, jf: 0, k }
}

fn jump(code: u32, k: u32, jt: u8, jf: u8) -> libc::sock_filter {
    libc::sock_filter { code: code as u16, jt, jf, k }
}

/// The filter program (exposed for tests).
pub(crate) fn filter(network: bool) -> Vec<libc::sock_filter> {
    use libc::{BPF_ABS, BPF_JEQ, BPF_JGE, BPF_JMP, BPF_K, BPF_LD, BPF_RET, BPF_W};
    let errno = |e: i32| libc::SECCOMP_RET_ERRNO | (e as u32 & 0xffff);
    // struct seccomp_data: nr at 0, arch at 4, args[0] at 16 (low half first, little endian).
    let mut p = vec![
        stmt(BPF_LD | BPF_W | BPF_ABS, 4),
        jump(BPF_JMP | BPF_JEQ | BPF_K, AUDIT_ARCH, 1, 0),
        stmt(BPF_RET | BPF_K, libc::SECCOMP_RET_KILL_PROCESS),
        stmt(BPF_LD | BPF_W | BPF_ABS, 0),
        // x32 syscalls on x86_64 (bit 30) would bypass the numbers below.
        jump(BPF_JMP | BPF_JGE | BPF_K, 0x4000_0000, 0, 1),
        stmt(BPF_RET | BPF_K, errno(libc::EPERM)),
    ];
    for nr in denied() {
        p.push(jump(BPF_JMP | BPF_JEQ | BPF_K, nr as u32, 0, 1));
        p.push(stmt(BPF_RET | BPF_K, errno(libc::EPERM)));
    }
    if !network {
        // socket(domain, ...): only AF_UNIX. Also socketpair is AF_UNIX by nature.
        p.push(jump(BPF_JMP | BPF_JEQ | BPF_K, libc::SYS_socket as u32, 0, 3));
        p.push(stmt(BPF_LD | BPF_W | BPF_ABS, 16));
        p.push(jump(BPF_JMP | BPF_JEQ | BPF_K, libc::AF_UNIX as u32, 1, 0));
        p.push(stmt(BPF_RET | BPF_K, errno(libc::EACCES)));
    }
    p.push(stmt(BPF_RET | BPF_K, libc::SECCOMP_RET_ALLOW));
    p
}

fn seccomp(policy: &Policy) -> Result<(), String> {
    let prog = filter(policy.network);
    let fprog = libc::sock_fprog { len: prog.len() as u16, filter: prog.as_ptr() as *mut _ };
    // SAFETY: `fprog` points at `prog`, alive for the call; no_new_privs is set, so an
    // unprivileged process may install a filter.
    if unsafe { libc::syscall(libc::SYS_seccomp, libc::SECCOMP_SET_MODE_FILTER, 0u32, &fprog) } != 0 {
        return Err(format!("seccomp: {}", io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_jumps_stay_in_range() {
        for net in [false, true] {
            let p = filter(net);
            for (i, ins) in p.iter().enumerate() {
                if ins.code as u32 & 0x07 == libc::BPF_JMP {
                    assert!(i + 1 + (ins.jt as usize) < p.len() && i + 1 + (ins.jf as usize) < p.len(), "jump {i} out of range");
                }
            }
            assert_eq!(p.last().unwrap().k, libc::SECCOMP_RET_ALLOW);
        }
    }

    #[test]
    fn handled_rights_grow_with_abi() {
        assert_eq!(handled_fs(1), FS_ABI1);
        assert!(handled_fs(3) & FS_TRUNCATE != 0);
        assert!(handled_fs(5) & FS_IOCTL_DEV != 0);
    }
}
