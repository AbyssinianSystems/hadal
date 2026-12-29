// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::{Args, CommandSpec, Effect, Kind, OpenedImage, ParamKind, ParamSpec, Pyramid, Value};

/// A minimal app for the shell's own tests: `.tdoc` files, a flag and an optional label.
#[derive(Clone, Debug, Default, PartialEq)]
struct T {
    on: bool,
    label: Option<String>,
}

struct TestApp;

impl App for TestApp {
    fn id(&self) -> &'static str {
        "test"
    }
    fn choices(&self, doc: &dyn crate::DocState, source: &str) -> Choices {
        let label = doc.as_any().downcast_ref::<T>().unwrap().label.clone();
        let choice = |l: &String| crate::Choice { value: Value::Text(l.clone()), label: format!("{l} in {source}") };
        Choices { list: label.iter().map(choice).collect(), picked: label.map(Value::Text) }
    }
    fn commands(&self, r: &mut AppCommands<'_>) {
        r.register(CommandSpec::new("test.toggle", "Toggle", Kind::Edit).needs_document(), |ctx, _| {
            ctx.edit_active(|s: &mut T| {
                s.on = !s.on;
                Box::new(|s: &mut T| s.on = !s.on)
            })
        });
        r.register(
            CommandSpec::new("test.set_label", "Set label", Kind::Edit).needs_document().param(ParamSpec::required(
                "label",
                ParamKind::Text,
                "Label",
            )),
            |ctx, a: &Args| {
                let l = a.text("label").to_string();
                ctx.edit_active(move |s: &mut T| {
                    let before = s.label.replace(l);
                    Box::new(move |s: &mut T| s.label = before)
                })
            },
        );
        // Checked: greyed out while there is no label to clear.
        r.register_when(
            CommandSpec::new("test.clear_label", "Clear label", Kind::Edit).needs_document(),
            |ctx| match ctx.docs().active().and_then(|d| d.state_as::<T>()) {
                Some(T { label: Some(_), .. }) => Ok(()),
                _ => Err(CommandError::Failed("Clear label needs a label".into())),
            },
            |ctx, _| {
                ctx.edit_active(|s: &mut T| {
                    let before = s.label.take();
                    Box::new(move |s: &mut T| s.label = before)
                })
            },
        );
        r.register(
            CommandSpec::new("test.link", "Link file", Kind::Edit).needs_document().param(ParamSpec::required(
                "path",
                ParamKind::Path,
                "File to link",
            )),
            |ctx, a: &Args| {
                let l = a.text("path").to_string();
                ctx.edit_active(move |s: &mut T| {
                    let before = s.label.replace(l);
                    Box::new(move |s: &mut T| s.label = before)
                })
            },
        );
        r.register(CommandSpec::new("test.noop", "No-op", Kind::App), |_, _| Ok(Effect::Done));
    }
    fn file_types(&self) -> &'static [&'static str] {
        &["tdoc"]
    }
    fn document_type(&self) -> Option<&'static str> {
        Some("tsaved")
    }
    fn new_doc(&self, _: &Path) -> Box<dyn crate::DocState> {
        Box::new(T::default())
    }
}

fn new_shell(config: Config) -> (Shell, Option<String>) {
    Shell::new(config, vec![Box::new(TestApp)])
}

fn state(s: &Shell) -> T {
    s.active_doc().unwrap().state_as::<T>().unwrap().clone()
}

/// A fresh folder under the system temp dir, removed on drop.
struct TempDir(PathBuf);
impl TempDir {
    fn new(name: &str) -> TempDir {
        let p = std::env::temp_dir().join(format!("hadal-core-{name}-{}", std::process::id()));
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

fn inv(id: &str) -> Invocation {
    Invocation::new(id)
}
fn with(id: &str, k: &str, v: &str) -> Invocation {
    inv(id).arg(k, Value::Text(v.into()))
}

fn shell_with_doc(dir: &Path) -> Shell {
    let src = dir.join("in.tdoc");
    std::fs::write(&src, b"stub").unwrap();
    let (mut s, warn) = new_shell(Config::default());
    assert!(warn.is_none());
    s.run(&with("file.open", "path", src.to_str().unwrap())).unwrap();
    s
}

#[test]
fn an_app_lists_choices_for_its_own_document() {
    let d = TempDir::new("choices");
    let mut s = shell_with_doc(&d.0);
    s.run(&with("test.set_label", "label", "a")).unwrap();
    let choices = s.choices("test.labels");
    assert_eq!((choices.list[0].label.as_str(), &choices.picked), ("a in test.labels", &Some(Value::Text("a".into()))));
    assert_eq!(s.choices("other.labels"), Choices::default(), "another app's list");
    assert_eq!(s.choices(crate::PANELS).picked, None, "the shell's own lists");
    s.run(&inv("file.close")).unwrap();
    assert_eq!(s.choices("test.labels"), Choices::default(), "no document");
}

#[test]
fn edits_undo_redo_and_view_commands_stay_out_of_history() {
    let d = TempDir::new("undo");
    let mut s = shell_with_doc(&d.0);
    s.run(&inv("test.toggle")).unwrap();
    s.run(&with("test.set_label", "label", "a")).unwrap();
    s.run(&inv("view.zoom_in")).unwrap();
    assert_eq!(s.history().0.len(), 2);
    let label = Some("a".to_string());
    assert_eq!(state(&s), T { on: true, label: label.clone() });
    assert_eq!(s.run(&inv("history.undo")).unwrap(), "Undo Set label");
    assert_eq!(state(&s), T { on: true, label: None });
    assert_eq!(s.run(&inv("history.redo")).unwrap(), "Redo Set label");
    assert_eq!(state(&s).label, label);
    s.run(&inv("history.undo")).unwrap();
    s.run(&inv("history.undo")).unwrap();
    assert_eq!(s.run(&inv("history.undo")).unwrap_err().to_string(), "nothing to undo");
    assert_eq!(state(&s), T::default());
}

#[test]
fn undo_and_redo_are_ready_only_with_something_to_step() {
    let nothing = |what| Err(CommandError::Nothing(what));
    let (mut s, _) = new_shell(Config::default());
    assert_eq!(s.ready("history.undo"), nothing("undo"), "no document");
    assert_eq!(s.ready("history.redo"), nothing("redo"), "no document");
    assert_eq!(s.run(&inv("history.undo")).unwrap_err(), CommandError::Nothing("undo"));

    let d = TempDir::new("ready-history");
    let mut s = shell_with_doc(&d.0);
    assert_eq!(s.ready("history.undo"), nothing("undo"), "empty history");
    s.run(&inv("test.toggle")).unwrap();
    assert_eq!(s.ready("history.undo"), Ok(()));
    assert_eq!(s.ready("history.redo"), nothing("redo"));
    s.run(&inv("history.undo")).unwrap();
    assert_eq!(s.ready("history.undo"), nothing("undo"));
    assert_eq!(s.ready("history.redo"), Ok(()));
    // Refused before the handler: the status line names why, nothing changes.
    assert_eq!(s.run(&inv("history.undo")).unwrap_err(), CommandError::Nothing("undo"));
    assert_eq!(state(&s), T::default());
}

#[test]
fn an_app_command_check_greys_it_out_and_refuses_it() {
    let d = TempDir::new("app-check");
    let mut s = shell_with_doc(&d.0);
    let off = || Err(CommandError::Failed("Clear label needs a label".into()));
    assert_eq!(s.ready("test.clear_label"), off());
    assert_eq!(s.run(&inv("test.clear_label")).map(|_| ()), off());
    assert!(s.history().0.is_empty(), "a refused edit is not recorded");
    s.run(&with("test.set_label", "label", "a")).unwrap();
    assert_eq!(s.ready("test.clear_label"), Ok(()));
    s.run(&inv("test.clear_label")).unwrap();
    assert_eq!(state(&s).label, None);
}

#[test]
fn edits_need_a_document() {
    let (mut s, _) = new_shell(Config::default());
    assert!(s.run(&inv("test.toggle")).unwrap_err().to_string().contains("needs an open document"));
}

/// A valid invocation of `spec`: every parameter filled, paths inside `dir`.
fn full_invocation(spec: &CommandSpec, dir: &Path) -> Invocation {
    let mut i = Invocation::new(spec.id);
    for p in &spec.params {
        let v = match &p.kind {
            ParamKind::Bool => Value::Bool(true),
            ParamKind::Int { min, .. } => Value::Int(min.unwrap_or(0)),
            ParamKind::Float { min, max } => Value::Float(1.0f64.clamp(min.unwrap_or(f64::MIN), max.unwrap_or(f64::MAX))),
            ParamKind::Color => Value::Text("#FF8800".into()),
            ParamKind::Text => Value::Text("x".into()),
            ParamKind::Path => Value::Text(dir.join(format!("{}.out", spec.id)).display().to_string()),
        };
        i.args.insert(p.name.into(), v);
    }
    i
}

#[test]
fn every_needs_document_command_is_refused_without_one() {
    let d = TempDir::new("needs-doc");
    let (mut s, _) = new_shell(Config::default());
    let specs: Vec<CommandSpec> = s.registry().specs().filter(|s| s.needs_document).cloned().collect();
    for id in ["file.export", "history.export_recipe", "recipe.apply", "file.close", "test.toggle", "view.fit"] {
        assert!(specs.iter().any(|s| s.id == id), "{id} should need a document");
    }
    for spec in &specs {
        let i = full_invocation(spec, &d.0);
        s.registry().validate(&i).unwrap_or_else(|e| panic!("test built a bad invocation for {}: {e}", spec.id));
        assert_eq!(s.ready(spec.id), Err(CommandError::NeedsDocument { id: spec.id.into(), title: spec.title }));
        assert_eq!(s.run(&i), Err(CommandError::NeedsDocument { id: spec.id.into(), title: spec.title }), "{}", spec.id);
    }
    assert_eq!(std::fs::read_dir(&d.0).unwrap().count(), 0, "a refused command wrote a file");

    // With a document open the precondition passes (a command's own check may still fail).
    let s = shell_with_doc(&d.0);
    for spec in &specs {
        assert!(!matches!(s.ready(spec.id), Err(CommandError::NeedsDocument { .. })), "{}", spec.id);
    }
}

#[test]
fn command_file_export_without_a_document_fails_before_writing() {
    let d = TempDir::new("needs-doc-file");
    let out = d.0.join("x.hstb");
    let (mut s, _) = new_shell(Config::default());
    let src = format!(
        "hadal {{\n  required_commands {{\n    hadal = 1\n  }}\n}}\ncommand \"file.export\" {{\n  path = {:?}\n}}\n",
        out.display().to_string()
    );
    let err = s.run_text(&src, None).unwrap_err();
    assert!(err.contains("Export needs an open document"), "{err}");
    assert!(!out.exists());
}

#[test]
#[should_panic(expected = "is an edit but not marked needs_document")]
fn an_app_edit_must_need_a_document() {
    struct E;
    impl App for E {
        fn id(&self) -> &'static str {
            "e"
        }
        fn commands(&self, r: &mut AppCommands<'_>) {
            r.register(CommandSpec::new("e.x", "X", Kind::Edit), |ctx, _| ctx.edit_active(|_: &mut ()| Box::new(|_: &mut ()| ())));
        }
        fn file_types(&self) -> &'static [&'static str] {
            &[]
        }
        fn new_doc(&self, _: &Path) -> Box<dyn crate::DocState> {
            Box::new(())
        }
    }
    let _ = Shell::new(Config::default(), vec![Box::new(E)]);
}

#[test]
fn recipe_exports_and_reloads_to_the_same_state() {
    let d = TempDir::new("recipe");
    let mut s = shell_with_doc(&d.0);
    s.run(&inv("test.toggle")).unwrap();
    s.run(&with("test.set_label", "label", "b")).unwrap();
    s.run(&inv("test.clear_label")).unwrap();
    s.run(&with("test.set_label", "label", "c")).unwrap();
    s.run(&inv("history.undo")).unwrap(); // undone edits are not in the recipe
    let recipe = d.0.join("out.recipe.hcl");
    s.run(&with("history.export_recipe", "path", recipe.to_str().unwrap())).unwrap();
    let before = state(&s);

    let text = std::fs::read_to_string(&recipe).unwrap();
    assert_eq!(text.matches("command \"").count(), 3, "{text}");

    let mut fresh = shell_with_doc(&d.0);
    fresh.run(&with("recipe.apply", "path", recipe.to_str().unwrap())).unwrap();
    assert_eq!(state(&fresh), before);
    assert_eq!(fresh.history().0.len(), 3, "applied edits land in history");
}

#[test]
fn recipe_paths_are_relative_to_the_recipe_and_move_with_it() {
    let d = TempDir::new("relrecipe");
    let mut s = shell_with_doc(&d.0);
    std::fs::create_dir_all(d.0.join("assets")).unwrap();
    s.run(&with("test.link", "path", d.0.join("assets").join("lut.cube").to_str().unwrap())).unwrap();
    let recipe = d.0.join("recipes").join("out.recipe.hcl");
    s.run(&with("history.export_recipe", "path", recipe.to_str().unwrap())).unwrap();

    let text = std::fs::read_to_string(&recipe).unwrap();
    assert!(text.contains(r#"source = "../in.tdoc""#), "{text}");
    assert!(text.contains(r#"path = "../assets/lut.cube""#), "{text}");
    assert!(!text.contains(d.0.to_str().unwrap()), "no absolute path left: {text}");

    // Move the whole tree: the recipe still finds its files.
    let moved = TempDir::new("relrecipe-moved");
    std::fs::rename(d.0.join("recipes"), moved.0.join("recipes")).unwrap();
    let mut fresh = shell_with_doc(&moved.0);
    fresh.run(&with("recipe.apply", "path", moved.0.join("recipes/out.recipe.hcl").to_str().unwrap())).unwrap();
    let linked = state(&fresh).label.unwrap();
    assert_eq!(Path::new(&linked), moved.0.join("recipes").join("../assets/lut.cube"));
}

#[test]
fn recipes_refuse_non_edits() {
    let d = TempDir::new("nonedit");
    let mut s = shell_with_doc(&d.0);
    let p = d.0.join("bad.recipe.hcl");
    std::fs::write(&p, "hadal {\n  required_commands {\n    hadal = 1\n  }\n}\nrecipe {\n  format = 2\n}\ncommand \"view.zoom_in\" {}\n")
        .unwrap();
    let e = s.run(&with("recipe.apply", "path", p.to_str().unwrap())).unwrap_err().to_string();
    assert!(e.contains("not an edit"), "{e}");

    // A bad command late in a recipe stops it before the first edit runs.
    std::fs::write(&p, "hadal {\n  required_commands {\n    test = 1\n  }\n}\nrecipe {\n  format = 2\n}\ncommand \"test.toggle\" {}\ncommand \"test.set_label\" {\n  color = \"red\"\n}\n").unwrap();
    let e = s.run(&with("recipe.apply", "path", p.to_str().unwrap())).unwrap_err().to_string();
    assert!(e.contains("color"), "{e}");
    assert!(!state(&s).on, "nothing applied");
}

#[test]
fn command_file_resolves_relative_paths_and_stops_at_failure() {
    let d = TempDir::new("file");
    std::fs::write(d.0.join("in.tdoc"), b"stub").unwrap();
    let cmds = d.0.join("run.hcl");
    std::fs::write(
        &cmds,
        r#"
hadal {
  required_commands {
    hadal = 1
    test  = 1
  }
}
command "file.open" {
  path = "in.tdoc"
}
command "test.toggle" {}
command "history.export_recipe" {
  path = "out.recipe.hcl"
}
"#,
    )
    .unwrap();
    let (mut s, _) = new_shell(Config::default());
    let log = s.run_file(&cmds).unwrap();
    assert_eq!(log.len(), 3);
    assert!(d.0.join("out.recipe.hcl").is_file());

    std::fs::write(&cmds, "hadal {\n  required_commands {\n    test = 1\n  }\n}\ncommand \"test.toggle\" {}\ncommand \"test.nope\" {}\ncommand \"test.toggle\" {}\n").unwrap();
    let err = s.run_file(&cmds).unwrap_err();
    assert!(err.contains("unknown command `test.nope`") && err.contains("command 2 of 3"), "{err}");
    assert!(!state(&s).on, "first command ran, third did not");
}

#[test]
fn layout_saves_and_loads_through_config() {
    let d = TempDir::new("layout");
    let path = d.0.join("cfg").join("layout.toml");
    let (mut s, _) = new_shell(Config { layout_path: Some(path.clone()), ..Config::default() });
    s.run(&with("layout.move_tab", "panel", "layers").arg("group", Value::Int(1))).unwrap();
    s.run(&inv("layout.save")).unwrap();
    let (s2, warn) = new_shell(Config { layout_path: Some(path.clone()), ..Config::default() });
    assert!(warn.is_none());
    assert_eq!(s2.layout(), s.layout());

    std::fs::write(&path, "garbage").unwrap();
    let (s3, warn) = new_shell(Config { layout_path: Some(path), ..Config::default() });
    assert!(warn.unwrap().contains("using the default layout"));
    assert_eq!(s3.layout(), &default_layout());
}

#[test]
fn tab_drags_replay_from_a_command_file_and_round_trip() {
    let d = TempDir::new("tabdrags");
    let path = d.0.join("layout.toml");
    let cmds = d.0.join("drags.hcl");
    // The three drops the GUI sends: reorder, split, join.
    std::fs::write(
        &cmds,
        r#"hadal {
  required_commands {
    hadal = 1
  }
}
command "layout.reorder_tab" {
  panel = "layers"
  index = 0
}
command "layout.split_tab" {
  panel = "history"
  group = 0
  side  = "bottom"
}
command "layout.move_tab" {
  panel = "properties"
  group = 1
}
command "layout.move_tab" {
  panel = "brush"
  group = 1
}
"#,
    )
    .unwrap();
    let (mut s, _) = new_shell(Config { layout_path: Some(path.clone()), ..Config::default() });
    let mut seen = vec![];
    for step in 1..=4 {
        let text = std::fs::read_to_string(&cmds).unwrap();
        let (header, blocks) = text.split_at(text.find("command ").unwrap());
        let blocks: Vec<_> = blocks.split_inclusive("}\n").collect();
        std::fs::write(d.0.join("one.hcl"), format!("{header}{}", blocks[step - 1])).unwrap();
        s.run_file(&d.0.join("one.hcl")).unwrap();
        let l = s.layout().clone();
        assert_eq!(dock_layout::Layout::parse(&l.to_text()).unwrap(), l, "step {step} round-trips");
        seen.push(l);
    }
    assert_eq!(seen[0].groups()[2].tabs, ["layers", "history", "queue", "remora"]);
    // Properties and the brush joined the new group under the canvas; their old group closed.
    assert_eq!(s.layout().panels(), ["canvas", "history", "properties", "brush", "layers", "queue", "remora"]);
    assert_eq!(s.layout().groups().len(), 3);

    // The whole file replays to the same layout, and it survives a save and reload.
    let (mut s2, _) = new_shell(Config { layout_path: Some(path.clone()), ..Config::default() });
    s2.run_file(&cmds).unwrap();
    assert_eq!(s2.layout(), s.layout());
    s2.run(&inv("layout.save")).unwrap();
    let (s3, warn) = new_shell(Config { layout_path: Some(path), ..Config::default() });
    assert!(warn.is_none());
    assert_eq!(s3.layout(), s.layout());

    let bad = with("layout.split_tab", "panel", "layers").arg("group", Value::Int(0)).arg("side", Value::Text("middle".into()));
    assert!(s2.run(&bad).unwrap_err().to_string().contains("not left, right, top or bottom"));
}

#[test]
fn closing_a_document_drops_its_history() {
    let d = TempDir::new("close");
    let mut s = shell_with_doc(&d.0);
    s.run(&inv("test.toggle")).unwrap();
    s.run(&inv("file.close")).unwrap();
    assert!(s.docs().active_id().is_none());
    assert!(s.ctx.histories.is_empty());
}

/// #259: a command file closes documents by tab, active or not, and older files still run.
#[test]
fn a_command_file_closes_documents_by_tab() {
    let d = TempDir::new("close-tabs");
    let file = |version: u32, commands: &str| format!("hadal {{\n  required_commands {{\n    hadal = {version}\n  }}\n}}\n{commands}");
    let at = |id: &str, i: usize| format!("command \"{id}\" {{\n  index = {i}\n}}\n");
    let open: String = ["a", "b", "c", "d"]
        .map(|n| {
            std::fs::write(d.0.join(format!("{n}.tdoc")), "").unwrap();
            format!("command \"file.open\" {{\n  path = \"{n}.tdoc\"\n}}\n")
        })
        .concat();
    let names = |s: &Shell| s.docs().iter().map(|d| d.name().to_string()).collect::<Vec<_>>();
    let active = |s: &Shell| s.active_doc().unwrap().name().to_string();
    let (mut s, _) = new_shell(Config::default());
    s.run_text(&file(4, &(open + &at("doc.select", 2))), Some(&d.0)).unwrap();
    s.run(&inv("test.toggle")).unwrap();

    s.run_text(&file(5, &at("doc.close", 0)), None).unwrap();
    assert_eq!((names(&s), active(&s)), (vec!["b.tdoc".into(), "c.tdoc".into(), "d.tdoc".into()], "c.tdoc".into()));
    let e = s.run_text(&file(5, &at("doc.close", 3)), None).unwrap_err().to_string();
    assert!(e.contains("no document tab 3") && s.docs().len() == 3, "{e}");
    s.run_text(&file(5, &at("doc.close_others", 0)), None).unwrap();
    assert_eq!((names(&s), active(&s)), (vec!["b.tdoc".into()], "b.tdoc".into()));
    assert!(s.ctx.histories.is_empty(), "closed documents leave no history");
    s.run_text(&file(5, &at("doc.close_others", 0)), None).unwrap();
    s.run_text(&file(5, &at("doc.close", 0)), None).unwrap();
    assert!(s.docs().is_empty());
}

fn float(id: &str, args: &[(&str, f64)]) -> Invocation {
    args.iter().fold(inv(id), |i, (k, v)| i.arg(k, Value::Float(*v)))
}

#[test]
fn view_commands_move_the_image_and_keep_the_anchor() {
    let (mut s, _) = new_shell(Config::default());
    s.set_viewport([800.0, 600.0]);
    s.run(&inv("doc.new_test")).unwrap();
    let d = s.active_doc().unwrap();
    assert_eq!(d.name(), "Colour chart");
    let fit = d.scale(s.viewport());
    assert!((fit - 800.0 / 1024.0 * 0.95).abs() < 1e-9, "{fit}");
    assert_eq!(d.zoom_label(s.viewport()), "Fit (74%)");

    // Zoom in steps from the real fit scale, about the viewport centre.
    s.run(&inv("view.zoom_in")).unwrap();
    let v = s.active_doc().unwrap().view(s.viewport()).unwrap();
    assert!((v.zoom - fit * 1.25).abs() < 1e-9);
    assert_eq!(v.center, [512.0, 384.0]);

    // Wheel zoom keeps the image point under the cursor.
    let before = v.screen_to_image([100.0, 50.0]);
    s.run(&float("view.zoom_at", &[("factor", 2.0), ("x", 100.0), ("y", 50.0)])).unwrap();
    let v = s.active_doc().unwrap().view(s.viewport()).unwrap();
    let after = v.screen_to_image([100.0, 50.0]);
    assert!((before[0] - after[0]).abs() < 1e-9 && (before[1] - after[1]).abs() < 1e-9);

    // Dragging right by 10 screen pixels moves the centre left by 10 / zoom image pixels.
    s.run(&float("view.pan", &[("dx", 10.0), ("dy", 0.0)])).unwrap();
    let w = s.active_doc().unwrap().view(s.viewport()).unwrap();
    assert!((w.center[0] - (v.center[0] - 10.0 / v.zoom)).abs() < 1e-9);

    s.run(&inv("view.fit")).unwrap();
    assert_eq!(s.active_doc().unwrap().view(s.viewport()).unwrap().center, [512.0, 384.0]);
    assert!(s.history().0.is_empty(), "view commands stay out of history");
    assert!(s.run(&with("doc.new_test", "pattern", "nope")).is_err());
}

#[test]
fn fit_never_enlarges_past_actual_size() {
    let (mut s, _) = new_shell(Config::default());
    // The 1024x768 chart fits a 2000x1600 canvas at about 185%; Fit stops at 100%.
    s.set_viewport([2000.0, 1600.0]);
    s.run(&inv("doc.new_test")).unwrap();
    let d = s.active_doc().unwrap();
    assert_eq!(d.scale(s.viewport()), 1.0);
    assert_eq!(d.zoom_label(s.viewport()), "Fit (100%)");
    let v = d.view(s.viewport()).unwrap();
    assert_eq!((v.zoom, v.center), (1.0, [512.0, 384.0]));

    // Zoom in still enlarges, stepping from 100%.
    s.run(&inv("view.zoom_in")).unwrap();
    assert!((s.active_doc().unwrap().view(s.viewport()).unwrap().zoom - 1.25).abs() < 1e-9);

    // A canvas smaller than the image still shrinks it to fit.
    s.run(&inv("view.fit")).unwrap();
    s.set_viewport([500.0, 500.0]);
    let fit = s.active_doc().unwrap().scale(s.viewport());
    assert!((fit - 500.0 / 1024.0 * 0.95).abs() < 1e-9, "{fit}");
}

/// Stands in for the image port: a file that says "image" is two pixels, red and blue.
#[derive(Debug)]
struct FakeImages;

impl ImageOpener for FakeImages {
    fn port(&self) -> &'static str {
        "fake"
    }
    fn file_types(&self) -> &'static [&'static str] {
        &["png"]
    }
    fn open(&self, path: &Path) -> Result<OpenedImage, String> {
        match std::fs::read(path).map_err(|e| e.to_string())?.as_slice() {
            b"image" => Ok(Pyramid::from_rgba8(2, 1, &[255, 0, 0, 255, 0, 0, 255, 255]).into()),
            b"odd" => Ok(OpenedImage { notice: Some("It looks odd.".into()), ..Pyramid::from_rgba8(1, 1, &[0; 4]).into() }),
            _ => Err("not an image".into()),
        }
    }
    fn busy(&self) -> bool {
        false
    }
    fn health(&self) -> EngineHealth {
        EngineHealth { state: EngineState::Up, ..EngineHealth::default() }
    }
}

fn with_images() -> Config {
    Config { images: Some(Arc::new(FakeImages)), ..Config::default() }
}

#[test]
fn image_files_open_with_pixels() {
    let d = TempDir::new("png");
    let p = d.0.join("two.png");
    std::fs::write(&p, b"image").unwrap();
    let (mut s, _) = new_shell(with_images());
    s.run(&with("file.open", "path", p.to_str().unwrap())).unwrap();
    let img = s.active_doc().unwrap().image().cloned().expect("pixels");
    assert_eq!(img.size(), [2.0, 1.0]);
    assert_eq!(img.pyramid.pixel(0, 1, 0), [0, 0, 255, 255]);
    let statuses: Vec<String> = s.engines().iter().map(ToString::to_string).collect();
    assert_eq!(statuses, ["fake: up"]);
    // Without an opener an image is a file like any other that no app claims.
    let (mut s, _) = new_shell(Config::default());
    let e = s.run(&with("file.open", "path", p.to_str().unwrap())).unwrap_err().to_string();
    assert!(e.contains("no app opens .png files"), "{e}");
}

#[test]
fn what_an_opener_has_to_say_is_in_the_status_line() {
    let d = TempDir::new("notice");
    let p = d.0.join("odd.png");
    std::fs::write(&p, b"odd").unwrap();
    let (mut s, _) = new_shell(with_images());
    assert_eq!(s.run(&with("file.open", "path", p.to_str().unwrap())).unwrap(), "Opened odd.png. It looks odd.");
}

#[test]
fn submitted_open_adds_the_document_only_when_its_load_finishes() {
    let d = TempDir::new("deferred");
    let p = d.0.join("two.png");
    std::fs::write(&p, b"image").unwrap();
    let (mut s, _) = new_shell(with_images());
    let (msg, jobs) = s.submit(&with("file.open", "path", p.to_str().unwrap()));
    assert_eq!(msg.unwrap(), "Loading two.png");
    assert_eq!(jobs.len(), 1);
    assert!(jobs[0].is_load());
    assert!(s.docs().is_empty(), "no half-loaded document");
    // The load runs on another thread, as the GUI does it.
    let done = std::thread::spawn(move || jobs.into_iter().next().unwrap().run()).join().unwrap();
    let (msg, more) = s.finish(done);
    assert_eq!(msg.unwrap().as_deref(), Some("Opened two.png"));
    assert!(more.is_empty(), "no engine, nothing follows");
    let doc = s.active_doc().unwrap();
    assert_eq!(doc.name(), "two.png");
    assert_eq!(doc.image().unwrap().pyramid.pixel(0, 1, 0), [0, 0, 255, 255]);
    // The waiting path runs the same job in turn, and reports the load's line.
    assert_eq!(s.run(&with("file.open", "path", p.to_str().unwrap())).unwrap(), "Opened two.png");
    assert_eq!(s.docs().len(), 2);
    assert!(s.ctx.jobs.is_empty());
}

#[test]
fn submitted_load_errors_report_at_finish_and_add_nothing() {
    let d = TempDir::new("deferred-bad");
    let p = d.0.join("bad.png");
    std::fs::write(&p, b"broken").unwrap();
    let (mut s, _) = new_shell(with_images());
    let (_, jobs) = s.submit(&with("file.open", "path", p.to_str().unwrap()));
    let done = jobs.into_iter().next().unwrap().run();
    assert!(matches!(s.finish(done).0, Err(CommandError::Failed(_))));
    assert!(s.docs().is_empty());
    // Bad arguments still fail at once, with nothing queued.
    let (r, jobs) = s.submit(&with("doc.new_test", "pattern", "nope"));
    assert!(r.is_err());
    assert!(jobs.is_empty());
    assert!(s.ctx.jobs.is_empty());
}

#[test]
fn submitted_commands_without_slow_work_complete_at_once() {
    let d = TempDir::new("deferred-stub");
    let src = d.0.join("in.tdoc");
    std::fs::write(&src, b"stub").unwrap();
    let (mut s, _) = new_shell(Config::default());
    let (msg, jobs) = s.submit(&with("file.open", "path", src.to_str().unwrap()));
    assert_eq!(msg.unwrap(), "Open file");
    assert!(jobs.is_empty(), "no engine for .tdoc files");
    assert_eq!(s.docs().len(), 1);
    let (_, jobs) = s.submit(&with("doc.new_test", "pattern", "chart"));
    assert_eq!(jobs.len(), 1);
    assert_eq!(s.docs().len(), 1);
}

// ---- the app seam ----

#[test]
fn file_open_picks_the_app_by_file_type() {
    let d = TempDir::new("pick");
    let mut s = shell_with_doc(&d.0);
    assert_eq!(s.active_doc().unwrap().app(), "test");
    let other = d.0.join("x.nope");
    std::fs::write(&other, b"?").unwrap();
    let e = s.run(&with("file.open", "path", other.to_str().unwrap())).unwrap_err().to_string();
    assert!(e.contains("no app opens .nope files"), "{e}");
    assert_eq!(s.docs().len(), 1);
}

#[test]
fn app_edits_refuse_another_apps_document() {
    let (mut s, _) = new_shell(Config::default());
    s.run(&inv("doc.new_test")).unwrap();
    assert_eq!(s.active_doc().unwrap().app(), crate::SHELL_DOCS);
    let e = s.run(&inv("test.toggle")).unwrap_err().to_string();
    assert_eq!(e, "Toggle works on .tdoc and .tsaved files, not on `Colour chart`");
    assert!(s.history().0.is_empty());
}

#[test]
fn export_needs_a_document_with_an_engine() {
    let d = TempDir::new("noexp");
    let mut s = shell_with_doc(&d.0);
    let e = s.run(&with("file.export", "path", d.0.join("x.out").to_str().unwrap())).unwrap_err().to_string();
    assert!(e.contains("has no engine to export it"), "{e}");
}

struct Bad(&'static str, &'static str);

impl App for Bad {
    fn id(&self) -> &'static str {
        self.0
    }
    fn commands(&self, r: &mut AppCommands<'_>) {
        r.register(CommandSpec::new(self.1, "Bad", Kind::App), |_, _| Ok(Effect::Done));
    }
    fn file_types(&self) -> &'static [&'static str] {
        &[]
    }
    fn new_doc(&self, _: &Path) -> Box<dyn crate::DocState> {
        Box::new(())
    }
}

#[test]
#[should_panic(expected = "app commands must be `bad.<verb>`")]
fn an_app_cannot_register_outside_its_prefix() {
    let _ = Shell::new(Config::default(), vec![Box::new(Bad("bad", "file.steal"))]);
}

#[test]
#[should_panic(expected = "app commands must be `bad.<verb>`")]
fn an_app_prefix_must_end_at_a_dot() {
    let _ = Shell::new(Config::default(), vec![Box::new(Bad("bad", "badger.x"))]);
}

#[test]
#[should_panic(expected = "reserved by the shell")]
fn an_app_cannot_take_a_shell_group_as_its_id() {
    let _ = Shell::new(Config::default(), vec![Box::new(Bad("history", "history.wipe"))]);
}

#[test]
#[should_panic(expected = "reserved by the shell")]
fn an_app_cannot_take_the_shell_command_set_as_its_id() {
    let _ = Shell::new(Config::default(), vec![Box::new(Bad("hadal", "hadal.x"))]);
}

/// An app whose set is at version 2: it renamed `up.name` to `up.set_name` and dropped `up.wipe`.
struct Up;

impl App for Up {
    fn id(&self) -> &'static str {
        "up"
    }
    fn commands_version(&self) -> u32 {
        2
    }
    fn commands(&self, r: &mut AppCommands<'_>) {
        let name = ParamSpec::required("name", ParamKind::Text, "");
        r.register(CommandSpec::new("up.set_name", "Set name", Kind::Edit).needs_document().param(name), |ctx, a| {
            let name = a.text("name").to_string();
            ctx.edit_active(move |s: &mut String| {
                let before = std::mem::replace(s, name);
                Box::new(move |s: &mut String| *s = before)
            })
        });
        r.upgrade(1, "up.name", |mut i| {
            i.id = "up.set_name".into();
            if let Some(v) = i.args.remove("to") {
                i.args.insert("name".into(), v);
            }
            Ok(i)
        });
        r.upgrade(1, "up.wipe", |_| Err("removed in version 2".into()));
    }
    fn file_types(&self) -> &'static [&'static str] {
        &["up"]
    }
    fn new_doc(&self, _: &Path) -> Box<dyn crate::DocState> {
        Box::new(String::new())
    }
}

/// ADR-007: a recipe written for an older set runs on the new build, and exporting it again
/// writes the current version. One that cannot be upgraded changes nothing.
#[test]
fn an_old_recipe_is_upgraded_and_exports_at_the_current_version() {
    let d = TempDir::new("upgrade");
    std::fs::write(d.0.join("in.up"), b"x").unwrap();
    let (mut s, _) = Shell::new(Config::default(), vec![Box::new(Up)]);
    s.run(&with("file.open", "path", d.0.join("in.up").to_str().unwrap())).unwrap();
    let name = |s: &Shell| s.active_doc().unwrap().state_as::<String>().unwrap().clone();
    let recipe = |version: u32, edits: &str| {
        let p = d.0.join("old.recipe.hcl");
        let text = format!("hadal {{\n  required_commands {{\n    up = {version}\n  }}\n}}\nrecipe {{\n  format = 2\n}}\n{edits}");
        std::fs::write(&p, text).unwrap();
        with("recipe.apply", "path", p.to_str().unwrap())
    };
    let old = "command \"up.name\" {\n  to = \"a\"\n}\n";

    let e = s.run(&recipe(1, &format!("{old}command \"up.wipe\" {{}}\n"))).unwrap_err().to_string();
    assert!(e.contains("`up.wipe` cannot be upgraded from version 1") && e.contains("removed in version 2"), "{e}");
    let e = s.run(&recipe(3, old)).unwrap_err().to_string();
    assert!(e.contains("pinned at version 3; this build reads versions 1 to 2"), "{e}");
    assert_eq!((name(&s).as_str(), s.history().0.len()), ("", 0), "nothing ran");

    s.run(&recipe(1, old)).unwrap();
    assert_eq!(name(&s), "a");
    let out = d.0.join("new.recipe.hcl");
    s.run(&with("history.export_recipe", "path", out.to_str().unwrap())).unwrap();
    let new = crate::recipe::parse(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(new.pins.into_iter().collect::<Vec<_>>(), [("up".to_string(), 2)], "only the sets it uses");
    assert_eq!(new.commands, [with("up.set_name", "name", "a")]);
}

#[test]
fn a_file_that_does_not_pin_what_it_uses_runs_nothing() {
    let (mut s, _) = new_shell(Config::default());
    let before = s.layout().clone();
    let e = s.run_text("command \"layout.move_tab\" {\n  panel = \"layers\"\n  group = 1\n}\n", None).unwrap_err();
    let add = format!("add `hadal = {SHELL_SET_VERSION}` to `hadal {{ required_commands {{ ... }} }}` at the top of the file");
    assert!(e.contains(&add), "{e}");
    assert_eq!(s.layout(), &before);
}

#[test]
#[should_panic(expected = "linked twice")]
fn an_app_id_is_linked_once() {
    let _ = Shell::new(Config::default(), vec![Box::new(TestApp), Box::new(TestApp)]);
}

// ---- Remora ----

fn shown(s: &Shell) -> Vec<String> {
    s.remora().shown().map(|a| a.name()).collect()
}

#[test]
fn remora_browses_filters_rates_and_tags() {
    let d = TempDir::new("remora");
    for f in ["a.tdoc", "b.tdoc"] {
        std::fs::write(d.0.join(f), b"x").unwrap();
    }
    std::fs::create_dir(d.0.join("sub")).unwrap();
    let (mut s, _) = new_shell(Config::default());
    assert!(s.run(&inv("remora.refresh")).is_err(), "nothing to refresh yet");
    let dir = d.0.to_str().unwrap();
    assert!(s.run(&with("remora.browse", "path", dir)).unwrap().starts_with("2 of 2 files in "));
    assert_eq!(s.remora().listing().unwrap().unwrap().folders, [d.0.join("sub")]);
    assert_eq!(s.layout().groups()[2].active_tab(), "remora", "browsing shows the panel");

    // The same commands from a file, with a path relative to it.
    let file = "hadal {\n  required_commands {\n    hadal = 1\n  }\n}\ncommand \"remora.rate\" {\n  path   = \"a.tdoc\"\n  rating = 4\n}\ncommand \"remora.tag\" {\n  path = \"a.tdoc\"\n  tag  = \"final\"\n}\n";
    s.run_text(file, Some(&d.0)).unwrap();
    s.run(&inv("remora.filter").arg("min_rating", Value::Int(4)).arg("tag", Value::Text("Final".into()))).unwrap();
    assert_eq!(shown(&s), ["a.tdoc"], "the listing follows the change");
    assert!(s.run(&with("remora.filter", "name", "[")).is_err());
    assert_eq!(shown(&s), ["a.tdoc"], "a refused filter changes nothing");
    s.run(&inv("remora.filter")).unwrap();
    assert_eq!(shown(&s).len(), 2);
    let untag = with("remora.untag", "tag", "final").arg("path", Value::Text(d.0.join("a.tdoc").display().to_string()));
    s.run(&untag).unwrap();
    assert!(s.remora().shown().all(|a| a.meta.tags.is_empty()));
    assert!(s.run(&with("remora.browse", "path", d.0.join("nope").to_str().unwrap())).is_err());
}

/// Files and layouts from before the asset browser was called Remora still work (ADR-055).
#[test]
fn the_old_asset_browser_names_still_load() {
    let d = TempDir::new("old-browser-names");
    std::fs::write(d.0.join("a.tdoc"), "").unwrap();
    let path = d.0.join("layout.toml");
    let (mut s, _) = new_shell(Config { layout_path: Some(path.clone()), ..Config::default() });
    let file = "hadal {\n  required_commands {\n    hadal = 2\n  }\n}\ncommand \"harbor.rate\" {\n  path   = \"a.tdoc\"\n  rating = 3\n}\ncommand \"layout.move_tab\" {\n  panel = \"harbor\"\n  group = 1\n}\n";
    s.run_text(file, Some(&d.0)).unwrap();
    assert_eq!(s.layout().groups()[1].tabs, ["properties", "brush", "remora"]);
    s.run(&with("remora.browse", "path", d.0.to_str().unwrap())).unwrap();
    assert_eq!(s.remora().shown().find(|a| a.name() == "a.tdoc").unwrap().meta.rating, 3);

    s.run(&inv("layout.save")).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"remora\""), "{text}");
    let old = text.replace("\"remora\"", "\"harbor\"");
    let set = format!("hadal {{\n  required_commands {{\n    hadal = 2\n  }}\n}}\ncommand \"layout.set\" {{\n  layout = {old:?}\n}}\n");
    s.run(&inv("layout.reset")).unwrap();
    s.run_text(&set, None).unwrap();
    assert_eq!(s.layout().groups()[1].tabs, ["properties", "brush", "remora"]);
    std::fs::write(&path, old).unwrap();
    let (s2, warn) = new_shell(Config { layout_path: Some(path), ..Config::default() });
    assert!(warn.is_none(), "{warn:?}");
    assert_eq!(s2.layout().groups()[1].tabs, ["properties", "brush", "remora"]);
}

/// A slow read that started before a newer one, or before a rating, never shows old details.
#[test]
fn remora_drops_a_stale_read() {
    let d = TempDir::new("remora-stale");
    let a = d.0.join("a.tdoc");
    std::fs::write(&a, b"x").unwrap();
    let (mut s, _) = new_shell(Config::default());
    let (r, first) = s.submit(&with("remora.browse", "path", d.0.to_str().unwrap()));
    assert!(r.unwrap().starts_with("Reading "));
    let first = first.into_iter().next().unwrap().run();
    let rate = with("remora.rate", "path", a.to_str().unwrap()).arg("rating", Value::Int(5));
    let (r, second) = s.submit(&rate);
    r.unwrap();
    assert!(s.finish(first).0.unwrap().is_none());
    assert!(s.remora().listing().is_none(), "the old read is dropped");
    for j in second {
        s.finish(j.run()).0.unwrap();
    }
    assert_eq!(s.remora().shown().next().unwrap().meta.rating, 5);
}

/// A layout saved before a panel existed keeps its arrangement and gains the panel.
#[test]
fn an_older_saved_layout_gains_new_panels() {
    let d = TempDir::new("old-layout");
    let path = d.0.join("layout.toml");
    let (mut s, _) = new_shell(Config { layout_path: Some(path.clone()), ..Config::default() });
    s.run(&with("layout.move_tab", "panel", "layers").arg("group", Value::Int(1))).unwrap();
    s.run(&inv("layout.save")).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let old = text.replace(", \"remora\"", "");
    assert_ne!(old, text);
    std::fs::write(&path, old.replace("active = 1", "active = 0")).unwrap();
    let (s2, warn) = new_shell(Config { layout_path: Some(path), ..Config::default() });
    assert!(warn.is_none(), "{warn:?}");
    assert_eq!(s2.layout().groups()[1].tabs, ["properties", "brush", "layers"]);
    assert_eq!(s2.layout().groups()[2].tabs, ["history", "queue", "remora"]);
}

#[test]
fn frame_times_save_as_csv_and_need_a_window() {
    let d = TempDir::new("frames");
    let path = d.0.join("out").join("frames.csv");
    let save = with("app.save_frame_times", "path", path.to_str().unwrap());
    let (mut headless, _) = new_shell(Config::default());
    assert!(headless.run(&save).unwrap_err().to_string().contains("no window"));
    assert!(!path.exists());

    let frames = Arc::new(crate::frames::Frames::default());
    let now = std::time::Instant::now();
    frames.present(now, now);
    let (mut s, _) = new_shell(Config { frames: Some(frames), ..Config::default() });
    assert!(s.run(&save).unwrap().starts_with("Saved 1 frame times"));
    assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 2);
}

/// Paths in a saved history are relative to the document (ADR-008), so both can move together.
#[test]
fn a_saved_document_and_the_files_it_names_move_together() {
    let d = TempDir::new("saved-paths");
    let config = || Config { documents_dir: Some(d.0.join("state")), ..Config::default() };
    let (here, there) = (d.0.join("here"), d.0.join("there"));
    std::fs::create_dir(&here).unwrap();
    std::fs::write(here.join("in.tdoc"), b"stub").unwrap();
    let path = |p: &Path| p.to_str().unwrap().to_string();
    let (mut s, _) = new_shell(config());
    s.run(&with("file.open", "path", &path(&here.join("in.tdoc")))).unwrap();
    s.run(&with("test.link", "path", &path(&here.join("linked.png")))).unwrap();
    s.run(&with("file.save_as", "path", &path(&here.join("a.tsaved")))).unwrap();
    std::fs::rename(&here, &there).unwrap();
    let (mut s, _) = new_shell(config());
    s.run(&with("file.open", "path", &path(&there.join("a.tsaved")))).unwrap();
    assert_eq!(state(&s).label, Some(path(&there.join("linked.png"))));

    // A recipe names the document the user knows, not Hadal's working copy.
    s.run(&with("history.export_recipe", "path", &path(&there.join("r.hcl")))).unwrap();
    let recipe = std::fs::read_to_string(there.join("r.hcl")).unwrap();
    assert!(recipe.contains("source = \"a.tsaved\""), "{recipe}");
}
