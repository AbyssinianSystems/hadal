// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Frames, the handshake and the byte codec (3.2, 3.10).
//!
//! On a socket, each side first writes a 16-byte preamble: [`MAGIC`], [`WIRE_VERSION`] (u32 LE)
//! and the port's [`schema_hash`] (u64 LE). A mismatch closes the link with
//! [`LinkError::Preamble`](crate::LinkError::Preamble) before any frame is decoded. After it,
//! frames are length-prefixed (u32 LE) postcard. The adapter sends `Hello` first; the host
//! answers `Accept` or `Reject`.

use crate::descriptor::{Lane, PortDescriptor, Version, fnv1a64_from};
use crate::error::PortError;
use crate::pool::PoolSpec;
use postcard_schema::Schema;
use postcard_schema::key::hash::fnv1a64::hash_ty_path;
use serde::{Deserialize, Serialize};

pub const MAGIC: [u8; 4] = *b"HDLP";
/// 2: `Request::files` (file grants, archive issue #71).
///
/// Bump it when frames keep their shape but change meaning, or when the codec changes.
/// [`schema_hash`] catches changes of shape.
pub const WIRE_VERSION: u32 = 2;
pub const PREAMBLE_LEN: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Schema)]
pub struct RequestId(pub u64);

/// `(document, revision)` (2.1). Replies echo it; the host drops stale replies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Schema)]
pub struct Revision {
    pub doc: u64,
    pub rev: u64,
}

/// The adapter's handshake (3.2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct Hello {
    pub wire_version: u32,
    pub port: String,
    pub port_version: Version,
    pub adapter: String,
    pub adapter_version: String,
    pub engine: String,
    pub engine_version: String,
    /// SPDX id of the engine's licence.
    pub engine_licence: String,
    pub capabilities: Vec<String>,
    pub max_concurrency: u32,
    pub manifest_id: String,
    /// `fnv1a64` of the manifest file's bytes.
    pub manifest_hash: u64,
    pub pid: u32,
}

/// Progress or a port event, tagged with the request it belongs to.
#[derive(Clone, Debug, Serialize, Deserialize, Schema)]
#[serde(bound = "")]
#[postcard(bound = "")]
pub enum Event<P: PortDescriptor> {
    Progress { done: u64, total: u64 },
    Port(P::Event),
}

#[derive(Clone, Debug, Serialize, Deserialize, Schema)]
#[serde(bound = "")]
#[postcard(bound = "")]
pub enum Frame<P: PortDescriptor> {
    Hello(Hello),
    /// Handshake accepted. Carries the shared pool to open, if the port uses one.
    Accept {
        pool: Option<PoolSpec>,
    },
    Reject {
        reason: String,
    },
    Ping {
        seq: u64,
    },
    Pong {
        seq: u64,
    },
    Request {
        id: RequestId,
        lane: Lane,
        rev: Option<Revision>,
        body: P::Request,
        /// One grant token per file of the call, in order (`grant.rs`). Empty for most calls.
        files: Vec<u64>,
    },
    Reply {
        id: RequestId,
        rev: Option<Revision>,
        result: Result<P::Reply, PortError>,
    },
    Event {
        id: RequestId,
        event: Event<P>,
    },
    Cancel {
        id: RequestId,
    },
    /// Host asks the adapter to drain and exit.
    Shutdown,
    /// A request the adapter cannot understand. The conformance runner sends it; the adapter
    /// must answer `Reply { result: Err(InvalidRequest) }` and keep going. Last, so adding
    /// variants above never shifts its index.
    Unknown {
        id: RequestId,
    },
}

/// Hash of everything both sides must agree on to decode a port's frames, so a stale adapter
/// binary is refused before any frame is decoded. Computed at compile time from:
/// - the whole [`Frame<P>`] type: the port's messages, the harness's own frames and every type
///   inside them, wherever it is defined (`Lease`, `FileRef`, `PortError`). Field and variant
///   names, their order and their types count; type names, comments and code do not;
/// - the port's name and [`PortDescriptor::WIRE_CONSTS`].
pub const fn schema_hash<P: PortDescriptor>() -> u64 {
    let mut h = u64::from_le_bytes(hash_ty_path::<Frame<P>>(P::NAME));
    let mut i = 0;
    while i < P::WIRE_CONSTS.len() {
        h = fnv1a64_from(h, &P::WIRE_CONSTS[i].to_le_bytes());
        i += 1;
    }
    h
}

pub fn preamble<P: PortDescriptor>() -> [u8; PREAMBLE_LEN] {
    let mut b = [0u8; PREAMBLE_LEN];
    b[..4].copy_from_slice(&MAGIC);
    b[4..8].copy_from_slice(&WIRE_VERSION.to_le_bytes());
    b[8..].copy_from_slice(&const { schema_hash::<P>() }.to_le_bytes());
    b
}

/// Checks a received preamble against this build's.
pub fn check_preamble<P: PortDescriptor>(got: &[u8; PREAMBLE_LEN]) -> Result<(), String> {
    let want = preamble::<P>();
    if got[..4] != want[..4] {
        return Err("not a Hadal port connection (bad magic)".into());
    }
    if got[4..8] != want[4..8] {
        return Err(format!("wire version {} here, {} on the other side", WIRE_VERSION, u32::from_le_bytes(got[4..8].try_into().unwrap())));
    }
    if got[8..] != want[8..] {
        return Err(format!("{} message schema differs (stale adapter binary?)", P::NAME));
    }
    Ok(())
}

/// Largest frame body accepted from a socket. Pixels go through the pool, so control frames stay
/// small; this only stops a corrupt length prefix from allocating gigabytes.
pub const MAX_FRAME: usize = 16 * 1024 * 1024;

/// One frame to bytes: u32 LE length, then postcard. Slice 1.
pub fn encode<P: PortDescriptor>(frame: &Frame<P>) -> Result<Vec<u8>, String> {
    let mut out = postcard::to_extend(frame, vec![0u8; 4]).map_err(|e| e.to_string())?;
    let n = out.len() - 4;
    if n > MAX_FRAME {
        return Err(format!("frame of {n} bytes exceeds the {MAX_FRAME} byte limit"));
    }
    out[..4].copy_from_slice(&(n as u32).to_le_bytes());
    Ok(out)
}

/// The postcard body of one frame (length prefix already stripped). Trailing bytes are an
/// error: a body must hold exactly one frame. Slice 1.
pub fn decode<P: PortDescriptor>(body: &[u8]) -> Result<Frame<P>, String> {
    let (frame, rest) = postcard::take_from_bytes(body).map_err(|e| e.to_string())?;
    if !rest.is_empty() {
        return Err(format!("{} trailing bytes after frame", rest.len()));
    }
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::descriptor::Liveness;
    use crate::pool::Lease;
    use std::marker::PhantomData;

    /// A port whose only variable parts are its request type and one constant.
    struct Port<R, const C: u64 = 0>(PhantomData<fn() -> R>);

    impl<R, const C: u64> PortDescriptor for Port<R, C>
    where
        R: Schema + Serialize + serde::de::DeserializeOwned + Clone + std::fmt::Debug + Send + Sync + 'static,
    {
        const NAME: &'static str = "test";
        const RESOURCE_PREFIX: &'static str = "test";
        const VERSION: Version = Version { major: 1, minor: 0, patch: 0 };
        const WIRE_CONSTS: &'static [u64] = &[C];
        type Request = R;
        type Reply = ();
        type Event = ();
        fn lane(_: &R) -> Lane {
            Lane::Interactive
        }
        fn liveness(_: &R) -> Liveness {
            Liveness::Deadline(std::time::Duration::from_secs(1))
        }
        fn idempotent(_: &R) -> bool {
            true
        }
        fn coalesce_key(_: &R) -> Option<u64> {
            None
        }
    }

    /// Each module holds a `Req` that differs from `base` in one way.
    macro_rules! req {
        ($name:ident, $($body:tt)*) => {
            mod $name {
                use super::*;
                #[derive(Clone, Debug, Serialize, Deserialize, Schema)]
                pub struct Req $($body)*
            }
        };
    }
    req!(base, { pub x: u32, pub y: u32, pub out: Lease });
    req!(documented, {
        /// A comment changes nothing on the wire.
        pub x: u32, pub y: u32, pub out: Lease
    });
    req!(swapped, { pub y: u32, pub x: u32, pub out: Lease });
    req!(widened, { pub x: u32, pub y: u64, pub out: Lease });

    /// `Lease` as another build of the harness might have it.
    mod other_lease {
        use super::*;
        #[derive(Clone, Debug, Serialize, Deserialize, Schema)]
        pub struct Lease {
            pub slot: u32,
            pub generation: u64,
            pub access: crate::pool::Access,
        }
        #[derive(Clone, Debug, Serialize, Deserialize, Schema)]
        pub struct Req {
            pub x: u32,
            pub y: u32,
            pub out: Lease,
        }
    }

    #[test]
    fn schema_hash_follows_the_types_not_the_source() {
        let base = schema_hash::<Port<base::Req>>();
        assert_eq!(base, schema_hash::<Port<documented::Req>>(), "a comment");
        assert_ne!(base, schema_hash::<Port<swapped::Req>>(), "field order");
        assert_ne!(base, schema_hash::<Port<widened::Req>>(), "field type");
        assert_ne!(base, schema_hash::<Port<other_lease::Req>>(), "a type from another crate");
        assert_ne!(base, schema_hash::<Port<base::Req, 1>>(), "a constant");
    }

    /// The harness's own frames are in the hash, so a change to them needs no manual step.
    #[test]
    fn schema_hash_covers_the_harness_frames() {
        type P = Port<base::Req>;
        let messages_only = hash_ty_path::<(base::Req, (), ())>(P::NAME);
        let frames = hash_ty_path::<Frame<P>>(P::NAME);
        assert_ne!(messages_only, frames);
        let schema = format!("{:?}", <Frame<P> as Schema>::SCHEMA);
        for part in ["manifest_hash", "slot_bytes", "generation", "AdapterLost", "Progress"] {
            assert!(schema.contains(part), "{part} missing from the frame schema");
        }
    }
}
