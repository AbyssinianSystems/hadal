// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The panic hook `init` installs, end to end (issue #51): a panic leaves a crash report under
//! the state folder and a line in the log, and the next start is told about the report once.
//!
//! One test in its own binary: `init` installs process-wide state (subscriber, panic hook).

use abyss_hadal_log::{Paths, build_line, init, take_unseen_crash_reports};

#[test]
fn a_panic_writes_a_crash_report_and_a_log_line() {
    let root = std::env::temp_dir().join(format!("hadal-panic-report-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = Paths { config: None, state: Some(root.clone()), cache: None };
    let log = init("panictest", &paths);

    let caught = std::thread::Builder::new().name("doomed".into()).spawn(|| panic!("boom {}", 42)).unwrap().join();
    assert!(caught.is_err());

    let reports = take_unseen_crash_reports(&paths);
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert_eq!(reports[0].parent(), paths.crash_dir().as_deref());
    let text = std::fs::read_to_string(&reports[0]).unwrap();
    assert!(text.starts_with(&build_line("panictest")), "{text}");
    assert!(text.contains("\nthread: doomed\n"), "{text}");
    assert!(text.contains("boom 42"), "{text}");
    assert!(text.contains("panic_report"), "a backtrace through this test: {text}");
    assert!(take_unseen_crash_reports(&paths).is_empty(), "told once");

    // Dropping the handle flushes the log file.
    let log_dir = log.log_dir().expect("file logging is on").to_path_buf();
    drop(log);
    let logged: String = std::fs::read_dir(&log_dir).unwrap().map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap()).collect();
    assert!(logged.contains("started") && logged.contains(&format!("commit=\"{}\"", abyss_hadal_log::COMMIT)), "{logged}");
    assert!(logged.contains("boom 42"), "{logged}");
    assert!(logged.contains(&format!("crash report: {}", reports[0].display())), "{logged}");
    let _ = std::fs::remove_dir_all(&root);
}
