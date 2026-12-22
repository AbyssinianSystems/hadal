// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! macOS confinement: `sandbox_init` with an SBPL profile string (the Seatbelt language
//! Chromium and Firefox also use). Deprecated in the headers since 10.8 but still the only
//! public way for a process to sandbox itself, and still shipped.
//!
//! The profile denies by default. Allowed: reading system libraries and frameworks (lazy
//! loads), the `read` folders, `/dev/null` and `/dev/urandom`, sysctl reads, signals to self,
//! and the network only when declared. Descriptors opened before the call (link socket, pool,
//! grant channel, stdio) keep working, as do descriptors received over the grant channel.
//!
//! Cloud sessions cannot run this. macOS CI does, and it passed on a real Mac on 2026-12-22
//! (`docs/phase-0b-notes.md`, "Mac run").

use super::{Policy, Report};
use std::ffi::{CStr, CString};

unsafe extern "C" {
    fn sandbox_init(profile: *const libc::c_char, flags: u64, errorbuf: *mut *mut libc::c_char) -> libc::c_int;
    fn sandbox_free_error(errorbuf: *mut libc::c_char);
}

/// SBPL string literal: backslash and double quote escaped.
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

pub(crate) fn profile(policy: &Policy) -> String {
    let mut p = String::from(
        "(version 1)\n\
         (deny default)\n\
         (allow signal (target self))\n\
         (allow sysctl-read)\n\
         (allow file-read-metadata)\n\
         (allow file-read* (subpath \"/usr/lib\") (subpath \"/System/Library\") (subpath \"/Library/Apple\")\n\
         \x20   (literal \"/dev/null\") (literal \"/dev/urandom\") (literal \"/dev/random\"))\n\
         (allow file-write-data (literal \"/dev/null\"))\n",
    );
    for dir in &policy.read {
        p.push_str(&format!("(allow file-read* (subpath {}))\n", quote(&dir.to_string_lossy())));
    }
    if let Some(dir) = &policy.scratch {
        p.push_str(&format!("(allow file-read* file-write* (subpath {}))\n", quote(&dir.to_string_lossy())));
    }
    if policy.network {
        p.push_str("(allow network-outbound)\n(allow system-socket)\n");
    }
    p
}

pub(super) fn lockdown(policy: &Policy) -> Result<Report, String> {
    let text = CString::new(profile(policy)).map_err(|e| format!("sandbox profile: {e}"))?;
    let mut err: *mut libc::c_char = std::ptr::null_mut();
    // SAFETY: NUL-terminated profile text, flags 0 (profile source, not a named profile),
    // and an out pointer for the error string, freed below.
    let r = unsafe { sandbox_init(text.as_ptr(), 0, &mut err) };
    if r != 0 {
        let msg = if err.is_null() {
            "unknown error".to_string()
        } else {
            // SAFETY: sandbox_init set a NUL-terminated message we must free.
            let m = unsafe { CStr::from_ptr(err) }.to_string_lossy().into_owned();
            unsafe { sandbox_free_error(err) };
            m
        };
        return Err(format!("sandbox_init: {msg}"));
    }
    let mut report = Report::default();
    report.applied.push(format!(
        "sandbox_init (deny default, read-only: {}, scratch: {}, network: {})",
        policy.read.len(),
        policy.scratch.is_some(),
        if policy.network { "outbound" } else { "denied" }
    ));
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_quotes_paths() {
        let p = Policy { require: true, network: false, read: vec!["/a \"b\"\\c".into()], container: String::new(), scratch: None };
        let text = profile(&p);
        assert!(text.contains(r#"(subpath "/a \"b\"\\c")"#), "{text}");
        assert!(!text.contains("network-outbound"));
    }
}
