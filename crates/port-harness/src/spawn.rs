// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Starting an adapter process under the 0.1 sandbox (design 3.2, 3.8).
//!
//! Enforced: scrubbed environment ([`KEPT_ENV`] plus the temp dir variables), working dir a
//! fresh private per-adapter temp dir (random name, 0700, swept after a host crash), memory and process limits. Windows: a job object with
//! kill-on-close, process memory and active process limits; the child starts suspended and is
//! resumed only once it is in the job. Linux: `PR_SET_PDEATHSIG(SIGKILL)` and `RLIMIT_AS`.
//! macOS: a sampled memory watchdog instead of `RLIMIT_AS`, which it does not enforce
//! (`spawn_unix.rs`); adapters watch the parent pid themselves. The shared pool reaches a macOS
//! adapter as an inherited fd (`pool.rs`).
//! Network and folders are enforced by the adapter's own lockdown (`sandbox.rs`, ADR-014),
//! from the policy the supervisor passes as `--sandbox`.
//!
//! The adapter's stdout and stderr are piped, not inherited: each line becomes a `tracing`
//! event (target `port_harness::adapter`, info level) tagged with the adapter label, pid and
//! stream, so adapter output and panics land in the host's log instead of interleaving with the
//! host's own output untagged.
//!
//! Slice 2. Private to the supervisor.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};

#[cfg(windows)]
#[path = "spawn_windows.rs"]
mod platform;

#[cfg(unix)]
#[path = "spawn_unix.rs"]
mod platform;

#[cfg(windows)]
pub(crate) use platform::{ProcessHandle, parent_pid};

/// Environment variables passed through from the host, if set. Everything else is dropped.
/// The temp dir variables (`TEMP`, `TMP` on Windows, `TMPDIR` on Unix) are set to the
/// adapter's own temp dir.
#[cfg(windows)]
pub(crate) const KEPT_ENV: &[&str] = &[
    // Needed by Windows itself: Winsock, crypto and many system DLLs fail without them.
    "SystemRoot",
    "SystemDrive",
    "windir",
    // Debugging aids for Rust adapters, no secrets.
    "RUST_BACKTRACE",
    "RUST_LOG",
];
#[cfg(unix)]
pub(crate) const KEPT_ENV: &[&str] = &["RUST_BACKTRACE", "RUST_LOG"];

/// Everything needed to start one adapter process.
#[derive(Clone, Debug)]
pub(crate) struct SpawnSpec {
    /// For log lines and the temp dir name, e.g. the manifest id.
    pub label: String,
    /// The port's `RESOURCE_PREFIX`: the temp dir name starts with it.
    pub prefix: String,
    pub program: PathBuf,
    pub args: Vec<String>,
    /// 0: no limit.
    pub memory_mb: u64,
    /// 0: no limit. Windows only; Unix has no per-process-tree rlimit (`RLIMIT_NPROC` counts
    /// the whole user), so there it is logged, not enforced.
    pub processes: u32,
    pub declared_network: bool,
    pub declared_folders: Vec<String>,
    /// Unix: give the child a file grant channel as fd `GRANT_FD` (`grant.rs`). Windows
    /// duplicates handles into the child instead.
    #[cfg_attr(windows, allow(dead_code))]
    pub grant_channel: bool,
    /// macOS (other Unix): the shared pool's fd, inherited by the child as `pool::POOL_FD`.
    /// Linux and Windows share the pool another way (`pool.rs`).
    #[cfg_attr(any(windows, target_os = "linux"), allow(dead_code))]
    pub pool_fd: Option<i32>,
    /// `false` for a program that is no adapter (`program.rs`): it keeps the host's environment and
    /// working dir, and gets no temp dir.
    pub sandboxed: bool,
}

/// The fd number the child's end of the grant channel gets on Unix (`--grants 3`).
#[cfg(unix)]
pub(crate) const GRANT_FD: i32 = 3;

/// A running adapter process. Dropping it kills the process (job close on Windows,
/// `kill_on_drop` elsewhere) and removes its temp dir.
pub(crate) struct Spawned {
    pub child: tokio::process::Child,
    pid: u32,
    /// Unix: the host end of the grant channel, if asked for.
    #[cfg(unix)]
    pub grants: Option<std::os::unix::net::UnixStream>,
    // Fields drop in order: `guard` (closing the job) before `temp_dir` is removed.
    guard: platform::Guard,
    temp_dir: Option<TempDir>,
}

impl Spawned {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    #[allow(dead_code)]
    pub fn temp_dir(&self) -> &Path {
        &self.temp_dir.as_ref().expect("a sandboxed program has one").0
    }

    /// Kills the process (and on Windows everything in its job), then reaps it.
    pub async fn kill(&mut self) {
        self.guard.kill();
        let _ = self.child.start_kill();
        let _ = self.child.wait().await;
    }
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        // Windows: a file still open in an exiting process, or held by a virus scanner, makes
        // removal fail for a moment. Retry briefly, then say so instead of leaking silently.
        let mut nap = std::time::Duration::from_millis(10);
        for attempt in 0.. {
            match std::fs::remove_dir_all(&self.0) {
                Ok(()) => return,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return,
                Err(e) if !cfg!(windows) || attempt == 5 => {
                    tracing::warn!(dir = %self.0.display(), "could not remove adapter temp dir: {e}");
                    return;
                }
                Err(_) => {
                    std::thread::sleep(nap);
                    nap *= 2;
                }
            }
        }
    }
}

/// A fresh private temp dir for one adapter: `<tmp>/<prefix>-<pid>-<label>-<random>`, created by
/// `mkdtemp` (mode 0700 on Unix, fails if the name exists), so another user cannot pre-create
/// or read it (archive issue #72). The first call in a process also sweeps dirs left by dead hosts.
fn make_temp_dir(prefix: &str, label: &str) -> io::Result<TempDir> {
    let root = std::env::temp_dir();
    // One sweep per prefix, not per process: two ports with different prefixes each get theirs.
    static SWEPT: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    {
        let mut swept = SWEPT.lock().unwrap_or_else(|e| e.into_inner());
        if !swept.iter().any(|p| p == prefix) {
            swept.push(prefix.to_string());
            sweep_stale(&root, prefix);
        }
    }
    let safe: String = label.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    let name_prefix = format!("{prefix}-{}-{safe}-", std::process::id());
    let mut b = tempfile::Builder::new();
    b.prefix(&name_prefix);
    // tempfile leaves dir permissions to the umask (often 0755); ask for 0700.
    #[cfg(unix)]
    b.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    let dir = b.tempdir_in(&root)?;
    // Our own Drop removes it, with the Windows retry.
    Ok(TempDir(dir.keep()))
}

/// Removes `<prefix>-<pid>-*` dirs in `root` whose host process is gone: a host killed before its
/// `Spawned` dropped leaks its adapter temp dirs. Only dirs this user owns (Unix), and never
/// through a symlink. Best effort: failures are logged and skipped.
fn sweep_stale(root: &Path, prefix: &str) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    let me = std::process::id();
    for e in entries.flatten() {
        let name = e.file_name();
        let Some(pid) = name.to_str().and_then(|n| host_pid(prefix, n)) else { continue };
        if pid == me || platform::process_alive(pid) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(e.path()) else { continue };
        if !meta.is_dir() || !owned_by_me(&meta) {
            continue;
        }
        match std::fs::remove_dir_all(e.path()) {
            Ok(()) => tracing::info!(dir = %e.path().display(), "removed adapter temp dir left by dead host {pid}"),
            Err(err) => tracing::debug!(dir = %e.path().display(), "could not sweep adapter temp dir: {err}"),
        }
    }
}

/// The host pid in an adapter temp dir name `<prefix>-<pid>-<label>-<suffix>`.
fn host_pid(prefix: &str, name: &str) -> Option<u32> {
    let rest = name.strip_prefix(prefix)?.strip_prefix('-')?;
    let (pid, rest) = rest.split_once('-')?;
    if rest.is_empty() {
        return None;
    }
    pid.parse().ok()
}

#[cfg(unix)]
fn owned_by_me(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    // SAFETY: geteuid has no preconditions.
    meta.uid() == unsafe { libc::geteuid() }
}

/// Windows: `%TEMP%` is per user, so everything in it is the user's.
#[cfg(windows)]
fn owned_by_me(_meta: &std::fs::Metadata) -> bool {
    true
}

/// The scrubbed environment for a child whose temp dir is `temp`.
pub(crate) fn scrubbed_env(temp: &Path) -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = KEPT_ENV.iter().filter_map(|k| std::env::var_os(k).map(|v| (OsString::from(k), v))).collect();
    #[cfg(windows)]
    for k in ["TEMP", "TMP"] {
        env.push((k.into(), temp.as_os_str().to_owned()));
    }
    #[cfg(unix)]
    env.push(("TMPDIR".into(), temp.as_os_str().to_owned()));
    env
}

/// The command with environment, working dir, stdio and the pre-spawn parts of the sandbox
/// (rlimits and parent-death signal on Unix). The job object is applied in [`spawn`].
pub(crate) fn build_command(spec: &SpawnSpec, temp: Option<&Path>, grant_fd: Option<i32>) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(&spec.program);
    if let Some(temp) = temp {
        cmd.env_clear().envs(scrubbed_env(temp)).current_dir(temp);
    }
    cmd.args(&spec.args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    platform::configure(&mut cmd, spec, grant_fd);
    cmd
}

/// Starts the adapter inside its sandbox and forwards its output to the log. Logs the declared
/// access once. Must run inside a tokio runtime (the forwarders are tasks).
pub(crate) fn spawn(spec: &SpawnSpec) -> io::Result<Spawned> {
    let temp_dir = if spec.sandboxed { Some(make_temp_dir(&spec.prefix, &spec.label)?) } else { None };
    #[cfg(unix)]
    let pair = if spec.grant_channel { Some(std::os::unix::net::UnixStream::pair()?) } else { None };
    #[cfg(unix)]
    let grant_fd = pair.as_ref().map(|(_, child)| std::os::fd::AsRawFd::as_raw_fd(child));
    #[cfg(not(unix))]
    let grant_fd = None;
    let mut cmd = build_command(spec, temp_dir.as_ref().map(|t| &*t.0), grant_fd);
    let (mut child, guard) = platform::spawn(&mut cmd, spec)?;
    // The child has its copy (fd 3); close ours so the channel ends when the child does.
    #[cfg(unix)]
    let grants = pair.map(|(host, _child_end)| host);
    let pid = child.id().unwrap_or(0);
    if let Some(out) = child.stdout.take() {
        forward(out, spec.label.clone(), pid, "stdout", !spec.sandboxed);
    }
    if let Some(err) = child.stderr.take() {
        forward(err, spec.label.clone(), pid, "stderr", !spec.sandboxed);
    }
    if !spec.sandboxed {
        tracing::info!(program = %spec.label, pid, "started");
        return Ok(Spawned {
            child,
            pid,
            #[cfg(unix)]
            grants,
            temp_dir,
            guard,
        });
    }
    tracing::info!(
        adapter = %spec.label,
        pid,
        memory_mb = spec.memory_mb,
        processes = spec.processes,
        "started adapter; declared: network {}, folders [{}] (enforced by the adapter sandbox)",
        spec.declared_network,
        spec.declared_folders.join(", ")
    );
    #[cfg(unix)]
    if spec.processes > 0 {
        tracing::info!(adapter = %spec.label, "process limit {} is declared only on Unix", spec.processes);
    }
    Ok(Spawned {
        child,
        pid,
        #[cfg(unix)]
        grants,
        temp_dir,
        guard,
    })
}

/// Longest line forwarded as one event; longer output is split. Bounds memory when an adapter
/// writes without newlines.
const MAX_LINE: u64 = 16 * 1024;

/// Reads `stream` until EOF and logs each line, tagged with the adapter. Invalid UTF-8 is
/// replaced, not dropped. The task ends when the adapter (and any child holding the pipe) exits.
/// With `levels`, a line that starts with a level (`WARN ...`) is logged at that level.
fn forward(stream: impl AsyncRead + Unpin + Send + 'static, label: String, pid: u32, name: &'static str, levels: bool) {
    tokio::spawn(async move {
        let mut reader = BufReader::new(stream);
        let mut line = Vec::new();
        loop {
            line.clear();
            match (&mut reader).take(MAX_LINE).read_until(b'\n', &mut line).await {
                Ok(0) | Err(_) => return,
                Ok(_) => {
                    let text = String::from_utf8_lossy(&line);
                    let text = text.trim_end_matches(['\r', '\n']);
                    if !levels {
                        tracing::info!(target: "port_harness::adapter", adapter = %label, pid, stream = name, "{text}");
                        continue;
                    }
                    let (level, rest) = text.trim_start().split_once(' ').unwrap_or_default();
                    match level {
                        "ERROR" => tracing::error!(target: "port_harness::program", program = %label, pid, "{rest}"),
                        "WARN" => tracing::warn!(target: "port_harness::program", program = %label, pid, "{rest}"),
                        "INFO" => tracing::info!(target: "port_harness::program", program = %label, pid, "{rest}"),
                        "DEBUG" | "TRACE" => tracing::debug!(target: "port_harness::program", program = %label, pid, "{rest}"),
                        _ => tracing::info!(target: "port_harness::program", program = %label, pid, stream = name, "{text}"),
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Sleeps about 30 s through a second process. Full path: the scrubbed env has no PATH.
    #[cfg(windows)]
    const PING: &str = r"%SystemRoot%\System32\PING.EXE -n 30 127.0.0.1 >nul";

    #[cfg(windows)]
    fn spec(program: &str, args: &[&str], processes: u32) -> SpawnSpec {
        SpawnSpec {
            prefix: "hadal".into(),
            label: "test".into(),
            program: program.into(),
            args: args.iter().map(|s| s.to_string()).collect(),
            memory_mb: 256,
            sandboxed: true,
            processes,
            declared_network: false,
            declared_folders: vec![],
            grant_channel: false,
            pool_fd: None,
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn env_is_scrubbed_and_cwd_is_temp_dir() {
        let s = spec("cmd.exe", &["/d", "/c", "set & cd"], 0);
        let temp = make_temp_dir("hadal", "envtest").unwrap();
        let out = build_command(&s, Some(&temp.0), None).stdout(Stdio::piped()).output().await.unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let names: Vec<String> =
            text.lines().filter_map(|l| l.split_once('=').map(|(k, _)| k.to_ascii_uppercase())).filter(|k| !k.is_empty()).collect();
        // cmd adds a few of its own (PROMPT, PATHEXT, COMSPEC); nothing from the host leaks.
        let allowed = ["SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "RUST_BACKTRACE", "RUST_LOG", "TEMP", "TMP", "PROMPT", "PATHEXT", "COMSPEC"];
        for n in &names {
            assert!(allowed.contains(&n.as_str()), "unexpected variable {n} in child env:\n{text}");
        }
        assert!(names.contains(&"SYSTEMROOT".to_string()));
        assert!(!names.contains(&"PATH".to_string()));
        assert!(!names.contains(&"USERPROFILE".to_string()));
        assert!(text.contains(&format!("TEMP={}", temp.0.display())), "{text}");
        assert!(text.trim_end().ends_with(&temp.0.display().to_string()), "cwd not the temp dir:\n{text}");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn child_dies_when_job_handle_closes() {
        // Two processes: cmd and ping. The child sleeps about 30 s unless the job kills it.
        let s = spec("cmd.exe", &["/d", "/c", PING], 4);
        let mut sp = spawn(&s).unwrap();
        let temp = sp.temp_dir().to_path_buf();
        assert!(temp.is_dir());
        assert!(platform::in_job(&sp.guard, &sp.child));
        let limits = platform::limits(&sp.guard);
        assert_eq!(limits, (256 * 1024 * 1024, 4, true));
        // Still running after a moment: it was resumed, not left suspended or killed.
        assert!(tokio::time::timeout(Duration::from_millis(300), sp.child.wait()).await.is_err());
        let Spawned { mut child, guard, temp_dir, .. } = sp;
        drop(guard); // terminates the job, waits for it to empty, closes the handle
        // Kill-on-close ends the process well before ping's 29 s. The bound is generous for
        // slow runners and still far below 29 s.
        tokio::time::timeout(Duration::from_secs(15), child.wait()).await.expect("child outlived its job").unwrap();
        // Dropping the guard waited for ping too, so nothing holds the temp dir any more
        // (ping's working dir held it open once and the dir leaked).
        drop(temp_dir);
        assert!(!temp.exists());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn process_limit_is_enforced() {
        // With a limit of 1, cmd cannot start ping, so it fails at once instead of sleeping.
        let s = spec("cmd.exe", &["/d", "/c", PING], 1);
        let mut sp = spawn(&s).unwrap();
        let status = tokio::time::timeout(Duration::from_secs(5), sp.child.wait()).await.expect("ping ran despite the limit").unwrap();
        assert!(!status.success());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn env_rlimit_and_cwd_on_unix() {
        let s = SpawnSpec {
            prefix: "hadal".into(),
            label: "test".into(),
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "ulimit -v; env; pwd".into()],
            memory_mb: 256,
            processes: 1,
            declared_network: true,
            declared_folders: vec!["/tmp".into()],
            grant_channel: false,
            pool_fd: None,
            sandboxed: true,
        };
        let temp = make_temp_dir("hadal", "envtest").unwrap();
        let out = build_command(&s, Some(&temp.0), None).stdout(Stdio::piped()).output().await.unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let mut lines = text.lines();
        // macOS: the memory limit is declared only (see spawn_unix.rs).
        let want = if cfg!(target_os = "macos") { "unlimited".to_string() } else { (256 * 1024).to_string() };
        assert_eq!(lines.next().unwrap().trim(), want, "{text}");
        assert!(text.contains(&format!("TMPDIR={}", temp.0.display())), "{text}");
        for l in text.lines().filter(|l| l.contains('=')) {
            let k = l.split_once('=').unwrap().0;
            assert!(
                ["TMPDIR", "RUST_BACKTRACE", "RUST_LOG", "PWD", "SHLVL", "_", "OLDPWD", "MALLOC_ARENA_MAX"].contains(&k),
                "unexpected {k}:\n{text}"
            );
        }
        assert_eq!(text.contains("MALLOC_ARENA_MAX=2"), cfg!(target_os = "linux"), "{text}");
        // Compare resolved paths: on macOS /var is a symlink to /private/var, and pwd resolves it.
        let cwd = std::fs::canonicalize(text.lines().last().unwrap()).unwrap();
        assert_eq!(cwd, std::fs::canonicalize(&temp.0).unwrap());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn spawn_and_kill_on_unix() {
        let s = SpawnSpec {
            prefix: "hadal".into(),
            label: "test".into(),
            program: "/bin/sleep".into(),
            args: vec!["30".into()],
            memory_mb: 64,
            processes: 1,
            declared_network: false,
            declared_folders: vec![],
            grant_channel: false,
            pool_fd: None,
            sandboxed: true,
        };
        let mut sp = spawn(&s).unwrap();
        assert!(sp.pid() > 0);
        let temp = sp.temp_dir().to_path_buf();
        assert!(tokio::time::timeout(Duration::from_millis(200), sp.child.wait()).await.is_err());
        tokio::time::timeout(Duration::from_secs(3), sp.kill()).await.unwrap();
        drop(sp);
        assert!(!temp.exists());
    }

    /// #11: macOS does not enforce RLIMIT_AS, so the watchdog must kill an adapter over its
    /// limit. perl ships with macOS and the runner image.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn memory_watchdog_kills_an_adapter_over_its_limit() {
        use std::os::unix::process::ExitStatusExt as _;
        let s = SpawnSpec {
            prefix: "hadal".into(),
            label: "hog".into(),
            program: "/usr/bin/perl".into(),
            // About 256 MB, touched, then a long sleep the watchdog must cut short.
            args: vec!["-e".into(), "my $x = 'a' x (256*1024*1024); sleep 30".into()],
            memory_mb: 64,
            processes: 1,
            declared_network: false,
            declared_folders: vec![],
            grant_channel: false,
            pool_fd: None,
            sandboxed: true,
        };
        let mut sp = spawn(&s).unwrap();
        let status = tokio::time::timeout(Duration::from_secs(15), sp.child.wait()).await.expect("watchdog did not kill the hog").unwrap();
        assert_eq!(status.signal(), Some(libc::SIGKILL), "{status:?}");

        // Under the limit it lives.
        let s = SpawnSpec { args: vec!["-e".into(), "sleep 30".into()], ..s };
        let mut sp = spawn(&s).unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(1), sp.child.wait()).await.is_err(), "small adapter was killed");
        sp.kill().await;
    }

    /// #59: Linux sends PR_SET_PDEATHSIG when the forking *thread* exits. An adapter started
    /// from a short-lived thread must outlive it.
    #[cfg(target_os = "linux")]
    #[test]
    fn adapter_outlives_the_thread_that_started_it() {
        let s = SpawnSpec {
            prefix: "hadal".into(),
            label: "orphan".into(),
            program: "/bin/sleep".into(),
            args: vec!["30".into()],
            memory_mb: 0,
            processes: 0,
            declared_network: false,
            declared_folders: vec![],
            grant_channel: false,
            pool_fd: None,
            sandboxed: true,
        };
        // The runtime and the child come back to this thread; the thread that spawned exits.
        let (rt, mut sp) = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let sp = rt.block_on(async { spawn(&s).unwrap() });
            (rt, sp)
        })
        .join()
        .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let exited = rt.block_on(async { tokio::time::timeout(Duration::from_millis(50), sp.child.wait()).await.is_ok() });
        assert!(!exited, "the adapter died with the thread that spawned it");
        rt.block_on(sp.kill());
    }

    #[test]
    fn temp_dir_is_fresh_and_private() {
        let a = make_temp_dir("hadal", "same").unwrap();
        let b = make_temp_dir("hadal", "same").unwrap();
        assert_ne!(a.0, b.0);
        let name = a.0.file_name().unwrap().to_str().unwrap().to_string();
        assert!(name.starts_with(&format!("hadal-{}-same-", std::process::id())), "{name}");
        assert_eq!(host_pid("hadal", &name), Some(std::process::id()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&a.0).unwrap().permissions().mode() & 0o777, 0o700);
        }
    }

    #[test]
    fn temp_dir_name_follows_the_prefix() {
        let a = make_temp_dir("acme", "x").unwrap();
        let name = a.0.file_name().unwrap().to_str().unwrap().to_string();
        assert!(name.starts_with(&format!("acme-{}-x-", std::process::id())), "{name}");
        assert_eq!(host_pid("acme", &name), Some(std::process::id()));
        assert_eq!(host_pid("hadal", &name), None, "another prefix is not ours to sweep");
    }

    #[test]
    fn host_pid_parses_only_adapter_dirs() {
        assert_eq!(host_pid("hadal", "hadal-123-stub-0"), Some(123));
        assert_eq!(host_pid("hadal", "hadal-123-"), None);
        assert_eq!(host_pid("hadal", "hadal-x-stub"), None);
        assert_eq!(host_pid("hadal", "other-123-stub"), None);
    }

    #[test]
    fn sweep_removes_dirs_of_dead_hosts_only() {
        let root = tempfile::tempdir().unwrap();
        // A pid that cannot be alive: above the Linux and macOS pid limits, and not a multiple of
        // 4 as Windows pids are.
        let dead = root.path().join("hadal-2000000001-stub-x");
        let alive = root.path().join(format!("hadal-{}-stub-x", std::process::id()));
        let other = root.path().join("unrelated-1-x");
        for d in [&dead, &alive, &other] {
            std::fs::create_dir(d).unwrap();
            std::fs::write(d.join("f"), b"x").unwrap();
        }
        sweep_stale(root.path(), "hadal");
        assert!(!dead.exists());
        assert!(alive.exists());
        assert!(other.exists());
    }

    /// Collects formatted events in memory.
    #[cfg(unix)]
    #[derive(Clone, Default)]
    struct Buf(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    #[cfg(unix)]
    impl std::io::Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn adapter_output_is_forwarded_as_tagged_events() {
        use tracing_subscriber::layer::SubscriberExt;
        let buf = Buf::default();
        let sink = buf.clone();
        let sub = tracing_subscriber::registry()
            .with(tracing_subscriber::fmt::layer().with_ansi(false).without_time().with_writer(move || sink.clone()));
        // Current-thread runtime: the forwarder tasks run on this thread, under this default.
        let _default = tracing::subscriber::set_default(sub);
        let s = SpawnSpec {
            prefix: "hadal".into(),
            label: "fwd".into(),
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "echo to-out; echo to-err >&2; printf 'no-newline' >&2".into()],
            memory_mb: 0,
            processes: 0,
            declared_network: false,
            declared_folders: vec![],
            grant_channel: false,
            pool_fd: None,
            sandboxed: true,
        };
        let mut sp = spawn(&s).unwrap();
        let pid = sp.pid();
        tokio::time::timeout(Duration::from_secs(5), sp.child.wait()).await.unwrap().unwrap();
        // Let the forwarders drain to EOF.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let text = loop {
            let text = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
            if text.contains("no-newline") || tokio::time::Instant::now() > deadline {
                break text;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        for (msg, stream) in [("to-out", "stdout"), ("to-err", "stderr"), ("no-newline", "stderr")] {
            let line = text.lines().find(|l| l.contains(msg)).unwrap_or_else(|| panic!("{msg} missing:\n{text}"));
            assert!(line.contains("port_harness::adapter"), "{line}");
            assert!(line.contains(&format!("adapter=fwd pid={pid} stream=\"{stream}\"")), "{line}");
        }
    }
}
