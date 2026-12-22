// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Logging for Hadal's binaries (ADR-004), and the suite's directory layout ([`Paths`]).
//!
//! Libraries only emit `tracing` events. A binary calls [`init`] once at the top of `main` and
//! keeps the returned [`Logging`] alive until it exits, so buffered lines reach the file.
//!
//! - **Log file**: `<state>/logs/<app>.YYYY-MM-DD.log`, rolled daily, the newest
//!   [`KEEP_FILES`] kept. Each line starts with the process id, then UTC time, level and
//!   component (`pid=4242 2026-12-20T03:52:48.123456Z  INFO port_harness::spawn: ...`). Several
//!   processes of one binary on one day append to the same file; the pid tells them apart.
//! - **stderr**: level, component and message, no time.
//! - **Filter**: `HADAL_LOG`, else `RUST_LOG`, in `tracing_subscriber::EnvFilter` syntax (for
//!   example `info` or `warn,port_harness=debug`), applied to both outputs. Unset, the file
//!   takes [`DEFAULT_FILE_FILTER`] and stderr [`DEFAULT_STDERR_FILTER`].
//! - **Panics** are logged at error level with a backtrace (file only; the standard panic
//!   message still prints on stderr), and each one also gets a crash report of its own under
//!   `<state>/crashes/` (module `crash`), whose path is printed on stderr.
//! - **Build identity**: [`build_line`] (version and commit) is what `--version` prints, and it
//!   is in the start line of every log and at the top of every crash report.
//!
//! - **Timing** (ADR-030): [`init_with`] can also time chosen spans ([`SpanProbe`]) and write a
//!   timeline file. The logs never show spans that exist only for timing.
//!
//! If the log folder cannot be created or opened, logging carries on with stderr only and says
//! so once.

mod crash;
mod identity;
mod paths;
mod profile;

pub use crash::{KEEP_CRASH_REPORTS, take_unseen_crash_reports};
pub use identity::{COMMIT, VERSION, build_id, build_line, wants_version};
pub use paths::Paths;
pub use profile::{SpanProbe, SpanSink, TIMING_TARGET};

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use tracing::{Event, Subscriber};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{Builder, Rotation};
use tracing_subscriber::filter::{FilterExt, filter_fn};
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::{self, FmtContext, FormatEvent, FormatFields, MakeWriter};
use tracing_subscriber::layer::{Filter, SubscriberExt};
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::{EnvFilter, Layer, Registry};

/// The file's filter when `HADAL_LOG` and `RUST_LOG` are unset: Hadal's own crates at info,
/// everything else (iced, wgpu, tokio) at warn. Targets match by prefix; the binaries' own
/// modules are `hadal::...` and `tide::...` (the binary name, not the package name).
pub const DEFAULT_FILE_FILTER: &str = "warn,abyss_hadal=info,port_harness=info,hadal=info,tide=info";
/// stderr's filter when `HADAL_LOG` and `RUST_LOG` are unset: warnings and errors only, so
/// command-line output stays readable, plus `hadal serve`'s stop line ([`SERVE_STOP_TARGET`]).
pub const DEFAULT_STDERR_FILTER: &str = "warn,hadal::serve_stop=info";
/// Target of the one line `hadal serve` logs when it stops, with the reason and the client that
/// asked. stderr shows it by default so a server never stops silently.
pub const SERVE_STOP_TARGET: &str = "hadal::serve_stop";
/// Daily log files kept per binary.
pub const KEEP_FILES: usize = 14;

/// The target panic events use; stderr leaves it out because the standard hook prints there.
const PANIC_TARGET: &str = "abyss_hadal_log::panic";

/// Keeps the log file's writer thread alive. Drop it last: dropping flushes buffered lines.
#[must_use = "dropping this stops file logging; keep it until main returns"]
pub struct Logging {
    _guard: Option<WorkerGuard>,
    _trace: Option<tracing_chrome::FlushGuard>,
    log_dir: Option<PathBuf>,
}

impl Logging {
    /// The folder the log file is in, when file logging is on.
    pub fn log_dir(&self) -> Option<&Path> {
        self.log_dir.as_deref()
    }
}

/// What a binary adds to the logs. The default adds nothing.
#[derive(Default)]
pub struct Extras {
    pub probe: Option<SpanProbe>,
    /// Write a Chrome trace of the whole run to this file.
    pub trace: Option<PathBuf>,
}

/// Installs the global subscriber for binary `app` (`hadal`, `tide`): stderr plus the log file
/// under `paths`. Also installs the panic hook and logs one start line. Calling it again in the
/// same process does nothing beyond returning a second, inert [`Logging`].
pub fn init(app: &'static str, paths: &Paths) -> Logging {
    init_with(app, paths, Extras::default())
}

/// [`init`], plus `extras`. A trace file that cannot be created is logged, and the run goes on.
pub fn init_with(app: &'static str, paths: &Paths, extras: Extras) -> Logging {
    let (filters, bad_spec) = Filters::from_env();
    let (writer, guard, log_dir, file_error) = match open_file(app, paths) {
        Ok(Some((w, g, d))) => (Some(w), Some(g), Some(d), None),
        Ok(None) => (None, None, None, Some("no state folder (no home directory and HADAL_STATE_DIR unset)".to_string())),
        Err(e) => (None, None, None, Some(e)),
    };
    // A list, not `.with(Option<layer>)`: an absent optional layer counts as wanting everything,
    // which would switch on every wgpu profiling span (about 0.3 us each, over 100 a frame).
    let mut layers: Vec<BoxedLayer> = vec![stderr_layer(filters.stderr).boxed()];
    layers.extend(writer.map(|w| file_layer(w, filters.file).boxed()));
    layers.extend(extras.probe.map(|p| p.layer().boxed()));
    let mut trace_guard = None;
    let mut trace_error = None;
    if let Some(p) = &extras.trace {
        match profile::chrome_layer(p) {
            Ok((layer, guard)) => {
                layers.push(layer.boxed());
                trace_guard = Some(guard);
            }
            Err(e) => trace_error = Some(format!("no trace file: cannot create {}: {e}", p.display())),
        }
    }
    let subscriber = tracing_subscriber::registry().with(layers);
    // Not `try_init`: tracing-chrome switches on tracing-subscriber's `tracing-log` feature, and
    // `try_init` would then also bridge iced's and wgpu's `log` records, which ADR-004 leaves out.
    if tracing::subscriber::set_global_default(subscriber).is_err() {
        return Logging { _guard: None, _trace: None, log_dir: None };
    }
    let crash_dir = paths.crash_dir();
    if let Some(dir) = &crash_dir {
        crash::prune(dir, KEEP_CRASH_REPORTS);
    }
    install_panic_hook(app, crash_dir);
    if let Some(e) = bad_spec {
        tracing::warn!("{e}; using the default filters");
    }
    if let Some(e) = file_error {
        tracing::warn!("log file off: {e}");
    }
    if let Some(e) = trace_error {
        tracing::warn!("{e}");
    }
    tracing::info!(
        target: "abyss_hadal_log",
        app,
        version = VERSION,
        commit = COMMIT,
        pid = std::process::id(),
        os = std::env::consts::OS,
        arch = std::env::consts::ARCH,
        args = ?std::env::args().skip(1).collect::<Vec<_>>(),
        "started"
    );
    Logging { _guard: guard, _trace: trace_guard, log_dir }
}

type FileParts = (tracing_appender::non_blocking::NonBlocking, WorkerGuard, PathBuf);

/// Creates the log folder and opens today's file. `Ok(None)` when there is no state folder.
fn open_file(app: &str, paths: &Paths) -> Result<Option<FileParts>, String> {
    let Some(dir) = paths.log_dir() else { return Ok(None) };
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let appender = Builder::new()
        .rotation(Rotation::DAILY)
        .filename_prefix(app)
        .filename_suffix("log")
        .max_log_files(KEEP_FILES)
        .build(&dir)
        .map_err(|e| format!("cannot open a log file in {}: {e}", dir.display()))?;
    let (writer, guard) = tracing_appender::non_blocking(appender);
    Ok(Some((writer, guard, dir)))
}

type BoxedLayer = Box<dyn Layer<Registry> + Send + Sync>;

/// The stderr layer: level, component and message, no time.
fn stderr_layer<S>(filter: EnvFilter) -> impl Layer<S>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fmt::layer().with_writer(std::io::stderr).without_time().with_ansi(std::io::stderr().is_terminal()).with_filter(log_filter(filter))
}

/// The file layer: no colour, pid first, full format with UTC time.
fn file_layer<S, W>(writer: W, filter: EnvFilter) -> impl Layer<S>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    W: for<'w> MakeWriter<'w> + Send + Sync + 'static,
{
    fmt::layer()
        .with_writer(writer)
        .with_ansi(false)
        .event_format(WithPid { pid: std::process::id(), inner: fmt::format().with_ansi(false) })
        .with_filter(log_filter(filter))
}

/// `filter`, without the spans that exist only for timing.
fn log_filter<S: Subscriber>(filter: EnvFilter) -> impl Filter<S> {
    filter.and(filter_fn(|m| !profile::is_timing_span(m)))
}

/// The two outputs' filters.
struct Filters {
    file: EnvFilter,
    stderr: EnvFilter,
}

impl Filters {
    fn from_env() -> (Self, Option<String>) {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let spec = var("HADAL_LOG").map(|v| ("HADAL_LOG", v)).or_else(|| var("RUST_LOG").map(|v| ("RUST_LOG", v)));
        Self::parse(spec.as_ref().map(|(k, v)| (*k, v.as_str())))
    }

    /// `spec` is `(variable name, value)`. A bad value falls back to the defaults and returns
    /// why, for a warning once the subscriber is up.
    fn parse(spec: Option<(&str, &str)>) -> (Self, Option<String>) {
        let mut bad = None;
        if let Some((name, value)) = spec {
            match (EnvFilter::try_new(value), EnvFilter::try_new(value)) {
                (Ok(file), Ok(stderr)) => return (Filters { file, stderr: without_panics(stderr) }, None),
                (Err(e), _) | (_, Err(e)) => bad = Some(format!("{name}={value:?} is not a valid filter: {e}")),
            }
        }
        let file = EnvFilter::new(DEFAULT_FILE_FILTER);
        let stderr = without_panics(EnvFilter::new(DEFAULT_STDERR_FILTER));
        (Filters { file, stderr }, bad)
    }
}

fn without_panics(f: EnvFilter) -> EnvFilter {
    f.add_directive(format!("{PANIC_TARGET}=off").parse().expect("static directive"))
}

/// Logs panics (with a backtrace) and writes a crash report for each into `crash_dir`, then
/// lets the standard hook print them. The report's path goes to stderr and the log.
fn install_panic_hook(app: &'static str, crash_dir: Option<PathBuf>) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let thread = thread.name().unwrap_or("unnamed");
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        let message = info.to_string();
        tracing::error!(target: PANIC_TARGET, thread, "{message}\n{backtrace}");
        previous(info);
        let Some(dir) = &crash_dir else { return };
        match crash::write_report(dir, &crash::Crash { app, thread, message: &message, backtrace: &backtrace }) {
            Ok(path) => {
                tracing::error!(target: PANIC_TARGET, "crash report: {}", path.display());
                eprintln!("crash report: {}", path.display());
            }
            Err(e) => tracing::error!(target: PANIC_TARGET, "cannot write a crash report in {}: {e}", dir.display()),
        }
    }));
}

/// Prefixes each line with `pid=N ` so several processes can share one file.
struct WithPid<F> {
    pid: u32,
    inner: F,
}

impl<S, N, F> FormatEvent<S, N> for WithPid<F>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
    F: FormatEvent<S, N>,
{
    fn format_event(&self, ctx: &FmtContext<'_, S, N>, mut writer: Writer<'_>, event: &Event<'_>) -> std::fmt::Result {
        write!(writer, "pid={} ", self.pid)?;
        self.inner.format_event(ctx, writer, event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Collects formatted lines in memory.
    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'w> MakeWriter<'w> for Buf {
        type Writer = Buf;
        fn make_writer(&'w self) -> Buf {
            self.clone()
        }
    }

    fn capture(filter: EnvFilter, f: impl FnOnce()) -> String {
        let buf = Buf::default();
        let sub = tracing_subscriber::registry().with(file_layer(buf.clone(), filter));
        tracing::subscriber::with_default(sub, f);
        String::from_utf8(buf.0.lock().unwrap().clone()).unwrap()
    }

    #[test]
    fn file_lines_carry_pid_level_component_and_fields() {
        let out = capture(Filters::parse(None).0.file, || {
            tracing::info!(target: "port_harness::spawn", adapter = "stub", pid = 7, "started");
        });
        let line = out.lines().next().expect("one line");
        assert!(line.starts_with(&format!("pid={} ", std::process::id())), "{line}");
        assert!(line.contains(" INFO port_harness::spawn: started adapter=\"stub\" pid=7"), "{line}");
        assert!(!line.contains('\x1b'), "no colour codes in the file: {line:?}");
    }

    #[test]
    fn default_file_filter_keeps_hadal_info_and_drops_dependency_info() {
        let out = capture(Filters::parse(None).0.file, || {
            tracing::info!(target: "abyss_hadal_core::shell", "ours");
            tracing::info!(target: "hadal::ipc", "binary");
            tracing::info!(target: "tide", "tide binary");
            tracing::info!(target: "wgpu_core::device", "theirs");
            tracing::warn!(target: "wgpu_core::device", "their warning");
            tracing::debug!(target: "port_harness::link", "too fine");
        });
        assert!(out.contains("ours") && out.contains("binary") && out.contains("tide binary"), "{out}");
        assert!(!out.contains("theirs"), "{out}");
        assert!(out.contains("their warning"), "{out}");
        assert!(!out.contains("too fine"), "{out}");
    }

    /// Info would otherwise put `Surface::present:` and the like in front of the message.
    #[test]
    fn lines_logged_inside_a_timing_span_do_not_show_it() {
        let (f, _) = Filters::parse(Some(("HADAL_LOG", "info")));
        let out = capture(f.file, || {
            let _timing = tracing::info_span!(target: "wgpu_core::present", "Surface::present").entered();
            let _ours = tracing::info_span!(target: TIMING_TARGET, "update").entered();
            let _other = tracing::info_span!(target: "port_harness::link", "request").entered();
            tracing::info!(target: "hadal::gui", "hello");
        });
        assert!(out.contains("request: hadal::gui: hello"), "{out}");
        assert!(!out.contains("present") && !out.contains("update"), "{out}");
    }

    /// The default setup must leave wgpu's other profiling scopes off: there are over 100 a frame.
    #[test]
    fn only_probed_timing_spans_are_on_by_default() {
        let filters = Filters::parse(None).0;
        let probe = SpanProbe { krate: "wgpu_core", names: &["Surface::present"], sink: Box::new(|_, _, _| {}) };
        let layers: Vec<BoxedLayer> =
            vec![stderr_layer(filters.stderr).boxed(), file_layer(Buf::default(), filters.file).boxed(), probe.layer().boxed()];
        tracing::subscriber::with_default(tracing_subscriber::registry().with(layers), || {
            assert!(!tracing::info_span!(target: "wgpu_core::present", "Surface::present").is_disabled());
            assert!(tracing::info_span!(target: "wgpu_core::device::queue", "Queue::submit").is_disabled());
            assert!(tracing::info_span!(target: TIMING_TARGET, "update").is_disabled());
        });
    }

    #[test]
    fn a_spec_applies_to_both_outputs_and_stderr_never_shows_panics() {
        let (f, bad) = Filters::parse(Some(("HADAL_LOG", "debug")));
        assert!(bad.is_none());
        let file = capture(f.file, || tracing::debug!(target: "port_harness::link", "fine"));
        assert!(file.contains("fine"), "{file}");
        let stderr = capture(f.stderr, || {
            tracing::debug!(target: "port_harness::link", "fine");
            tracing::error!(target: PANIC_TARGET, "boom");
        });
        assert!(stderr.contains("fine") && !stderr.contains("boom"), "{stderr}");
    }

    #[test]
    fn a_bad_spec_falls_back_to_defaults_and_says_why() {
        let (f, bad) = Filters::parse(Some(("HADAL_LOG", "port_harness=loud")));
        let bad = bad.expect("reported");
        assert!(bad.starts_with("HADAL_LOG=\"port_harness=loud\" is not a valid filter"), "{bad}");
        let stderr = capture(f.stderr, || {
            tracing::info!(target: "abyss_hadal_shell", "chatter");
            tracing::warn!(target: "abyss_hadal_shell", "problem");
        });
        assert!(!stderr.contains("chatter") && stderr.contains("problem"), "{stderr}");
    }

    #[test]
    fn open_file_creates_the_folder_and_writes_a_daily_file() {
        let root = std::env::temp_dir().join(format!("hadal-log-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = Paths { config: None, state: Some(root.clone()), cache: None };
        let (writer, guard, dir) = open_file("unit", &paths).unwrap().unwrap();
        assert_eq!(dir, root.join("logs"));
        let sub = tracing_subscriber::registry().with(file_layer(writer, EnvFilter::new("info")));
        tracing::subscriber::with_default(sub, || tracing::info!(target: "abyss_hadal_log", "hello file"));
        drop(guard);
        let files: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
        assert_eq!(files.len(), 1, "{files:?}");
        let name = files[0].file_name().unwrap().to_string_lossy().to_string();
        assert!(name.starts_with("unit.") && name.ends_with(".log"), "{name}");
        assert!(std::fs::read_to_string(&files[0]).unwrap().contains("hello file"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn no_state_folder_means_no_file() {
        assert!(open_file("unit", &Paths { config: None, state: None, cache: None }).unwrap().is_none());
    }
}
