// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Build identity: the version and commit every binary reports (`--version`, the log's start
//! line, crash reports), so a log or a crash file names the build it came from.
//!
//! The commit is read at compile time from `HADAL_COMMIT`, which CI sets to the commit it
//! builds. Local builds leave it unset and say `dev`. It lives in this crate so every binary
//! reads the same value from one place.

/// The suite version (the workspace version).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The commit this build came from, or `dev` for a build made without `HADAL_COMMIT`.
pub const COMMIT: &str = match option_env!("HADAL_COMMIT") {
    Some(c) if !c.is_empty() => c,
    _ => "dev",
};

/// The build in one word, for programs to compare: `0.1.0+794d155`, or `0.1.0+dev` for every
/// local build. No platform: the same commit on another OS is the same build. `hadal serve`'s
/// handshake and Tide's cache keys carry it (ADR-027).
pub fn build_id() -> String {
    format!("{VERSION}+{COMMIT}")
}

/// One line naming the build: `hadal 0.1.0 (commit 794d155, linux x86_64)`. `--version` prints
/// it, and it heads every crash report.
pub fn build_line(app: &str) -> String {
    format!("{app} {VERSION} (commit {COMMIT}, {} {})", std::env::consts::OS, std::env::consts::ARCH)
}

/// True when `args` (without the program name) is exactly `--version` or `-V`.
pub fn wants_version(args: &[String]) -> bool {
    matches!(args, [a] if a == "--version" || a == "-V")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_build_line_names_app_version_commit_and_platform() {
        let line = build_line("hadal");
        assert!(line.starts_with(&format!("hadal {VERSION} (commit {COMMIT}, ")), "{line}");
        assert!(line.ends_with(&format!("{} {})", std::env::consts::OS, std::env::consts::ARCH)), "{line}");
        assert!(!COMMIT.is_empty());
    }

    #[test]
    fn only_a_lone_version_flag_asks_for_the_version() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(wants_version(&args(&["--version"])));
        assert!(wants_version(&args(&["-V"])));
        assert!(!wants_version(&args(&[])));
        assert!(!wants_version(&args(&["run", "--version"])));
    }
}
