// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Headless local IPC front end: `hadal serve` runs commands sent over a local socket; `hadal
//! send` is a small client. The wire format is in `abyss_hadal_core::ipc`.
//!
//! Each connection gets its own reader thread, so an idle or slow client never blocks another;
//! commands still run one at a time on this thread, and requests on one connection run in
//! order. Only the serving user can connect (see `abyss_hadal_core::ipc`). Relative paths in a
//! request resolve against the client's folder. `app.quit` ends the server after its response.
//!
//! The server's stdout carries only the "listening on" line; everything after it goes to the log
//! (stderr and the log file), so a client that stops reading stdout after that line, as Tide
//! does, never breaks a later write. Each request is logged with its number, client pid, outcome
//! and time. The line saying why the server stopped also reaches stderr by default (target
//! [`STOP_TARGET`]), so a server stopped by `app.quit` from another terminal says so and who sent
//! it.

use abyss_hadal_core::ipc::{self, Client};
use abyss_hadal_core::reply::Reply;
use abyss_hadal_core::{Config, DeviceChoice, Shell};
use interprocess::local_socket::{Stream, prelude::*};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub use ipc::DEFAULT_NAME;

/// Log target of the stop line. `abyss_hadal_log`'s default stderr filter lets it through at
/// info, so it shows without `HADAL_LOG`.
pub const STOP_TARGET: &str = abyss_hadal_log::SERVE_STOP_TARGET;

/// The client process, for log lines: its pid when the platform reports one.
#[derive(Clone, Copy)]
struct Peer(Option<u32>);

impl std::fmt::Display for Peer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(pid) => write!(f, "pid {pid}"),
            None => f.write_str("an unknown pid"),
        }
    }
}

/// One request from a connection thread to the thread that owns the shell.
struct Job {
    base: Option<PathBuf>,
    text: String,
    peer: Peer,
    /// The device chosen earlier on this connection, if any.
    device: Option<DeviceChoice>,
    reply: mpsc::Sender<Answer>,
}

struct Answer {
    reply: Reply,
    /// The connection's device after the request, for its next one.
    device: Option<DeviceChoice>,
    /// Set when the server is quitting: dropped once the response is written.
    written: Option<mpsc::Sender<()>>,
}

/// `hadal serve [NAME] [--exit-on-stdin-eof]`: serves until `app.quit`, or, with the flag,
/// until stdin reaches end of file (the parent holding the pipe has gone).
pub fn serve(config: Config, socket: &str, exit_on_stdin_eof: bool) -> ExitCode {
    let (mut shell, warning) = Shell::new(config, crate::apps());
    if let Some(w) = warning {
        tracing::warn!("{w}");
    }
    let listener = match ipc::listen(socket) {
        Ok(l) => l,
        Err(e) => {
            tracing::error!("cannot listen on {socket:?}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let (jobs, queue) = mpsc::channel::<Job>();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            match conn {
                Ok(c) => {
                    let jobs = jobs.clone();
                    std::thread::spawn(move || connection(c, jobs));
                }
                Err(e) => tracing::warn!("accept: {e}"),
            }
        }
    });
    if exit_on_stdin_eof {
        let socket = socket.to_string();
        std::thread::spawn(move || {
            let mut sink = [0u8; 256];
            let mut stdin = std::io::stdin();
            while matches!(std::io::Read::read(&mut stdin, &mut sink), Ok(n) if n > 0) {}
            tracing::info!(target: STOP_TARGET, "stopping: stdin closed");
            #[cfg(unix)]
            if let Ok(p) = ipc::socket_path(&socket) {
                let _ = std::fs::remove_file(p);
            }
            std::process::exit(0);
        });
    }
    // Clients wait for this line before connecting.
    println!("listening on {socket}");
    let _ = std::io::stdout().flush();
    tracing::info!(socket, pid = std::process::id(), "serving");
    for (n, job) in (1u64..).zip(queue) {
        let started = Instant::now();
        let (reply, device) = answer(&mut shell, &job);
        let elapsed = started.elapsed();
        if reply.ok {
            tracing::info!(request = n, client = %job.peer, commands = reply.results.len(), elapsed = ?elapsed, "request ok");
        } else {
            // Debug format keeps the multi-line error on one log line.
            tracing::info!(request = n, client = %job.peer, elapsed = ?elapsed, error = ?reply.lines().join("\n"), "request failed");
        }
        if !shell.quit_requested() {
            let _ = job.reply.send(Answer { reply, device, written: None });
            continue;
        }
        let (written, done) = mpsc::channel();
        if job.reply.send(Answer { reply, device, written: Some(written) }).is_ok() {
            let _ = done.recv_timeout(Duration::from_secs(5));
        }
        // Only `app.quit` sets the flag today; name the request so the log shows which one.
        tracing::info!(target: STOP_TARGET, request = n, "stopping: app.quit from {}", job.peer);
        break;
    }
    // The listener lives on the accept thread, which ends with the process; remove the socket
    // file here so the next server does not find a stale one.
    #[cfg(unix)]
    if let Ok(p) = ipc::socket_path(socket) {
        let _ = std::fs::remove_file(p);
    }
    ExitCode::SUCCESS
}

/// Runs one request. A device it chooses lasts as long as its connection, which is one run, so it
/// is handed back for the connection to keep.
fn answer(shell: &mut Shell, job: &Job) -> (Reply, Option<DeviceChoice>) {
    shell.swap_run_device(job.device.clone());
    let reply = shell.run_reply(&job.text, job.base.as_deref());
    (reply, shell.swap_run_device(None))
}

/// Reads requests from one client, hands each to the shell thread and writes the response.
fn connection(conn: Stream, jobs: mpsc::Sender<Job>) {
    let peer = Peer(ipc::peer_pid(&conn));
    if let Err(e) = ipc::check_peer(&conn) {
        tracing::warn!("refused a connection from {peer}: {e}");
        return;
    }
    let mut reader = BufReader::new(&conn);
    match ipc::greet(&mut reader, &mut &conn, &abyss_hadal_log::build_id()) {
        Ok(Some(hello)) => tracing::info!(client = %peer, build = hello.build, "connected"),
        Ok(None) => return,
        Err(e) => {
            tracing::warn!("refused a connection from {peer}: {e}");
            return;
        }
    }
    let mut device = None;
    loop {
        let request = match ipc::read_message(&mut reader) {
            Ok(Some(r)) => r,
            Ok(None) => return,
            Err(e) => {
                tracing::warn!("request from {peer} rejected: {e}");
                // Tell the client why, then drop it: after an over-long message the stream is
                // out of step.
                if e.kind() == std::io::ErrorKind::InvalidData {
                    let _ = ipc::write_message(&mut &conn, &[Reply::refused(format!("request rejected: {e}")).to_json()]);
                }
                return;
            }
        };
        let (base, text) = ipc::split_request(request);
        let (reply, answer) = mpsc::channel();
        if jobs.send(Job { base, text, peer, device: device.take(), reply }).is_err() {
            return;
        }
        let Ok(Answer { reply, device: chosen, written }) = answer.recv() else { return };
        device = chosen;
        let result = ipc::write_message(&mut &conn, &[reply.to_json()]);
        drop(written);
        if let Err(e) = result {
            tracing::warn!("cannot answer {peer}: {e}");
            return;
        }
    }
}

/// `hadal send [--to NAME] FILE`: sends a command file (`-` for stdin) and prints the response.
/// Exits non-zero if the server reports an error.
pub fn send(socket: &str, file: &str) -> ExitCode {
    let text = if file == "-" {
        let mut s = String::new();
        if let Err(e) = std::io::stdin().read_to_string(&mut s) {
            eprintln!("stdin: {e}");
            return ExitCode::FAILURE;
        }
        s
    } else {
        match std::fs::read_to_string(file) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("{file}: {e}");
                return ExitCode::FAILURE;
            }
        }
    };
    // Relative paths resolve against the file's folder, as with `hadal run`; stdin uses the
    // current folder.
    let dir = match file {
        "-" => std::env::current_dir().ok(),
        f => std::path::absolute(f).ok().and_then(|p| p.parent().map(Path::to_path_buf)),
    };
    match Client::connect(socket, &abyss_hadal_log::build_id()).and_then(|mut c| c.request(dir.as_deref(), &text)) {
        Ok(reply) => {
            for l in &reply.lines() {
                if reply.ok { println!("{l}") } else { eprintln!("{l}") }
            }
            if reply.ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
        }
        Err(e) => {
            eprintln!("{socket}: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_lasts_as_long_as_the_connection_that_chose_it() {
        let (mut shell, _) = Shell::new(Config::default(), vec![]);
        let mut ask = |device: Option<DeviceChoice>, command: &str| {
            let text = format!("hadal {{\n  required_commands {{\n    hadal = 2\n  }}\n}}\n{command}\n");
            let (reply, device) = answer(&mut shell, &Job { base: None, text, peer: Peer(None), device, reply: mpsc::channel().0 });
            assert!(reply.ok, "{reply:?}");
            assert!(!shell.device().for_this_run(), "nothing is left for the next connection");
            device
        };
        let new = "command \"doc.new_test\" {}";
        let a = ask(None, "command \"device.use\" {\n  device  = \"cpu\"\n  threads = 3\n}");
        assert_eq!(a.as_ref().and_then(DeviceChoice::threads), Some(3));
        assert_eq!(ask(None, new), None, "another connection");
        assert_eq!(ask(a.clone(), new), a, "a later request on the same one");
        assert_eq!(ask(a, "command \"device.use\" {\n  device = \"saved\"\n}"), None);
    }
}
