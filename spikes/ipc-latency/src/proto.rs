//! Wire messages, framing and the transport abstraction.

use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::sync::mpsc;

pub const MAGIC: [u8; 4] = *b"ABYS";
pub const PROTO: u32 = 1;
pub const TILE_BYTES: usize = 256 * 256 * 8; // 256x256 RGBA16F = 512 KiB

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum Msg {
    Hello { proto: u32, pid: u32 },
    Ping { seq: u64 },
    Pong { seq: u64 },
    /// Write a pattern into these pool slots, then spin `work_us` to simulate engine compute.
    Tiles { id: u64, slots: Vec<u32>, work_us: u32 },
    TilesDone { id: u64, checksum: u64 },
    Preview { id: u64, view: u32, work_ms: u32 },
    PreviewDone { id: u64 },
    Configure { coalesce: bool },
    /// Block the worker thread inside a "C call" for `ms`.
    HangWorker { ms: u32 },
    /// Map one slot read-only and write to it. Should fault.
    WriteReadOnly { slot: u32 },
    /// Open region `name` and map `count` read-only views of `view_bytes` each.
    MapMany { name: String, count: u32, view_bytes: u32 },
    MapManyDone { mapped: u32, map_us: u64, unmap_us: u64, err: Option<String> },
    Bye,
    /// Host-side only: the connection closed.
    Lost,
}

pub trait Tx: Send {
    fn send(&mut self, m: &Msg) -> io::Result<()>;
}
pub trait Rx: Send {
    fn recv(&mut self) -> io::Result<Msg>;
}

/// Length-prefixed postcard frames over any byte stream.
pub struct FrameTx<W: Write + Send>(pub W);
pub struct FrameRx<R: Read + Send>(pub R, pub Vec<u8>);

impl<W: Write + Send> Tx for FrameTx<W> {
    fn send(&mut self, m: &Msg) -> io::Result<()> {
        let body = postcard::to_stdvec(m).map_err(io::Error::other)?;
        let mut frame = Vec::with_capacity(4 + body.len());
        frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
        frame.extend_from_slice(&body);
        self.0.write_all(&frame)?;
        self.0.flush()
    }
}

impl<R: Read + Send> Rx for FrameRx<R> {
    fn recv(&mut self) -> io::Result<Msg> {
        let mut len = [0u8; 4];
        self.0.read_exact(&mut len)?;
        let n = u32::from_le_bytes(len) as usize;
        self.1.resize(n, 0);
        self.0.read_exact(&mut self.1)?;
        postcard::from_bytes(&self.1).map_err(io::Error::other)
    }
}

/// Preamble: magic and protocol version before any postcard frame (design doc 3.10).
pub fn write_preamble(w: &mut impl Write) -> io::Result<()> {
    w.write_all(&MAGIC)?;
    w.write_all(&PROTO.to_le_bytes())?;
    w.flush()
}

pub fn read_preamble(r: &mut impl Read) -> io::Result<()> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    if b[..4] != MAGIC || u32::from_le_bytes(b[4..].try_into().unwrap()) != PROTO {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "bad preamble"));
    }
    Ok(())
}

/// In-process transport: the same messages through channels, no serialization.
pub struct ChanTx(pub mpsc::Sender<Msg>);
pub struct ChanRx(pub mpsc::Receiver<Msg>);

impl Tx for ChanTx {
    fn send(&mut self, m: &Msg) -> io::Result<()> {
        self.0.send(m.clone()).map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))
    }
}
impl Rx for ChanRx {
    fn recv(&mut self) -> io::Result<Msg> {
        self.0.recv().map_err(|_| io::Error::from(io::ErrorKind::UnexpectedEof))
    }
}
