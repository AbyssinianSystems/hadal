// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `hadal serve` access and robustness (issue #70): an idle or half-sent client does not block
//! others, over-long requests are refused without taking the server down, the socket folder is
//! private, stale socket files are reclaimed, a live name is not stolen, and `app.quit` ends the
//! server.

use abyss_hadal_core::ipc::{self, Client, MAX_MESSAGE_BYTES};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const QUIT: &str = "command \"app.quit\" {\n  version = 1\n}\n";

/// A unique socket name per test and run.
fn name(tag: &str) -> String {
    format!("serve-test-{tag}-{}", std::process::id())
}

struct Server(Child);

impl Server {
    fn start(name: &str) -> Server {
        let cfg = std::env::temp_dir().join(format!("hadal-serve-test-cfg-{name}"));
        let mut child = Command::new(env!("CARGO_BIN_EXE_hadal"))
            .args(["serve", name])
            .env("HADAL_CONFIG_DIR", &cfg)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start hadal serve");
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        assert!(line.starts_with("listening on"), "got {line:?}");
        Server(child)
    }

    fn quit(mut self, name: &str) {
        let (ok, log) = Client::connect(name).unwrap().request(None, QUIT).unwrap();
        assert!(ok, "{log:?}");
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
    // Connected and silent, and connected with half a request. Before #70 the first one held
    // the only serving slot.
    let _idle = ipc::connect(&n).unwrap();
    let half = ipc::connect(&n).unwrap();
    (&half).write_all(b"command \"app.quit\" {\n").unwrap();
    let (ok, log) = Client::connect(&n).unwrap().request(None, "command \"no.such\" {\n  version = 1\n}\n").unwrap();
    assert!(!ok);
    assert!(!log.is_empty());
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
    let out = Command::new(env!("CARGO_BIN_EXE_hadal")).args(["serve", "../x"]).stdin(Stdio::null()).output().unwrap();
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
    let out = Command::new(env!("CARGO_BIN_EXE_hadal")).args(["serve", &n]).stdin(Stdio::null()).output().unwrap();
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
