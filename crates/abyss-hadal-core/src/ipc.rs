// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Local IPC to a headless shell (`hadal serve`): the wire format and the client. The server
//! loop lives in the `hadal` binary; the workflow orchestrator and scripts are clients.
//!
//! Line based, so any language can speak it. A message is some lines, then a line holding only
//! `.`; a content line starting with `.` is sent with one extra `.` (dot-stuffing, as in SMTP).
//! - Handshake (ADR-028), once per connection, client first: `hadal-ipc <version> <build id>`.
//!   The server answers with its own line in the same form. If the versions differ, both sides
//!   name both builds and the connection ends ([`Hello`]).
//! - Request: `cwd <client folder>` (optional), then command-file text.
//! - Response: one line of JSON, a [`Reply`] with one result per command that ran.
//! - A client that does not open with a handshake is answered `error` and a line saying why, the
//!   form replies had before there was a handshake, then dropped.
//!
//! Only the user who runs `hadal serve` can drive it:
//! - Unix (Linux, macOS): a socket file in a per-user folder (`$XDG_RUNTIME_DIR/hadal/`, or
//!   `<temp dir>/hadal-<uid>/` without it), created 0700 and refused if another user owns it;
//! - Windows: a named pipe whose DACL allows only the current user; remote clients are refused;
//! - both: each side checks that the peer runs as the same user ([`check_peer`]), so a client
//!   cannot reach a squatter's server either.
//!
//! Requests are capped at [`MAX_MESSAGE_BYTES`], responses at [`MAX_REPLY_BYTES`].

#![allow(unsafe_code)]

use crate::reply::Reply;
use interprocess::local_socket::{Listener, Stream};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;

/// Socket name `hadal serve` uses when given none.
pub const DEFAULT_NAME: &str = "hadal-shell";

/// The protocol version. Bumped when a client or server of the version before could misread a
/// message; a new field in a [`Reply`] is not such a change (readers ignore ones they do not know).
///
/// 2: command text pins command sets in a `hadal` block, and results carry no version (ADR-007).
pub const PROTOCOL_VERSION: u32 = 2;

/// Largest request the server reads, terminator included. Longer ones are an error.
pub const MAX_MESSAGE_BYTES: usize = 1 << 20;

/// Largest response a client reads. A result is longer than the shortest command that causes it,
/// so this is well above [`MAX_MESSAGE_BYTES`].
pub const MAX_REPLY_BYTES: usize = 16 << 20;

/// Checks a socket name: 1 to 64 of `A-Z a-z 0-9 - _ .`, not starting with `.`. Names are
/// not paths; where the socket lives is decided here.
pub fn check_name(n: &str) -> io::Result<()> {
    let ok = !n.is_empty()
        && n.len() <= 64
        && !n.starts_with('.')
        && n.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    if ok {
        Ok(())
    } else {
        Err(io::Error::new(io::ErrorKind::InvalidInput, format!("bad socket name {n:?}: use 1-64 of A-Z a-z 0-9 - _ .")))
    }
}

/// Starts listening on `n`. Fails if a live server already holds the name.
pub fn listen(n: &str) -> io::Result<Listener> {
    check_name(n)?;
    sys::listen(n)
}

/// Connects to the server on `n` and checks it runs as the same user.
pub fn connect(n: &str) -> io::Result<Stream> {
    check_name(n)?;
    let s = sys::connect(n)?;
    check_peer(&s)?;
    Ok(s)
}

/// Fails with `PermissionDenied` unless the other end of `s` runs as the current user.
pub fn check_peer(s: &Stream) -> io::Result<()> {
    if sys::same_user(s)? { Ok(()) } else { Err(io::Error::new(io::ErrorKind::PermissionDenied, "peer runs as another user")) }
}

/// The process id at the other end of `s`, when the platform reports it (Windows, Linux and
/// macOS do; some BSDs do not). For logs only: a pid can be reused once that process exits.
pub fn peer_pid(s: &Stream) -> Option<u32> {
    sys::peer_pid(s)
}

/// The socket file for `n` (Unix only): `<private dir>/<n>.sock`. Does not create anything.
#[cfg(unix)]
pub fn socket_path(n: &str) -> io::Result<std::path::PathBuf> {
    check_name(n)?;
    Ok(sys::socket_dir().join(format!("{n}.sock")))
}

#[cfg(unix)]
mod sys {
    use interprocess::local_socket::{GenericFilePath, Listener, ListenerOptions, Stream, prelude::*};
    use std::io;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    use std::path::{Path, PathBuf};

    fn euid() -> u32 {
        // SAFETY: geteuid has no preconditions and cannot fail.
        unsafe { libc::geteuid() }
    }

    /// `$XDG_RUNTIME_DIR/hadal` when that is set (Linux sessions), else `<temp>/hadal-<uid>`
    /// (macOS `$TMPDIR` is already per user).
    pub fn socket_dir() -> PathBuf {
        match std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
            Some(d) if d.is_absolute() => d.join("hadal"),
            _ => std::env::temp_dir().join(format!("hadal-{}", euid())),
        }
    }

    /// Creates `dir` 0700, or accepts an existing one only if it is a real folder we own; a
    /// folder of ours with looser bits is tightened.
    pub fn private_dir(dir: &Path) -> io::Result<()> {
        match std::fs::DirBuilder::new().mode(0o700).create(dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(io::Error::new(e.kind(), format!("{}: {e}", dir.display()))),
        }
        // lstat: a symlink planted by someone else is refused, not followed.
        let m = std::fs::symlink_metadata(dir)?;
        if !m.file_type().is_dir() || m.uid() != euid() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{} is not a folder owned by this user; refusing to use it", dir.display()),
            ));
        }
        if m.mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }

    fn path(n: &str) -> PathBuf {
        socket_dir().join(format!("{n}.sock"))
    }

    pub fn listen(n: &str) -> io::Result<Listener> {
        let dir = socket_dir();
        private_dir(&dir)?;
        let p = path(n);
        let create = || ListenerOptions::new().name(p.as_path().to_fs_name::<GenericFilePath>()?).create_sync();
        match create() {
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                // A file is there. A live server answers; a crashed one left a stale file,
                // which is safe to remove because the folder is ours alone.
                if Stream::connect(p.as_path().to_fs_name::<GenericFilePath>()?).is_ok() {
                    return Err(io::Error::new(io::ErrorKind::AddrInUse, format!("a server is already listening on {}", p.display())));
                }
                std::fs::remove_file(&p)?;
                create()
            }
            r => r,
        }
    }

    pub fn connect(n: &str) -> io::Result<Stream> {
        let p = path(n);
        Stream::connect(p.as_path().to_fs_name::<GenericFilePath>()?)
    }

    pub fn same_user(s: &Stream) -> io::Result<bool> {
        Ok(s.peer_creds()?.euid() == Some(euid()))
    }

    #[cfg(not(target_vendor = "apple"))]
    pub fn peer_pid(s: &Stream) -> Option<u32> {
        u32::try_from(s.peer_creds().ok()?.pid()?).ok()
    }

    /// `interprocess` reports no pid on macOS (`LOCAL_PEERCRED` has none), so ask for
    /// `LOCAL_PEERPID` directly.
    #[cfg(target_vendor = "apple")]
    pub fn peer_pid(s: &Stream) -> Option<u32> {
        use std::os::fd::{AsFd, AsRawFd};
        let Stream::UdSocket(s) = s;
        let mut pid: libc::pid_t = 0;
        let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
        // SAFETY: the fd is a live Unix socket borrowed from `s`; `pid` and `len` are valid for
        // writes and `len` holds `pid`'s size.
        let r = unsafe { libc::getsockopt(s.as_fd().as_raw_fd(), libc::SOL_LOCAL, libc::LOCAL_PEERPID, (&raw mut pid).cast(), &mut len) };
        if r == 0 { u32::try_from(pid).ok().filter(|&p| p != 0) } else { None }
    }
}

#[cfg(windows)]
mod sys {
    use interprocess::local_socket::{GenericNamespaced, Listener, ListenerOptions, Stream, prelude::*};
    use interprocess::os::windows::local_socket::ListenerOptionsExt;
    use interprocess::os::windows::security_descriptor::SecurityDescriptor;
    use std::io;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};

    /// A process token's `TOKEN_USER`, kept in an 8-byte aligned buffer.
    struct TokenUserBuf(Vec<u64>);

    impl TokenUserBuf {
        fn sid(&self) -> *mut core::ffi::c_void {
            // SAFETY: the buffer holds a TOKEN_USER written by GetTokenInformation and is
            // aligned for it; its SID pointer points into the same buffer.
            unsafe { (*(self.0.as_ptr() as *const TOKEN_USER)).User.Sid }
        }
    }

    /// The user of `process` (a handle with query rights).
    fn process_user(process: HANDLE) -> io::Result<TokenUserBuf> {
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: `process` is a valid process handle; `token` receives a handle we close.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut len = 0u32;
        // SAFETY: a size query with no buffer; fails with ERROR_INSUFFICIENT_BUFFER and sets len.
        unsafe { GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len) };
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        // SAFETY: `buf` holds at least `len` bytes; `token` is valid.
        let ok = unsafe { GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len) };
        let err = io::Error::last_os_error();
        // SAFETY: `token` came from OpenProcessToken and is not used again.
        unsafe { CloseHandle(token) };
        if ok == 0 { Err(err) } else { Ok(TokenUserBuf(buf)) }
    }

    fn current_user() -> io::Result<TokenUserBuf> {
        // SAFETY: GetCurrentProcess returns a pseudo handle that needs no closing.
        process_user(unsafe { GetCurrentProcess() })
    }

    /// `D:P(A;;GA;;;<our SID>)`: a protected DACL granting all access to this user only.
    fn owner_only() -> io::Result<SecurityDescriptor> {
        let me = current_user()?;
        let mut w: *mut u16 = std::ptr::null_mut();
        // SAFETY: `me.sid()` is a valid SID; `w` receives a LocalAlloc'd string we free.
        if unsafe { ConvertSidToStringSidW(me.sid(), &mut w) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `w` is NUL-terminated, from ConvertSidToStringSidW.
        let sid = unsafe { widestring::U16CStr::from_ptr_str(w) }.to_string_lossy();
        // SAFETY: `w` was allocated by the system with LocalAlloc and is not used again.
        unsafe { LocalFree(w.cast()) };
        let sddl = widestring::U16CString::from_str(format!("D:P(A;;GA;;;{sid})")).map_err(io::Error::other)?;
        SecurityDescriptor::deserialize(&sddl)
    }

    pub fn listen(n: &str) -> io::Result<Listener> {
        ListenerOptions::new().name(n.to_ns_name::<GenericNamespaced>()?).security_descriptor(owner_only()?).create_sync()
    }

    pub fn connect(n: &str) -> io::Result<Stream> {
        Stream::connect(n.to_ns_name::<GenericNamespaced>()?)
    }

    /// Named pipes report the client's pid (`GetNamedPipeClientProcessId`).
    pub fn peer_pid(s: &Stream) -> Option<u32> {
        s.peer_creds().ok()?.pid()
    }

    pub fn same_user(s: &Stream) -> io::Result<bool> {
        let pid = s.peer_creds()?.pid().ok_or_else(|| io::Error::other("peer process id unknown"))?;
        // SAFETY: plain call; a null handle is checked below.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        let peer = process_user(process);
        // SAFETY: `process` came from OpenProcess and is not used again.
        unsafe { CloseHandle(process) };
        let (peer, me) = (peer?, current_user()?);
        // SAFETY: both are valid SIDs held by live buffers.
        Ok(unsafe { EqualSid(peer.sid(), me.sid()) } != 0)
    }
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

/// Reads one message. `Ok(None)` at a clean end of stream before any line. A message over
/// [`MAX_MESSAGE_BYTES`] is an `InvalidData` error, and the stream is then out of step.
pub fn read_message(r: &mut impl BufRead) -> std::io::Result<Option<Vec<String>>> {
    read_capped(r, MAX_MESSAGE_BYTES)
}

fn read_capped(r: &mut impl BufRead, max: usize) -> std::io::Result<Option<Vec<String>>> {
    let mut lines = vec![];
    let mut used = 0;
    loop {
        let mut l = String::new();
        // One byte past the budget, so an over-long message is seen without reading it all.
        let n = r.by_ref().take((max - used + 1) as u64).read_line(&mut l)?;
        if n == 0 {
            return if lines.is_empty() { Ok(None) } else { Err(std::io::ErrorKind::UnexpectedEof.into()) };
        }
        used += n;
        if used > max {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("message over {max} bytes")));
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

/// The line each side opens a connection with: `hadal-ipc <version> <build id>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hello {
    pub version: u32,
    /// Which build is speaking, such as `0.1.0+794d155`. Free text without spaces: compared and
    /// shown, never parsed.
    pub build: String,
}

impl std::fmt::Display for Hello {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "hadal-ipc {} {}", self.version, self.build)
    }
}

impl Hello {
    /// This side's hello.
    pub fn new(build: &str) -> Hello {
        Hello { version: PROTOCOL_VERSION, build: build.to_string() }
    }

    /// Reads a handshake message. Fields after the build id are ignored, so a later version can
    /// add some and still be told apart by its number.
    fn parse(message: &[String]) -> Option<Hello> {
        let mut words = message.first()?.strip_prefix("hadal-ipc ")?.split_whitespace();
        Some(Hello { version: words.next()?.parse().ok()?, build: words.next()?.to_string() })
    }
}

/// The server's half of the handshake: reads the client's hello from `r` and answers on `w`.
/// `Ok(None)`: the client left without a word. An error means the client was refused and told
/// why; the caller drops the connection.
pub fn greet(r: &mut impl BufRead, w: &mut impl Write, build: &str) -> io::Result<Option<Hello>> {
    let refuse = |w: &mut dyn Write, why: String| {
        let _ = write_message(&mut &mut *w, &["error".into(), why.clone()]);
        io::Error::new(io::ErrorKind::InvalidData, why)
    };
    let message = match read_message(r) {
        Ok(Some(m)) => m,
        Ok(None) => return Ok(None),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => return Err(refuse(w, format!("request rejected: {e}"))),
        Err(e) => return Err(e),
    };
    let ours = Hello::new(build);
    let Some(theirs) = Hello::parse(&message) else {
        return Err(refuse(
            w,
            format!("request rejected: open the connection with `hadal-ipc {PROTOCOL_VERSION} <build id>` (this is hadal {build})"),
        ));
    };
    write_message(w, &[ours.to_string()])?;
    if theirs.version != ours.version {
        return Err(io::Error::new(io::ErrorKind::InvalidData, mismatch("client", &theirs, &ours)));
    }
    Ok(Some(theirs))
}

/// `peer`: what the other side is, for the message.
fn mismatch(peer: &str, theirs: &Hello, ours: &Hello) -> String {
    format!(
        "the {peer} (build {}) speaks hadal-ipc {}, this build ({}) speaks hadal-ipc {}; use builds of the same version",
        theirs.build, theirs.version, ours.build, ours.version
    )
}

/// One connection to a serving shell. Requests on it run in order.
pub struct Client {
    conn: Stream,
    server: Hello,
}

impl Client {
    /// Connects and shakes hands. `build` is the caller's build id. Fails if the server speaks
    /// another version of the protocol, naming both builds.
    pub fn connect(socket: &str, build: &str) -> std::io::Result<Client> {
        let conn = connect(socket)?;
        let ours = Hello::new(build);
        write_message(&mut &conn, &[ours.to_string()])?;
        let answer = read_message(&mut BufReader::new(&conn))?.ok_or(io::ErrorKind::UnexpectedEof)?;
        let Some(server) = Hello::parse(&answer) else {
            // A shell from before the handshake ran our hello as command text and says so.
            let why = format!(
                "the shell does not speak hadal-ipc {PROTOCOL_VERSION}; use one from the same build as this program ({build}). It answered: {}",
                answer.join(" ")
            );
            return Err(io::Error::new(io::ErrorKind::InvalidData, why));
        };
        if server.version != ours.version {
            return Err(io::Error::new(io::ErrorKind::InvalidData, mismatch("shell", &server, &ours)));
        }
        Ok(Client { conn, server })
    }

    /// What the server said in the handshake.
    pub fn server(&self) -> &Hello {
        &self.server
    }

    /// Sends command text; returns the shell's answer.
    pub fn request(&mut self, base: Option<&Path>, text: &str) -> std::io::Result<Reply> {
        write_message(&mut &self.conn, &request_lines(base, text))?;
        let mut r = BufReader::new(&self.conn);
        let answer = read_capped(&mut r, MAX_REPLY_BYTES)?.ok_or(std::io::ErrorKind::UnexpectedEof)?;
        Reply::parse(&answer.join("\n")).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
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
    fn messages_are_capped() {
        // Exactly at the cap is fine; one byte more is refused.
        let body = "x".repeat(MAX_MESSAGE_BYTES - 3);
        let mut r = std::io::Cursor::new(format!("{body}\n.\n").into_bytes());
        assert_eq!(read_message(&mut r).unwrap().unwrap(), vec![body.clone()]);
        let mut r = std::io::Cursor::new(format!("{body}x\n.\n").into_bytes());
        assert_eq!(read_message(&mut r).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
        // Many short lines count too.
        let mut r = std::io::Cursor::new("a\n".repeat(MAX_MESSAGE_BYTES).into_bytes());
        assert_eq!(read_message(&mut r).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
    }

    /// The server's answer to `client`'s first message, and what the server made of it.
    fn greeted(client: &[&str]) -> (Vec<String>, io::Result<Option<Hello>>) {
        let (mut sent, mut answer) = (vec![], vec![]);
        write_message(&mut sent, &client.iter().map(|l| l.to_string()).collect::<Vec<_>>()).unwrap();
        let r = greet(&mut io::Cursor::new(sent), &mut answer, "0.1.0+server");
        (read_message(&mut io::Cursor::new(answer)).unwrap().unwrap(), r)
    }

    #[test]
    fn a_hello_of_the_same_version_is_answered_and_accepted() {
        let (answer, r) = greeted(&["hadal-ipc 2 0.1.0+client"]);
        assert_eq!(answer, ["hadal-ipc 2 0.1.0+server"]);
        assert_eq!(r.unwrap(), Some(Hello { version: 2, build: "0.1.0+client".into() }));
        // Leaving without a word is not an error.
        assert_eq!(greet(&mut io::Cursor::new(vec![]), &mut vec![], "b").unwrap(), None);
    }

    #[test]
    fn another_version_is_refused_and_still_told_ours() {
        // A later version may say more in its hello.
        let (answer, r) = greeted(&["hadal-ipc 1 0.9.0+client more", "and more"]);
        assert_eq!(answer, ["hadal-ipc 2 0.1.0+server"]);
        let e = r.unwrap_err().to_string();
        for want in ["0.9.0+client", "hadal-ipc 1", "0.1.0+server", "hadal-ipc 2"] {
            assert!(e.contains(want), "{want}: {e}");
        }
    }

    #[test]
    fn commands_without_a_hello_are_refused_in_the_old_reply_form() {
        for first in [&["cwd /w", "command \"app.quit\" {", "}"][..], &["hadal-ipc one x"], &["hadal-ipc 2"], &[]] {
            let (answer, r) = greeted(first);
            assert_eq!(answer[0], "error", "{first:?}");
            assert!(answer[1].contains("hadal-ipc 2 <build id>") && r.is_err(), "{first:?}: {answer:?}");
        }
    }

    #[test]
    fn names_are_checked() {
        for ok in ["hadal-shell", "tide-0123abcd-0", "a.b_c"] {
            assert!(check_name(ok).is_ok(), "{ok}");
        }
        for bad in ["", "a/b", "..", ".x", "a b", "a\\b", "\0x"] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_private_dir_refuses_symlinks_and_tightens_modes() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("hadal-ipc-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let link = root.join("link");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        assert_eq!(sys::private_dir(&link).unwrap_err().kind(), std::io::ErrorKind::PermissionDenied);
        let loose = root.join("loose");
        std::fs::create_dir(&loose).unwrap();
        std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o777)).unwrap();
        sys::private_dir(&loose).unwrap();
        assert_eq!(std::fs::metadata(&loose).unwrap().permissions().mode() & 0o777, 0o700);
        let fresh = root.join("fresh");
        sys::private_dir(&fresh).unwrap();
        assert_eq!(std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o777, 0o700);
        std::fs::remove_dir_all(&root).unwrap();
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
