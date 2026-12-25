//! Frames on a local socket, in any of the formats, and what both ends make of the messages.

use serde::{Serialize, de::DeserializeOwned};
use std::io::{self, Read, Write};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    /// What `port-harness` uses today, without its schema hash.
    Postcard,
    Json,
    MessagePack,
    Protobuf,
}

impl Format {
    pub const ALL: [Format; 4] = [Format::Postcard, Format::Json, Format::MessagePack, Format::Protobuf];

    pub fn name(self) -> &'static str {
        match self {
            Format::Postcard => "postcard",
            Format::Json => "json",
            Format::MessagePack => "messagepack",
            Format::Protobuf => "protobuf",
        }
    }

    pub fn from_name(name: &str) -> Option<Format> {
        Format::ALL.into_iter().find(|f| f.name() == name)
    }

    pub fn encode<M: Message>(self, m: &M) -> Vec<u8> {
        match self {
            Format::Postcard => postcard::to_stdvec(m).expect("encodes"),
            Format::Json => serde_json::to_vec(m).expect("encodes"),
            // With field names: without them it is as strict about fields as postcard.
            Format::MessagePack => rmp_serde::to_vec_named(m).expect("encodes"),
            Format::Protobuf => m.encode_to_vec(),
        }
    }

    pub fn decode<M: Message>(self, b: &[u8]) -> Result<M, String> {
        match self {
            // As `port-harness` does: a body holds exactly one message.
            Format::Postcard => match postcard::take_from_bytes(b) {
                Ok((m, [])) => Ok(m),
                Ok((_, rest)) => Err(format!("{} bytes too many", rest.len())),
                Err(e) => Err(e.to_string()),
            },
            Format::Json => serde_json::from_slice(b).map_err(|e| e.to_string()),
            Format::MessagePack => rmp_serde::from_slice(b).map_err(|e| e.to_string()),
            Format::Protobuf => M::decode(b).map_err(|e| e.to_string()),
        }
    }
}

pub trait Message: prost::Message + Default + Serialize + DeserializeOwned {}
impl<M: prost::Message + Default + Serialize + DeserializeOwned> Message for M {}

pub fn send(w: &mut impl Write, format: Format, m: &impl Message) -> io::Result<()> {
    let body = format.encode(m);
    let mut frame = Vec::with_capacity(body.len() + 4);
    frame.extend((body.len() as u32).to_le_bytes());
    frame.extend(body);
    w.write_all(&frame)?;
    w.flush()
}

/// The outer error is a broken link, the inner one a message this side cannot read.
pub fn recv<M: Message>(r: &mut impl Read, format: Format) -> io::Result<Result<M, String>> {
    let mut len = [0; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len);
    if len > 16 << 20 {
        return Err(io::Error::other(format!("a message of {len} bytes")));
    }
    let mut body = vec![0; len as usize];
    r.read_exact(&mut body)?;
    Ok(format.decode(&body))
}

/// A slot of the shared memory: its number and generation.
pub type SlotRef = (u32, u32);

/// What hadal asks, whichever messages the app was built with.
#[derive(Debug, PartialEq)]
pub enum Do {
    Welcome {
        pool: String,
        slot_bytes: u64,
        slots: u32,
        free: Vec<SlotRef>,
    },
    Drag {
        seq: u64,
        x: f32,
        y: f32,
        pressure: f32,
        free: Vec<SlotRef>,
    },
    Pause(bool),
    /// Readable, but not a message this side knows.
    Unknown,
}

/// What an app answers.
pub enum Say {
    Hello { app: String },
    Opened { width: u32, height: u32, engine: u32 },
    Picture { seq: u64, tiles: Vec<(u32, u32, SlotRef)> },
    Failed(String),
}
