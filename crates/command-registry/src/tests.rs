// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

/// A counter context: `n.add` is an edit, `n.peek` is a view command.
fn registry() -> Registry<i64> {
    let mut r = Registry::default();
    r.register(
        CommandSpec::new("n.add", 2, "Add", Kind::Edit).shortcut("Mod+Shift+A").menu("Edit").param(ParamSpec::optional(
            "by",
            ParamKind::Int { min: Some(-10), max: Some(10) },
            Value::Int(1),
            "",
        )),
        |n: &mut i64, a: &Args| {
            let by = a.int("by");
            *n += by;
            Ok(Effect::Undoable(Box::new(move |n: &mut i64| *n -= by)))
        },
    );
    r.register(CommandSpec::new("n.peek", 1, "Peek", Kind::View), |_, _| Ok(Effect::Done));
    r.register(CommandSpec::new("n.tint", 1, "Tint", Kind::Edit).param(ParamSpec::required("color", ParamKind::Color, "")), |_, _| {
        Ok(Effect::Undoable(Box::new(|_| {})))
    });
    r
}

#[test]
fn validation_reports_each_kind_of_error() {
    let r = registry();
    let e = |inv: Invocation| r.validate(&inv).map(|_| ()).unwrap_err();
    assert_eq!(e(Invocation::new("n.nope", 1)), CommandError::Unknown("n.nope".into()));
    assert!(matches!(e(Invocation::new("n.add", 1)), CommandError::Version { found: 1, current: 2, .. }));
    assert!(matches!(e(Invocation::new("n.add", 2).arg("bye", Value::Int(1))), CommandError::UnknownParam { .. }));
    assert!(matches!(e(Invocation::new("n.add", 2).arg("by", Value::Int(11))), CommandError::BadParam { .. }));
    assert!(matches!(e(Invocation::new("n.add", 2).arg("by", Value::Text("1".into()))), CommandError::BadParam { .. }));
    assert!(matches!(e(Invocation::new("n.tint", 1)), CommandError::MissingParam { .. }));
    assert!(matches!(e(Invocation::new("n.tint", 1).arg("color", Value::Text("red".into()))), CommandError::BadParam { .. }));
    let (_, args) = r.validate(&Invocation::new("n.tint", 1).arg("color", Value::Text("#ff8800".into()))).unwrap();
    assert_eq!(args.text("color"), "#FF8800");
    let (_, args) = r.validate(&Invocation::new("n.add", 2)).unwrap();
    assert_eq!(args.int("by"), 1, "default filled");
}

#[test]
fn history_undoes_and_redoes_edits_only() {
    let r = registry();
    let mut h = History::default();
    let mut n = 0i64;
    h.execute(&r, &mut n, &Invocation::new("n.add", 2).arg("by", Value::Int(5))).unwrap();
    h.execute(&r, &mut n, &Invocation::new("n.peek", 1)).unwrap();
    h.execute(&r, &mut n, &Invocation::new("n.add", 2)).unwrap();
    assert_eq!(n, 6);
    assert_eq!(h.done().count(), 2, "view command not recorded");
    h.undo(&mut n).unwrap();
    assert_eq!(n, 5);
    h.redo(&r, &mut n).unwrap();
    assert_eq!(n, 6);
    h.undo(&mut n).unwrap();
    h.undo(&mut n).unwrap();
    assert_eq!(n, 0);
    assert_eq!(h.undo(&mut n).unwrap_err(), CommandError::Nothing("undo"));
    h.redo(&r, &mut n).unwrap();
    h.execute(&r, &mut n, &Invocation::new("n.add", 2).arg("by", Value::Int(-2))).unwrap();
    assert!(!h.can_redo(), "a new edit clears redo");
    assert_eq!(n, 3);
    let recipe: Vec<i64> = h
        .applied()
        .iter()
        .map(|i| match i.args.get("by") {
            Some(Value::Int(v)) => *v,
            _ => 0,
        })
        .collect();
    assert_eq!(recipe, vec![5, -2]);
    h.execute(&r, &mut n, &Invocation::new("n.add", 2)).unwrap();
    assert_eq!(h.applied().last().unwrap().args.get("by"), Some(&Value::Int(1)), "history records defaults");
}

#[test]
fn rollback_takes_back_everything_since_the_mark() {
    let r = registry();
    let add = |by| Invocation::new("n.add", 2).arg("by", Value::Int(by));
    let mut h = History::default();
    let mut n = 0i64;
    h.execute(&r, &mut n, &add(1)).unwrap();
    h.execute(&r, &mut n, &add(2)).unwrap();
    h.execute(&r, &mut n, &add(4)).unwrap();
    h.undo(&mut n).unwrap();
    let before = (n, h.done().cloned().collect::<Vec<_>>(), h.undone().cloned().collect::<Vec<_>>());
    let same = |n: i64, h: &History<i64>| (n, h.done().cloned().collect::<Vec<_>>(), h.undone().cloned().collect::<Vec<_>>()) == before;

    // Nothing since the mark: nothing to take back.
    h.mark();
    assert!(!h.changed());
    h.rollback(&r, &mut n).unwrap();
    assert!(same(n, &h));

    // Edits: undone and forgotten, and the redo list they cleared is back.
    h.execute(&r, &mut n, &add(8)).unwrap();
    h.execute(&r, &mut n, &add(-3)).unwrap();
    assert!(h.changed() && !h.can_redo());
    h.rollback(&r, &mut n).unwrap();
    assert!(same(n, &h), "n = {n}");
    assert!(!h.changed());

    // An undo is run again, a redo is undone, in reverse order.
    h.mark();
    h.undo(&mut n).unwrap();
    h.undo(&mut n).unwrap();
    h.redo(&r, &mut n).unwrap();
    assert_eq!(n, 1);
    h.rollback(&r, &mut n).unwrap();
    assert!(same(n, &h), "n = {n}");

    // Steps before the mark stay.
    h.execute(&r, &mut n, &add(5)).unwrap();
    h.mark();
    h.rollback(&r, &mut n).unwrap();
    assert_eq!(n, 8);
}

#[test]
fn shortcuts_parse_and_look_up() {
    let r = registry();
    let sc: Shortcut = "Mod+Shift+a".parse().unwrap();
    assert_eq!(r.by_shortcut(&sc).unwrap().id, "n.add");
    assert_eq!(sc.to_string(), "Mod+Shift+A");
    assert_eq!("Escape".parse::<Shortcut>().unwrap().to_string(), "Escape");
    assert!("Cmd+Z".parse::<Shortcut>().is_err(), "only Mod and Ctrl are accepted");
    let ctrl: Shortcut = "Ctrl+Tab".parse().unwrap();
    assert!(ctrl.ctrl && !ctrl.primary);
    assert_eq!(ctrl.to_string(), "Ctrl+Tab");
    assert!("Mod+Mod+Z".parse::<Shortcut>().is_err());
    assert_eq!(r.menu("Edit").len(), 1);
}

#[test]
#[should_panic(expected = "already used")]
fn duplicate_shortcut_panics() {
    let mut r = registry();
    r.register(CommandSpec::new("n.other", 1, "Other", Kind::App).shortcut("Mod+Shift+A"), |_, _| Ok(Effect::Done));
}

#[test]
fn filter_ranks_tight_matches_first() {
    let r = registry();
    assert_eq!(filter(r.specs(), "add")[0].id, "n.add");
    assert_eq!(filter(r.specs(), "").len(), 3);
    assert!(filter(r.specs(), "qqq").is_empty());
}

#[test]
fn invocation_fills_defaults_or_needs_params() {
    let r = registry();
    assert_eq!(r.invocation("n.add").unwrap().args.get("by"), Some(&Value::Int(1)));
    assert!(matches!(r.invocation("n.tint"), Err(CommandError::MissingParam { .. })));
}

#[test]
fn needs_document_is_checked_by_ready() {
    let free = CommandSpec::new("v.fit", 1, "Fit", Kind::View);
    let bound = CommandSpec::new("f.export", 1, "Export", Kind::App).needs_document();
    assert!(!free.needs_document && bound.needs_document);
    assert_eq!(free.ready(false), Ok(()));
    assert_eq!(bound.ready(true), Ok(()));
    let err = bound.ready(false).unwrap_err();
    assert_eq!(err, CommandError::NeedsDocument { id: "f.export".into(), title: "Export" });
    assert_eq!(err.to_string(), "Export needs an open document (`f.export`)");
}

#[test]
fn a_failing_check_refuses_the_command_before_its_handler() {
    let mut r = registry();
    r.register_when(
        CommandSpec::new("n.halve", 1, "Halve", Kind::App),
        |n: &i64| if *n % 2 == 0 { Ok(()) } else { Err(CommandError::Failed("odd".into())) },
        |n: &mut i64, _: &Args| {
            *n /= 2;
            Ok(Effect::Done)
        },
    );
    let mut n = 3;
    assert_eq!(r.check(&n, "n.halve"), Err(CommandError::Failed("odd".into())));
    assert!(matches!(r.execute(&mut n, &Invocation::new("n.halve", 1)), Err(CommandError::Failed(_))));
    assert_eq!(n, 3, "handler did not run");
    n = 4;
    assert_eq!(r.check(&n, "n.halve"), Ok(()));
    r.execute(&mut n, &Invocation::new("n.halve", 1)).unwrap();
    assert_eq!(n, 2);
    // Commands without a check always pass it; unknown ids do not.
    assert_eq!(r.check(&n, "n.peek"), Ok(()));
    assert_eq!(r.check(&n, "n.nope"), Err(CommandError::Unknown("n.nope".into())));
}

#[test]
fn ctrl_is_mod_off_macos_and_distinct_on_macos() {
    let mut r = registry();
    r.register(CommandSpec::new("n.next", 1, "Next", Kind::App).shortcut("Ctrl+Tab").also("Mod+Shift+]"), |_, _| Ok(Effect::Done));
    assert_eq!(r.by_shortcut(&"Ctrl+Tab".parse().unwrap()).unwrap().id, "n.next");
    assert_eq!(r.by_shortcut(&"Mod+Shift+]".parse().unwrap()).unwrap().id, "n.next", "extra shortcuts match too");
    let mod_tab = r.by_shortcut(&"Mod+Tab".parse().unwrap()).map(|s| s.id);
    assert_eq!(mod_tab.is_some(), !cfg!(target_os = "macos"));
}
