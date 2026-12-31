// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Proof of the app seam (ADR-062): apps written against `abyss-hadal-app` only, as a crate in another
//! repo would be, register commands, open their own file types, edit with undo, sync an engine and export,
//! without editing core.

use abyss_hadal_app::{
    App, CommandSpec, Commands, DocId, EngineDocs, ExportTo, ExportType, Kind, NewFile, ParamKind, ParamSpec, PortEngine, Pyramid, Shown,
    link,
};
use abyss_hadal_core::{Config, Invocation, Shell, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// App 1: a counter per `.cnt` file. The state is a bare `u32`.
struct Counter {
    /// What the engine saw at each sync, shared with the test.
    seen: Arc<Mutex<BTreeMap<DocId, u32>>>,
}

impl App for Counter {
    type Doc = u32;

    fn id(&self) -> &'static str {
        "counter"
    }
    fn commands(&self, r: &mut Commands<u32>) {
        r.register(
            CommandSpec::new("counter.bump", "Bump", Kind::Edit).needs_document().param(ParamSpec::required(
                "by",
                ParamKind::Int { min: Some(1), max: None },
                "Step",
            )),
            |n, a| {
                *n += a.int("by") as u32;
                Ok(())
            },
        );
    }
    fn file_types(&self) -> &'static [&'static str] {
        &["cnt"]
    }
    fn exports(&self) -> &'static [ExportType] {
        const TEXT: ExportType = ExportType::new("Text", &["txt"]);
        &[TEXT, ExportType::JPEG, ExportType::WEBP]
    }
    fn show(&self, doc: &u32) -> Shown {
        Shown { summary: doc.to_string(), panels: vec![] }
    }
    fn new_doc(&self, source: &Path) -> u32 {
        // Start from the file's number, so new_doc sees the source.
        std::fs::read_to_string(source).ok().and_then(|s| s.trim().parse::<u32>().ok()).unwrap_or(0)
    }
    fn engines(&mut self) -> Vec<Box<dyn PortEngine<u32>>> {
        vec![Box::new(CounterEngine { held: BTreeMap::new(), seen: self.seen.clone() })]
    }
}

/// An in-process engine for the counter port: renders the count as one grey pixel, exports it
/// as text.
struct CounterEngine {
    held: BTreeMap<DocId, u32>,
    seen: Arc<Mutex<BTreeMap<DocId, u32>>>,
}

impl PortEngine<u32> for CounterEngine {
    fn port(&self) -> &'static str {
        "counter"
    }
    fn sync(&mut self, docs: &mut EngineDocs<u32>) -> Result<(), String> {
        self.held.retain(|id, _| docs.get(*id).is_some());
        let want: Vec<(DocId, u32)> = docs.iter().map(|d| (d.id(), *d.state())).collect();
        for (id, n) in want {
            if n == 13 {
                docs.refuse(id);
                return Err("13 is unlucky".into());
            }
            if self.held.get(&id) != Some(&n) {
                if n == 7 {
                    docs.say("Seven is lucky.");
                }
                let v = (n % 256) as u8;
                docs.set_pixels(id, Pyramid::from_rgba8(1, 1, &[v, v, v, 255]));
                self.held.insert(id, n);
            }
        }
        *self.seen.lock().unwrap() = self.held.clone();
        Ok(())
    }
    fn export(&mut self, doc: DocId, to: &mut ExportTo) -> Result<u64, String> {
        let path = to.path();
        let n = self.held.get(&doc).ok_or("not a counter document")?;
        let mut text = n.to_string();
        if !path.extension().is_some_and(|e| e == "txt") {
            let o = to.options();
            text += &format!(" {:?} {:?}", o.quality, o.background.unwrap().map(|v| (v * 255.0) as u8));
            to.say("Digits became ink.");
        }
        let path = to.path();
        std::fs::write(path, &text).map_err(|e| e.to_string())?;
        Ok(text.len() as u64)
    }
}

/// App 2: notes in `.note` files, no engine. The state is a `String`, which starts as the file's text.
struct Notes;

impl App for Notes {
    type Doc = String;

    fn id(&self) -> &'static str {
        "notes"
    }
    fn commands(&self, r: &mut Commands<String>) {
        r.register(
            CommandSpec::new("notes.append", "Append", Kind::Edit).needs_document().param(ParamSpec::required(
                "text",
                ParamKind::Text,
                "Text",
            )),
            |s, a| {
                s.push_str(a.text("text"));
                Ok(())
            },
        );
        r.create(
            CommandSpec::new("notes.new", "New note", Kind::App).param(ParamSpec::required("text", ParamKind::Text, "Text")),
            "note",
            |a| {
                let text = a.text("text").to_string();
                let make = move |p: &Path| match text.as_str() {
                    "" => Err("no text".into()),
                    t => std::fs::write(p, t).map_err(|e| e.to_string()),
                };
                Ok(NewFile { name: "Untitled".into(), make: Box::new(make) })
            },
        );
    }
    fn file_types(&self) -> &'static [&'static str] {
        &["note"]
    }
    fn document_type(&self) -> Option<&'static str> {
        Some("notedoc")
    }
    fn show(&self, doc: &String) -> Shown {
        Shown { summary: doc.clone(), panels: vec![] }
    }
    fn new_doc(&self, source: &Path) -> String {
        std::fs::read_to_string(source).unwrap_or_default()
    }
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(name: &str) -> TempDir {
        let p = std::env::temp_dir().join(format!("hadal-seam-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn shell() -> (Shell, Arc<Mutex<BTreeMap<DocId, u32>>>) {
    let seen = Arc::new(Mutex::new(BTreeMap::new()));
    let (s, warn) = Shell::new(Config::default(), vec![link(Counter { seen: seen.clone() }), link(Notes)]);
    assert!(warn.is_none());
    (s, seen)
}

fn open(p: &Path) -> Invocation {
    Invocation::new("file.open").arg("path", Value::Text(p.display().to_string()))
}

fn bump(by: i64) -> Invocation {
    Invocation::new("counter.bump").arg("by", Value::Int(by))
}

fn count(s: &Shell) -> u32 {
    s.active_doc().unwrap().shown().summary.parse().unwrap()
}

#[test]
fn two_apps_link_without_editing_core() {
    let d = TempDir::new("two");
    let (c, n) = (d.0.join("a.cnt"), d.0.join("b.note"));
    std::fs::write(&c, "40").unwrap();
    std::fs::write(&n, "").unwrap();
    let (mut s, seen) = shell();

    assert_eq!(s.file_types(), vec![("counter", &["cnt"][..]), ("notes", &["note"][..])]);
    assert!(s.registry().spec("counter.bump").is_some() && s.registry().spec("notes.append").is_some());

    // File types pick the app; new_doc sees the source.
    s.run(&open(&c)).unwrap();
    assert_eq!(s.active_doc().unwrap().app(), "counter");
    assert_eq!(count(&s), 40);

    // Edits, undo and redo; the engine follows each through sync.
    s.run(&bump(1)).unwrap();
    s.run(&bump(2)).unwrap();
    assert_eq!(count(&s), 43);
    let id = s.active_doc().unwrap().id();
    assert_eq!(seen.lock().unwrap().get(&id), Some(&43));
    assert_eq!(s.active_doc().unwrap().image().unwrap().pyramid.pixel(0, 0, 0), [43, 43, 43, 255]);
    s.run(&Invocation::new("history.undo")).unwrap();
    assert_eq!(count(&s), 41);
    assert_eq!(seen.lock().unwrap().get(&id), Some(&41), "undo reaches the engine");
    s.run(&Invocation::new("history.redo")).unwrap();
    assert_eq!(count(&s), 43);

    // Export goes through the document's app's engine.
    let out = d.0.join("out").join("a.txt");
    let msg = s.run(&Invocation::new("file.export").arg("path", Value::Text(out.display().to_string()))).unwrap();
    assert!(msg.starts_with("Exported"), "{msg}");
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "43");

    // With what the kind of file takes, and nothing else.
    let mut export = |name: &str, args: &[(&str, Value)]| {
        let to = d.0.join(name);
        let inv = Invocation::new("file.export").arg("path", Value::Text(to.display().to_string()));
        let said = s.run(&args.iter().fold(inv, |i, (k, v)| i.arg(k, v.clone()))).map_err(|e| e.to_string())?;
        Ok::<_, String>((said, std::fs::read_to_string(to).unwrap()))
    };
    let text = |s: &str| Value::Text(s.into());
    let (quality, blue) = (("quality", Value::Int(70)), ("background", text("3080c0")));
    let (said, wrote) = export("a.JPEG", &[quality.clone(), blue.clone()]).unwrap();
    assert_eq!(wrote, "43 Some(70) [48, 128, 192]");
    assert!(said.ends_with("bytes). Digits became ink."), "{said}");
    assert_eq!(export("b.webp", &[]).unwrap().1, "43 None [255, 255, 255]");
    for (name, option, why) in [
        ("c.txt", &quality, "Text files take no quality"),
        ("c.out", &quality, "these files take no quality"),
        ("c.webp", &blue, "WebP files take no background colour"),
        ("c.jpg", &("background", text("#3080C080")), "has to be opaque"),
        ("c.jpg", &("quality", Value::Int(101)), "quality"),
    ] {
        let e = export(name, std::slice::from_ref(option)).unwrap_err();
        assert!(e.contains(why) && !d.0.join(name).exists(), "{e}");
    }

    // The second app's document; one app's edit refuses the other's.
    s.run(&open(&n)).unwrap();
    assert_eq!(s.active_doc().unwrap().app(), "notes");
    let e = s.run(&bump(1)).unwrap_err().to_string();
    assert_eq!(e, "Bump works on .cnt files, not on `b.note`");
    s.run(&Invocation::new("notes.append").arg("text", Value::Text("hi".into()))).unwrap();
    assert_eq!(s.active_doc().unwrap().shown().summary, "hi");
    let e = s.run(&Invocation::new("file.export").arg("path", Value::Text(d.0.join("x").display().to_string()))).unwrap_err();
    assert!(e.to_string().contains("has no engine to export it"), "{e}");

    // Histories stay per document.
    assert_eq!(s.history().0.len(), 1);
    s.run(&Invocation::new("doc.select").arg("index", Value::Int(0))).unwrap();
    assert_eq!(s.history().0.len(), 2);
}

#[test]
fn recipes_replay_app_edits() {
    let d = TempDir::new("recipe");
    let c = d.0.join("a.cnt");
    std::fs::write(&c, "1").unwrap();
    let recipe = d.0.join("r.recipe.hcl");
    let (mut a, _) = shell();
    a.run(&open(&c)).unwrap();
    a.run(&bump(5)).unwrap();
    a.run(&bump(6)).unwrap();
    a.run(&Invocation::new("history.export_recipe").arg("path", Value::Text(recipe.display().to_string()))).unwrap();

    let (mut b, _) = shell();
    b.run(&open(&c)).unwrap();
    b.run(&Invocation::new("recipe.apply").arg("path", Value::Text(recipe.display().to_string()))).unwrap();
    assert_eq!(count(&b), 12, "1 + 5 + 6");
    assert_eq!(b.history().0.len(), 2);
}

#[test]
fn a_document_the_engine_refuses_is_closed_again() {
    let d = TempDir::new("refuse");
    let c = d.0.join("a.cnt");
    std::fs::write(&c, "13").unwrap();
    let (mut s, _) = shell();
    let e = s.run(&open(&c)).unwrap_err();
    assert!(e.to_string().contains("unlucky"), "{e}");
    assert!(s.docs().is_empty());
}

#[test]
fn doc_next_and_previous_cycle_tabs_and_wrap() {
    let d = TempDir::new("cycle");
    let next = Invocation::new("doc.next");
    let prev = Invocation::new("doc.previous");
    let (mut s, _) = shell();

    // Zero documents: nothing to switch, no error.
    s.run(&next).unwrap();
    s.run(&prev).unwrap();
    assert!(s.active_doc().is_none());

    // One document: stays put.
    let files: Vec<PathBuf> = (1..=3).map(|i| d.0.join(format!("{i}.cnt"))).collect();
    for f in &files {
        std::fs::write(f, "1").unwrap();
    }
    s.run(&open(&files[0])).unwrap();
    let first = s.active_doc().unwrap().id();
    s.run(&next).unwrap();
    s.run(&prev).unwrap();
    assert_eq!(s.active_doc().unwrap().id(), first);

    // Three documents, last opened is active. Next wraps to the first, previous back to the last.
    s.run(&open(&files[1])).unwrap();
    s.run(&open(&files[2])).unwrap();
    let last = s.active_doc().unwrap().id();
    s.run(&next).unwrap();
    assert_eq!(s.active_doc().unwrap().id(), first);
    s.run(&prev).unwrap();
    assert_eq!(s.active_doc().unwrap().id(), last);
    s.run(&prev).unwrap();
    assert_ne!(s.active_doc().unwrap().id(), last);
}

#[test]
fn an_engine_can_tell_the_user_something() {
    let d = TempDir::new("say");
    let c = d.0.join("a.cnt");
    std::fs::write(&c, "7").unwrap();
    let (mut s, _) = shell();
    assert_eq!(s.run(&open(&c)).unwrap(), "Seven is lucky.");
    assert_ne!(s.run(&bump(1)).unwrap(), "Seven is lucky.");
}

/// A document that comes from no file is edited, exported as a recipe, recovered and saved like any other.
#[test]
fn an_app_creates_a_document_without_a_file() {
    let d = TempDir::new("create");
    let state = d.0.join("state");
    let shell = || {
        let config = Config { documents_dir: Some(state.clone()), journal: true, ..Config::default() };
        Shell::new(config, vec![link(Notes)]).0
    };
    let with = |id: &str, name: &str, v: &str| Invocation::new(id).arg(name, Value::Text(v.into()));
    let folders = || std::fs::read_dir(&state).unwrap().flatten().filter(|e| e.path().is_dir()).count();
    let text = |s: &Shell| s.active_doc().unwrap().shown().summary.clone();

    let mut s = shell();
    let e = s.run(&with("notes.new", "text", "")).unwrap_err().to_string();
    assert_eq!((e.as_str(), s.docs().len(), folders()), ("Untitled: no text", 0, 0));
    assert_eq!(s.run(&with("notes.new", "text", "a")).unwrap(), "Created Untitled");
    s.run(&with("notes.append", "text", "b")).unwrap();
    let doc = s.active_doc().unwrap();
    assert_eq!((text(&s).as_str(), doc.is_new(), doc.path()), ("ab", true, Path::new("Untitled")));
    let recipe = d.0.join("r.recipe.hcl");
    s.run(&with("history.export_recipe", "path", recipe.to_str().unwrap())).unwrap();
    assert!(!std::fs::read_to_string(&recipe).unwrap().contains("source"), "there is no file to name");
    // Dropped without quitting, as after a crash.
    drop(s);

    let mut s = shell();
    assert_eq!(s.run(&Invocation::new("doc.recover")).unwrap(), "Recovered Untitled");
    assert_eq!((text(&s).as_str(), s.active_doc().unwrap().is_new()), ("ab", true));
    let file = d.0.join("n.notedoc");
    s.run(&with("file.save_as", "path", file.to_str().unwrap())).unwrap();
    assert_eq!((s.active_doc().unwrap().is_new(), s.active_doc().unwrap().path()), (false, file.as_path()));
    s.run(&Invocation::new("file.close")).unwrap();
    assert_eq!(folders(), 0);
    s.run(&open(&file)).unwrap();
    assert_eq!((text(&s).as_str(), s.history().0.len()), ("ab", 1));

    let mut none = Shell::new(Config::default(), vec![link(Notes)]).0;
    let e = none.run(&with("notes.new", "text", "a")).unwrap_err().to_string();
    assert!(e.contains("no state folder"), "{e}");
}
