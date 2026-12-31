// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `hadal` as a process (issue #63): argument handling, `hadal commands`, `hadal paths`,
//! `hadal run`, `hadal check` and `hadal send`. No test here opens a window: bad GUI flags are refused before
//! the GUI starts. No document is opened either, so no adapter is needed.

mod common;

use abyss_hadal_core::SHELL_SET_VERSION;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};

const USAGE_EXIT: i32 = 2;

/// Per-test config and state folder, removed on drop, so tests never touch the real ones.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let p = std::env::temp_dir().join(format!("hadal-cli-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Scratch(p)
    }

    fn hadal(&self) -> Command {
        let mut c = common::hadal();
        c.env("HADAL_CONFIG_DIR", &self.0).env("HADAL_STATE_DIR", &self.0).env_remove("HADAL_LOG").env_remove("RUST_LOG");
        c.current_dir(&self.0).stdin(Stdio::null());
        c
    }

    fn run(&self, args: &[&str]) -> Out {
        Out::of(self.hadal().args(args).output().expect("run hadal"))
    }

    fn file(&self, name: &str, text: &str) -> PathBuf {
        let p = self.0.join(name);
        std::fs::write(&p, text).unwrap();
        p
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Out {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Out {
    fn of(o: Output) -> Out {
        Out { code: o.status.code(), stdout: String::from_utf8_lossy(&o.stdout).into(), stderr: String::from_utf8_lossy(&o.stderr).into() }
    }
}

/// The header every command file here opens with (ADR-007).
const PINS: &str = "hadal {\n  required_commands {\n    hadal = 1\n    stub  = 1\n  }\n}\n";

fn command(id: &str) -> String {
    format!("command \"{id}\" {{}}\n")
}

/// A running `hadal serve`, killed on drop.
struct Server(Child);

impl Server {
    fn start(s: &Scratch, name: &str) -> Server {
        let mut child = s.hadal().args(["serve", name]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("start hadal serve");
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        assert!(line.starts_with("listening on"), "got {line:?}");
        Server(child)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Issue #51: the build names itself, without starting logging or creating a folder.
#[test]
fn version_prints_the_build_line_and_writes_nothing() {
    let s = Scratch::new("version");
    for flag in ["--version", "-V"] {
        let o = s.run(&[flag]);
        assert_eq!(o.code, Some(0), "{}", o.stderr);
        let line = o.stdout.trim_end();
        assert!(line.starts_with(concat!("hadal ", env!("CARGO_PKG_VERSION"), " (commit ")) && line.ends_with(')'), "{line}");
        assert_eq!(line.lines().count(), 1, "{line}");
        assert!(o.stderr.is_empty(), "{}", o.stderr);
    }
    assert_eq!(std::fs::read_dir(&s.0).unwrap().count(), 0, "`hadal --version` created something");
}

#[test]
fn bad_arguments_print_usage_and_exit_2() {
    let s = Scratch::new("usage");
    let cases: &[&[&str]] = &[
        &["run"],
        &["run", "a.hcl", "b.hcl"],
        &["commands", "extra"],
        &["commands", "--engines"],
        &["check"],
        &["check", "a.hcl", "b.hcl"],
        &["serve", "a", "b"],
        &["send"],
        &["send", "--to", "name"],
        &["send", "--from", "name", "file.hcl"],
        // GUI flags: an unknown one, and one missing its value. Refused before any window.
        &["--bogus"],
        &["--open"],
        &["--shot"],
        &["--gallery"],
        &["--steps", "a.hcl"],
        &["--steps", "a.hcl", "--out"],
        &["--steps", "a.hcl", "--out", "dir", "--bench"],
        &["paths", "extra"],
        &["fonts"],
        &["fonts", "nope"],
        &["fonts", "list", "Inter"],
        &["fonts", "show"],
        &["fonts", "show", "Inter", "--weight", "400"],
        &["fonts", "find", "--weight", "400"],
        &["fonts", "find", "Inter", "--weight", "heavy"],
        &["fonts", "find", "Inter", "--project"],
        &["fonts", "check"],
    ];
    for args in cases {
        let o = s.run(args);
        assert_eq!(o.code, Some(USAGE_EXIT), "{args:?}: {}", o.stderr);
        assert!(o.stderr.starts_with("usage:\n  hadal ") && o.stdout.is_empty(), "{args:?}: {} / {}", o.stdout, o.stderr);
    }
    // Asked for: the same text, and success.
    for flag in ["-h", "--help"] {
        let o = s.run(&[flag]);
        assert_eq!(o.code, Some(0), "{flag}");
        assert!(o.stderr.contains("hadal send [--to NAME] FILE"), "{}", o.stderr);
    }
}

#[test]
fn commands_lists_every_command_with_set_kind_and_parameters() {
    let s = Scratch::new("commands");
    let o = s.run(&["commands"]);
    assert_eq!(o.code, Some(0), "{}", o.stderr);
    // The list, then a header to paste into a file.
    let (list, header) = o.stdout.split_once("\n\n").unwrap();
    let pins = abyss_hadal_core::recipe::parse(header).unwrap().pins;
    let pins: Vec<(&str, u32)> = pins.iter().map(|(set, v)| (set.as_str(), *v)).collect();
    assert_eq!(pins, [("brush", 2), ("hadal", SHELL_SET_VERSION), ("moray", 1), ("stub", 1), ("tyrian", 6)], "{header}");
    let lines: Vec<&str> = list.lines().collect();
    assert!(lines.len() > 20, "{}", o.stdout);
    for l in &lines {
        let mut cols = l.split_whitespace();
        let (id, set, kind) = (cols.next().unwrap(), cols.next().unwrap(), cols.next().unwrap());
        assert!(id.contains('.'), "{l}");
        assert_eq!(
            set,
            ["stub", "tyrian", "moray", "brush"].into_iter().find(|app| id.split('.').next() == Some(app)).unwrap_or("hadal"),
            "{l}"
        );
        assert!(["App", "View", "Edit"].contains(&kind), "{l}");
    }
    let row = |id: &str| lines.iter().find(|l| l.split_whitespace().next() == Some(id)).unwrap_or_else(|| panic!("no {id}")).to_string();
    assert!(row("file.open").contains("Mod+O") && row("file.open").ends_with("path: path"), "{}", row("file.open"));
    assert!(row("stub.set_tint").contains("Edit") && row("stub.set_tint").ends_with("color: color"), "{}", row("stub.set_tint"));
    assert!(row("doc.new_test").ends_with("pattern: text?"), "an optional parameter is marked: {}", row("doc.new_test"));
    // One row per command, no duplicates.
    let mut ids: Vec<&str> = lines.iter().map(|l| l.split_whitespace().next().unwrap()).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), lines.len());
}

/// Issue #46: the same commands for programs, with the build and the apps.
#[test]
fn commands_json_describes_the_build() {
    use abyss_hadal_core::schema::Schema;
    let s = Scratch::new("commands-json");
    let o = s.run(&["commands", "--json"]);
    assert_eq!(o.code, Some(0), "{}", o.stderr);
    let schema = Schema::parse(&o.stdout).unwrap();
    assert_eq!((schema.ipc, schema.build), (abyss_hadal_core::ipc::PROTOCOL_VERSION, abyss_hadal_log::build_id()));
    assert_eq!(schema.commands.len(), s.run(&["commands"]).stdout.lines().take_while(|l| !l.is_empty()).count());
    let sets: Vec<(&str, u32, u32)> = schema.sets.iter().map(|s| (s.name.as_str(), s.version, s.oldest)).collect();
    assert_eq!(sets, [("hadal", SHELL_SET_VERSION, 1), ("moray", 1, 1), ("stub", 1, 1), ("tyrian", 6, 1), ("brush", 2, 1)]);
    let tint = schema.commands.iter().find(|c| c.id == "stub.set_tint").unwrap();
    assert!(tint.set == "stub" && tint.needs_document && tint.params[0].kind == "color" && tint.params[0].default.is_none(), "{tint:?}");
    let invert = schema.commands.iter().find(|c| c.id == "stub.invert").unwrap();
    assert_eq!((invert.menu.as_deref(), invert.shortcut.as_deref()), (Some("Image"), Some("Mod+I")));
    assert_eq!((&tint.shortcut, &tint.help), (&None, &None), "left out, not empty");
    let stub = schema.apps.iter().find(|a| a.id == "stub").unwrap();
    assert_eq!((stub.file_types.join(","), stub.ports.join(",")), ("hstb".into(), "stub".into()));
    assert!(schema.engines.is_empty(), "engines start only when asked: {:?}", schema.engines);
}

#[test]
fn paths_follows_the_environment_and_writes_nothing() {
    let s = Scratch::new("paths");
    let o = s.run(&["paths"]);
    assert_eq!(o.code, Some(0), "{}", o.stderr);
    let dir = s.0.display().to_string();
    assert!(o.stdout.contains(&format!("config: {dir}")) && o.stdout.contains(&format!("state: {dir}")), "{}", o.stdout);
    assert!(o.stdout.contains("logs: ") && o.stdout.contains("cache: "), "{}", o.stdout);
    assert_eq!(std::fs::read_dir(&s.0).unwrap().count(), 0, "`hadal paths` created something");
}

// Issue #101: Tide reads these lines, so the format is pinned here.
#[test]
fn check_names_every_refused_command_and_runs_none() {
    let s = Scratch::new("check");
    // `doc.new_test` would open a document and `file.export` write a file if they ran.
    let export = "command \"file.export\" {\n  path = \"ran.png\"\n}\n";
    let good = s.file("good.hcl", &format!("{PINS}{}{}{export}", command("doc.new_test"), command("stub.invert")));
    let o = s.run(&["check", good.to_str().unwrap()]);
    assert_eq!((o.code, o.stdout.as_str()), (Some(0), ""), "{}", o.stderr);
    assert!(!s.0.join("ran.png").exists(), "check ran a command");

    // Every refusal, not only the first: an argument of the wrong form, an unknown id, an unknown argument and a missing one.
    let bad = [
        PINS.into(),
        command("stub.invert"),
        "command \"stub.set_tint\" {\n  color = \"a=b\"\n}\n".into(),
        command("stub.sharpen"),
        "command \"stub.invert\" {\n  amount = 2\n}\n".into(),
        command("stub.set_tint"),
    ]
    .concat();
    let o = s.run(&["check", s.file("bad.hcl", &bad).to_str().unwrap()]);
    assert_eq!(o.code, Some(1), "{}", o.stderr);
    let lines: Vec<&str> = o.stdout.lines().collect();
    assert_eq!(lines.len(), 4, "{}", o.stdout);
    assert!(lines[0].starts_with("command 2: `stub.set_tint` parameter `color`: "), "{}", o.stdout);
    assert_eq!(lines[1], "command 3: unknown command `stub.sharpen`");
    assert_eq!(lines[2], "command 4: `stub.invert` has no parameter `amount`");
    assert_eq!(lines[3], "command 5: `stub.set_tint` needs parameter `color`");

    // ADR-007: pins are checked first. A set this build lacks, one it is too old for, and one the
    // file uses but does not pin, with the line to add.
    let pins = "hadal {\n  required_commands {\n    wrasse = 1\n    stub = 7\n  }\n}\n";
    let o = s.run(&["check", s.file("pins.hcl", &format!("{pins}{}{}", command("stub.invert"), command("app.quit"))).to_str().unwrap()]);
    assert_eq!(o.code, Some(1), "{}", o.stderr);
    let lines: Vec<&str> = o.stdout.lines().collect();
    assert_eq!(lines[0], "pins: command set `stub` is pinned at version 7; this build reads versions 1 to 1");
    assert_eq!(lines[1], "pins: this build has no command set `wrasse`");
    let add = format!("pins: command set `hadal` is not pinned (`app.quit` is in it): add `hadal = {SHELL_SET_VERSION}` to ");
    assert!(lines[2].starts_with(&add), "{}", o.stdout);
    assert_eq!(lines.len(), 3, "{}", o.stdout);
    // `hadal run` refuses the same file whole, and one from before ADR-007 says where versions go.
    let o = s.run(&["run", "pins.hcl"]);
    assert!(o.code == Some(1) && o.stderr.contains("no command set `wrasse`") && o.stdout.is_empty(), "{} / {}", o.stdout, o.stderr);
    let old = s.file("old.hcl", "command \"stub.invert\" {\n  version = 1\n}\n");
    let o = s.run(&["check", old.to_str().unwrap()]);
    assert!(o.code == Some(1) && o.stderr.contains("pin the command set once"), "{}", o.stderr);

    // Stdin, as Tide sends it.
    let mut child = s.hadal().args(["check", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(command("stub.sharpen").as_bytes()).unwrap();
    let o = Out::of(child.wait_with_output().unwrap());
    assert_eq!((o.code, o.stdout.as_str()), (Some(1), "command 1: unknown command `stub.sharpen`\n"), "{}", o.stderr);

    // A file that cannot be read or parsed: exit 1 with the reason on stderr and no refusal lines.
    let o = s.run(&["check", "missing.hcl"]);
    assert_eq!(o.code, Some(1));
    assert!(o.stderr.starts_with("missing.hcl: ") && o.stdout.is_empty(), "{}", o.stderr);
    let o = s.run(&["check", s.file("syntax.hcl", "command {").to_str().unwrap()]);
    assert_eq!(o.code, Some(1));
    assert!(o.stderr.contains("syntax.hcl") && o.stdout.is_empty(), "{}", o.stderr);
}

#[test]
fn run_prints_a_line_per_command_and_fails_at_the_first_bad_one() {
    let s = Scratch::new("run");
    let good = s.file("good.hcl", &format!("{PINS}{}{}", command("doc.new_test"), command("view.zoom_in")));
    let o = s.run(&["run", good.to_str().unwrap()]);
    assert_eq!(o.code, Some(0), "{}", o.stderr);
    let lines: Vec<&str> = o.stdout.lines().collect();
    assert_eq!(lines.len(), 3, "{}", o.stdout);
    assert!(lines[0].starts_with("ok   doc.new_test: Opened ") && lines[1] == "ok   view.zoom_in: Zoom in", "{}", o.stdout);
    assert!(lines[2].starts_with("doc 1 ") && lines[2].contains("(shell)") && lines[2].contains("pixels="), "{}", o.stdout);

    // The failure and its place go to stderr, exit 1; what ran before it is not on stdout.
    let bad = s.file("bad.hcl", &format!("{PINS}{}{}{}", command("palette.open"), command("history.undo"), command("palette.close")));
    let o = s.run(&["run", bad.to_str().unwrap()]);
    assert_eq!(o.code, Some(1));
    assert!(o.stderr.contains("ok   palette.open") && o.stderr.contains("FAIL history.undo"), "{}", o.stderr);
    assert!(o.stderr.trim_end().ends_with("command 2 of 3 failed"), "{}", o.stderr);
    assert!(o.stdout.is_empty(), "{}", o.stdout);

    let o = s.run(&["run", "missing.hcl"]);
    assert_eq!(o.code, Some(1));
    assert!(o.stderr.starts_with("missing.hcl: "), "{}", o.stderr);
    let o = s.run(&["run", s.file("syntax.hcl", "command {").to_str().unwrap()]);
    assert_eq!(o.code, Some(1));
    assert!(o.stderr.contains("syntax.hcl"), "{}", o.stderr);
}

/// Issue #161: a step file with a mistake in it is refused before any window opens.
#[test]
fn steps_refuses_a_bad_file_and_names_the_step() {
    let s = Scratch::new("steps");
    let step = |body: &str| format!("{PINS}step \"Tint it\" {{\n{body}}}\n");
    let cases = [
        (step(&command("stub.sharpen")), "step \"Tint it\": unknown command `stub.sharpen`"),
        (step(&command("stub.set_tint")), "step \"Tint it\": `stub.set_tint` needs parameter `color`"),
        (step("capture \"a b\" {}\n"), "only letters"),
        (command("stub.invert"), "unknown block type `command`"),
    ];
    for (src, want) in cases {
        s.file("bad.hcl", &src);
        let o = s.run(&["--steps", "bad.hcl", "--out", "shots"]);
        assert_eq!(o.code, Some(1), "{}", o.stderr);
        assert!(o.stderr.starts_with("bad.hcl: ") && o.stderr.contains(want), "{}", o.stderr);
        assert!(!s.0.join("shots").exists());
    }
    assert_eq!(s.run(&["--steps", "missing.hcl", "--out", "shots"]).code, Some(1));
}

#[test]
fn send_runs_a_file_or_stdin_on_the_server_and_reports_failures() {
    let s = Scratch::new("send");
    let name = format!("cli-test-send-{}", std::process::id());
    let _server = Server::start(&s, &name);

    // A file: the server's log comes back on stdout.
    let good = s.file("good.hcl", &format!("{PINS}{}", command("doc.new_test")));
    let o = s.run(&["send", "--to", &name, good.to_str().unwrap()]);
    assert_eq!(o.code, Some(0), "{}", o.stderr);
    assert!(o.stdout.starts_with("ok   doc.new_test: Opened "), "{}", o.stdout);

    // The server keeps its state between requests: the document is still open.
    let mut child = s.hadal().args(["send", "--to", &name, "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(format!("{PINS}{}", command("view.zoom_in")).as_bytes()).unwrap();
    let o = Out::of(child.wait_with_output().unwrap());
    assert_eq!(o.code, Some(0), "{}", o.stderr);
    assert_eq!(o.stdout.trim_end(), "ok   view.zoom_in: Zoom in");

    // A failed command: the log goes to stderr and the exit code is 1.
    let bad = s.file("bad.hcl", &format!("{PINS}{}", command("history.undo")));
    let o = s.run(&["send", "--to", &name, bad.to_str().unwrap()]);
    assert_eq!(o.code, Some(1));
    assert!(o.stderr.contains("FAIL history.undo") && o.stdout.is_empty(), "{} / {}", o.stdout, o.stderr);

    // A file that is not there, before anything is sent.
    let o = s.run(&["send", "--to", &name, "missing.hcl"]);
    assert_eq!(o.code, Some(1));
    assert!(o.stderr.starts_with("missing.hcl: "), "{}", o.stderr);

    // Nobody listening under that name (also the default name's case: `hadal send FILE`).
    let nobody = format!("cli-test-nobody-{}", std::process::id());
    let o = s.run(&["send", "--to", &nobody, good.to_str().unwrap()]);
    assert_eq!(o.code, Some(1));
    assert!(o.stderr.starts_with(&format!("{nobody}: ")), "{}", o.stderr);
}

/// Issue #116: with `--exit-on-stdin-eof`, `serve` stops once its stdin closes, which is what
/// happens to a killed parent's pipe. Without the flag it ignores stdin.
#[test]
fn serve_exits_when_stdin_closes_if_asked() {
    let s = Scratch::new("stdin-eof");
    let name = format!("cli-eof-{}", std::process::id());
    let mut child = s
        .hadal()
        .args(["serve", &name, "--exit-on-stdin-eof"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start hadal serve");
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    assert!(line.starts_with("listening on"), "got {line:?}");
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(child.try_wait().unwrap().is_none(), "exited while stdin was open");
    drop(child.stdin.take());
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "{status}");
            break;
        }
        if std::time::Instant::now() > until {
            let _ = child.kill();
            panic!("serve still running 10 s after stdin closed");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Issue #15: the library changes through commands in a command file, and `hadal fonts` sees it.
/// The font's weight is changed to one no real Inter has, so an installed Inter cannot answer.
#[test]
fn fonts_are_imported_found_checked_and_removed() {
    let s = Scratch::new("fonts");
    let mut font = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/fonts/Inter-Regular.ttf")).unwrap();
    let record = (12..).step_by(16).find(|&r| &font[r..r + 4] == b"OS/2").unwrap();
    let os2 = u32::from_be_bytes(font[record + 8..record + 12].try_into().unwrap()) as usize;
    font[os2 + 4..os2 + 6].copy_from_slice(&437u16.to_be_bytes());
    std::fs::write(s.0.join("odd.ttf"), font).unwrap();
    let list = s.file("fonts.toml", "format = 1\n[[font]]\nfamily = \"Inter\"\nweight = 437\n");
    let list = list.to_str().unwrap();
    let find = ["fonts", "find", "Inter", "--weight", "437"];

    let o = s.run(&find);
    assert_eq!(o.code, Some(1));
    assert!(o.stderr.starts_with("Inter 437: missing"), "{}", o.stderr);
    assert_eq!(s.run(&["fonts", "check", list]).code, Some(1));

    // A relative path is relative to the command file.
    let import =
        s.file("import.hcl", "hadal {\n  required_commands {\n    hadal = 1\n  }\n}\ncommand \"font.import\" {\n  path = \"odd.ttf\"\n}\n");
    let o = s.run(&["run", import.to_str().unwrap()]);
    assert_eq!(o.stdout.trim_end(), "ok   font.import: Imported: odd.ttf (Inter 437)", "{}", o.stderr);

    let copy = s.0.join("fonts").join("odd.ttf");
    let o = s.run(&find);
    assert_eq!(o.code, Some(0), "{}", o.stderr);
    assert!(o.stdout.starts_with(&format!("source: library\nfile: {}\n", copy.display())), "{}", o.stdout);
    let o = s.run(&["fonts", "check", list]);
    assert_eq!((o.code, o.stdout.trim_end()), (Some(0), "1 fonts found and embeddable"), "{}", o.stderr);
    let o = s.run(&["fonts", "list"]);
    assert!(o.stdout.lines().any(|l| l.starts_with("library") && l.contains("437")), "{}", o.stdout);
    let o = s.run(&["fonts", "show", "Inter"]);
    assert!(o.stdout.contains("embedding: installable") && o.stdout.contains("Open Font License"), "{}", o.stdout);

    let remove =
        s.file("remove.hcl", "hadal {\n  required_commands {\n    hadal = 1\n  }\n}\ncommand \"font.remove\" {\n  file = \"odd.ttf\"\n}\n");
    assert_eq!(s.run(&["run", remove.to_str().unwrap()]).code, Some(0));
    assert!(!copy.exists() && s.0.join("odd.ttf").exists());
    assert_eq!(s.run(&find).code, Some(1));
}
