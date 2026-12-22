// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Policies built by hand, with no front end: what they accept, refuse and report.

use media_policy::expr::{BinOp, Expr, PathSeg, Value};
use media_policy::{Facts, Level, Policy, Rule};

fn path(p: &str) -> Expr {
    Expr::Path(p.split('.').map(|s| PathSeg::Attr(s.into())).collect())
}

fn bin(op: BinOp, lhs: Expr, rhs: Expr) -> Expr {
    Expr::Binary { op, lhs: Box::new(lhs), rhs: Box::new(rhs) }
}

fn rule(name: &str, condition: Expr) -> Rule {
    Rule { name: name.into(), condition, level: Level::Error, message: None }
}

fn policy(rules: Vec<Rule>) -> Policy {
    Policy { name: "web".into(), rules }
}

fn facts() -> Facts {
    Facts::from([("width".into(), Value::Number(5000.0)), ("format".into(), Value::Str("png".into()))])
}

#[test]
fn reports_every_broken_rule_with_what_it_saw() {
    let max = || bin(BinOp::LtEq, path("output.width"), Expr::Number(2048.0));
    let p = policy(vec![
        rule("png", bin(BinOp::Eq, path("output.format"), Expr::Str("png".into()))),
        rule("max", max()),
        Rule { message: Some("at most 2048 wide".into()), level: Level::Warn, ..rule("wide", max()) },
        rule("never", Expr::Bool(false)),
    ]);
    let got = p.check(&facts());
    assert_eq!(
        got.iter().map(|v| v.to_string()).collect::<Vec<_>>(),
        ["web.max: not met (output.width = 5000)", "web.wide: at most 2048 wide (output.width = 5000)", "web.never: not met"]
    );
    assert_eq!(got.iter().map(|v| v.level).collect::<Vec<_>>(), [Level::Error, Level::Warn, Level::Error]);
}

#[test]
fn a_condition_that_cannot_be_evaluated_is_broken() {
    for (condition, why) in [
        (bin(BinOp::Eq, path("output.color_space"), Expr::Str("sRGB".into())), "`output.color_space` is not defined"),
        (path("output.width"), "must be true or false, got a number"),
        (bin(BinOp::Lt, path("output.format"), Expr::Number(1.0)), "does not apply to string and number"),
        (path("var.ok"), "unknown name `var`"),
        (Expr::Call { name: "file".into(), args: vec![] }, "function `file` is not available"),
    ] {
        let got = policy(vec![rule("r", condition)]).check(&facts());
        assert!(got.len() == 1 && got[0].reason.contains(why), "{why}: {got:?}");
    }
}

#[test]
fn problems_are_found_without_a_file() {
    let known = ["width", "format"];
    assert_eq!(policy(vec![rule("r", path("output.width"))]).problems(&known), Vec::<String>::new());
    // Inside the branch an evaluation might never reach.
    let hidden = Expr::Cond { cond: Box::new(Expr::Bool(true)), then: Box::new(Expr::Bool(true)), other: Box::new(path("output.widht")) };
    for (rules, why) in [
        (vec![], "has no rules"),
        (vec![rule("r", Expr::Bool(true)), rule("r", Expr::Bool(true))], "rule `r` declared twice"),
        (vec![rule("r", hidden)], "`output.widht` is not known (known: width, format)"),
        (vec![rule("r", path("output"))], "name one fact, as in `output.width`"),
        (vec![rule("r", path("var.max"))], "`var` is not available in a policy"),
        (vec![rule("r", Expr::Call { name: "file".into(), args: vec![] })], "function `file`"),
    ] {
        let got = policy(rules).problems(&known);
        assert!(got.len() == 1 && got[0].contains(why), "{why}: {got:?}");
    }
}
