// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Folder scans, filters and sidecar files on a real folder, through the library and `harbor`.

use abyss_hadal_harbor::{Asset, Query, rate, scan, tag, untag};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str, files: &[&str]) -> Dir {
        let d = std::env::temp_dir().join(format!("harbor-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for f in files {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"pixels").unwrap();
        }
        Dir(d)
    }
    fn p(&self, f: &str) -> PathBuf {
        self.0.join(f)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn names(dir: &Path, recursive: bool, q: &Query) -> Vec<String> {
    scan(dir, recursive).unwrap().assets.iter().filter(|a| q.matches(a)).map(Asset::name).collect()
}

const PACKET: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="2" xmp:Label="Blue"/></rdf:RDF></x:xmpmeta>"#;

#[test]
fn rates_tags_and_filters() {
    let d = Dir::new("filter", &["a.jpg", "B.PNG", "c.txt", ".hidden", "sub/d.jpg"]);
    rate(&d.p("a.jpg"), 4).unwrap();
    tag(&d.p("a.jpg"), " final ").unwrap();
    assert_eq!(tag(&d.p("a.jpg"), "FINAL").unwrap().meta.tags, ["final"], "one tag whatever the case");
    rate(&d.p("sub/d.jpg"), 5).unwrap();

    let all = Query::default();
    assert_eq!(names(&d.0, false, &all), ["B.PNG", "a.jpg", "c.txt"], "no sidecars, no hidden files");
    assert_eq!(scan(&d.0, false).unwrap().folders, [d.p("sub")]);
    let q = |min, tags: &[&str]| Query { min_rating: min, tags: tags.iter().map(|t| t.to_string()).collect(), ..Query::default() };
    assert_eq!(names(&d.0, false, &q(Some(4), &["Final"])), ["a.jpg"]);
    assert_eq!(names(&d.0, true, &q(Some(4), &[])), ["a.jpg", "d.jpg"]);
    assert_eq!(names(&d.0, false, &Query { types: vec![".png".into()], ..Query::default() }), ["B.PNG"]);
    assert_eq!(names(&d.0, false, &Query::default().name("b.p").unwrap()), ["B.PNG"], "text matches anywhere, any case");
    assert_eq!(names(&d.0, false, &Query::default().glob("*.png").unwrap()), [""; 0], "a glob is as written");

    assert!(untag(&d.p("a.jpg"), "Final").unwrap().meta.tags.is_empty());
    assert!(rate(&d.p("a.jpg"), 6).is_err());
    assert!(tag(&d.p("a.jpg"), "  ").is_err());
    assert!(rate(&d.p("a.jpg.xmp"), 1).unwrap_err().contains("is a sidecar"));
}

#[test]
fn an_unchanged_value_writes_nothing() {
    let d = Dir::new("noop", &["a.jpg"]);
    rate(&d.p("a.jpg"), 0).unwrap();
    untag(&d.p("a.jpg"), "x").unwrap();
    assert!(!d.p("a.jpg.xmp").exists());
}

/// Adobe names a sidecar `a.xmp`. Harbor uses it in place while only one file could own it.
#[test]
fn uses_an_adobe_sidecar_only_when_it_is_unambiguous() {
    let d = Dir::new("adobe", &["a.jpg"]);
    std::fs::write(d.p("a.xmp"), PACKET).unwrap();
    assert_eq!(rate(&d.p("a.jpg"), 3).unwrap().meta.rating, 3);
    assert!(!d.p("a.jpg.xmp").exists());
    let text = std::fs::read_to_string(d.p("a.xmp")).unwrap();
    assert_eq!(text, PACKET.replace("Rating=\"2\"", "Rating=\"3\""));

    std::fs::write(d.p("a.cr3"), b"raw").unwrap();
    assert_eq!(Asset::read(&d.p("a.jpg")).unwrap().meta.rating, 0, "could be the RAW's");
    rate(&d.p("a.jpg"), 5).unwrap();
    assert!(d.p("a.jpg.xmp").exists());
    assert_eq!(std::fs::read_to_string(d.p("a.xmp")).unwrap(), text);
}

#[test]
fn a_broken_sidecar_is_reported_and_never_overwritten() {
    let d = Dir::new("broken", &["a.jpg", "b.jpg"]);
    std::fs::write(d.p("a.jpg.xmp"), "<oops").unwrap();
    let a = Asset::read(&d.p("a.jpg")).unwrap();
    assert!(a.problem.unwrap().contains("not valid XML"));
    assert!(rate(&d.p("a.jpg"), 5).is_err());
    assert_eq!(std::fs::read_to_string(d.p("a.jpg.xmp")).unwrap(), "<oops");
    assert_eq!(names(&d.0, false, &Query { min_rating: Some(0), ..Query::default() }), ["b.jpg"], "an unknown rating matches no rating");
}

#[cfg(unix)]
#[test]
fn a_sidecar_is_as_readable_as_its_asset() {
    use std::os::unix::fs::PermissionsExt;
    let d = Dir::new("mode", &["a.jpg"]);
    std::fs::set_permissions(d.p("a.jpg"), std::fs::Permissions::from_mode(0o644)).unwrap();
    rate(&d.p("a.jpg"), 1).unwrap();
    let mode = || std::fs::metadata(d.p("a.jpg.xmp")).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(), 0o644);
    std::fs::set_permissions(d.p("a.jpg.xmp"), std::fs::Permissions::from_mode(0o664)).unwrap();
    rate(&d.p("a.jpg"), 2).unwrap();
    assert_eq!(mode(), 0o664, "an existing sidecar keeps its own");
}

fn harbor(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_harbor")).args(args).output().unwrap()
}

#[test]
fn command_line() {
    let d = Dir::new("cli", &["a.jpg", "b.jpg"]);
    let (dir, a, b) = (d.0.display().to_string(), d.p("a.jpg").display().to_string(), d.p("b.jpg").display().to_string());
    assert!(harbor(&["rate", "4", &a, &b]).status.success());
    assert!(harbor(&["tag", "final", &b]).status.success());
    let o = harbor(&["find", &dir, "-min-rating", "4", "-tag", "final", "-paths"]);
    assert_eq!(String::from_utf8_lossy(&o.stdout).trim_end(), b);
    let o = harbor(&["show", &b]);
    assert!(String::from_utf8_lossy(&o.stdout).contains("rating  4\ntags    final\n"));

    std::fs::write(d.p("a.jpg.xmp"), "<oops").unwrap();
    let o = harbor(&["find", &dir]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("a.jpg.xmp"));
    assert!(String::from_utf8_lossy(&o.stdout).contains("b.jpg"), "the rest is still listed");
    assert_eq!(harbor(&["find", &dir, "-nope", "x"]).status.code(), Some(2));
    assert_eq!(harbor(&["rate", "4"]).status.code(), Some(2));
}
