// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

/// A counter context: `n.add` is an edit, `n.peek` is a view command.
fn registry() -> Registry<i64> {
    let mut reg = Registry::default();
    let mut r = reg.command_set("n", 1);
    r.register(
        CommandSpec::new("n.add", "Add", Kind::Edit).shortcut("Mod+Shift+A").menu("Edit").param(ParamSpec::optional(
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
    r.register(CommandSpec::new("n.peek", "Peek", Kind::View), |_, _| Ok(Effect::Done));
    r.register(CommandSpec::new("n.tint", "Tint", Kind::Edit).param(ParamSpec::required("color", ParamKind::Color, "")), |_, _| {
        Ok(Effect::Undoable(Box::new(|_| {})))
    });
    reg
}

#[test]
fn validation_reports_each_kind_of_error() {
    let r = registry();
    let e = |inv: Invocation| r.validate(&inv).map(|_| ()).unwrap_err();
    assert_eq!(e(Invocation::new("n.nope")), CommandError::Unknown("n.nope".into()));
    assert!(matches!(e(Invocation::new("n.add").arg("bye", Value::Int(1))), CommandError::UnknownParam { .. }));
    assert!(matches!(e(Invocation::new("n.add").arg("by", Value::Int(11))), CommandError::BadParam { .. }));
    assert!(matches!(e(Invocation::new("n.add").arg("by", Value::Text("1".into()))), CommandError::BadParam { .. }));
    assert!(matches!(e(Invocation::new("n.tint")), CommandError::MissingParam { .. }));
    assert!(matches!(e(Invocation::new("n.tint").arg("color", Value::Text("red".into()))), CommandError::BadParam { .. }));
    let (_, args) = r.validate(&Invocation::new("n.tint").arg("color", Value::Text("#ff8800".into()))).unwrap();
    assert_eq!(args.text("color"), "#FF8800");
    let tint =
        |s: &str| r.validate(&Invocation::new("n.tint").arg("color", Value::Text(s.into()))).map(|(_, a)| a.text("color").to_string());
    for (typed, stored) in [("ff8800", "#FF8800"), ("001122", "#001122"), ("#ff8800a0", "#FF8800A0"), ("Ff8800a0", "#FF8800A0")] {
        assert_eq!(tint(typed).unwrap(), stored);
    }
    for bad in ["", "#", "##FF8800", "#FF880", "FF880", "F80", "FF8800A", "FF8800A0F", "GG8800", "+F8800", "FF8800#", "é8800"] {
        assert!(matches!(tint(bad), Err(CommandError::BadParam { .. })), "{bad}");
    }
    let (_, args) = r.validate(&Invocation::new("n.add")).unwrap();
    assert_eq!(args.int("by"), 1, "default filled");
}

#[test]
fn history_undoes_and_redoes_edits_only() {
    let r = registry();
    let mut h = History::default();
    let mut n = 0i64;
    h.execute(&r, &mut n, &Invocation::new("n.add").arg("by", Value::Int(5))).unwrap();
    h.execute(&r, &mut n, &Invocation::new("n.peek")).unwrap();
    h.execute(&r, &mut n, &Invocation::new("n.add")).unwrap();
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
    h.execute(&r, &mut n, &Invocation::new("n.add").arg("by", Value::Int(-2))).unwrap();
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
    h.execute(&r, &mut n, &Invocation::new("n.add")).unwrap();
    assert_eq!(h.applied().last().unwrap().args.get("by"), Some(&Value::Int(1)), "history records defaults");
}

#[test]
fn rollback_takes_back_everything_since_the_mark() {
    let r = registry();
    let add = |by| Invocation::new("n.add").arg("by", Value::Int(by));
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
    r.command_set("more", 1).register(CommandSpec::new("n.other", "Other", Kind::App).shortcut("Mod+Shift+A"), |_, _| Ok(Effect::Done));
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
    let free = CommandSpec::new("v.fit", "Fit", Kind::View);
    let bound = CommandSpec::new("f.export", "Export", Kind::App).needs_document();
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
    r.command_set("more", 1).register_when(
        CommandSpec::new("n.halve", "Halve", Kind::App),
        |n: &i64| if *n % 2 == 0 { Ok(()) } else { Err(CommandError::Failed("odd".into())) },
        |n: &mut i64, _: &Args| {
            *n /= 2;
            Ok(Effect::Done)
        },
    );
    let mut n = 3;
    assert_eq!(r.check(&n, "n.halve"), Err(CommandError::Failed("odd".into())));
    assert!(matches!(r.execute(&mut n, &Invocation::new("n.halve")), Err(CommandError::Failed(_))));
    assert_eq!(n, 3, "handler did not run");
    n = 4;
    assert_eq!(r.check(&n, "n.halve"), Ok(()));
    r.execute(&mut n, &Invocation::new("n.halve")).unwrap();
    assert_eq!(n, 2);
    // Commands without a check always pass it; unknown ids do not.
    assert_eq!(r.check(&n, "n.peek"), Ok(()));
    assert_eq!(r.check(&n, "n.nope"), Err(CommandError::Unknown("n.nope".into())));
}

#[test]
fn ctrl_is_mod_off_macos_and_distinct_on_macos() {
    let mut r = registry();
    r.command_set("more", 1)
        .register(CommandSpec::new("n.next", "Next", Kind::App).shortcut("Ctrl+Tab").also("Mod+Shift+]"), |_, _| Ok(Effect::Done));
    assert_eq!(r.by_shortcut(&"Ctrl+Tab".parse().unwrap()).unwrap().id, "n.next");
    assert_eq!(r.by_shortcut(&"Mod+Shift+]".parse().unwrap()).unwrap().id, "n.next", "extra shortcuts match too");
    let mod_tab = r.by_shortcut(&"Mod+Tab".parse().unwrap()).map(|s| s.id);
    assert_eq!(mod_tab.is_some(), !cfg!(target_os = "macos"));
}

/// A set at version 3. Version 2 renamed `t.old` to `t.mid` and made its percent a fraction;
/// version 3 renamed that to `t.new`, gave it a required `mode`, and removed `t.gone`.
fn upgraded() -> Registry<i64> {
    let mut reg = Registry::default();
    let mut r = reg.command_set("t", 3);
    let frac = ParamSpec::required("frac", ParamKind::Float { min: Some(0.0), max: Some(1.0) }, "");
    r.register(CommandSpec::new("t.new", "New", Kind::App).param(frac).param(ParamSpec::required("mode", ParamKind::Text, "")), |_, _| {
        Ok(Effect::Done)
    });
    r.register(CommandSpec::new("t.same", "Same", Kind::App), |_, _| Ok(Effect::Done));
    r.upgrade(1, "t.old", |mut i| {
        i.id = "t.mid".into();
        match i.args.remove("percent") {
            Some(Value::Int(p)) => Ok(i.arg("frac", Value::Float(p as f64 / 100.0))),
            other => Err(format!("percent is {other:?}")),
        }
    });
    r.upgrade(2, "t.mid", |mut i| {
        i.id = "t.new".into();
        Ok(i.arg("mode", Value::Text("plain".into())))
    });
    r.upgrade(2, "t.gone", |_| Err("it was removed; use `t.new`".into()));
    r.upgrade(2, "t.stray", |mut i| {
        i.id = "n.add".into();
        Ok(i)
    });
    reg.command_set("u", 1).register(CommandSpec::new("u.x", "X", Kind::App), |_, _| Ok(Effect::Done));
    reg
}

fn pins(p: &[(&str, u32)]) -> Pins {
    p.iter().map(|(n, v)| (n.to_string(), *v)).collect()
}

#[test]
fn old_commands_run_through_every_later_step() {
    let r = upgraded();
    let new = Invocation::new("t.new").arg("frac", Value::Float(0.5)).arg("mode", Value::Text("plain".into()));
    let old = Invocation::new("t.old").arg("percent", Value::Int(50));
    assert_eq!(r.upgrade(&pins(&[("t", 1)]), &old).unwrap(), new);
    r.validate(&new).unwrap();
    let mid = Invocation::new("t.mid").arg("frac", Value::Float(0.5));
    assert_eq!(r.upgrade(&pins(&[("t", 2)]), &mid).unwrap(), new, "starts at the pinned version");
    for v in 1..=3 {
        assert_eq!(r.upgrade(&pins(&[("t", v)]), &Invocation::new("t.same")).unwrap(), Invocation::new("t.same"));
    }
    // At the current version nothing runs: an id from before is simply unknown.
    let kept = r.upgrade(&pins(&[("t", 3)]), &old).unwrap();
    assert_eq!(r.validate(&kept).unwrap_err(), CommandError::Unknown("t.old".into()));
}

#[test]
fn a_step_that_fails_or_leaves_the_set_is_an_error() {
    let r = upgraded();
    let e = |id: &str| r.upgrade(&pins(&[("t", 1)]), &Invocation::new(id)).unwrap_err().to_string();
    assert_eq!(e("t.gone"), "`t.gone` cannot be upgraded from version 2 of command set `t`: it was removed; use `t.new`");
    assert!(e("t.old").contains("percent is None"), "{}", e("t.old"));
    assert!(e("t.stray").contains("not in the set"), "{}", e("t.stray"));
}

#[test]
fn pins_are_checked_against_the_sets_in_the_build() {
    let r = upgraded();
    let used = [Invocation::new("t.gone"), Invocation::new("t.same"), Invocation::new("u.x"), Invocation::new("no.such")];
    let of = |p: &[(&str, u32)]| r.check_pins(&pins(p), &used).iter().map(|e| e.to_string()).collect::<Vec<_>>();
    assert!(of(&[("t", 1), ("u", 1)]).is_empty());
    assert_eq!(of(&[("u", 1)]), ["command set `t` is not pinned (`t.gone` is in it): add `t = 3`"], "once per set");
    assert_eq!(of(&[("t", 4), ("u", 1)]), ["command set `t` is pinned at version 4; this build reads versions 1 to 3"]);
    assert_eq!(of(&[("t", 1), ("u", 1), ("w", 1)]), ["this build has no command set `w`"]);
    assert_eq!(r.pins_for(&used), pins(&[("t", 3), ("u", 1)]));
}

#[test]
fn versions_below_the_oldest_are_refused() {
    let mut r: Registry<i64> = Registry::default();
    let mut s = r.command_set("t", 3);
    s.oldest(2);
    s.register(CommandSpec::new("t.x", "X", Kind::App), |_, _| Ok(Effect::Done));
    let up = |v| r.upgrade(&pins(&[("t", v)]), &Invocation::new("t.x"));
    assert!(up(2).is_ok());
    assert_eq!(up(1).unwrap_err(), CommandError::SetVersion { set: "t", found: 1, oldest: 2, current: 3 });
}

#[test]
#[should_panic(expected = "no upgrade from version 1")]
fn an_upgrade_from_the_current_version_panics() {
    Registry::<i64>::default().command_set("t", 1).upgrade(1, "t.x", Ok);
}

#[test]
#[should_panic(expected = "duplicate command `n.add`")]
fn an_id_two_sets_register_panics() {
    registry().command_set("more", 1).register(CommandSpec::new("n.add", "Add", Kind::App), |_, _| Ok(Effect::Done));
}

#[test]
fn a_history_restores_from_its_edits_and_names_its_position() {
    let r = registry();
    let add = |by| Invocation::new("n.add").arg("by", Value::Int(by));
    let (mut h, mut n) = (History::default(), 0i64);
    assert_eq!(h.position(), 0);
    for by in [1, 2, 3, 4] {
        h.execute(&r, &mut n, &add(by)).unwrap();
    }
    let four = h.position();
    h.undo(&mut n).unwrap();
    h.undo(&mut n).unwrap();
    assert_ne!(h.position(), four);

    let list = |i: &mut dyn Iterator<Item = &HistoryEntry>| i.map(|e| e.invocation.clone()).collect::<Vec<_>>();
    let (done, undone) = (list(&mut h.done()), list(&mut h.undone()));
    let mut m = 0i64;
    let mut again = History::restore(&r, &mut m, &done, &undone).unwrap();
    assert_eq!((m, list(&mut again.done()), list(&mut again.undone())), (n, done, undone));
    assert!(!again.changed(), "nothing to roll back");
    let at = again.position();
    again.redo(&r, &mut m).unwrap();
    again.redo(&r, &mut m).unwrap();
    assert_eq!(m, 10);
    (0..2).for_each(|_| drop(again.undo(&mut m).unwrap()));
    assert_eq!(again.position(), at, "back to the same edits");
    again.undo(&mut m).unwrap();
    again.execute(&r, &mut m, &add(2)).unwrap();
    assert_ne!(again.position(), at, "the same command again is another edit");
    use Change::{Ran, Redid, Undid};
    assert_eq!(again.changes(), [Redid, Redid, Undid, Undid, Undid, Ran(add(2))]);

    assert!(History::restore(&r, &mut m, &[Invocation::new("n.gone")], &[]).is_err());
    assert!(History::restore(&r, &mut m, &[], &[add(99)]).is_err());
}
