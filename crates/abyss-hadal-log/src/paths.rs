// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where Hadal keeps its files. Defined once here; every binary and `hadal paths` use it.
//!
//! | Root | Default | Override | Holds |
//! | --- | --- | --- | --- |
//! | config | OS config folder + `Hadal` | `HADAL_CONFIG_DIR` | `layout.toml`, `settings.toml` |
//! | state | XDG state folder on Linux, else OS local data folder, + `Hadal` | `HADAL_STATE_DIR` | `logs/`, `crashes/`, `queue/`, `fonts/`, `documents/` |
//! | cache | OS cache folder + `Hadal` | `HADAL_CACHE_DIR` | `adapters/` (adapter scratch) |
//!
//! Each root is `None` only when the OS gives no base folder (no home directory) and no override
//! is set. An empty override counts as unset.

use std::ffi::OsString;
use std::path::PathBuf;

const SUITE: &str = "Hadal";

/// The three roots. Nothing is created here; callers create what they write to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    pub config: Option<PathBuf>,
    pub state: Option<PathBuf>,
    pub cache: Option<PathBuf>,
}

impl Paths {
    /// Resolves the roots from the environment and the OS folders.
    pub fn from_env() -> Self {
        Self::resolve(|k| std::env::var_os(k), OsDirs::current())
    }

    fn resolve(env: impl Fn(&str) -> Option<OsString>, os: OsDirs) -> Self {
        let pick = |var: &str, base: Option<PathBuf>| {
            env(var).filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| base.map(|d| d.join(SUITE)))
        };
        Paths {
            config: pick("HADAL_CONFIG_DIR", os.config),
            state: pick("HADAL_STATE_DIR", os.state.or(os.data_local)),
            cache: pick("HADAL_CACHE_DIR", os.cache),
        }
    }

    /// The shell's dock layout file.
    pub fn layout_file(&self) -> Option<PathBuf> {
        self.config.as_ref().map(|d| d.join("layout.toml"))
    }

    /// The user's settings, the same for every app (ADR-051).
    pub fn settings_file(&self) -> Option<PathBuf> {
        self.config.as_ref().map(|d| d.join("settings.toml"))
    }

    /// Rolling log files, one set per binary (`hadal.YYYY-MM-DD.log`, `tide.YYYY-MM-DD.log`).
    pub fn log_dir(&self) -> Option<PathBuf> {
        self.state.as_ref().map(|d| d.join("logs"))
    }

    /// Crash reports: one text file per panic (`crash` module), next to the panic's log line.
    pub fn crash_dir(&self) -> Option<PathBuf> {
        self.state.as_ref().map(|d| d.join("crashes"))
    }

    /// The export queue (ADR-020): `queue.toml`, its locks and `runs/`.
    pub fn queue_dir(&self) -> Option<PathBuf> {
        self.state.as_ref().map(|d| d.join("queue"))
    }

    /// The user's font library (ADR-024): the font files they imported.
    pub fn fonts_dir(&self) -> Option<PathBuf> {
        self.state.as_ref().map(|d| d.join("fonts"))
    }

    /// Working files and crash journals of open documents (ADR-056).
    pub fn documents_dir(&self) -> Option<PathBuf> {
        self.state.as_ref().map(|d| d.join("documents"))
    }

    /// Adapter scratch folders. Defined now; adapters still get a folder under the OS temp dir.
    pub fn adapter_scratch_dir(&self) -> Option<PathBuf> {
        self.cache.as_ref().map(|d| d.join("adapters"))
    }

    /// `name: path` lines for `hadal paths`, in a fixed order. Unknown roots print `(none)`.
    pub fn report(&self) -> String {
        let rows = [
            ("config", self.config.clone()),
            ("layout", self.layout_file()),
            ("settings", self.settings_file()),
            ("state", self.state.clone()),
            ("logs", self.log_dir()),
            ("crashes", self.crash_dir()),
            ("queue", self.queue_dir()),
            ("fonts", self.fonts_dir()),
            ("documents", self.documents_dir()),
            ("cache", self.cache.clone()),
            ("adapter-scratch", self.adapter_scratch_dir()),
        ];
        rows.iter()
            .map(|(name, p)| match p {
                Some(p) => format!("{name}: {}", p.display()),
                None => format!("{name}: (none)"),
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The OS base folders, split out so tests can pin them.
#[derive(Clone, Debug, Default)]
struct OsDirs {
    config: Option<PathBuf>,
    state: Option<PathBuf>,
    data_local: Option<PathBuf>,
    cache: Option<PathBuf>,
}

impl OsDirs {
    fn current() -> Self {
        // `dirs::state_dir` is Linux only (XDG_STATE_HOME); macOS and Windows fall back to the
        // local data folder (`~/Library/Application Support`, `%LOCALAPPDATA%`).
        OsDirs { config: dirs::config_dir(), state: dirs::state_dir(), data_local: dirs::data_local_dir(), cache: dirs::cache_dir() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn os() -> OsDirs {
        OsDirs { config: Some("/c".into()), state: None, data_local: Some("/d".into()), cache: Some("/k".into()) }
    }

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let m: HashMap<String, OsString> = pairs.iter().map(|(k, v)| (k.to_string(), OsString::from(v))).collect();
        move |k| m.get(k).cloned()
    }

    #[test]
    fn defaults_append_suite_name_and_state_falls_back_to_local_data() {
        let p = Paths::resolve(env(&[]), os());
        assert_eq!(p.config, Some(PathBuf::from("/c/Hadal")));
        assert_eq!(p.state, Some(PathBuf::from("/d/Hadal")));
        assert_eq!(p.cache, Some(PathBuf::from("/k/Hadal")));
        assert_eq!(p.log_dir(), Some(PathBuf::from("/d/Hadal/logs")));
        assert_eq!(p.crash_dir(), Some(PathBuf::from("/d/Hadal/crashes")));
        assert_eq!(p.adapter_scratch_dir(), Some(PathBuf::from("/k/Hadal/adapters")));
        assert_eq!(p.layout_file(), Some(PathBuf::from("/c/Hadal/layout.toml")));
    }

    #[test]
    fn xdg_state_wins_over_local_data() {
        let p = Paths::resolve(env(&[]), OsDirs { state: Some("/s".into()), ..os() });
        assert_eq!(p.state, Some(PathBuf::from("/s/Hadal")));
    }

    #[test]
    fn overrides_are_used_as_is_and_empty_means_unset() {
        let p = Paths::resolve(env(&[("HADAL_CONFIG_DIR", "/x"), ("HADAL_STATE_DIR", "/y"), ("HADAL_CACHE_DIR", "")]), os());
        assert_eq!(p.config, Some(PathBuf::from("/x")));
        assert_eq!(p.state, Some(PathBuf::from("/y")));
        assert_eq!(p.cache, Some(PathBuf::from("/k/Hadal")));
    }

    #[test]
    fn no_home_gives_none_and_report_says_so() {
        let p = Paths::resolve(env(&[]), OsDirs::default());
        assert_eq!(p, Paths { config: None, state: None, cache: None });
        assert!(p.report().lines().all(|l| l.ends_with("(none)")), "{}", p.report());
        assert_eq!(p.report().lines().count(), 11);
    }
}
