// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Adapter confinement (archive issue #71, ADR-014). An adapter parses untrusted files with a C
//! engine, so an engine bug must not become the user's full rights.
//!
//! The host decides the [`Policy`] from the manifest (`declared.network`,
//! `declared.folders`) and passes it as `--sandbox`. The adapter runtime applies it in
//! `adapter_main` after the handshake and the pool open, while the process is still
//! single-threaded, and before the first request. User files never need a path rule: the host
//! opens them and grants the handle (`grant.rs`).
//!
//! | | filesystem | network | other |
//! | --- | --- | --- | --- |
//! | Linux | Landlock: every access right the kernel knows is handled; only `read` paths are readable; only the adapter's private temp dir is writable; nothing is executable | Landlock TCP bind/connect denied (ABI 4+); seccomp refuses `socket()` for every family but `AF_UNIX` | `no_new_privs`; seccomp refuses ptrace, exec, mount, namespaces, bpf, io_uring, keyrings, kernel modules; Landlock scopes abstract sockets and signals to the sandbox (ABI 6+) |
//! | macOS | `sandbox_init` profile: deny by default; system libraries and `read` paths readable; the private temp dir writable | denied unless declared | no fork or exec; signals to self only |
//! | Windows | AppContainer (the adapter relaunches itself into one): no access to user files beyond explicit grants; `read` paths get a read ACE for the container, the private temp dir a modify ACE and a low label | no `internetClient` capability unless declared | Low integrity; the job object from the spawn still applies |
//!
//! `declared.gpu` opens what a graphics driver needs (ADR-050): device files, system libraries and
//! hardware details on Linux, the GPU service and shader compiler on macOS. Windows needs nothing.
//!
//! Enforcement level: the host passes `require` when `HADAL_SANDBOX=require`, else
//! `best-effort`. Best effort applies every layer the OS has and reports the missing ones in
//! the adapter's log line; require fails the adapter instead. `HADAL_SANDBOX=off` passes no
//! policy at all (debugging only). See ADR-014 for why the default is best effort in 0.1.

use std::fmt;
use std::path::PathBuf;

#[cfg(target_os = "linux")]
#[path = "sandbox_linux.rs"]
mod imp;

#[cfg(target_os = "macos")]
#[path = "sandbox_macos.rs"]
mod imp;

#[cfg(windows)]
#[path = "sandbox_windows.rs"]
mod imp;

#[cfg(windows)]
pub(crate) use imp::{appcontainer_sid, relaunch_confined};

/// What a confined adapter may still do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy {
    /// Fail the adapter if any layer cannot be applied.
    pub require: bool,
    /// Outbound network (manifest `declared.network`).
    pub network: bool,
    /// What a graphics driver needs (manifest `declared.gpu`).
    pub gpu: bool,
    /// Folders the adapter may read (manifest `declared.folders`), absolute.
    pub read: Vec<PathBuf>,
    /// Windows: the AppContainer profile name (from the manifest id). Ignored elsewhere.
    pub container: String,
    /// The adapter's private temp dir, readable and writable (scratch space for engines). Not
    /// on the wire: the adapter fills it from its own environment ([`Policy::with_scratch`]).
    pub scratch: Option<PathBuf>,
}

const VERSION: &str = "v1";

impl Policy {
    /// From the environment and a manifest. `None` when `HADAL_SANDBOX=off`.
    pub fn for_manifest(prefix: &str, m: &crate::manifest::LoadedManifest) -> Option<Policy> {
        let mode = std::env::var("HADAL_SANDBOX").unwrap_or_default();
        if mode == "off" {
            tracing::warn!(adapter = %m.manifest.id, "HADAL_SANDBOX=off: adapter runs unconfined");
            return None;
        }
        let read = m
            .manifest
            .declared
            .folders
            .iter()
            .map(|f| {
                let p = PathBuf::from(f);
                if p.is_absolute() { p } else { m.dir.join(p) }
            })
            .collect();
        Some(Policy {
            require: mode == "require",
            network: m.manifest.declared.network,
            gpu: m.manifest.declared.gpu,
            read,
            container: container_name(prefix, &m.manifest.id),
            scratch: None,
        })
    }

    /// One command-line argument: `v1;req=0;net=0;gpu=0;ctr=<hex>;read=<hex>,<hex>`. Paths and the
    /// container name are hex-encoded UTF-8 (or raw bytes on Unix) so no separator can clash.
    pub fn encode(&self) -> String {
        let read: Vec<String> = self.read.iter().map(|p| hex(&path_bytes(p))).collect();
        format!(
            "{VERSION};req={};net={};gpu={};ctr={};read={}",
            u8::from(self.require),
            u8::from(self.network),
            u8::from(self.gpu),
            hex(self.container.as_bytes()),
            read.join(",")
        )
    }

    pub fn decode(s: &str) -> Result<Policy, String> {
        let mut parts = s.split(';');
        if parts.next() != Some(VERSION) {
            return Err(format!("sandbox policy {s:?} is not version {VERSION}"));
        }
        let mut p = Policy { require: true, network: false, gpu: false, read: Vec::new(), container: String::new(), scratch: None };
        let flag = |v: &str| match v {
            "0" => Ok(false),
            "1" => Ok(true),
            _ => Err(format!("bad flag {v:?}")),
        };
        for part in parts {
            let (k, v) = part.split_once('=').ok_or_else(|| format!("bad policy field {part:?}"))?;
            match k {
                "req" => p.require = flag(v)?,
                "net" => p.network = flag(v)?,
                "gpu" => p.gpu = flag(v)?,
                "ctr" => p.container = String::from_utf8(unhex(v)?).map_err(|e| e.to_string())?,
                "read" => {
                    p.read = v.split(',').filter(|x| !x.is_empty()).map(|x| unhex(x).map(bytes_path)).collect::<Result<_, _>>()?;
                }
                other => return Err(format!("unknown policy field {other:?}")),
            }
        }
        Ok(p)
    }

    /// Adds the adapter's temp dir as scratch space. The host points `TMPDIR` (`TEMP` on
    /// Windows) at a fresh private dir named `<prefix>-<host pid>-<label>-<random>` (`spawn.rs`);
    /// anything else (a shared `/tmp`, say) is not made writable. Runs before lockdown, while
    /// the adapter has seen no untrusted input, so its environment is still the host's.
    pub fn with_scratch(mut self, prefix: &str, host_pid: u32) -> Policy {
        let dir = std::env::temp_dir();
        let ours = dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&format!("{prefix}-{host_pid}-")));
        self.scratch = if ours { dir.canonicalize().ok() } else { None };
        self
    }
}

/// AppContainer profile names: at most 64 characters, letters, digits, `.`, `-`, `_`.
fn container_name(prefix: &str, id: &str) -> String {
    let safe: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    let mut name = format!("{prefix}.{safe}");
    name.truncate(64);
    name
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Result<Vec<u8>, String> {
    if !s.len().is_multiple_of(2) {
        return Err(format!("odd hex length in {s:?}"));
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|e| format!("{s:?}: {e}"))).collect()
}

#[cfg(unix)]
fn path_bytes(p: &std::path::Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    p.as_os_str().as_bytes().to_vec()
}

#[cfg(unix)]
fn bytes_path(b: Vec<u8>) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    PathBuf::from(std::ffi::OsString::from_vec(b))
}

#[cfg(not(unix))]
fn path_bytes(p: &std::path::Path) -> Vec<u8> {
    p.to_string_lossy().into_owned().into_bytes()
}

#[cfg(not(unix))]
fn bytes_path(b: Vec<u8>) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(&b).into_owned())
}

/// What `lockdown` applied, for the adapter's log line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub applied: Vec<String>,
    /// Layers the OS lacks. Empty under `require` (it fails instead).
    pub missing: Vec<String>,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "applied [{}]", self.applied.join(", "))?;
        if !self.missing.is_empty() {
            write!(f, "; NOT AVAILABLE [{}]", self.missing.join(", "))?;
        }
        Ok(())
    }
}

impl Report {
    /// Records a layer the OS lacks, or fails under `require`.
    #[allow(dead_code)]
    fn missing(&mut self, policy: &Policy, what: String) -> Result<(), String> {
        if policy.require {
            return Err(format!("{what} (HADAL_SANDBOX=require)"));
        }
        self.missing.push(what);
        Ok(())
    }
}

/// The kernel's Landlock ABI version, 0 when Landlock is off or missing.
#[cfg(target_os = "linux")]
pub fn landlock_abi() -> u32 {
    imp::landlock_abi()
}

/// Confines the calling process. Must run while the process has one thread. See the module
/// docs for what each OS gets.
pub fn lockdown(policy: &Policy) -> Result<Report, String> {
    imp::lockdown(policy)
}

/// Whether the adapter's own parent watch is unneeded because the OS already kills it with
/// the host, and the sandbox would refuse it: inside a Windows AppContainer the adapter may
/// not open the host process, and the job object kills it with the host anyway.
pub fn parent_watch_redundant() -> bool {
    #[cfg(windows)]
    {
        imp::in_appcontainer()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_round_trip() {
        let p = Policy {
            require: true,
            network: false,
            gpu: true,
            read: vec![PathBuf::from("/a b/c;d,e"), PathBuf::from("/x")],
            container: "hadal.hadal.adapter.stub".into(),
            scratch: None,
        };
        let s = p.encode();
        assert!(!s.contains(' '), "{s}");
        assert_eq!(Policy::decode(&s).unwrap(), p);
        let none = Policy { read: vec![], ..p };
        assert_eq!(Policy::decode(&none.encode()).unwrap(), none);
    }

    #[test]
    fn bad_policies_are_refused() {
        assert!(Policy::decode("v0;req=1").is_err());
        assert!(Policy::decode("v1;req=2").is_err());
        assert!(Policy::decode("v1;what=1").is_err());
        assert!(Policy::decode("v1;read=zz").is_err());
        // Missing fields default to the strict side.
        let p = Policy::decode("v1").unwrap();
        assert!(p.require && !p.network && !p.gpu && p.read.is_empty());
    }

    #[test]
    fn scratch_is_only_the_hosts_private_dir() {
        let p = Policy::decode("v1").unwrap();
        // This test process's temp dir is not named after any host pid.
        assert_eq!(p.clone().with_scratch("hadal", std::process::id()).scratch, None);
    }

    #[test]
    fn container_names_are_safe() {
        assert_eq!(container_name("hadal", "hadal.adapter.stub"), "hadal.hadal.adapter.stub");
        assert_eq!(container_name("hadal", "a/b c"), "hadal.a_b_c");
        assert_eq!(container_name("hadal", &"x".repeat(100)).len(), 64);
    }
}
