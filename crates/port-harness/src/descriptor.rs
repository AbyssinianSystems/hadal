// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a port is: names, versions, message types and per-request policy.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::fmt::Debug;
use std::time::Duration;

/// Semver for ports. The host rejects an adapter whose major differs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

/// Priority lane (3.3). Interactive jumps the adapter's queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Schema)]
pub enum Lane {
    Interactive,
    Background,
    Batch,
}

/// How the host decides an operation is stuck (3.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Liveness {
    /// Lost if no reply within this time.
    Deadline(Duration),
    /// Batch work: lost if no progress event within this interval.
    Watchdog(Duration),
}

/// Longest allowed [`PortDescriptor::RESOURCE_PREFIX`]: `/` + prefix + `-` + a 10 digit pid + `-`
/// + a 10 digit counter is 31 bytes at 8.
pub const MAX_PREFIX_LEN: usize = 8;

/// Whether `p` is a valid resource prefix (see [`PortDescriptor::RESOURCE_PREFIX`]).
pub const fn valid_prefix(p: &str) -> bool {
    let b = p.as_bytes();
    if b.is_empty() || b.len() > MAX_PREFIX_LEN || !b[0].is_ascii_alphabetic() {
        return false;
    }
    let mut i = 0;
    while i < b.len() {
        if !(b[i].is_ascii_alphanumeric() || b[i] == b'-') {
            return false;
        }
        i += 1;
    }
    true
}

/// A port: implemented once per domain, on a marker type, in `abyss-hadal-port-<domain>`.
pub trait PortDescriptor: Send + Sync + 'static {
    const NAME: &'static str;
    /// Names the OS resources this port creates (adapter temp dirs, sockets, sandbox profiles),
    /// so the harness itself carries no product name. The suite's ports use `"hadal"`. At most
    /// [`MAX_PREFIX_LEN`] bytes of ASCII letters, digits and `-`, starting with a letter; a
    /// bad value fails to compile where the port is used. The limit keeps `/<prefix>-<pid>-<n>`
    /// inside macOS's 31 byte POSIX shared memory name limit.
    const RESOURCE_PREFIX: &'static str;
    const VERSION: Version;
    /// Constants host and adapter must agree on that the message types do not show: tile size,
    /// limits, file magic. Part of [`schema_hash`](crate::wire::schema_hash) with the message
    /// types, so a change refuses old adapter binaries. The compiler cannot tell when one is
    /// missing: add each such constant here. A change of meaning alone needs a new major
    /// in [`Self::VERSION`].
    const WIRE_CONSTS: &'static [u64];

    /// `Schema` (derive it next to `Serialize`) feeds the schema hash. The derive ignores serde
    /// attributes other than `rename`, so message types must not use `skip`, `with` and the like.
    type Request: Schema + Serialize + DeserializeOwned + Clone + Debug + Send + Sync + 'static;
    type Reply: Schema + Serialize + DeserializeOwned + Clone + Debug + Send + Sync + 'static;
    /// Port-specific one-way events (besides progress).
    type Event: Schema + Serialize + DeserializeOwned + Clone + Debug + Send + Sync + 'static;

    fn lane(req: &Self::Request) -> Lane;
    fn liveness(req: &Self::Request) -> Liveness;
    /// Safe to retry once after a restart.
    fn idempotent(req: &Self::Request) -> bool;
    /// Requests with the same key supersede queued ones (slider previews). `None`: never.
    fn coalesce_key(req: &Self::Request) -> Option<u64>;
}

/// FNV-1a, 64 bit.
pub const fn fnv1a64(bytes: &[u8]) -> u64 {
    fnv1a64_from(0xcbf2_9ce4_8422_2325, bytes)
}

/// Carries on an FNV-1a hash from state `h`.
pub(crate) const fn fnv1a64_from(mut h: u64, bytes: &[u8]) -> u64 {
    let mut i = 0;
    while i < bytes.len() {
        h ^= bytes[i] as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
        i += 1;
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_rules() {
        assert!(valid_prefix("hadal"));
        assert!(valid_prefix("a-b9"));
        assert!(valid_prefix("abcdefgh"), "8 bytes");
        assert!(!valid_prefix(""));
        assert!(!valid_prefix("toolongpx"), "9 bytes");
        assert!(!valid_prefix("1abc"), "must start with a letter");
        assert!(!valid_prefix("a/b"));
        assert!(!valid_prefix("a.b"));
        assert!(!valid_prefix("a b"));
    }

    #[test]
    fn longest_prefix_fits_a_macos_shm_name() {
        let name = format!("/{}-{}-{}", "x".repeat(MAX_PREFIX_LEN), u32::MAX, u32::MAX);
        assert!(name.len() <= 31, "{name}");
    }
}
