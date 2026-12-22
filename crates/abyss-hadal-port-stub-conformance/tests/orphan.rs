// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Unix orphan protection (issue #60): an adapter whose host dies exits on its own.
//!
//! On macOS the adapter's `getppid` poll is the only guard (no parent-death signal). This
//! test gives the real stub adapter a host that is not the test: a shell starts the adapter in
//! the background with `--parent` set to the shell's pid. The test plays the other end of the
//! link and completes the handshake, so the adapter is past its startup check and serving.
//! Then the shell exits. The adapter must notice it was reparented and exit, which the test
//! sees as its link closing.
//!
//! Linux: the test also makes itself the child subreaper, so the orphaned adapter is
//! reparented to it and the exit code can be checked (`EXIT_ORPHANED`, 3). macOS has no
//! subreaper; there the closed link is the evidence.

#![cfg(unix)]
#![allow(unsafe_code)]

use abyss_hadal_port_stub::Stub;
use abyss_hadal_port_stub_conformance::launch::adapter_binary;
use port_harness::PortDescriptor;
use port_harness::link::{Listener, socket_name};
use port_harness::wire::Frame;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// `adapter_main`'s exit code when its parent is gone.
#[cfg(target_os = "linux")]
const EXIT_ORPHANED: i32 = 3;
/// The adapter polls every 500 ms; leave room for a slow runner.
const NOTICE_WITHIN: Duration = Duration::from_secs(5);

/// `$0` is the adapter, `$1` the socket. Prints the adapter's pid, then waits for stdin to
/// close before exiting.
const HOST_SCRIPT: &str = r#""$0" --socket "$1" --parent $$ >/dev/null 2>&1 </dev/null & echo $!; read _ || true"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn adapter_exits_when_its_host_dies() {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: prctl with these arguments has no memory effects.
        let r = unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) };
        assert_eq!(r, 0, "PR_SET_CHILD_SUBREAPER: {}", std::io::Error::last_os_error());
    }

    let bin = adapter_binary().expect("build the stub adapter");
    let name = socket_name(Stub::RESOURCE_PREFIX, Stub::NAME);
    let listener = Listener::<Stub>::bind(&name).await.expect("bind");
    let mut host = Command::new("/bin/sh")
        .args(["-c", HOST_SCRIPT])
        .arg(&bin)
        .arg(&name)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the host shell");
    let mut line = String::new();
    BufReader::new(host.stdout.take().unwrap()).read_line(&mut line).expect("adapter pid from the host");
    let adapter: i32 = line.trim().parse().unwrap_or_else(|_| panic!("not a pid: {line:?}"));

    let mut link =
        tokio::time::timeout(Duration::from_secs(10), listener.accept()).await.expect("adapter connects within 10 s").expect("accept");
    match tokio::time::timeout(Duration::from_secs(10), link.rx.recv()).await {
        Ok(Some(Ok(Frame::Hello(h)))) => assert_eq!(h.port, Stub::NAME),
        other => panic!("expected Hello, got {:?}", other.map(|o| o.map(|r| r.map(|_| ()).map_err(|e| e.to_string())))),
    }
    link.tx.send(Frame::Accept { pool: None }).expect("send Accept");
    // Serving: a ping is answered, so the adapter passed its startup parent check.
    link.tx.send(Frame::Ping { seq: 7 }).expect("send Ping");
    loop {
        match tokio::time::timeout(Duration::from_secs(10), link.rx.recv()).await {
            Ok(Some(Ok(Frame::Pong { seq: 7 }))) => break,
            Ok(Some(Ok(_))) => {}
            other => panic!("no Pong after Accept: {}", if other.is_err() { "timed out" } else { "link closed" }),
        }
    }

    // The host dies; the adapter keeps its link to us.
    drop(host.stdin.take());
    assert!(host.wait().expect("wait for the host").success());
    let died = Instant::now();

    let closed = tokio::time::timeout(NOTICE_WITHIN, async {
        loop {
            match link.rx.recv().await {
                None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            }
        }
    })
    .await;
    if closed.is_err() {
        // SAFETY: plain kill; the pid is the adapter's, not reused while it is still running.
        unsafe { libc::kill(adapter, libc::SIGKILL) };
        panic!("adapter {adapter} still connected {} s after its host died", NOTICE_WITHIN.as_secs());
    }
    eprintln!("adapter left {} ms after its host died", died.elapsed().as_millis());

    #[cfg(target_os = "linux")]
    {
        let status = tokio::task::spawn_blocking(move || {
            let mut status = 0;
            // SAFETY: waits for our reparented child; `status` is a valid out pointer.
            let r = unsafe { libc::waitpid(adapter, &mut status, 0) };
            assert_eq!(r, adapter, "waitpid: {}", std::io::Error::last_os_error());
            status
        })
        .await
        .unwrap();
        assert!(libc::WIFEXITED(status), "adapter did not exit normally: wait status {status:#x}");
        assert_eq!(libc::WEXITSTATUS(status), EXIT_ORPHANED);
    }
}
