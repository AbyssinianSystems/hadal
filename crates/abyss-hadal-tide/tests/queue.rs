// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The export queue (issue #14, ADR-020) end to end: `tide queue` and `hadal run` against one
//! queue folder, with the runner (`tide queue run`) driving real `hadal serve` processes and the
//! stub adapter, as `gate.rs` does for `tide build`.

mod common;

use abyss_hadal_port_stub::StubState;
use abyss_hadal_port_stub_conformance::{TOLERANCE, reference};
use common::{TempDir, hadal, stub_file};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

/// One queue folder and the workflows it runs, all under one temp folder.
struct Fixture {
    root: TempDir,
}

impl Fixture {
    fn new(name: &str) -> Fixture {
        Fixture { root: TempDir::new(&format!("queue-{name}")) }
    }

    fn queue(&self) -> PathBuf {
        self.root.0.join("state/queue")
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_tide"));
        c.arg("queue").args(args).current_dir(&self.root.0).env("HADAL_STATE_DIR", self.root.0.join("state"));
        if args.first() == Some(&"run") {
            c.arg("-hadal").arg(hadal());
        }
        c
    }

    fn tide(&self, args: &[&str]) -> Output {
        self.cmd(args).output().expect("run tide")
    }

    /// Runs `tide queue ARGS`, expects it to succeed and returns its stdout.
    fn ok(&self, args: &[&str]) -> String {
        let o = self.tide(args);
        assert!(o.status.success(), "tide queue {args:?}: {}", text(&o));
        // stdout only: the shell's warnings (a slow engine request, say) reach stderr.
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    /// A workflow folder `name` with inputs a and b and `extra` before the export.
    fn workflow(&self, name: &str, extra: &str) -> PathBuf {
        let d = self.root.0.join(name);
        std::fs::create_dir_all(d.join("in")).unwrap();
        stub_file(&d.join("in/a.hstb"), 70, 9, 0);
        stub_file(&d.join("in/b.hstb"), 5, 66, 40);
        std::fs::write(d.join("w.tide.hcl"), workflow(extra)).unwrap();
        d.join("w.tide.hcl")
    }

    /// Each entry's status, in order.
    fn statuses(&self) -> Vec<String> {
        let list = self.ok(&["list"]);
        list.lines().skip(1).map(|l| l.split_whitespace().nth(1).unwrap().to_string()).collect()
    }

    fn reason(&self, id: u64) -> String {
        let show = self.ok(&["show", &id.to_string()]);
        show.lines().take_while(|l| !l.starts_with("build ")).skip(2).map(str::trim).collect::<Vec<_>>().join("\n")
    }
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

fn workflow(extra: &str) -> String {
    format!(
        r##"
hadal {{
  required_commands {{
    hadal = 1
    stub  = 1
  }}
}}
source "folder" "in" {{
  path = "in"
  glob = "*.hstb"
}}
build "q" {{
  sources = ["source.folder.in"]
  step "stub" "invert" {{
    command "stub.invert" {{}}
  }}
{extra}
  step "stub" "tint" {{
    command "stub.set_tint" {{
      color = "#ff8800"
    }}
  }}
  post-processor "export" {{
    path = "out/${{input.stem}}.hstb"
  }}
}}
"##
    )
}

fn arg(p: &Path) -> String {
    p.display().to_string()
}

/// `tide build` of the same workflow in a fresh copy: what a queued run must write.
fn built_by_tide_build(f: &Fixture, extra: &str, approve: &[&str]) -> PathBuf {
    let wf = f.workflow("reference", extra);
    let mut c = Command::new(env!("CARGO_BIN_EXE_tide"));
    c.args(["build", "w.tide.hcl", "-hadal"]).arg(hadal()).current_dir(wf.parent().unwrap()).env("HADAL_STATE_DIR", f.root.0.join("state"));
    for a in approve {
        c.args(["-approve", a]);
    }
    let o = c.output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    wf.parent().unwrap().join("out")
}

#[test]
fn queued_workflows_run_in_order_and_write_what_tide_build_writes() {
    let f = Fixture::new("order");
    let (one, two) = (f.workflow("one", ""), f.workflow("two", ""));
    assert!(f.ok(&["add", &arg(&one)]).contains("queued entry 1"));
    assert!(f.ok(&["add", &arg(&two)]).contains("queued entry 2"));
    assert_eq!(f.statuses(), ["pending", "pending"]);
    let ran = f.ok(&["run"]);
    // One after the other, in order.
    assert_eq!(ran.lines().collect::<Vec<_>>(), ["entry 1: complete", "entry 2: complete"], "{ran}");
    assert_eq!(f.statuses(), ["complete", "complete"]);
    let want = built_by_tide_build(&f, "", &[]);
    for wf in [&one, &two] {
        for n in ["a", "b"] {
            let got = std::fs::read(wf.parent().unwrap().join(format!("out/{n}.hstb"))).unwrap();
            assert_eq!(got, std::fs::read(want.join(format!("{n}.hstb"))).unwrap(), "{}: {n}", wf.display());
        }
    }
    // Every input and row of the run, with its state.
    let show = f.ok(&["show", "1"]);
    for want in
        ["entry 1: complete", "build \"q\"", "complete  in/a.hstb", "complete  stub.invert", "complete  stub.tint", "complete  export"]
    {
        assert!(show.contains(want), "{want}:\n{show}");
    }
    assert!(!show.contains("planned") && !show.contains("running"), "{show}");
    // The build's text log, as `tide build` prints it.
    let log = std::fs::read_to_string(f.queue().join("runs/1.log")).unwrap();
    let export = format!("export -> {}", Path::new("out").join("a.hstb").display());
    assert!(log.contains("+ a.hstb") && log.contains(&export) && log.contains("done; state in"), "{log}");
    // A drained queue: the runner has nothing to do and says nothing.
    assert_eq!(f.ok(&["run"]), "");
    f.ok(&["remove", "1"]);
    assert_eq!(f.statuses(), ["complete"]);
    assert!(!f.queue().join("runs/1.toml").exists());
}

/// `rounds` rounds of building and closing the 100-megapixel test image, as commands of one
/// step: one long request, about a second a round in a debug build.
fn slow_rounds(rounds: usize) -> String {
    (0..rounds)
        .map(|_| {
            r#"
    command "doc.new_test" {
      pattern = "large"
    }
    command "file.close" {}"#
        })
        .collect()
}

#[test]
fn a_killed_runner_restarts_the_entry_and_reruns_only_what_did_not_finish() {
    // Two builds: `fast` finishes and is saved to Tide's state (every build saves at its end),
    // then the runner is killed while `slow` runs.
    let wf = format!(
        r##"
hadal {{
  required_commands {{
    hadal = 1
    stub  = 1
  }}
}}
source "folder" "in" {{
  path = "in"
  glob = "*.hstb"
}}
build "fast" {{
  sources = ["source.folder.in"]
  step "stub" "invert" {{
    command "stub.invert" {{}}
  }}
  post-processor "export" {{
    path = "out/fast-${{input.stem}}.hstb"
  }}
}}
build "slow" {{
  sources = ["source.folder.in"]
  step "stub" "slow" {{{}
  }}
  post-processor "export" {{
    path = "out/slow-${{input.stem}}.hstb"
  }}
}}
"##,
        slow_rounds(3)
    );
    let f = Fixture::new("restart");
    let file = f.workflow("one", "");
    let dir = file.parent().unwrap().to_path_buf();
    std::fs::write(&file, wf).unwrap();
    f.ok(&["add", &arg(&file)]);
    let mut runner = f.cmd(&["run"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let state = dir.join("w.tidestate.toml");
    let until = Instant::now() + Duration::from_secs(120);
    while !std::fs::read_to_string(&state).is_ok_and(|s| s.contains("[builds.fast.inputs")) {
        assert!(Instant::now() < until, "the fast build never finished");
        assert!(runner.try_wait().unwrap().is_none(), "the runner ended before it was killed");
        std::thread::sleep(Duration::from_millis(20));
    }
    // Killed outright: no destructor runs, so the queue still says running. Its shell goes with
    // it (#116).
    runner.kill().unwrap();
    runner.wait().unwrap();
    assert_eq!(f.statuses(), ["running"]);
    assert!(!dir.join("out/slow-a.hstb").exists(), "killed before the slow build exported");

    assert_eq!(f.ok(&["run"]).trim(), "entry 1: complete");
    let show = f.ok(&["show", "1"]);
    let builds: Vec<&str> = show.split("build \"").skip(1).collect();
    assert_eq!(builds.len(), 2, "{show}");
    for want in ["cached    in/a.hstb", "cached    in/b.hstb"] {
        assert!(builds[0].starts_with("fast") && builds[0].contains(want), "{want}:\n{show}");
    }
    for want in ["complete  in/a.hstb", "complete  in/b.hstb"] {
        assert!(builds[1].starts_with("slow") && builds[1].contains(want), "{want}:\n{show}");
    }
    for n in ["fast-a", "fast-b", "slow-a", "slow-b"] {
        assert!(dir.join(format!("out/{n}.hstb")).exists(), "{n}");
    }
}

const SHARED: &str = r##"
  pause "review" {
    message = "look at the inverted set"
  }
"##;

const PER_FILE: &str = r##"
  pause "review" {
    message  = "look at each inverted file"
    approval = "per_file"
  }
"##;

#[test]
fn a_waiting_entry_does_not_hold_up_the_queue_and_continues_once_approved() {
    let f = Fixture::new("pause");
    let (shared, plain, per_file) = (f.workflow("shared", SHARED), f.workflow("plain", ""), f.workflow("perfile", PER_FILE));
    for wf in [&shared, &plain, &per_file] {
        f.ok(&["add", &arg(wf)]);
    }
    let ran = f.ok(&["run"]);
    assert!(ran.contains("entry 1: waiting: waiting at pause review in build q;"), "{ran}");
    assert!(ran.contains("entry 2: complete") && ran.contains("entry 3: waiting"), "{ran}");
    assert_eq!(f.statuses(), ["waiting", "complete", "waiting"]);
    let show = f.ok(&["show", "1"]);
    assert!(show.contains("waiting   in/a.hstb") && show.contains("waiting   pause review"), "{show}");
    assert!(show.contains("complete  stub.invert") && show.contains("planned   stub.tint"), "{show}");
    assert!(!shared.parent().unwrap().join("out").exists());
    // The run file says what approves each pause, for the shell's Queue panel.
    let pause = |id: u64| {
        let run = std::fs::read_to_string(f.queue().join(format!("runs/{id}.toml"))).unwrap();
        (run.matches("name = \"q.review\"").count(), run.matches("per_file = true").count())
    };
    assert_eq!((pause(1), pause(3)), ((2, 0), (2, 2)));

    // Shared: one approval continues every file.
    assert_eq!(f.ok(&["approve", "1", "review"]).trim(), "entry 1: pending");
    assert_eq!(f.ok(&["run"]).trim(), "entry 1: complete");
    let want = built_by_tide_build(&f, SHARED, &["review"]);
    for n in ["a", "b"] {
        let got = std::fs::read(shared.parent().unwrap().join(format!("out/{n}.hstb"))).unwrap();
        assert_eq!(got, std::fs::read(want.join(format!("{n}.hstb"))).unwrap(), "{n}");
    }

    // Per file: each approval lets one file through.
    f.ok(&["approve", "3", "review=a.hstb"]);
    assert!(f.ok(&["run"]).contains("entry 3: waiting"));
    let out = per_file.parent().unwrap().join("out");
    assert!(out.join("a.hstb").exists() && !out.join("b.hstb").exists());
    // a changes after its approval. Approving b must not approve a again (issue #48).
    let a = per_file.parent().unwrap().join("in/a.hstb");
    let original = std::fs::read(&a).unwrap();
    stub_file(&a, 8, 8, 77);
    f.ok(&["approve", "3", "review=b.hstb"]);
    assert!(f.ok(&["run"]).contains("entry 3: waiting"));
    let show = f.ok(&["show", "3"]);
    assert!(show.contains("waiting   in/a.hstb") && show.contains("complete  in/b.hstb"), "{show}");
    std::fs::write(&a, original).unwrap();
    f.ok(&["approve", "3", "review=a.hstb"]);
    assert_eq!(f.ok(&["run"]).trim(), "entry 3: complete");
    let show = f.ok(&["show", "3"]);
    assert!(show.contains("cached    in/a.hstb") && show.contains("cached    in/b.hstb"), "{show}");
    assert!(out.join("b.hstb").exists());

    // Nothing is left waiting, so there is nothing to approve.
    let o = f.tide(&["approve", "3", "review"]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("entry 3 is complete"), "{}", text(&o));
}

#[test]
fn a_failed_entry_says_what_tide_build_says_and_the_queue_moves_on() {
    let broken = r##"
  step "stub" "broken" {
    command "history.redo" {}
  }
"##;
    let f = Fixture::new("fail");
    let (bad, _good) = (f.workflow("bad", broken), f.workflow("good", ""));
    // Added by a path from the current folder, as `tide build` below is run: on macOS the temp
    // folder is a symlink (`/var` to `/private/var`) and the error text names the path.
    f.ok(&["add", "bad/w.tide.hcl"]);
    f.ok(&["add", "good/w.tide.hcl"]);
    let ran = f.ok(&["run"]);
    assert!(ran.contains("entry 1: failed") && ran.contains("entry 2: complete"), "{ran}");
    let o = Command::new(env!("CARGO_BIN_EXE_tide"))
        .args(["build", "w.tide.hcl", "-hadal"])
        .arg(hadal())
        .current_dir(bad.parent().unwrap())
        .env("HADAL_STATE_DIR", f.root.0.join("state"))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&o.stderr);
    let printed = &stderr[stderr.find("error: ").expect("tide build prints the error") + "error: ".len()..];
    let printed = printed.lines().map(str::trim).collect::<Vec<_>>().join("\n");
    assert_eq!(f.reason(1), printed);
    assert!(printed.contains("nothing to redo"), "{printed}");
    let show = f.ok(&["show", "1"]);
    assert!(show.contains("failed    in/a.hstb") && show.contains("failed    stub.broken"), "{show}");
    assert!(show.contains("planned   in/b.hstb"), "{show}");
}

/// Waits for `child` up to `limit`; kills it and fails past that.
fn wait(child: &mut Child, limit: Duration) -> Output {
    let until = Instant::now() + limit;
    while Instant::now() < until {
        if child.try_wait().unwrap().is_some() {
            return Output { status: child.wait().unwrap(), stdout: read(child.stdout.take()), stderr: read(child.stderr.take()) };
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    panic!("still running after {limit:?}");
}

fn read(r: Option<impl std::io::Read>) -> Vec<u8> {
    let mut v = vec![];
    if let Some(mut r) = r {
        r.read_to_end(&mut v).unwrap();
    }
    v
}

#[test]
fn a_cancel_stops_the_running_entry_and_the_next_one_runs() {
    // One long request: thirty rounds of the 100-megapixel test image.
    let rounds = slow_rounds(30);
    let slow = format!("  step \"stub\" \"slow\" {{{rounds}\n  }}\n");
    let f = Fixture::new("cancel");
    let (long, next) = (f.workflow("long", &slow), f.workflow("next", ""));
    f.ok(&["add", &arg(&long)]);
    f.ok(&["add", &arg(&next)]);
    let mut runner = f.cmd(&["run"]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    // The run file appears once the entry is planned and its shell about to start.
    let until = Instant::now() + Duration::from_secs(60);
    while !f.queue().join("runs/1.toml").exists() {
        assert!(Instant::now() < until, "entry 1 never started");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(f.statuses()[0], "running");
    // One runner per queue.
    let o = f.tide(&["run"]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("another runner is already running the queue"), "{}", text(&o));
    // A running entry cannot be removed, only cancelled.
    assert!(text(&f.tide(&["remove", "1"])).contains("cancel it first"));

    let cancelled = Instant::now();
    assert_eq!(f.ok(&["cancel", "1"]).trim(), "entry 1: running; cancelling");
    let o = wait(&mut runner, Duration::from_secs(120));
    assert!(o.status.success(), "{}", text(&o));
    // Stopped in the middle of the request, not after thirty rounds of it.
    assert!(cancelled.elapsed() < Duration::from_secs(15), "{:?}: {}", cancelled.elapsed(), text(&o));
    let out = text(&o);
    assert!(out.contains("entry 1: failed: cancelled") && out.contains("entry 2: complete"), "{out}");
    assert_eq!(f.statuses(), ["failed", "complete"]);
    assert_eq!(f.reason(1), "cancelled");
    let show = f.ok(&["show", "1"]);
    assert!(show.contains("failed    stub.slow") && !show.contains("running"), "{show}");
    assert!(!long.parent().unwrap().join("out").exists());
}

/// The same store through the shell's own commands: what a command file, the palette and IPC
/// run.
#[test]
fn the_shell_queue_commands_change_the_same_queue() {
    let f = Fixture::new("shell");
    let wf = f.workflow("one", SHARED);
    let cmds = format!(
        r##"
hadal {{
  required_commands {{
    hadal = 1
  }}
}}
command "queue.add" {{
  path = "{}"
}}
command "queue.add" {{
  path = "one/w.tide.hcl"
  vars = "unused=1"
}}
command "queue.cancel" {{
  id = 2
}}
"##,
        wf.display().to_string().replace('\\', "\\\\")
    );
    std::fs::write(f.root.0.join("q.hcl"), cmds).unwrap();
    let shell = |file: &str| {
        let o = Command::new(hadal())
            .args(["run", file])
            .current_dir(&f.root.0)
            .env("HADAL_STATE_DIR", f.root.0.join("state"))
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", text(&o));
        text(&o)
    };
    let out = shell("q.hcl");
    assert!(out.contains("as entry 1") && out.contains("as entry 2") && out.contains("Cancelled entry 2"), "{out}");
    assert_eq!(f.statuses(), ["pending", "failed"]);
    assert!(f.ok(&["show", "2"]).contains("var unused = 1"));
    assert!(f.ok(&["run"]).contains("entry 1: waiting"));
    std::fs::write(
        f.root.0.join("approve.hcl"),
        "hadal {\n  required_commands {\n    hadal = 1\n  }\n}\ncommand \"queue.approve\" {\n  id    = 1\n  pause = \"review\"\n}\ncommand \"queue.remove\" {\n  id = 2\n}\n",
    )
    .unwrap();
    let out = shell("approve.hcl");
    assert!(out.contains("Approved review for entry 1; it is pending") && out.contains("Removed entry 2"), "{out}");
    assert_eq!(f.ok(&["run"]).trim(), "entry 1: complete");
    assert_eq!(f.statuses(), ["complete"]);
}

/// A `hadal serve` standing in for the GUI: killed on drop.
struct Shell(Child);

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Add, cancel and approve over IPC (`hadal send`), and a running entry that outlives the shell
/// that queued it: the runner is its own process (ADR-020), so closing every window leaves it be.
#[test]
fn ipc_reaches_the_queue_and_the_runner_outlives_the_shell() {
    use std::io::{BufRead, BufReader, Write};
    let rounds = slow_rounds(4);
    let slow = format!("  step \"stub\" \"slow\" {{{rounds}\n  }}\n");
    let f = Fixture::new("ipc");
    let (long, cut) = (f.workflow("long", &slow), f.workflow("cut", ""));
    let name = format!("queue-test-ipc-{}", std::process::id());
    let mut child = Command::new(hadal())
        .args(["serve", &name])
        .env("HADAL_STATE_DIR", f.root.0.join("state"))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start hadal serve");
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    assert!(line.starts_with("listening on"), "got {line:?}");
    let shell = Shell(child);
    let send = |body: String| {
        let mut c = Command::new(hadal())
            .args(["send", "--to", &name, "-"])
            .env("HADAL_STATE_DIR", f.root.0.join("state"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin.take().unwrap().write_all(body.as_bytes()).unwrap();
        let o = wait(&mut c, Duration::from_secs(60));
        assert!(o.status.success(), "{}", text(&o));
        text(&o)
    };
    let esc = |p: &Path| p.display().to_string().replace('\\', "\\\\");
    let add = |p: &Path| format!("command \"queue.add\" {{\n  path = \"{}\"\n}}\n", esc(p));
    let out = send(format!("hadal {{\n  required_commands {{\n    hadal = 1\n  }}\n}}\n{}{}", add(&long), add(&cut)));
    assert!(out.contains("as entry 1") && out.contains("as entry 2"), "{out}");
    send("hadal {\n  required_commands {\n    hadal = 1\n  }\n}\ncommand \"queue.cancel\" {\n  id = 2\n}\n".into());
    assert_eq!(f.statuses(), ["pending", "failed"]);

    let mut runner = f.cmd(&["run"]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let until = Instant::now() + Duration::from_secs(60);
    while f.statuses()[0] != "running" {
        assert!(Instant::now() < until, "entry 1 never started");
        std::thread::sleep(Duration::from_millis(50));
    }
    // Every window closed: the shell goes, the run carries on to the end.
    drop(shell);
    let o = wait(&mut runner, Duration::from_secs(120));
    assert!(o.status.success() && text(&o).contains("entry 1: complete"), "{}", text(&o));
    assert_eq!(f.statuses(), ["complete", "failed"]);
}

/// A runner in the background: killed on drop.
struct Runner(Child);

impl Drop for Runner {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A watch folder (issue #16, ADR-027): files that land start runs by themselves, a pause still
/// waits for a person, and an approval covers its own run's files and no later ones.
#[test]
fn a_watch_folder_queues_runs_and_approves_nothing() {
    let f = Fixture::new("watch");
    let wf = f.workflow("one", SHARED);
    let dir = wf.parent().unwrap().to_path_buf();
    let folder = std::fs::read_to_string(&wf).unwrap();
    assert!(text(&f.tide(&["watch", &arg(&wf)])).contains("no build uses a `source \"watch\"`"));
    std::fs::write(&wf, folder.replace("source \"folder\"", "source \"watch\"").replace("source.folder.in", "source.watch.in")).unwrap();
    // b lands later.
    std::fs::rename(dir.join("in/b.hstb"), dir.join("b.hstb")).unwrap();
    std::fs::write(
        f.root.0.join("w.hcl"),
        "hadal {\n  required_commands {\n    hadal = 1\n  }\n}\ncommand \"queue.watch\" {\n  path = \"one/w.tide.hcl\"\n}\n",
    )
    .unwrap();
    let shell = |file: &str| {
        let o = Command::new(hadal())
            .args(["run", file])
            .current_dir(&f.root.0)
            .env("HADAL_STATE_DIR", f.root.0.join("state"))
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", text(&o));
        text(&o)
    };
    assert!(shell("w.hcl").contains("as watch 1"));
    assert!(text(&f.tide(&["watch", &arg(&wf)])).contains("watch 1 already"), "the shell and the CLI share the store");
    // Without -watch the runner does not look.
    assert_eq!(f.ok(&["run"]), "");
    assert!(f.statuses().is_empty());

    let _runner = Runner(f.cmd(&["run", "-watch"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let until = |want: &[&str]| {
        let end = Instant::now() + Duration::from_secs(60);
        while f.statuses() != want {
            assert!(Instant::now() < end, "{want:?}, got:\n{}", f.ok(&["list"]));
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    until(&["waiting"]);
    std::fs::rename(dir.join("b.hstb"), dir.join("in/b.hstb")).unwrap();
    until(&["waiting", "waiting"]);
    assert!(!dir.join("out").exists());
    f.ok(&["approve", "1", "review"]);
    until(&["complete", "waiting"]);
    assert!(dir.join("out/a.hstb").exists() && !dir.join("out/b.hstb").exists(), "b was not approved");
    let show = f.ok(&["show", "2"]);
    assert!(show.contains("watch 1") && show.contains("file in/b.hstb") && !show.contains("in/a.hstb"), "{show}");
    f.ok(&["approve", "2", "review"]);
    until(&["complete", "complete"]);
    let want = built_by_tide_build(&f, SHARED, &["review"]);
    for n in ["a.hstb", "b.hstb"] {
        assert_eq!(std::fs::read(dir.join("out").join(n)).unwrap(), std::fs::read(want.join(n)).unwrap(), "{n}");
    }

    std::fs::write(
        f.root.0.join("u.hcl"),
        "hadal {\n  required_commands {\n    hadal = 1\n  }\n}\ncommand \"queue.unwatch\" {\n  id = 1\n}\n",
    )
    .unwrap();
    assert!(f.ok(&["watches"]).contains("w.tide.hcl"));
    assert!(shell("u.hcl").contains("Stopped watch 1"));
    assert_eq!(f.ok(&["watches"]).lines().count(), 1);
}

/// The Phase 0c gate (issue #18, `docs/plan.md`): a watch folder starts a workflow that exports
/// through a policy. Runs the shipped example as it is. Files only land once the runner is
/// watching, one that breaks the policy fails its own run and exports nothing, and what does reach
/// `out/watched` is checked against the CPU reference renderer, not only against another run of
/// the same shell and adapter.
#[test]
fn gate_0c_a_watch_folder_starts_a_workflow_that_exports_through_a_policy() {
    let f = Fixture::new("gate-0c");
    let root = &f.root.0;
    let wf = root.join("examples/workflows/watch.tide.hcl");
    let drop = root.join("out/drop");
    for d in [wf.parent().unwrap(), &drop, &root.join("made")] {
        std::fs::create_dir_all(d).unwrap();
    }
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/workflows/watch.tide.hcl");
    std::fs::copy(example, &wf).unwrap();
    // Files are made elsewhere and moved in, so none is seen half written.
    let land = |name: &str, w: u32, h: u32| {
        let made = root.join("made").join(name);
        stub_file(&made, w, h, 40);
        let bytes = std::fs::read(&made).unwrap();
        std::fs::rename(made, drop.join(name)).unwrap();
        bytes
    };

    f.ok(&["watch", &arg(&wf)]);
    let _runner = Runner(f.cmd(&["run", "-watch"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let until = |want: &[&str]| {
        let end = Instant::now() + Duration::from_secs(60);
        while f.statuses() != want {
            assert!(Instant::now() < end, "{want:?}, got:\n{}", f.ok(&["list"]));
            std::thread::sleep(Duration::from_millis(50));
        }
    };

    land("wide.hstb", 2049, 3);
    until(&["failed"]);
    assert!(f.reason(1).contains("web_safe.max_width: at most 2048 wide (output.width = 2049)"), "{}", f.reason(1));
    let show = f.ok(&["show", "1"]);
    assert!(show.contains("failed    export"), "{show}");

    // At the limit, and the next file still runs.
    let input = land("fits.hstb", 2048, 3);
    until(&["failed", "complete"]);
    let show = f.ok(&["show", "2"]);
    assert!(show.contains("watch 1") && show.contains("fits.hstb") && !show.contains("wide.hstb"), "{show}");
    let out: Vec<_> = std::fs::read_dir(root.join("out/watched")).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(out, ["fits.hstb"], "only the file that meets the policy is exported");

    // Invert, then tint #ff8800 in linear light.
    let want = reference::render(&reference::decode(&input).unwrap(), &StubState { invert: true, tint: Some([0xFF, 0x88, 0x00]) });
    let got = reference::decode(&std::fs::read(root.join("out/watched/fits.hstb")).unwrap()).unwrap();
    assert_eq!((got.width, got.height), (want.width, want.height));
    reference::within(&got.rgba, &want.rgba, want.width, TOLERANCE).unwrap();
}
