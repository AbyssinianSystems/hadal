// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a saved document holds besides its source and its edits (ADR-063): the images its brushes name,
//! and what its engine wants kept.

use abyss_hadal_app::{
    App, CommandSpec, Commands, DocId, EngineDocs, ExportTo, Kept, Kind, Painter, ParamKind, ParamSpec, Peek, PortEngine, link_and_peek,
};
use abyss_hadal_core::{Config, Invocation, Shell, Value};
use brush_model::Stroke;
use brush_model::commands::Target;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// What the engine found kept, each time it saw a document.
type Found = Arc<Mutex<Vec<Option<Vec<u8>>>>>;

#[derive(Clone, Debug, Default, PartialEq)]
struct Canvas(Vec<Stroke>);

struct Paints(Found);

impl App for Paints {
    type Doc = Canvas;

    fn id(&self) -> &'static str {
        "paints"
    }
    fn commands(&self, _: &mut Commands<Canvas>) {}
    fn file_types(&self) -> &'static [&'static str] {
        &["paint"]
    }
    fn document_type(&self) -> Option<&'static str> {
        Some("painted")
    }
    fn new_doc(&self, _: &Path) -> Canvas {
        Canvas::default()
    }
    fn painter(&self) -> Option<&dyn Painter<Canvas>> {
        Some(self)
    }
    fn engines(&mut self) -> Vec<Box<dyn PortEngine<Canvas>>> {
        vec![Box::new(Engine { found: self.0.clone(), strokes: 0 })]
    }
}

impl Painter<Canvas> for Paints {
    fn target(&self, _: &Canvas) -> Result<Target, String> {
        Ok(Target { layer: 1, mask: None })
    }
    fn paint(&self, doc: &mut Canvas, _: Target, stroke: Stroke) -> Result<(), String> {
        doc.0.push(stroke);
        Ok(())
    }
}

/// Keeps a line that says how many strokes it had, in two parts. Nothing without strokes.
struct Engine {
    found: Found,
    strokes: usize,
}

impl PortEngine<Canvas> for Engine {
    fn port(&self) -> &'static str {
        "canvas"
    }
    fn sync(&mut self, docs: &mut EngineDocs<Canvas>) -> Result<(), String> {
        for d in docs.iter() {
            self.strokes = d.state().0.len();
            self.found.lock().unwrap().push(d.kept().map(|p| std::fs::read(p).unwrap()));
        }
        Ok(())
    }
    fn export(&mut self, _: DocId, _: &mut ExportTo) -> Result<u64, String> {
        Err("no".into())
    }
    fn keep(&mut self, _: DocId) -> Option<Kept> {
        let parts = vec![b"strokes: ".as_slice().into(), self.strokes.to_string().into_bytes().into()];
        (self.strokes > 0).then_some(Kept(parts))
    }
}

struct Test {
    s: Shell,
    canvases: Peek<Canvas>,
    found: Found,
    dir: PathBuf,
}

impl Test {
    fn new(dir: &Path) -> Test {
        let found = Found::default();
        let config = Config { documents_dir: Some(dir.join("state")), journal: true, ..Config::default() };
        let (app, canvases) = link_and_peek(Paints(found.clone()));
        let s = Shell::new(config, vec![app]).0;
        Test { s, canvases, found, dir: dir.into() }
    }
    fn path(&mut self, id: &str, name: &str) -> Result<String, String> {
        let path = self.dir.join(name).to_str().unwrap().to_string();
        self.s.run(&Invocation::new(id).arg("path", Value::Text(path))).map_err(|e| e.to_string())
    }
    fn stroke(&mut self, brush: &str) -> Result<String, String> {
        let text = |t: &str| Value::Text(t.into());
        let stroke = Invocation::new("brush.stroke").arg("layer", text("1")).arg("points", text("1,2")).arg("brush", text(brush));
        self.s.run(&stroke).map_err(|e| e.to_string())
    }
    /// What the images of the strokes hold.
    fn images(&self) -> Vec<Vec<u8>> {
        let strokes = &self.canvases.state(self.s.docs().active_id().unwrap()).unwrap().0;
        strokes.iter().flat_map(|s| s.setup.brush.images()).flatten().map(|p| std::fs::read(p).unwrap()).collect()
    }
    fn found(&self) -> Option<Vec<u8>> {
        self.found.lock().unwrap().last().unwrap().clone()
    }
}

/// `a.painted` in `dir`: two strokes with a tip that changed in between, and one undone.
fn saved(dir: &Path) {
    std::fs::write(dir.join("in.paint"), b"in").unwrap();
    let mut t = Test::new(dir);
    t.path("file.open", "in.paint").unwrap();
    let tip = format!("tip={}", dir.join("tip.png").display().to_string().replace('/', "%2F"));
    assert!(t.stroke(&tip).unwrap_err().contains("tip.png"), "no such file");
    for image in ["one", "two, longer", "three"] {
        std::fs::write(dir.join("tip.png"), image).unwrap();
        t.stroke(&tip).unwrap();
    }
    t.s.run(&Invocation::new("history.undo")).unwrap();
    std::fs::remove_file(dir.join("tip.png")).unwrap();
    assert_eq!(t.images(), [b"one".to_vec(), b"two, longer".to_vec()]);
    t.path("file.save_as", "a.painted").unwrap();
    t.s.run(&Invocation::new("app.quit")).unwrap();
}

#[test]
fn a_document_holds_the_images_of_its_brushes_and_what_its_engine_keeps() {
    let d = tempfile::tempdir().unwrap();
    saved(d.path());
    let bytes = std::fs::read(d.path().join("a.painted")).unwrap();
    let here = d.path().file_name().unwrap().to_str().unwrap().as_bytes();
    assert!(!bytes.windows(here.len()).any(|w| w == here), "it names no folder of this computer");
    std::fs::rename(d.path().join("a.painted"), d.path().join("b.painted")).unwrap();
    // Saved again by a shell that never had the originals.
    for _ in 0..2 {
        let mut t = Test::new(d.path());
        t.path("file.open", "b.painted").unwrap();
        assert_eq!(t.found().unwrap(), b"strokes: 2");
        t.s.run(&Invocation::new("file.save")).unwrap();
        t.s.run(&Invocation::new("history.redo")).unwrap();
        assert_eq!(t.images(), [b"one".to_vec(), b"two, longer".to_vec(), b"three".to_vec()]);
        t.s.run(&Invocation::new("app.quit")).unwrap();
    }
}

/// So that builds from before format 2 open it.
#[test]
fn a_document_without_either_stays_in_the_first_format() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("in.paint"), b"in").unwrap();
    let mut t = Test::new(d.path());
    t.path("file.open", "in.paint").unwrap();
    let format = |name: &str| {
        let text = String::from_utf8_lossy(&std::fs::read(d.path().join(name)).unwrap()).into_owned();
        text.split_once("format = ").unwrap().1.chars().next().unwrap()
    };
    t.path("file.save_as", "plain.painted").unwrap();
    t.stroke("size=3").unwrap();
    t.path("file.save_as", "painted.painted").unwrap();
    assert_eq!((format("plain.painted"), format("painted.painted")), ('1', '2'));
}

/// The archive's entries, for a copy with some of them changed.
fn rewrite(from: &Path, to: &Path, change: impl Fn(&str, Vec<u8>) -> Option<(String, Vec<u8>)>) {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(from).unwrap()).unwrap();
    let mut out = zip::ZipWriter::new(std::fs::File::create(to).unwrap());
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).unwrap();
        let name = entry.name().unwrap().to_string();
        let mut bytes = vec![];
        std::io::Read::read_to_end(&mut entry, &mut bytes).unwrap();
        if let Some((name, bytes)) = change(&name, bytes) {
            out.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut out, &bytes).unwrap();
        }
    }
    out.finish().unwrap();
}

#[test]
fn a_document_from_a_newer_hadal_is_refused_and_says_so() {
    let d = tempfile::tempdir().unwrap();
    saved(d.path());
    rewrite(&d.path().join("a.painted"), &d.path().join("new.painted"), |name, bytes| {
        let text = |b: Vec<u8>| String::from_utf8(b).unwrap().replace("format = 2", "format = 3").into_bytes();
        Some((name.into(), if name == "document.toml" { text(bytes) } else { bytes }))
    });
    let mut t = Test::new(d.path());
    let e = t.path("file.open", "new.painted").unwrap_err();
    assert!(e.contains("a newer Hadal wrote it, so update Hadal to open it") && e.contains("format 3"), "{e}");
    assert!(t.s.docs().is_empty());
}

#[test]
fn a_document_cannot_reach_outside_itself() {
    let d = tempfile::tempdir().unwrap();
    saved(d.path());
    let good = d.path().join("a.painted");
    let mut t = Test::new(d.path());
    // An image that is not there, and one whose name leads elsewhere.
    rewrite(&good, &d.path().join("lost.painted"), |name, bytes| (!name.starts_with("files/")).then(|| (name.into(), bytes)));
    rewrite(&good, &d.path().join("out.painted"), |name, bytes| {
        let name = name.strip_prefix("files/").map_or(name.into(), |hash| format!("files/../../../reached-{hash}"));
        Some((name, bytes))
    });
    // One of the user's own files.
    std::fs::write(d.path().join("mine.png"), b"mine").unwrap();
    let mine = d.path().join("mine.png").display().to_string().replace('/', "%2F").replace('\\', "\\\\");
    rewrite(&good, &d.path().join("mine.painted"), |name, bytes| {
        let Some(text) = String::from_utf8(bytes.clone()).ok().filter(|_| name == "history.hcl") else { return Some((name.into(), bytes)) };
        let (before, rest) = text.split_once("tip=files%2F").unwrap();
        let after = rest.split_once(' ').unwrap().1;
        Some((name.into(), format!("{before}tip={mine} {after}").into_bytes()))
    });
    for name in ["lost.painted", "out.painted", "mine.painted"] {
        let e = t.path("file.open", name).unwrap_err();
        assert!(e.contains("which it does not hold"), "{e}");
    }
    let reached = || std::fs::read_dir(d.path()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("reached"));
    assert!(!reached() && t.s.docs().is_empty());
    // What engines keep is only a cache: the document opens without it, and never writes elsewhere.
    rewrite(&good, &d.path().join("cache.painted"), |name, bytes| {
        Some((if name.starts_with("kept/") { "kept/../../reached.png".into() } else { name.into() }, bytes))
    });
    t.path("file.open", "cache.painted").unwrap();
    assert_eq!((t.found(), t.images().len()), (None, 2));
    assert!(!reached());
}

/// An app whose documents hold files: where each one is, and what it was called.
struct Holds;

type Held = Vec<(PathBuf, String)>;

impl App for Holds {
    type Doc = Held;

    fn id(&self) -> &'static str {
        "holds"
    }
    fn commands(&self, r: &mut Commands<Held>) {
        let path = ParamSpec::required("path", ParamKind::Path, "The file").kept("name");
        let name = ParamSpec::optional("name", ParamKind::Text, Value::Text(String::new()), "Its name");
        r.register(CommandSpec::new("holds.put", "Put", Kind::Edit).needs_document().param(path).param(name), |d, a| {
            if a.text("name") == "bad" {
                return Err("not that one".into());
            }
            d.push((a.text("path").into(), a.text("name").into()));
            Ok(())
        });
    }
    fn file_types(&self) -> &'static [&'static str] {
        &["thing"]
    }
    fn document_type(&self) -> Option<&'static str> {
        Some("things")
    }
    fn new_doc(&self, _: &Path) -> Held {
        vec![]
    }
    fn place(&self) -> Option<&'static str> {
        Some("holds.put")
    }
}

/// The files an edit names are the document's own from then on (#348).
#[test]
fn a_document_holds_the_files_that_are_put_in_it() {
    let d = tempfile::tempdir().unwrap();
    let at = |name: &str| d.path().join(name);
    let start = || {
        let config = Config { documents_dir: Some(at("state")), journal: true, ..Config::default() };
        let (app, docs) = link_and_peek(Holds);
        (Shell::new(config, vec![app]).0, docs)
    };
    let (mut s, docs) = start();
    let run = |s: &mut Shell, id: &str, name: &str| {
        s.run(&Invocation::new(id).arg("path", Value::Text(at(name).display().to_string()))).map_err(|e| e.to_string())
    };
    // What each file holds, and its name.
    let has = |s: &Shell, docs: &Peek<Held>| -> Vec<(String, String)> {
        let held = docs.state(s.docs().active_id().unwrap()).unwrap();
        held.iter().map(|(p, name)| (std::fs::read_to_string(p).unwrap(), name.clone())).collect()
    };
    let want = |all: &[(&str, &str)]| all.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
    std::fs::write(at("in.thing"), "in").unwrap();
    assert_eq!((s.place(), s.drop_file(&at("in.thing")).id.as_str()), (None, "file.open"), "nothing is open");
    run(&mut s, "file.open", "in.thing").unwrap();
    assert_eq!(s.drop_file(&at("a.THING")).id, "holds.put");
    assert_eq!(s.drop_file(&at("saved.things")).id, "file.open", "a document of its own");

    assert!(run(&mut s, "holds.put", "a b.thing").unwrap_err().contains("a b.thing"), "no such file");
    std::fs::write(at("a b.thing"), "one").unwrap();
    s.run(&s.drop_file(&at("a b.thing"))).unwrap();
    std::fs::write(at("a b.thing"), "two").unwrap();
    s.run(&s.drop_file(&at("a b.thing")).arg("name", Value::Text("Mine".into()))).unwrap();
    std::fs::write(at("bad.thing"), "bad").unwrap();
    assert!(run(&mut s, "holds.put", "bad.thing").unwrap_err().contains("not that one"));
    std::fs::remove_file(at("a b.thing")).unwrap();
    let both = want(&[("one", "a b"), ("two", "Mine")]);
    assert_eq!(has(&s, &docs), both);
    run(&mut s, "history.export_recipe", "out/r.hcl").unwrap();
    s.run(&Invocation::new("history.undo")).unwrap();
    run(&mut s, "file.save_as", "saved.things").unwrap();
    s.run(&Invocation::new("app.quit")).unwrap();
    drop((s, docs));

    // Only what the document and the recipe have is left, somewhere else.
    std::fs::create_dir(at("moved")).unwrap();
    for name in ["saved.things", "out"] {
        std::fs::rename(at(name), at("moved").join(name)).unwrap();
    }
    let (mut s, docs) = start();
    run(&mut s, "file.open", "moved/saved.things").unwrap();
    assert_eq!(has(&s, &docs), both[..1]);
    s.run(&Invocation::new("history.redo")).unwrap();
    assert_eq!(has(&s, &docs), both);
    run(&mut s, "file.open", "in.thing").unwrap();
    run(&mut s, "recipe.apply", "moved/out/r.hcl").unwrap();
    std::fs::remove_dir_all(at("moved/out")).unwrap();
    assert_eq!(has(&s, &docs), both);
    s.run(&Invocation::new("app.quit")).unwrap();

    // One of the user's own files, named by a document from somebody else.
    std::fs::write(at("mine.thing"), "mine").unwrap();
    let mine = at("mine.thing").display().to_string().replace('\\', "\\\\");
    rewrite(&at("moved/saved.things"), &at("moved/bad.things"), |name, bytes| {
        let Some(text) = String::from_utf8(bytes.clone()).ok().filter(|_| name == "history.hcl") else { return Some((name.into(), bytes)) };
        let (before, rest) = text.split_once("\"files/").unwrap();
        Some((name.into(), format!("{before}\"{mine}\"{}", rest.split_once('"').unwrap().1).into_bytes()))
    });
    let (mut s, _docs) = start();
    let e = run(&mut s, "file.open", "moved/bad.things").unwrap_err();
    assert!(e.contains("which it does not hold"), "{e}");
}
