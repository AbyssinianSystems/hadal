// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! ADR-062: the shell gets by without the states of an app's documents. This app never shows them, as an
//! app in another process cannot. What a document holds is read from what its engine exports.

use abyss_hadal_app::{
    App, Args, Choices, CommandSpec, Commands, DocId, DocState, EngineDocs, EngineHealth, EngineRequest, HoldId, Kind, Link, Manifest,
    Painter, ParamKind, ParamSpec, PortEngine, Pyramid, Revision, Target, link,
};
use abyss_hadal_core::{Config, Invocation, Shell, Value};
use brush_model::Stroke;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::Sender;

struct Notes;

impl App for Notes {
    type Doc = String;

    fn id(&self) -> &'static str {
        "notes"
    }
    fn commands(&self, r: &mut Commands<String>) {
        let spec = |id, title, kind| {
            CommandSpec::new(id, title, kind).needs_document().param(ParamSpec::required("text", ParamKind::Text, "Text"))
        };
        r.register(spec("notes.append", "Append", Kind::Edit), |s, a| {
            s.push_str(a.text("text"));
            if a.text("text") == "bad" { Err("not that".into()) } else { Ok(()) }
        });
        r.register(spec("notes.mark", "Mark", Kind::View), |s, a| {
            *s = format!("{}|{}", s.split('|').next().unwrap(), a.text("text"));
            Ok(())
        });
    }
    fn file_types(&self) -> &'static [&'static str] {
        &["note"]
    }
    fn document_type(&self) -> Option<&'static str> {
        Some("notedoc")
    }
    fn new_doc(&self, source: &Path) -> String {
        std::fs::read_to_string(source).unwrap()
    }
    fn painter(&self) -> Option<&dyn Painter<String>> {
        Some(self)
    }
    fn engines(&mut self) -> Vec<Box<dyn PortEngine<String>>> {
        vec![Box::new(Engine(BTreeMap::new()))]
    }
}

impl Painter<String> for Notes {
    fn target(&self, _: &String) -> Result<Target, String> {
        Ok(Target { layer: 1, mask: None })
    }
    fn paint(&self, doc: &mut String, _: Target, stroke: Stroke) -> Result<(), String> {
        doc.push_str(&"*".repeat(stroke.points.len()));
        Ok(())
    }
}

struct Engine(BTreeMap<DocId, String>);

impl PortEngine<String> for Engine {
    fn port(&self) -> &'static str {
        "text"
    }
    fn sync(&mut self, docs: &mut EngineDocs<String>) -> Result<(), String> {
        self.0 = docs.iter().map(|d| (d.id(), d.state().clone())).collect();
        if self.0.values().any(|s| s.contains("refuse")) {
            return Err("refused".into());
        }
        for (id, s) in &self.0 {
            docs.set_pixels(*id, Pyramid::from_rgba8(1, 1, &[s.len() as u8; 4]));
        }
        Ok(())
    }
    fn export(&mut self, doc: DocId, path: &Path) -> Result<u64, String> {
        std::fs::write(path, &self.0[&doc]).map_err(|e| e.to_string())?;
        Ok(self.0[&doc].len() as u64)
    }
}

/// Leaves the states out of an app's answers.
struct Opaque(Arc<dyn Link>);

fn hide(state: DocState) -> DocState {
    DocState { view: None, ..state }
}

impl Link for Opaque {
    fn manifest(&self) -> Manifest {
        self.0.manifest()
    }
    fn upgrade(&self, from: u32, command: Invocation) -> Result<Invocation, String> {
        self.0.upgrade(from, command)
    }
    fn open(&self, doc: DocId, source: &Path) -> DocState {
        hide(self.0.open(doc, source))
    }
    fn close(&self, doc: DocId) {
        self.0.close(doc);
    }
    fn check(&self, doc: DocId, command: &str) -> Result<(), String> {
        self.0.check(doc, command)
    }
    fn run(&self, doc: DocId, command: &str, args: &Args) -> Result<DocState, String> {
        self.0.run(doc, command, args).map(hide)
    }
    fn create(&self, command: &str, args: &Args, to: PathBuf, done: Sender<Result<(), String>>) -> Result<String, String> {
        self.0.create(command, args, to, done)
    }
    fn restore(&self, doc: DocId, to: Revision) -> Result<DocState, String> {
        self.0.restore(doc, to).map(hide)
    }
    fn choices(&self, doc: DocId, source: &str) -> Choices {
        self.0.choices(doc, source)
    }
    fn target(&self, doc: DocId) -> Result<Target, String> {
        self.0.target(doc)
    }
    fn paint(&self, doc: DocId, target: Target, stroke: Stroke) -> Result<DocState, String> {
        self.0.paint(doc, target, stroke).map(hide)
    }
    fn hold(&self, states: &[(DocId, Revision)]) -> HoldId {
        self.0.hold(states)
    }
    fn release(&self, hold: HoldId) {
        self.0.release(hold);
    }
    fn engine(&self, port: &str, request: EngineRequest) {
        self.0.engine(port, request);
    }
    fn health(&self, port: &str) -> EngineHealth {
        self.0.health(port)
    }
    fn stop(&self) {
        self.0.stop();
    }
}

struct Test {
    s: Shell,
    dir: PathBuf,
}

impl Test {
    fn new(dir: &Path) -> Test {
        let config = Config { documents_dir: Some(dir.join("state")), journal: true, ..Config::default() };
        Test { s: Shell::new(config, vec![Arc::new(Opaque(link(Notes)))]).0, dir: dir.into() }
    }
    fn run(&mut self, id: &str, args: &[(&str, &str)]) -> Result<String, String> {
        let inv = args.iter().fold(Invocation::new(id), |i, (k, v)| i.arg(k, Value::Text(v.to_string())));
        self.s.run(&inv).map_err(|e| e.to_string())
    }
    fn file(&mut self, id: &str, name: &str) -> Result<String, String> {
        let path = self.dir.join(name);
        self.run(id, &[("path", path.to_str().unwrap())])
    }
    fn append(&mut self, text: &str) -> Result<String, String> {
        self.run("notes.append", &[("text", text)])
    }
    /// What the document holds, and what it shows.
    #[track_caller]
    fn holds(&mut self, want: &str) {
        self.file("file.export", "out.txt").unwrap();
        assert_eq!(std::fs::read_to_string(self.dir.join("out.txt")).unwrap(), want);
        let doc = self.s.active_doc().unwrap();
        assert_eq!(doc.image().unwrap().pyramid.pixel(0, 0, 0)[0], want.len() as u8);
        assert!(doc.state_as::<String>().is_none(), "the shell cannot read it");
    }
}

#[test]
fn undo_redo_and_refused_edits() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("a.note"), "a").unwrap();
    let mut t = Test::new(d.path());
    t.file("file.open", "a.note").unwrap();
    t.append("b").unwrap();
    t.run("brush.stroke", &[("layer", "1"), ("brush", ""), ("points", "1,1 2,2")]).unwrap();
    t.append("c").unwrap();
    t.holds("ab**c");
    t.run("history.undo", &[]).unwrap();
    t.run("history.undo", &[]).unwrap();
    t.holds("ab");
    // Not in the history: undo and redo step over it.
    t.run("notes.mark", &[("text", "x")]).unwrap();
    t.holds("ab|x");
    t.run("history.undo", &[]).unwrap();
    t.holds("a");
    for _ in 0..3 {
        t.run("history.redo", &[]).unwrap();
    }
    t.holds("ab**c");
    assert_eq!(t.append("bad").unwrap_err(), "not that");
    assert!(t.append("refuse").unwrap_err().ends_with("rolled back"));
    t.holds("ab**c");
    assert_eq!(t.s.history().0.len(), 3);
}

#[test]
fn recipes_saving_and_crash_recovery() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("a.note"), "a").unwrap();
    std::fs::write(d.path().join("z.note"), "z").unwrap();
    let mut t = Test::new(d.path());
    t.file("file.open", "a.note").unwrap();
    for text in ["b", "c", "d"] {
        t.append(text).unwrap();
    }
    t.run("history.undo", &[]).unwrap();
    t.file("history.export_recipe", "r.recipe.hcl").unwrap();
    t.file("file.save_as", "a.notedoc").unwrap();
    assert!(!t.s.unsaved(t.s.docs().active_id().unwrap()));
    t.append("e").unwrap();
    assert!(t.s.unsaved(t.s.docs().active_id().unwrap()));
    // Dropped without quitting, as after a crash.
    drop(t);

    let mut t = Test::new(d.path());
    t.run("doc.recover", &[]).unwrap();
    t.holds("abce");
    t.run("history.undo", &[]).unwrap();
    t.holds("abc");
    t.file("file.open", "z.note").unwrap();
    t.file("recipe.apply", "r.recipe.hcl").unwrap();
    t.holds("zbc");
    t.run("app.quit", &[]).unwrap();
    drop(t);

    let mut t = Test::new(d.path());
    t.file("file.open", "a.notedoc").unwrap();
    t.holds("abc");
    t.run("history.redo", &[]).unwrap();
    t.holds("abcd");
}
