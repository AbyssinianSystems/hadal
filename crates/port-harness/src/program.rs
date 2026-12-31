// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Programs that are no adapters, such as Hadal's apps (ADR-062): started like adapters, so that they end
//! when their host does, however it ends. They are not sandboxed: they keep the host's environment and
//! working dir and have no limits.
//!
//! The host starts one with [`start`], which tells it the name of a local socket. The program calls
//! [`join`]. Both get a connection as a [`Reading`] and a [`Writing`] half that block, and say over it what they
//! like. A side closes the connection by dropping its writing half, although another thread waits for
//! something to read from the other: that thread and the other side both read the end. (Nothing is closed while
//! the reading half is neither read from nor dropped.)

use crate::link::{self, TokioListener, TokioStream, to_name};
use crate::pool::{HostPool, PoolSpec};
use crate::runtime::SharedRuntime;
use crate::supervisor::spawn::{SpawnSpec, Spawned, spawn};
use interprocess::local_socket::ListenerOptions;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;

/// The argument in front of the socket's name.
pub const CONNECT: &str = "--connect";

/// A program this process started. Dropping it kills the program, and on Windows all that it started.
/// On Linux its adapters end with it by themselves, and on macOS a moment later.
pub struct Program {
    pid: u32,
    /// `None` once it is over.
    running: Mutex<Option<Spawned>>,
    rt: SharedRuntime,
}

/// What [`start`] gives.
pub struct Started {
    pub program: Program,
    /// The pool, as the program has to open it.
    pub pool: PoolSpec,
    pub from: Reading,
    pub to: Writing,
}

/// Starts `program` with the arguments `--connect NAME` and waits up to `within` for it to [`join`]. No other
/// process can take its place. `label` is for the log.
pub fn start(label: &str, program: &Path, pool: &HostPool, within: Duration) -> Result<Started, String> {
    let rt = SharedRuntime::get().map_err(|e| format!("cannot start a runtime: {e}"))?;
    let name = link::socket_name("hadal", label);
    #[cfg(all(unix, not(target_os = "linux")))]
    let (pool_fd, pool) = {
        let (fd, spec) = pool.inherit();
        (Some(fd), spec)
    };
    #[cfg(any(windows, target_os = "linux"))]
    let (pool_fd, pool) = (None, pool.spec());
    let spec = SpawnSpec {
        label: label.into(),
        prefix: "hadal".into(),
        program: program.into(),
        args: vec![CONNECT.into(), name.clone()],
        memory_mb: 0,
        processes: 0,
        declared_network: false,
        declared_folders: vec![],
        grant_channel: false,
        pool_fd,
        sandboxed: false,
    };
    let (spawned, stream) = rt.wait(async {
        let bind = |e: String| format!("cannot open the socket {name}: {e}");
        let socket = to_name(&name).map_err(|e| bind(e.to_string()))?;
        let listener = ListenerOptions::new().name(socket).create_tokio().map_err(|e| bind(e.to_string()))?;
        let mut spawned = spawn(&spec).map_err(|e| format!("cannot start {}: {e}", spec.program.display()))?;
        let pid = spawned.pid();
        let joined = tokio::select! {
            r = tokio::time::timeout(within, accept(&listener, pid)) => match r {
                Ok(Ok(stream)) => Ok(stream),
                Ok(Err(e)) => Err(format!("its connection failed: {e}")),
                Err(_) => Err(format!("it did not connect within {} s", within.as_secs_f32())),
            },
            status = spawned.child.wait() => Err(ended(status)),
        };
        match joined {
            Ok(stream) => Ok((spawned, stream)),
            Err(why) => {
                spawned.kill().await;
                Err(why)
            }
        }
    })?;
    let (from, to) = halves(stream, rt.clone());
    Ok(Started { program: Program { pid: spawned.pid(), running: Mutex::new(Some(spawned)), rt }, pool, from, to })
}

/// The connection of the process `pid`. Any other is refused before it sees a byte.
async fn accept(listener: &TokioListener, pid: u32) -> io::Result<TokioStream> {
    use interprocess::local_socket::traits::tokio::Listener as _;
    loop {
        let stream = listener.accept().await?;
        match link::peer_pid(&stream) {
            Ok(p) if p == pid => return Ok(stream),
            Ok(p) => tracing::warn!(peer = p, "refused a connection from a process that is not the program"),
            Err(e) => tracing::warn!("refused a connection whose process is unknown: {e}"),
        }
    }
}

fn ended(status: io::Result<std::process::ExitStatus>) -> String {
    match status {
        Ok(status) => format!("it ended ({status})"),
        Err(e) => format!("it ended: {e}"),
    }
}

impl Program {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Waits up to `within` for the program to end by itself, and kills it if it does not. How it ended, if
    /// that was by itself. Later calls do nothing.
    pub fn end(&self, within: Duration) -> Option<String> {
        let mut spawned = self.running.lock().unwrap_or_else(PoisonError::into_inner).take()?;
        self.rt.wait(async move {
            let by_itself = tokio::time::timeout(within, spawned.child.wait()).await.ok().map(ended);
            // On Windows also what it left running.
            spawned.kill().await;
            by_itself
        })
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        self.end(Duration::ZERO);
    }
}

/// What the other side says. The end comes when it closes the connection or ends, or when this side has
/// dropped its [`Writing`].
pub struct Reading {
    stream: Arc<TokioStream>,
    closed: watch::Receiver<()>,
    rt: SharedRuntime,
}

impl Read for Reading {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let (mut stream, closed) = (&*self.stream, &mut self.closed);
        let read = self.rt.wait(async {
            tokio::select! {
                biased;
                r = stream.read(buf) => r,
                _ = closed.changed() => Ok(0),
            }
        });
        // A program that was killed.
        read.or_else(|e| match e.kind() {
            io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset => Ok(0),
            _ => Err(e),
        })
    }
}

/// To the other side. Dropping it closes the connection.
pub struct Writing {
    stream: Arc<TokioStream>,
    /// Dropped with this: the other half stops waiting and lets go of the stream.
    _open: watch::Sender<()>,
    rt: SharedRuntime,
}

impl Write for Writing {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.rt.wait((&*self.stream).write(buf))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// In a program that was started with `--connect NAME`: connects to its host. From here on the program ends
/// when the host does, also on macOS, which has nothing of its own for that.
pub fn join(name: &str) -> io::Result<(Reading, Writing)> {
    use interprocess::local_socket::traits::tokio::Stream as _;
    #[cfg(all(unix, not(target_os = "linux")))]
    crate::adapter::watch_parent(std::os::unix::process::parent_id()).map_err(io::Error::other)?;
    let rt = SharedRuntime::get()?;
    let name = to_name(name).map_err(|e| io::Error::other(e.to_string()))?;
    let stream = rt.wait(TokioStream::connect(name))?;
    Ok(halves(stream, rt))
}

/// One thread may read while others write. On Windows that takes a stream that never blocks, as tokio's.
fn halves(stream: TokioStream, rt: SharedRuntime) -> (Reading, Writing) {
    let (stream, (open, closed)) = (Arc::new(stream), watch::channel(()));
    (Reading { stream: stream.clone(), closed, rt: rt.clone() }, Writing { stream, _open: open, rt })
}
