//! The messages as an older app was built with: `messages.rs` without what was added since.
//!
//! One set of types serves every format: `prost` reads its attributes, the others go through serde.

use app_process::link::{Do, Say};
use serde::{Deserialize, Serialize};

pub const NAME: &str = "old";

/// From hadal to the app.
#[derive(Clone, PartialEq, prost::Message, Serialize, Deserialize)]
#[serde(default)]
pub struct ToApp {
    #[prost(oneof = "ToAppKind", tags = "1, 2")]
    pub kind: Option<ToAppKind>,
}

#[derive(Clone, PartialEq, prost::Oneof, Serialize, Deserialize)]
pub enum ToAppKind {
    #[prost(message, tag = "1")]
    Welcome(Welcome),
    #[prost(message, tag = "2")]
    Drag(Drag),
}

/// The shared memory for pixels, and slots the app may fill.
#[derive(Clone, PartialEq, prost::Message, Serialize, Deserialize)]
#[serde(default)]
pub struct Welcome {
    #[prost(string, tag = "1")]
    pub pool: String,
    #[prost(uint64, tag = "2")]
    pub slot_bytes: u64,
    #[prost(uint32, tag = "3")]
    pub slots: u32,
    #[prost(message, repeated, tag = "4")]
    pub free: Vec<Slot>,
}

/// The pointer moved with the button down.
#[derive(Clone, PartialEq, prost::Message, Serialize, Deserialize)]
#[serde(default)]
pub struct Drag {
    #[prost(uint64, tag = "1")]
    pub seq: u64,
    #[prost(float, tag = "2")]
    pub x: f32,
    #[prost(float, tag = "3")]
    pub y: f32,
    /// More slots to fill.
    #[prost(message, repeated, tag = "4")]
    pub free: Vec<Slot>,
}

#[derive(Clone, Copy, PartialEq, prost::Message, Serialize, Deserialize)]
#[serde(default)]
pub struct Slot {
    #[prost(uint32, tag = "1")]
    pub slot: u32,
    #[prost(uint32, tag = "2")]
    pub generation: u32,
}

/// From the app to hadal.
#[derive(Clone, PartialEq, prost::Message, Serialize, Deserialize)]
#[serde(default)]
pub struct ToHost {
    #[prost(oneof = "ToHostKind", tags = "1, 2, 3, 4")]
    pub kind: Option<ToHostKind>,
}

#[derive(Clone, PartialEq, prost::Oneof, Serialize, Deserialize)]
pub enum ToHostKind {
    #[prost(message, tag = "1")]
    Hello(Hello),
    #[prost(message, tag = "2")]
    Opened(Opened),
    #[prost(message, tag = "3")]
    Picture(Picture),
    #[prost(message, tag = "4")]
    Failed(Failed),
}

#[derive(Clone, PartialEq, prost::Message, Serialize, Deserialize)]
#[serde(default)]
pub struct Hello {
    #[prost(string, tag = "1")]
    pub app: String,
}

#[derive(Clone, PartialEq, prost::Message, Serialize, Deserialize)]
#[serde(default)]
pub struct Opened {
    #[prost(uint32, tag = "1")]
    pub width: u32,
    #[prost(uint32, tag = "2")]
    pub height: u32,
    /// The process the app's engine runs in, 0 if it does not say.
    #[prost(uint32, tag = "3")]
    pub engine: u32,
}

/// The tiles that changed, answering the drag `seq` (0 for the picture on opening).
#[derive(Clone, PartialEq, prost::Message, Serialize, Deserialize)]
#[serde(default)]
pub struct Picture {
    #[prost(uint64, tag = "1")]
    pub seq: u64,
    #[prost(message, repeated, tag = "2")]
    pub tiles: Vec<Tile>,
}

#[derive(Clone, PartialEq, prost::Message, Serialize, Deserialize)]
#[serde(default)]
pub struct Tile {
    #[prost(uint32, tag = "1")]
    pub x: u32,
    #[prost(uint32, tag = "2")]
    pub y: u32,
    #[prost(message, optional, tag = "3")]
    pub at: Option<Slot>,
}

#[derive(Clone, PartialEq, prost::Message, Serialize, Deserialize)]
#[serde(default)]
pub struct Failed {
    #[prost(string, tag = "1")]
    pub why: String,
}

impl From<ToApp> for Do {
    fn from(m: ToApp) -> Do {
        let slots = |free: Vec<Slot>| free.into_iter().map(|s| (s.slot, s.generation)).collect();
        match m.kind {
            Some(ToAppKind::Welcome(w)) => Do::Welcome { pool: w.pool, slot_bytes: w.slot_bytes, slots: w.slots, free: slots(w.free) },
            Some(ToAppKind::Drag(d)) => Do::Drag { seq: d.seq, x: d.x, y: d.y, pressure: 1.0, free: slots(d.free) },
            None => Do::Unknown,
        }
    }
}

impl From<Say> for ToHost {
    fn from(s: Say) -> ToHost {
        let kind = match s {
            Say::Hello { app } => ToHostKind::Hello(Hello { app }),
            Say::Opened { width, height, engine } => ToHostKind::Opened(Opened { width, height, engine }),
            Say::Picture { seq, tiles } => {
                let tile = |(x, y, (slot, generation))| Tile { x, y, at: Some(Slot { slot, generation }) };
                ToHostKind::Picture(Picture { seq, tiles: tiles.into_iter().map(tile).collect() })
            }
            Say::Failed(why) => ToHostKind::Failed(Failed { why }),
        };
        ToHost { kind: Some(kind) }
    }
}
