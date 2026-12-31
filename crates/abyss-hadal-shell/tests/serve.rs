// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `hadal serve` access and robustness (archive issue #70): an idle or half-sent client does not block
//! others, over-long requests are refused without taking the server down, the socket folder is
//! private, stale socket files are reclaimed, a live name is not stolen, and `app.quit` ends the
//! server. Also: each request is logged to the log file under `HADAL_STATE_DIR` (archive issue #87).

mod common;

use abyss_hadal_app_conformance::process::{is_running, wait_until};
use abyss_hadal_core::ipc::{self, Client, MAX_MESSAGE_BYTES};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const QUIT: &str = "hadal {\n  required_commands {\n    hadal = 1\n  }\n}\ncommand \"app.quit\" {}\n";

/// A unique socket name per test and run.
fn name(tag: &str) -> String {
    format!("serve-test-{tag}-{}", std::process::id())
}

/// Per-test config and state folder, so tests never touch the real ones.
fn scratch(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("hadal-serve-test-cfg-{name}"))
}

/// `hadal` with config and state pointed at the test's scratch folder.
fn hadal(name: &str) -> Command {
    let mut c = common::hadal();
    c.env("HADAL_CONFIG_DIR", scratch(name)).env("HADAL_STATE_DIR", scratch(name)).env_remove("HADAL_LOG").env_remove("RUST_LOG");
    c
}

struct Server(Child);

impl Server {
    fn start(name: &str) -> Server {
        let mut child = hadal(name).args(["serve", name]).stdin(Stdio::null()).stdout(Stdio::piped()).spawn().expect("start hadal serve");
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        assert!(line.starts_with("listening on"), "got {line:?}");
        Server(child)
    }

    fn quit(mut self, name: &str) {
        let reply = Client::connect(name, "test").unwrap().request(None, QUIT).unwrap();
        assert!(reply.ok, "{reply:?}");
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            if let Some(status) = self.0.try_wait().unwrap() {
                assert!(status.success());
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("server did not quit");
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn an_idle_client_does_not_block_others() {
    let n = name("idle");
    let server = Server::start(&n);
    // Connected and silent, and connected with half a request. Before archive #70 the first one held
    // the only serving slot.
    let _idle = ipc::connect(&n).unwrap();
    let half = ipc::connect(&n).unwrap();
    (&half).write_all(b"command \"app.quit\" {\n").unwrap();
    let reply = Client::connect(&n, "test").unwrap().request(None, "command \"no.such\" {}\n").unwrap();
    assert!(!reply.ok);
    assert_eq!(reply.results.len(), 1, "{reply:?}");
    server.quit(&n);
}

#[test]
fn over_long_requests_are_refused() {
    let n = name("long");
    let server = Server::start(&n);
    let s = ipc::connect(&n).unwrap();
    let line = format!("# {}\n", "x".repeat(MAX_MESSAGE_BYTES));
    // The server may stop reading before the end; only its response matters.
    let _ = (&s).write_all(line.as_bytes());
    let resp = ipc::read_message(&mut BufReader::new(&s)).unwrap().unwrap();
    assert_eq!(resp[0], "error");
    assert!(resp[1].contains("request rejected"), "{resp:?}");
    // Still up for everyone else.
    server.quit(&n);
}

#[test]
fn names_cannot_be_paths() {
    for bad in ["", "../x", "a/b", "a\\b", ".hidden", &"x".repeat(65)] {
        assert!(ipc::check_name(bad).is_err(), "{bad:?}");
    }
    let out = hadal("bad-name").args(["serve", "../x"]).stdin(Stdio::null()).output().unwrap();
    assert!(!out.status.success());
}

#[cfg(unix)]
#[test]
fn stale_socket_files_are_reclaimed_and_live_ones_are_not() {
    let n = name("stale");
    let path = ipc::socket_path(&n).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    // std's listener leaves its file behind when dropped, like a crashed server.
    drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
    assert!(path.exists());
    let server = Server::start(&n);
    // A second server on a live name must fail, not displace it.
    let out = hadal(&n).args(["serve", &n]).stdin(Stdio::null()).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("already listening"), "{out:?}");
    server.quit(&n);
    assert!(!path.exists(), "app.quit should remove the socket file");
}

#[cfg(unix)]
#[test]
fn the_socket_folder_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let n = name("mode");
    let server = Server::start(&n);
    let dir = ipc::socket_path(&n).unwrap().parent().unwrap().to_path_buf();
    assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
    server.quit(&n);
}

#[test]
fn requests_are_logged_to_the_log_file() {
    let n = name("log");
    let _ = std::fs::remove_dir_all(scratch(&n).join("logs"));
    let server = Server::start(&n);
    let reply = Client::connect(&n, "test").unwrap().request(None, "command \"no.such\" {}\n").unwrap();
    assert!(!reply.ok);
    server.quit(&n);
    let logs: Vec<_> = std::fs::read_dir(scratch(&n).join("logs")).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(logs.len(), 1, "{logs:?}");
    assert!(logs[0].file_name().unwrap().to_string_lossy().starts_with("hadal."), "{logs:?}");
    let text = std::fs::read_to_string(&logs[0]).unwrap();
    let pid = format!("pid={} ", server_pid(&text));
    for want in
        ["abyss_hadal_log: started", "serving", "request failed", "request=1", "request ok", "client=pid ", "stopping: app.quit from pid "]
    {
        assert!(text.contains(want), "{want:?} missing:\n{text}");
    }
    assert!(text.lines().all(|l| l.starts_with(&pid) || !l.starts_with("pid=")), "{text}");
}

#[test]
fn quitting_says_why_and_who_on_stderr() {
    let n = name("stop");
    let mut child = hadal(&n).args(["serve", &n]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    assert!(line.starts_with("listening on"), "got {line:?}");
    let reply = Client::connect(&n, "test").unwrap().request(None, QUIT).unwrap();
    assert!(reply.ok, "{reply:?}");
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    // This test process is the client. Default filters: no HADAL_LOG or RUST_LOG.
    let want = format!("stopping: app.quit from pid {}", std::process::id());
    assert!(err.contains(&want), "{want:?} missing from stderr:\n{err}");
    // Request lines stay in the log file unless HADAL_LOG asks for them.
    assert!(!err.contains("request ok"), "{err}");
}

/// The pid on the first line of a log file.
fn server_pid(text: &str) -> u32 {
    let first = text.lines().next().expect("a line");
    first.strip_prefix("pid=").and_then(|r| r.split(' ').next()).and_then(|p| p.parse().ok()).expect("pid prefix")
}

/// Issue #46: a client of another protocol version, or none, is told so instead of being misread.
#[test]
fn connections_open_with_a_versioned_hello() {
    let n = name("hello");
    let server = Server::start(&n);
    let client = Client::connect(&n, "test").unwrap();
    assert_eq!(client.server(), &ipc::Hello::new(&abyss_hadal_log::build_id()));

    let first = |lines: &[&str]| {
        let s = ipc::connect(&n).unwrap();
        ipc::write_message(&mut &s, &lines.iter().map(|l| l.to_string()).collect::<Vec<_>>()).unwrap();
        let mut r = BufReader::new(&s);
        let answer = ipc::read_message(&mut r).unwrap().unwrap();
        assert!(!matches!(ipc::read_message(&mut r), Ok(Some(_))), "refused connections end");
        answer
    };
    assert_eq!(first(&["hadal-ipc 999 later"]), [ipc::Hello::new(&abyss_hadal_log::build_id()).to_string()]);
    // The way clients spoke before the handshake. The command must not run.
    let old = first(&["command \"app.quit\" {", "  version = 1", "}"]);
    assert_eq!(old[0], "error");
    assert!(old[1].contains("open the connection with `hadal-ipc 2 <build id>`"), "{old:?}");
    server.quit(&n);
}

#[test]
fn replies_carry_one_result_per_command() {
    let n = name("reply");
    let server = Server::start(&n);
    let mut c = Client::connect(&n, "test").unwrap();
    let pins = "hadal {\n  required_commands {\n    hadal = 1\n  }\n}\n";
    let new = "command \"doc.new_test\" {}\n";
    let reply = c.request(None, &format!("{pins}{new}{new}command \"no.such\" {{}}\n{new}")).unwrap();
    assert!(!reply.ok);
    let ran: Vec<(&str, bool)> = reply.results.iter().map(|r| (r.command.as_str(), r.ok)).collect();
    assert_eq!(ran, [("doc.new_test", true), ("doc.new_test", true), ("no.such", false)]);
    assert!(reply.results[0].doc.is_some() && reply.results[0].doc != reply.results[1].doc, "{reply:?}");
    assert_eq!(reply.error.as_deref(), Some("command 3 of 4 failed"));
    // Text that does not parse runs nothing, and the connection stays usable.
    let reply = c.request(None, "command {").unwrap();
    assert!(!reply.ok && reply.results.is_empty() && reply.error.is_some(), "{reply:?}");
    assert!(c.request(None, &format!("{pins}{new}")).unwrap().ok);
    server.quit(&n);
}

/// The app's program and its engine never outlive the Hadal that needed them.
#[test]
fn what_hadal_started_ends_with_it_however_it_ends() {
    let photo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/stub/photo.hstb");
    let pins = "hadal {\n  required_commands {\n    hadal = 1\n    stub = 1\n  }\n}\n";
    let open = format!("{pins}command \"file.open\" {{\n  path = {:?}\n}}\ncommand \"stub.invert\" {{}}\n", photo.display().to_string());
    for killed in [true, false] {
        let name = name(if killed { "killed" } else { "ended" });
        let mut server = Server::start(&name);
        let reply = Client::connect(&name, "test").unwrap().request(None, &open).unwrap();
        assert!(reply.ok, "{reply:?}");
        // Its log names both, after its own pid.
        let logs = || -> String {
            let files = std::fs::read_dir(scratch(&name).join("logs")).into_iter().flatten().flatten();
            files.map(|f| std::fs::read_to_string(f.path()).unwrap_or_default()).collect()
        };
        let pids = || -> std::collections::BTreeSet<u32> {
            let number = |l: &str| l.split("pid=").nth(2)?.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok();
            logs().lines().filter(|l| l.contains("started")).filter_map(number).collect()
        };
        assert!(wait_until(Duration::from_secs(10), || pids().len() >= 2), "{}", logs());
        let pids = pids();
        assert!(pids.iter().all(|p| is_running(*p)), "{pids:?}\n{}", logs());
        if killed {
            server.0.kill().unwrap();
            server.0.wait().unwrap();
        } else {
            server.quit(&name);
        }
        assert!(wait_until(Duration::from_secs(20), || !pids.iter().any(|p| is_running(*p))), "something still runs");
    }
}
