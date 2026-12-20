// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Crash reports: one text file per panic under `<state>/crashes/` (issue #51).
//!
//! The log file already takes each panic as an error line. A crash report is the same panic as
//! a file of its own, so it is easy to find and attach, and it survives the log's rotation. It
//! starts with the build line ([`crate::build_line`]), then the time, process, thread, panic
//! message and a backtrace.
//!
//! A panic that the program catches and carries on from (a worker's job) is reported too: it is
//! still a bug.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Crash reports kept in the folder; older ones are removed when a binary starts.
pub const KEEP_CRASH_REPORTS: usize = 20;

/// The file that records when the GUI last told the user about crash reports.
const SEEN_MARKER: &str = ".seen";

/// What one report says, besides the build line and the time.
pub(crate) struct Crash<'a> {
    pub app: &'a str,
    pub thread: &'a str,
    pub message: &'a str,
    pub backtrace: &'a str,
}

/// Writes one report into `dir` (created if missing) and returns its path. The name is
/// `<app>.<UTC time>.<pid>.txt`, with `-N` after the pid when one process panics twice in a
/// second. Called from the panic hook, so it never panics itself.
pub(crate) fn write_report(dir: &Path, crash: &Crash<'_>) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let pid = std::process::id();
    let stamp = utc_stamp(secs);
    for n in 0..100 {
        let extra = if n == 0 { String::new() } else { format!("-{n}") };
        let path = dir.join(format!("{}.{}.{pid}{extra}.txt", crash.app, stamp.replace([':', '-'], "")));
        let mut file = match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        write!(
            file,
            "{}\ntime: {stamp}\npid: {pid}\nthread: {}\nargs: {:?}\n\n{}\n\n{}\n",
            crate::build_line(crash.app),
            crash.thread,
            std::env::args().skip(1).collect::<Vec<_>>(),
            crash.message,
            crash.backtrace
        )?;
        file.sync_all()?;
        return Ok(path);
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "too many crash reports in one second"))
}

/// The report files in `dir` with their modification times, oldest first.
fn reports(dir: &Path) -> Vec<(SystemTime, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
    let mut found: Vec<_> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "txt"))
        .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    found.sort();
    found
}

/// Removes all but the newest `keep` reports in `dir`.
pub(crate) fn prune(dir: &Path, keep: usize) {
    let all = reports(dir);
    for (_, path) in all.iter().take(all.len().saturating_sub(keep)) {
        let _ = std::fs::remove_file(path);
    }
}

/// The crash reports written since this was last called, oldest first, and marks them seen. The
/// GUI calls it once at start to tell the user where the reports from earlier runs are. Returns
/// nothing when there is no state folder or it cannot be read.
pub fn take_unseen_crash_reports(paths: &crate::Paths) -> Vec<PathBuf> {
    let Some(dir) = paths.crash_dir() else { return vec![] };
    let all = reports(&dir);
    if all.is_empty() {
        return vec![];
    }
    let marker = dir.join(SEEN_MARKER);
    let seen = std::fs::metadata(&marker).and_then(|m| m.modified()).ok();
    let unseen: Vec<_> = all.into_iter().filter(|(t, _)| seen.is_none_or(|s| *t > s)).map(|(_, p)| p).collect();
    if !unseen.is_empty() {
        let _ = std::fs::write(&marker, b"");
    }
    unseen
}

/// `secs` since the Unix epoch as `YYYY-MM-DDTHH:MM:SSZ`.
fn utc_stamp(secs: u64) -> String {
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // Days to a civil date (Howard Hinnant's `civil_from_days`), for dates from 1970 on.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Paths;

    fn temp(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("hadal-crash-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        root
    }

    fn crash() -> Crash<'static> {
        Crash { app: "unit", thread: "worker", message: "panicked at src/x.rs:1:2:\nboom", backtrace: "0: frame" }
    }

    #[test]
    fn utc_stamps_match_known_dates() {
        assert_eq!(utc_stamp(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc_stamp(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(utc_stamp(1_797_799_594), "2026-12-20T20:46:34Z");
        assert_eq!(utc_stamp(4_102_444_799), "2099-12-31T23:59:59Z");
    }

    #[test]
    fn a_report_names_the_build_thread_message_and_backtrace() {
        let root = temp("write");
        let dir = root.join("crashes");
        let path = write_report(&dir, &crash()).unwrap();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        assert!(name.starts_with("unit.") && name.ends_with(&format!(".{}.txt", std::process::id())), "{name}");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(&crate::build_line("unit")), "{text}");
        for part in ["\ntime: ", "\nthread: worker\n", "\nboom\n", "\n0: frame\n"] {
            assert!(text.contains(part), "missing {part:?} in {text}");
        }
        // A second panic in the same second gets its own file.
        let second = write_report(&dir, &crash()).unwrap();
        assert_ne!(path, second);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pruning_keeps_the_newest_reports() {
        let root = temp("prune");
        let dir = root.join("crashes");
        let made: Vec<_> = (0..4).map(|_| write_report(&dir, &crash()).unwrap()).collect();
        let newest = reports(&dir).pop().unwrap().1;
        prune(&dir, 1);
        let left = reports(&dir);
        assert_eq!(left.len(), 1, "{left:?} of {made:?}");
        assert_eq!(left[0].1, newest);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reports_are_unseen_once() {
        let root = temp("unseen");
        let paths = Paths { config: None, state: Some(root.clone()), cache: None };
        assert!(take_unseen_crash_reports(&paths).is_empty(), "no folder yet");
        let first = write_report(&paths.crash_dir().unwrap(), &crash()).unwrap();
        assert_eq!(take_unseen_crash_reports(&paths), vec![first]);
        assert!(take_unseen_crash_reports(&paths).is_empty(), "already seen");
        assert!(take_unseen_crash_reports(&Paths { config: None, state: None, cache: None }).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
