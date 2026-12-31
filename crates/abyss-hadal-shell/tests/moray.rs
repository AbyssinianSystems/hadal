// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Moray in the suite, end to end: `hadal run` with Moray and its engine, each in its own process. What each
//! command does to pictures and sound is tested in Moray's own repository.

mod common;

use std::path::{Path, PathBuf};

/// Three seconds with sound, 30 pictures a second.
const FILM: &[u8] = include_bytes!("../../abyss-hadal-adapter-video/tests/files/coarse.mkv");

/// Moray's engine is an empty program without FFmpeg, by the rule of the adapter's `build.rs`. CI has it on
/// Linux and Windows and says so with `HADAL_REQUIRE_FFMPEG`.
fn has_engine() -> bool {
    let default = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/engines/ffmpeg");
    let home = std::env::var_os("HADAL_FFMPEG").map_or(default, PathBuf::from);
    let there = home.join("built").exists();
    assert!(there || std::env::var("HADAL_REQUIRE_FFMPEG").is_err(), "there is no FFmpeg in {}", home.display());
    if !there {
        eprintln!("skipped: Moray has no engine without FFmpeg (scripts/build-ffmpeg)");
    }
    there
}

fn run(dir: &Path, name: &str, commands: &str) -> String {
    let file = format!("hadal {{\n  required_commands {{\n    hadal = 1\n    moray = 1\n  }}\n}}\n{commands}");
    std::fs::write(dir.join(name), file).unwrap();
    let mut c = common::hadal();
    for state in ["HADAL_CONFIG_DIR", "HADAL_STATE_DIR", "HADAL_CACHE_DIR"] {
        c.env(state, dir.join("state"));
    }
    let out = c.current_dir(dir).args(["run", name]).env_remove("HADAL_LOG").env_remove("RUST_LOG").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{name}:\n{text}\n{}", String::from_utf8_lossy(&out.stderr));
    text
}

#[test]
fn a_film_is_cut_exported_saved_and_opened_again() {
    if !has_engine() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("film.mkv"), FILM).unwrap();
    let export = |file: &str| format!("command \"file.export\" {{\n  path = \"{file}\"\n}}\n");
    let commands = [
        "command \"moray.new\" {\n  width  = 320\n  height = 180\n}\n",
        "command \"moray.add_clip\" {\n  path = \"film.mkv\"\n}\n",
        "command \"moray.trim\" {\n  clip = 1\n  end  = 60\n}\n",
        "command \"moray.add_clip\" {\n  path = \"film.mkv\"\n}\n",
        "command \"moray.move_clip\" {\n  clip = 4\n  to   = 50\n}\n",
        &export("cut.mp4"),
        &export("cut.otio"),
        "command \"history.export_recipe\" {\n  path = \"cut.recipe.hcl\"\n}\n",
        "command \"file.save_as\" {\n  path = \"cut\"\n}\ncommand \"app.engine_status\" {}\n",
    ];
    let out = run(d.path(), "make.hcl", &commands.concat());
    assert!(out.contains("(moray): clips=4 frames=140 size=320x180 ") && out.contains("pixels=320x180"), "{out}");
    let status = out.lines().find(|l| l.contains("app.engine_status")).unwrap();
    assert!(status.contains("video: up, pid "), "the engine has its own process: {status}");
    assert!(std::fs::read_to_string(d.path().join("cut.recipe.hcl")).unwrap().contains("moray.move_clip"));

    // The film and the document open, the timeline is imported, and the document is still the same edit.
    let open = |file: &str| format!("command \"file.open\" {{\n  path = \"{file}\"\n}}\n");
    let import = "command \"moray.new\" {}\ncommand \"moray.import_timeline\" {\n  path = \"cut.otio\"\n}\n".to_string();
    let again = [open("cut.mp4"), import, open("cut.moray"), export("again.otio"), export("again.mp4")];
    let out = run(d.path(), "again.hcl", &again.concat());
    let docs: Vec<_> = out.lines().filter(|l| l.starts_with("doc ")).collect();
    assert_eq!(docs.len(), 3, "{out}");
    for (doc, clips) in docs.iter().zip([2, 4, 4]) {
        assert!(doc.contains(&format!("clips={clips} frames=140 size=320x180 ")), "{doc}");
    }
    let read = |name: &str| std::fs::read(d.path().join(name)).unwrap();
    let text = |name: &str| String::from_utf8(read(name)).unwrap().replace("\"again\"", "\"cut\"");
    assert_eq!(text("again.otio"), text("cut.otio"));
    assert!(read("again.mp4") == read("cut.mp4"), "the same edit makes the same film");
}

/// It says which file, and nothing crashes.
#[test]
fn what_is_no_film_is_refused() {
    if !has_engine() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("no.mp4"), b"no film").unwrap();
    std::fs::write(
        d.path().join("run.hcl"),
        "hadal {\n  required_commands {\n    hadal = 1\n  }\n}\ncommand \"file.open\" {\n  path = \"no.mp4\"\n}\n",
    )
    .unwrap();
    let state = d.path().join("state");
    let mut c = common::hadal();
    c.current_dir(d.path()).args(["run", "run.hcl"]);
    let out = c.env("HADAL_STATE_DIR", &state).env("HADAL_CONFIG_DIR", &state).env("HADAL_CACHE_DIR", &state).output().unwrap();
    let said = [out.stdout, out.stderr].concat();
    let said = String::from_utf8_lossy(&said);
    assert!(!out.status.success() && said.contains("no.mp4") && !said.contains("panicked"), "{said}");
}
