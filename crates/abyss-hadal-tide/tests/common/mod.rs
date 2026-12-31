// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Shared test helpers: temp folders, stub files, and the built `hadal` and adapter binaries.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(name: &str) -> TempDir {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("hadal-tide-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Writes a `w` x `h` stub file with a ramp seeded by `seed`.
pub fn stub_file(p: &Path, w: u32, h: u32, seed: u8) {
    let mut b = b"HSTB".to_vec();
    b.extend_from_slice(&w.to_le_bytes());
    b.extend_from_slice(&h.to_le_bytes());
    for y in 0..h {
        for x in 0..w {
            b.extend_from_slice(&[(x as u8).wrapping_add(seed), (y as u8).wrapping_mul(3), 200, 255]);
        }
    }
    std::fs::write(p, b).unwrap();
}

/// `hadal`, built with the stub app and its adapter beside it. Built once per test process. `HADAL_BIN`
/// names a prebuilt one instead (both must sit next to it) and skips the nested build,
/// like `HADAL_ADAPTER_STUB_BIN` does for the conformance tests.
pub fn hadal() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = std::env::var_os("HADAL_BIN").map(PathBuf::from) {
            assert!(p.is_file(), "HADAL_BIN={} is not a file", p.display());
            for name in ["hadal-app-stub", "hadal-adapter-stub"] {
                let beside = p.with_file_name(format!("{name}{}", std::env::consts::EXE_SUFFIX));
                assert!(beside.is_file(), "HADAL_BIN is set but {} is missing", beside.display());
            }
            return p;
        }
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let out = std::process::Command::new(cargo)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args([
                "build",
                "--quiet",
                "-p",
                "abyss-hadal-shell",
                "--bin",
                "hadal",
                "-p",
                "abyss-hadal-stub",
                "--bin",
                "hadal-app-stub",
                "-p",
                "abyss-hadal-adapter-stub",
                "--bin",
                "hadal-adapter-stub",
            ])
            .arg("--message-format=json")
            .output()
            .expect("run cargo build");
        assert!(out.status.success(), "cargo build failed:\n{}", String::from_utf8_lossy(&out.stderr));
        let stdout = String::from_utf8_lossy(&out.stdout);
        let exe = |name: &str| executable(&stdout, name).unwrap_or_else(|| panic!("cargo reported no executable for {name}"));
        let hadal = exe("hadal");
        for beside in [exe("hadal-app-stub"), exe("hadal-adapter-stub")] {
            assert_eq!(hadal.parent(), beside.parent(), "hadal finds the app next to itself, and the app its adapter");
        }
        hadal
    })
    .clone()
}

fn executable(stdout: &str, name: &str) -> Option<PathBuf> {
    stdout.lines().filter(|l| l.contains("\"reason\":\"compiler-artifact\"") && l.contains(&format!("\"name\":\"{name}\""))).find_map(|l| {
        let start = l.find("\"executable\":\"")? + "\"executable\":\"".len();
        let mut path = String::new();
        let mut chars = l[start..].chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => return Some(PathBuf::from(path)),
                '\\' => path.push(chars.next()?),
                c => path.push(c),
            }
        }
        None
    })
}
