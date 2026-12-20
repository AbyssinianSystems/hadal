// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Starting an adapter process under the 0.1 sandbox (design 3.2, 3.8).
//!
//! Enforced: scrubbed environment ([`KEPT_ENV`] plus the temp dir variables), working dir a
//! fresh per-adapter temp dir, memory and process limits. Windows: a job object with
//! kill-on-close, process memory and active process limits; the child starts suspended and is
//! resumed only once it is in the job. Linux: `PR_SET_PDEATHSIG(SIGKILL)` and `RLIMIT_AS`.
//! Other Unix: `RLIMIT_AS` only (macOS adapters watch the parent pid themselves).
//! Declared only: network and folders, logged once at spawn.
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
use std::sync::atomic::{AtomicU32, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};

#[cfg(windows)]
#[path = "spawn_windows.rs"]
mod platform;

#[cfg(unix)]
#[path = "spawn_unix.rs"]
mod platform;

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
    pub program: PathBuf,
    pub args: Vec<String>,
    /// 0: no limit.
    pub memory_mb: u64,
    /// 0: no limit. Windows only; Unix has no per-process-tree rlimit (`RLIMIT_NPROC` counts
    /// the whole user), so there it is logged, not enforced.
    pub processes: u32,
    pub declared_network: bool,
    pub declared_folders: Vec<String>,
}

/// A running adapter process. Dropping it kills the process (job close on Windows,
/// `kill_on_drop` elsewhere) and removes its temp dir.
pub(crate) struct Spawned {
    pub child: tokio::process::Child,
    pid: u32,
    // Fields drop in order: `guard` (closing the job) before `temp_dir` is removed.
    guard: platform::Guard,
    temp_dir: TempDir,
}

impl Spawned {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    #[allow(dead_code)]
    pub fn temp_dir(&self) -> &Path {
        &self.temp_dir.0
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

fn make_temp_dir(label: &str) -> io::Result<TempDir> {
    static N: AtomicU32 = AtomicU32::new(0);
    let safe: String = label.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    let dir = std::env::temp_dir().join(format!("hadal-{}-{safe}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir)?;
    Ok(TempDir(dir))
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
pub(crate) fn build_command(spec: &SpawnSpec, temp: &Path) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(&spec.program);
    cmd.args(&spec.args)
        .env_clear()
        .envs(scrubbed_env(temp))
        .current_dir(temp)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    platform::configure(&mut cmd, spec);
    cmd
}

/// Starts the adapter inside its sandbox and forwards its output to the log. Logs the declared
/// (not enforced) access once. Must run inside a tokio runtime (the forwarders are tasks).
pub(crate) fn spawn(spec: &SpawnSpec) -> io::Result<Spawned> {
    let temp_dir = make_temp_dir(&spec.label)?;
    let mut cmd = build_command(spec, &temp_dir.0);
    let (mut child, guard) = platform::spawn(&mut cmd, spec)?;
    let pid = child.id().unwrap_or(0);
    if let Some(out) = child.stdout.take() {
        forward(out, spec.label.clone(), pid, "stdout");
    }
    if let Some(err) = child.stderr.take() {
        forward(err, spec.label.clone(), pid, "stderr");
    }
    tracing::info!(
        adapter = %spec.label,
        pid,
        memory_mb = spec.memory_mb,
        processes = spec.processes,
        "started adapter; declared (not enforced in 0.1): network {}, folders [{}]",
        spec.declared_network,
        spec.declared_folders.join(", ")
    );
    #[cfg(unix)]
    if spec.processes > 0 {
        tracing::info!(adapter = %spec.label, "process limit {} is declared only on Unix", spec.processes);
    }
    #[cfg(target_os = "macos")]
    if spec.memory_mb > 0 {
        tracing::info!(adapter = %spec.label, "memory limit {} MB is declared only on macOS", spec.memory_mb);
    }
    Ok(Spawned { child, pid, temp_dir, guard })
}

/// Longest line forwarded as one event; longer output is split. Bounds memory when an adapter
/// writes without newlines.
const MAX_LINE: u64 = 16 * 1024;

/// Reads `stream` until EOF and logs each line, tagged with the adapter. Invalid UTF-8 is
/// replaced, not dropped. The task ends when the adapter (and any child holding the pipe) exits.
fn forward(stream: impl AsyncRead + Unpin + Send + 'static, label: String, pid: u32, name: &'static str) {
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
                    tracing::info!(target: "port_harness::adapter", adapter = %label, pid, stream = name, "{text}");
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
            label: "test".into(),
            program: program.into(),
            args: args.iter().map(|s| s.to_string()).collect(),
            memory_mb: 256,
            processes,
            declared_network: false,
            declared_folders: vec![],
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn env_is_scrubbed_and_cwd_is_temp_dir() {
        let s = spec("cmd.exe", &["/d", "/c", "set & cd"], 0);
        let temp = make_temp_dir("envtest").unwrap();
        let out = build_command(&s, &temp.0).stdout(Stdio::piped()).output().await.unwrap();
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
            label: "test".into(),
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "ulimit -v; env; pwd".into()],
            memory_mb: 256,
            processes: 1,
            declared_network: true,
            declared_folders: vec!["/tmp".into()],
        };
        let temp = make_temp_dir("envtest").unwrap();
        let out = build_command(&s, &temp.0).stdout(Stdio::piped()).output().await.unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let mut lines = text.lines();
        // macOS: the memory limit is declared only (see spawn_unix.rs).
        let want = if cfg!(target_os = "macos") { "unlimited".to_string() } else { (256 * 1024).to_string() };
        assert_eq!(lines.next().unwrap().trim(), want, "{text}");
        assert!(text.contains(&format!("TMPDIR={}", temp.0.display())), "{text}");
        for l in text.lines().filter(|l| l.contains('=')) {
            let k = l.split_once('=').unwrap().0;
            assert!(["TMPDIR", "RUST_BACKTRACE", "RUST_LOG", "PWD", "SHLVL", "_", "OLDPWD"].contains(&k), "unexpected {k}:\n{text}");
        }
        // Compare resolved paths: on macOS /var is a symlink to /private/var, and pwd resolves it.
        let cwd = std::fs::canonicalize(text.lines().last().unwrap()).unwrap();
        assert_eq!(cwd, std::fs::canonicalize(&temp.0).unwrap());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn spawn_and_kill_on_unix() {
        let s = SpawnSpec {
            label: "test".into(),
            program: "/bin/sleep".into(),
            args: vec!["30".into()],
            memory_mb: 64,
            processes: 1,
            declared_network: false,
            declared_folders: vec![],
        };
        let mut sp = spawn(&s).unwrap();
        assert!(sp.pid() > 0);
        let temp = sp.temp_dir().to_path_buf();
        assert!(tokio::time::timeout(Duration::from_millis(200), sp.child.wait()).await.is_err());
        tokio::time::timeout(Duration::from_secs(3), sp.kill()).await.unwrap();
        drop(sp);
        assert!(!temp.exists());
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
            label: "fwd".into(),
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "echo to-out; echo to-err >&2; printf 'no-newline' >&2".into()],
            memory_mb: 0,
            processes: 0,
            declared_network: false,
            declared_folders: vec![],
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
