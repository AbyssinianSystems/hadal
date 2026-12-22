// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Runner tests with fake cases: no adapter, supervisor or pool is started.

use super::*;
use crate::descriptor::{Lane, Liveness, Version};
use std::sync::atomic::{AtomicU32, Ordering};

struct Fake;

impl PortDescriptor for Fake {
    const NAME: &'static str = "fake";
    const RESOURCE_PREFIX: &'static str = "test";
    const VERSION: Version = Version { major: 1, minor: 0, patch: 0 };
    const WIRE_CONSTS: &'static [u64] = &[];
    type Request = ();
    type Reply = ();
    type Event = ();
    fn lane(_: &()) -> Lane {
        Lane::Interactive
    }
    fn liveness(_: &()) -> Liveness {
        Liveness::Deadline(Duration::from_secs(1))
    }
    fn idempotent(_: &()) -> bool {
        true
    }
    fn coalesce_key(_: &()) -> Option<u64> {
        None
    }
}

enum Behave {
    Pass,
    Fail,
    Panic,
    Hang,
    Sleep(Duration),
    /// Passes only if `env.transport` matches.
    SeesTransport(Transport),
    Measured,
}

struct FakeCase {
    name: &'static str,
    behave: Behave,
    requires: &'static [&'static str],
    process_only: bool,
}

fn case(name: &'static str, behave: Behave) -> Box<dyn Case<Fake>> {
    Box::new(FakeCase { name, behave, requires: &[], process_only: false })
}

impl Case<Fake> for FakeCase {
    fn name(&self) -> &str {
        self.name
    }
    fn kind(&self) -> CaseKind {
        CaseKind::Functional
    }
    fn requires(&self) -> &[&str] {
        self.requires
    }
    fn process_only(&self) -> bool {
        self.process_only
    }
    fn timeout(&self) -> Duration {
        Duration::from_millis(200)
    }
    fn run<'a>(&'a self, env: &'a Env<Fake>) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            match &self.behave {
                Behave::Pass => Outcome::Pass,
                Behave::Fail => Outcome::Fail("expected 3, got 4".into()),
                Behave::Panic => panic!("boom in case"),
                Behave::Hang => {
                    tokio::time::sleep(Duration::from_secs(3600)).await;
                    Outcome::Pass
                }
                Behave::Sleep(d) => {
                    tokio::time::sleep(*d).await;
                    Outcome::Pass
                }
                Behave::SeesTransport(t) => {
                    Outcome::from_result(if env.transport == *t { Ok(()) } else { Err(format!("saw {:?}", env.transport)) })
                }
                Behave::Measured => Outcome::Measured("p50 1 us".into()),
            }
        })
    }
}

fn launcher() -> Launcher<Fake> {
    Arc::new(|_| Launch::InProcess(Arc::new(|| panic!("fake cases never start an adapter"))))
}

fn outcome<'r>(r: &'r Report, name: &str, t: Transport) -> &'r Outcome {
    &r.cases.iter().find(|c| c.name == name && c.transport == t).unwrap_or_else(|| panic!("{name} on {t:?} missing")).outcome
}

async fn run_fake(cases: &[Box<dyn Case<Fake>>], transports: &[Transport], caps: Result<Vec<String>, String>, calls: &AtomicU32) -> Report {
    run_with(cases, &launcher(), transports, |_env| {
        calls.fetch_add(1, Ordering::SeqCst);
        let caps = caps.clone();
        Box::pin(async move { caps })
    })
    .await
}

const BOTH: [Transport; 2] = [Transport::Process, Transport::InProcess];

#[tokio::test]
async fn pass_and_fail_are_reported_per_transport() {
    let cases = vec![case("ok", Behave::Pass), case("bad", Behave::Fail), case("timed", Behave::Measured)];
    let calls = AtomicU32::new(0);
    let r = run_fake(&cases, &BOTH, Ok(vec![]), &calls).await;
    assert_eq!(r.cases.len(), 6);
    for t in BOTH {
        assert_eq!(outcome(&r, "ok", t), &Outcome::Pass);
        assert_eq!(outcome(&r, "timed", t), &Outcome::Measured("p50 1 us".into()));
        assert_eq!(outcome(&r, "bad", t), &Outcome::Fail("expected 3, got 4".into()));
    }
    assert!(!r.passed());
    // No case needs capabilities, so no adapter is started to look them up.
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn panic_is_a_failure_and_the_run_continues() {
    let cases = vec![case("explodes", Behave::Panic), case("after", Behave::Pass)];
    let r = run_fake(&cases, &[Transport::InProcess], Ok(vec![]), &AtomicU32::new(0)).await;
    match outcome(&r, "explodes", Transport::InProcess) {
        Outcome::Fail(m) => assert!(m.contains("panicked") && m.contains("boom in case"), "{m}"),
        o => panic!("{o:?}"),
    }
    assert_eq!(outcome(&r, "after", Transport::InProcess), &Outcome::Pass);
}

#[tokio::test]
async fn hang_times_out_as_failure() {
    let cases = vec![case("hangs", Behave::Hang), case("after", Behave::Pass)];
    let t0 = Instant::now();
    let r = run_fake(&cases, &[Transport::Process], Ok(vec![]), &AtomicU32::new(0)).await;
    assert!(t0.elapsed() < Duration::from_secs(5));
    match outcome(&r, "hangs", Transport::Process) {
        Outcome::Fail(m) => assert!(m.contains("timed out"), "{m}"),
        o => panic!("{o:?}"),
    }
    assert_eq!(outcome(&r, "after", Transport::Process), &Outcome::Pass);
}

#[tokio::test]
async fn capability_gate_skips_and_looks_up_once_per_transport() {
    let cases: Vec<Box<dyn Case<Fake>>> = vec![
        Box::new(FakeCase { name: "needs-x", behave: Behave::Pass, requires: &["x.cap"], process_only: false }),
        Box::new(FakeCase { name: "needs-y", behave: Behave::Pass, requires: &["y.cap"], process_only: false }),
        Box::new(FakeCase { name: "needs-y-z", behave: Behave::Pass, requires: &["y.cap", "z.cap"], process_only: false }),
    ];
    let calls = AtomicU32::new(0);
    let r = run_fake(&cases, &BOTH, Ok(vec!["y.cap".into()]), &calls).await;
    for t in BOTH {
        assert_eq!(outcome(&r, "needs-x", t), &Outcome::Skipped("missing capability: x.cap".into()));
        assert_eq!(outcome(&r, "needs-y", t), &Outcome::Pass);
        assert_eq!(outcome(&r, "needs-y-z", t), &Outcome::Skipped("missing capability: z.cap".into()));
    }
    assert!(r.passed(), "skips are not failures");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn capability_lookup_failure_fails_gated_cases_only() {
    let cases: Vec<Box<dyn Case<Fake>>> = vec![
        Box::new(FakeCase { name: "gated", behave: Behave::Pass, requires: &["x.cap"], process_only: false }),
        case("plain", Behave::Pass),
    ];
    let r = run_fake(&cases, &[Transport::Process], Err("adapter would not start".into()), &AtomicU32::new(0)).await;
    match outcome(&r, "gated", Transport::Process) {
        Outcome::Fail(m) => assert!(m.contains("capability lookup failed") && m.contains("would not start"), "{m}"),
        o => panic!("{o:?}"),
    }
    assert_eq!(outcome(&r, "plain", Transport::Process), &Outcome::Pass);
}

#[tokio::test]
async fn capability_lookup_panic_is_caught() {
    let cases: Vec<Box<dyn Case<Fake>>> =
        vec![Box::new(FakeCase { name: "gated", behave: Behave::Pass, requires: &["x.cap"], process_only: false })];
    let r = run_with(&cases, &launcher(), &[Transport::InProcess], |_| Box::pin(async { panic!("todo: supervisor") })).await;
    match outcome(&r, "gated", Transport::InProcess) {
        Outcome::Fail(m) => assert!(m.contains("panicked: todo: supervisor"), "{m}"),
        o => panic!("{o:?}"),
    }
}

#[tokio::test]
async fn process_only_case_is_skipped_in_process() {
    let cases: Vec<Box<dyn Case<Fake>>> =
        vec![Box::new(FakeCase { name: "kills", behave: Behave::Pass, requires: &[], process_only: true })];
    let r = run_fake(&cases, &BOTH, Ok(vec![]), &AtomicU32::new(0)).await;
    assert_eq!(outcome(&r, "kills", Transport::Process), &Outcome::Pass);
    assert!(matches!(outcome(&r, "kills", Transport::InProcess), Outcome::Skipped(m) if m.contains("process only")));
}

#[tokio::test]
async fn env_carries_the_transport_under_test() {
    let cases = vec![case("p", Behave::SeesTransport(Transport::Process)), case("i", Behave::SeesTransport(Transport::InProcess))];
    let r = run_fake(&cases, &BOTH, Ok(vec![]), &AtomicU32::new(0)).await;
    assert_eq!(outcome(&r, "p", Transport::Process), &Outcome::Pass);
    assert_eq!(outcome(&r, "i", Transport::InProcess), &Outcome::Pass);
    assert!(matches!(outcome(&r, "p", Transport::InProcess), Outcome::Fail(_)));
}

#[tokio::test]
async fn elapsed_is_recorded() {
    // The gap leaves room for a stalled runner: "quick" only has to finish faster than the sleep.
    let nap = Duration::from_millis(150);
    let cases = vec![case("sleeps", Behave::Sleep(nap)), case("quick", Behave::Pass)];
    let r = run_fake(&cases, &[Transport::Process], Ok(vec![]), &AtomicU32::new(0)).await;
    assert!(r.cases[0].elapsed >= nap, "{:?}", r.cases[0].elapsed);
    assert!(r.cases[1].elapsed < nap, "{:?}", r.cases[1].elapsed);
}

#[test]
fn to_text_lines_and_totals() {
    let mk = |name: &str, kind, transport, outcome, ms| CaseReport {
        name: name.into(),
        kind,
        transport,
        outcome,
        elapsed: Duration::from_millis(ms),
    };
    let r = Report {
        cases: vec![
            mk("handshake accepted", CaseKind::Protocol, Transport::Process, Outcome::Pass, 12),
            mk("tint", CaseKind::Functional, Transport::InProcess, Outcome::Fail("max delta 9 > 2".into()), 3),
            mk("crash", CaseKind::Robustness, Transport::InProcess, Outcome::Skipped("process only".into()), 0),
            mk("trips", CaseKind::Performance, Transport::Process, Outcome::Measured("p50 80 us".into()), 250),
        ],
    };
    let text = r.to_text();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines,
        [
            "PASS  protocol     process     handshake accepted     12 ms",
            "FAIL  functional   in-process  tint                  3.0 ms  max delta 9 > 2",
            "SKIP  robustness   in-process  crash                 0.0 ms  process only",
            "MEAS  performance  process     trips                 250 ms  p50 80 us",
            "4 runs: 1 passed, 1 failed, 1 skipped, 1 measured",
        ]
    );
    assert!(!r.passed());
}

#[test]
fn empty_report_passes() {
    let r = Report::default();
    assert!(r.passed());
    assert_eq!(r.to_text(), "0 runs: 0 passed, 0 failed, 0 skipped, 0 measured\n");
}

#[test]
fn summarize_percentiles() {
    let mut times: Vec<Duration> = (1..=1000).rev().map(Duration::from_micros).collect();
    assert_eq!(cases::summarize(&mut times), "1000 round trips: p50 501 us, p99 991 us, max 1000 us");
    assert_eq!(cases::summarize(&mut []), "0 round trips");
}

struct NoFixtures;

impl Fixtures<Fake> for NoFixtures {
    fn slow_request(&self) {}
    fn quick_request(&self) {}
    fn hang_request(&self) {}
    fn crash_request(&self) {}
    fn write_read_lease_request(&self, _: Lease) {}
    fn malformed_request(&self) -> ((), Vec<std::sync::Arc<std::fs::File>>) {
        ((), vec![])
    }
    fn wrong_major_launch(&self, _: Transport) -> Launch<Fake> {
        unimplemented!()
    }
    fn commit_tiles<'a>(&'a self, _: &'a Session<Fake>) -> BoxFuture<'a, Result<Vec<Lease>, crate::PortError>> {
        unimplemented!()
    }
}

#[test]
fn shared_cases_cover_the_design_list() {
    let cases = shared_cases::<Fake>(Arc::new(NoFixtures));
    let summary: Vec<(&str, CaseKind, bool)> = cases.iter().map(|c| (c.name(), c.kind(), c.process_only())).collect();
    use CaseKind::*;
    assert_eq!(
        summary,
        [
            ("handshake accepted", Protocol, false),
            ("major version mismatch rejected", Protocol, false),
            ("unknown message answered InvalidRequest", Protocol, false),
            ("cancel mid-operation", Protocol, false),
            ("kill mid-write leaves committed tiles intact", Robustness, true),
            ("write to a read lease faults, tile intact", Robustness, true),
            ("malformed input gives EngineError", Robustness, false),
            ("deadline exceeded gives AdapterLost and restart", Robustness, false),
            ("1000 small round trips", Performance, false),
        ]
    );
    assert!(cases.iter().all(|c| c.requires().is_empty()));
}
