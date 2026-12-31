// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The two halves of a program's connection on Windows. One thread may read while others write, which takes a
//! pipe that never blocks, as tokio's.

use crate::link::TokioStream;
use crate::runtime::SharedRuntime;
use std::io::{self, Read, Write};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;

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

pub(crate) fn halves(stream: TokioStream, rt: SharedRuntime) -> io::Result<(Reading, Writing)> {
    let (stream, (open, closed)) = (Arc::new(stream), watch::channel(()));
    Ok((Reading { stream: stream.clone(), closed, rt: rt.clone() }, Writing { stream, _open: open, rt }))
}
