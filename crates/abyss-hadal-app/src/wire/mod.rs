// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The interface between Hadal and an app that is a program of its own (ADR-062), over any two-way
//! connection: [`connect`] is Hadal's end and gives a [`Link`](crate::Link), [`serve`] is the app's end and
//! puts one behind it. `docs/design-app-interface.md` describes it.
//!
//! Hadal ends the connection by dropping what it writes to, so that must close it: a pipe does, and so does
//! `port_harness::program`. Half of a cloned socket does not.
//!
//! A frame is the length of a message as 4 bytes, the lowest first, and the message as protobuf. Pixels
//! go through shared memory only.

mod convert;
mod host;
mod images;
pub mod messages;
mod serve;

pub(crate) use convert::manifest as read_manifest;
pub use host::connect;
pub(crate) use host::{NoApp, Remote, Settings, connect_as, pool};
pub(crate) use images::FarImages;
pub use serve::serve;

use std::fmt;
use std::io::{self, Read, Write};

/// A version of the interface. It is not Hadal's own version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Version {
    /// Something was changed or removed.
    pub major: u32,
    /// Something was added.
    pub minor: u32,
}

/// The version of [`messages`].
pub const VERSION: Version = Version { major: 1, minor: 4 };

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// Whether a Hadal that speaks version `hadal` can work with an app that speaks `app`: the same major version
/// or the one before it. Otherwise the reason, for the user. `hadal_is` and `app_is` name the two programs,
/// with their own versions.
pub fn settle(hadal: Version, hadal_is: &str, app: Version, app_is: &str) -> Result<(), String> {
    if app.major != 0 && (app.major == hadal.major || app.major + 1 == hadal.major) {
        return Ok(());
    }
    let update = if app.major > hadal.major { "Hadal" } else { "the app" };
    Err(format!("{app_is} speaks version {app} of the app interface and {hadal_is} speaks version {hadal}. Update {update}."))
}

/// The longest message. Nothing sensible comes near it.
const MAX_MESSAGE: usize = 64 << 20;

/// Sends one message.
pub fn send(to: &mut dyn Write, message: &impl prost::Message) -> io::Result<()> {
    let len = message.encoded_len();
    if len > MAX_MESSAGE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("a message of {len} bytes is too long")));
    }
    let mut frame = Vec::with_capacity(len + 4);
    frame.extend((len as u32).to_le_bytes());
    message.encode(&mut frame).expect("a Vec has room");
    to.write_all(&frame)?;
    to.flush()
}

/// The next message. An error also if it is too long or cannot be read. `None`: the other side closed the connection between two of them.
pub fn receive<M: prost::Message + Default>(from: &mut dyn Read) -> io::Result<Option<M>> {
    let mut len = [0; 4];
    match from.read(&mut len)? {
        0 => return Ok(None),
        n => from.read_exact(&mut len[n..])?,
    }
    let len = u32::from_le_bytes(len) as usize;
    let bad = |why: String| io::Error::new(io::ErrorKind::InvalidData, why);
    if len > MAX_MESSAGE {
        return Err(bad(format!("a message of {len} bytes is too long")));
    }
    let mut body = vec![0; len];
    from.read_exact(&mut body)?;
    M::decode(&body[..]).map(Some).map_err(|e| bad(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_and_the_previous_major_version_work() {
        let v = |major, minor| Version { major, minor };
        let settle = |hadal, app| settle(hadal, "Hadal 0.9.0", app, "Stub 2.1.0");
        for (hadal, app) in [(v(1, 0), v(1, 0)), (v(1, 0), v(1, 7)), (v(1, 7), v(1, 0)), (v(3, 0), v(2, 9))] {
            settle(hadal, app).unwrap();
        }
        for (hadal, app) in [(v(3, 4), v(1, 2)), (v(1, 0), v(2, 0)), (v(1, 0), v(0, 0))] {
            let why = settle(hadal, app).unwrap_err();
            for part in ["Hadal 0.9.0", "Stub 2.1.0", &hadal.to_string(), &app.to_string()] {
                assert!(why.contains(part), "{why}");
            }
        }
        assert!(settle(v(1, 0), v(2, 0)).unwrap_err().ends_with("Update Hadal."));
        assert!(settle(v(3, 0), v(1, 0)).unwrap_err().ends_with("Update the app."));
    }

    #[test]
    fn a_frame_that_is_cut_off_or_too_long_is_an_error() {
        let mut sent = vec![];
        send(&mut sent, &messages::Failed { why: "no".into() }).unwrap();
        let read = |mut bytes: &[u8]| receive::<messages::Failed>(&mut bytes);
        assert_eq!(read(&sent).unwrap().unwrap().why, "no");
        assert!(read(&[]).unwrap().is_none());
        assert!(read(&sent[..2]).is_err() && read(&sent[..sent.len() - 1]).is_err());
        assert!(read(&u32::MAX.to_le_bytes()).unwrap_err().to_string().contains("too long"));
    }
}
