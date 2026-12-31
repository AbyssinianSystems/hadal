// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The two halves of a program's connection on Unix: a plain blocking socket. Going through the runtime
//! would wake one of its threads for each message, and that one the reader, which every move of a brush pays.

use crate::link::TokioStream;
use crate::runtime::SharedRuntime;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;

/// What the other side says. The end comes when it closes the connection or ends, or when this side has
/// dropped its [`Writing`].
pub struct Reading(UnixStream);

impl Read for Reading {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        // A program that was killed.
        self.0.read(buf).or_else(|e| match e.kind() {
            io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset => Ok(0),
            _ => Err(e),
        })
    }
}

/// To the other side. Dropping it closes the connection.
pub struct Writing(UnixStream);

impl Write for Writing {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        // Ends the reading here too, also when a thread waits in it. It fails if the other side is gone.
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

pub(crate) fn halves(stream: TokioStream, _: SharedRuntime) -> io::Result<(Reading, Writing)> {
    let TokioStream::UdSocket(stream) = stream;
    // The runtime lets go of it.
    let stream = UnixStream::from(OwnedFd::try_from(stream)?);
    stream.set_nonblocking(false)?;
    Ok((Reading(stream.try_clone()?), Writing(stream)))
}
