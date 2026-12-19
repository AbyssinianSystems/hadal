// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Local IPC to a headless shell (`hadal serve`): the wire format and the client. The server
//! loop lives in the `hadal` binary; the workflow orchestrator and scripts are clients.
//!
//! Line based, so any language can speak it:
//! - request: `cwd <client folder>` (optional), then command-file text, then a line holding
//!   only `.`;
//! - response: `ok` or `error`, then one line per command (as `hadal run` prints), then `.`;
//! - a content line starting with `.` is sent with one extra `.` (dot-stuffing, as in SMTP).
//!
//! Sockets are named pipes on Windows, abstract Unix sockets on Linux and socket files under
//! `/tmp` on macOS (`interprocess`'s namespaced names).

use interprocess::local_socket::{GenericNamespaced, Name, Stream, prelude::*};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;

/// Socket name `hadal serve` uses when given none.
pub const DEFAULT_NAME: &str = "hadal-shell";

pub fn name(n: &str) -> std::io::Result<Name<'_>> {
    n.to_ns_name::<GenericNamespaced>()
}

/// Writes `lines` as one message: dot-stuffed, then the `.` terminator.
pub fn write_message(w: &mut impl Write, lines: &[String]) -> std::io::Result<()> {
    let mut out = String::new();
    for l in lines.iter().flat_map(|l| l.split('\n')) {
        if l.starts_with('.') {
            out.push('.');
        }
        out.push_str(l.trim_end_matches('\r'));
        out.push('\n');
    }
    out.push_str(".\n");
    w.write_all(out.as_bytes())?;
    w.flush()
}

/// Reads one message. `Ok(None)` at a clean end of stream before any line.
pub fn read_message(r: &mut impl BufRead) -> std::io::Result<Option<Vec<String>>> {
    let mut lines = vec![];
    loop {
        let mut l = String::new();
        if r.read_line(&mut l)? == 0 {
            return if lines.is_empty() { Ok(None) } else { Err(std::io::ErrorKind::UnexpectedEof.into()) };
        }
        let l = l.trim_end_matches(['\n', '\r']);
        if l == "." {
            return Ok(Some(lines));
        }
        lines.push(l.strip_prefix('.').unwrap_or(l).to_string());
    }
}

/// A request's text as message lines: the `cwd` line, then the commands.
pub fn request_lines(base: Option<&Path>, text: &str) -> Vec<String> {
    let mut lines: Vec<String> = base.map(|d| format!("cwd {}", d.display())).into_iter().collect();
    lines.extend(text.lines().map(str::to_string));
    lines
}

/// Splits a request into its base folder and command text.
pub fn split_request(lines: Vec<String>) -> (Option<std::path::PathBuf>, String) {
    let mut it = lines.into_iter().peekable();
    let base = it.peek().and_then(|l| l.strip_prefix("cwd ")).map(std::path::PathBuf::from);
    if base.is_some() {
        it.next();
    }
    (base, it.collect::<Vec<_>>().join("\n"))
}

/// One connection to a serving shell. Requests on it run in order.
pub struct Client {
    conn: Stream,
}

impl Client {
    pub fn connect(socket: &str) -> std::io::Result<Client> {
        Ok(Client { conn: Stream::connect(name(socket)?)? })
    }

    /// Sends command text; returns whether every command succeeded, and the log lines.
    pub fn request(&mut self, base: Option<&Path>, text: &str) -> std::io::Result<(bool, Vec<String>)> {
        write_message(&mut &self.conn, &request_lines(base, text))?;
        let mut r = BufReader::new(&self.conn);
        let mut resp = read_message(&mut r)?.ok_or(std::io::ErrorKind::UnexpectedEof)?;
        if resp.is_empty() {
            return Err(std::io::Error::other("empty response"));
        }
        let status = resp.remove(0);
        Ok((status == "ok", resp))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip_with_dot_stuffing() {
        let lines: Vec<String> = ["a", ".", "..x", "", "command \"x\" {"].map(String::from).to_vec();
        let mut buf = vec![];
        write_message(&mut buf, &lines).unwrap();
        assert!(String::from_utf8(buf.clone()).unwrap().ends_with("\n.\n"));
        let mut r = std::io::Cursor::new(buf);
        assert_eq!(read_message(&mut r).unwrap(), Some(lines));
        assert_eq!(read_message(&mut r).unwrap(), None);
    }

    #[test]
    fn a_cut_message_is_an_error() {
        let mut r = std::io::Cursor::new(b"cwd x\ncommand".to_vec());
        assert!(read_message(&mut r).is_err());
    }

    #[test]
    fn requests_carry_the_base_folder() {
        let lines = request_lines(Some(Path::new("/w")), "a\nb");
        assert_eq!(split_request(lines), (Some("/w".into()), "a\nb".to_string()));
        assert_eq!(split_request(request_lines(None, "a")), (None, "a".to_string()));
    }
}
