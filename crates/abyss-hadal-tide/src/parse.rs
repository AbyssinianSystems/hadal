// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! HCL front end: the only module that sees hcl-rs types. It turns an HCL body into the
//! suite's workflow model. A future suite-owned grammar would replace only this module.

use crate::expr::{BinOp, Expr, PathSeg, TemplatePart, UnOp};
use crate::model::*;
use abyss_hadal_core::recipe::{NO_VERSION, parse_pins};
use command_registry::Pins;
use hcl::expr::{Expression, TraversalOperator};
use hcl::template::Element;
use hcl::{BinaryOperator, Block, Body, UnaryOperator};
use media_policy::{Level, Policy, Rule};
use std::collections::BTreeMap;
use std::str::FromStr;

pub type Errors = Vec<String>;

pub fn parse_workflow(src: &str) -> Result<Workflow, Errors> {
    let body = hcl::parse(src).map_err(|e| vec![format!("syntax: {e}")])?;
    let mut errs = Vec::new();
    let mut pins = None;
    let mut wf = Workflow { pins: Pins::new(), variables: BTreeMap::new(), sources: vec![], builds: vec![], policies: vec![] };

    for attr in body.attributes() {
        errs.push(format!("unexpected top-level attribute `{}`", attr.key()));
    }
    for block in body.blocks() {
        match block.identifier() {
            // The same block as in command files, so the same reader.
            "hadal" if pins.is_none() => {
                pins = Some(parse_pins(block).unwrap_or_else(|e| {
                    errs.push(format!("hadal block: {e}"));
                    Pins::new()
                }))
            }
            "hadal" => errs.push("more than one hadal block".into()),
            "variable" => {
                if let Some([name]) = labels::<1>(block, &mut errs) {
                    let default = block.body().attributes().find(|a| a.key() == "default").map(|a| expr(a.expr(), &mut errs));
                    if wf.variables.insert(name.clone(), Variable { name: name.clone(), default }).is_some() {
                        errs.push(format!("variable `{name}` declared twice"));
                    }
                }
            }
            "source" => {
                if let Some([kind, name]) = labels::<2>(block, &mut errs) {
                    wf.sources.push(Source { kind, name, attrs: attrs(block.body(), &mut errs) });
                }
            }
            "build" => {
                if let Some([name]) = labels::<1>(block, &mut errs) {
                    wf.builds.push(build(name, block.body(), &mut errs));
                }
            }
            "policy" => {
                if let Some([name]) = labels::<1>(block, &mut errs) {
                    wf.policies.push(policy(name, block.body(), &mut errs));
                }
            }
            other => errs.push(format!("unknown block type `{other}`")),
        }
    }
    wf.pins = pins.unwrap_or_default();
    if errs.is_empty() { Ok(wf) } else { Err(errs) }
}

fn build(name: String, body: &Body, errs: &mut Errors) -> Build {
    let mut sources = vec![];
    for a in body.attributes() {
        match (a.key(), a.expr()) {
            ("sources", Expression::Array(items)) => {
                for item in items {
                    match item {
                        Expression::String(s) => sources.push(s.clone()),
                        // Also accept bare references: sources = [source.folder.card]
                        other => match expr(other, errs) {
                            Expr::Path(segs) => sources.push(path_to_string(&segs)),
                            _ => errs.push(format!("build `{name}`: sources entries must be source addresses")),
                        },
                    }
                }
            }
            (k, _) => errs.push(format!("build `{name}`: unknown attribute `{k}`")),
        }
    }
    let mut items = vec![];
    for b in body.blocks() {
        match b.identifier() {
            "step" => {
                if let Some([app, step_name]) = labels::<2>(b, errs) {
                    items.push(BuildItem::Step(step(app, step_name, b.body(), errs)));
                }
            }
            "pause" => {
                if let Some([pause_name]) = labels::<1>(b, errs) {
                    let a = attrs(b.body(), errs);
                    let message = a.get("message").cloned().unwrap_or_else(|| {
                        errs.push(format!("pause `{pause_name}`: missing `message`"));
                        Expr::Null
                    });
                    for k in a.keys().filter(|k| *k != "message" && *k != "approval") {
                        errs.push(format!("pause `{pause_name}`: unknown attribute `{k}`"));
                    }
                    let approval = a.get("approval").cloned();
                    items.push(BuildItem::Pause { name: pause_name, message, approval });
                }
            }
            "post-processor" => {
                if let Some([kind]) = labels::<1>(b, errs) {
                    items.push(BuildItem::PostProcessor { kind, attrs: attrs(b.body(), errs) });
                }
            }
            other => errs.push(format!("build `{name}`: unknown block `{other}`")),
        }
    }
    Build { name, sources, items }
}

/// `policy "name" { rule "name" { condition = ... } }`; a rule may also set `level` (`"error"`,
/// the default, or `"warn"`) and `message`, both plain strings.
fn policy(name: String, body: &Body, errs: &mut Errors) -> Policy {
    for a in body.attributes() {
        errs.push(format!("policy `{name}`: unknown attribute `{}` (conditions go in `rule` blocks)", a.key()));
    }
    let mut rules = vec![];
    for b in body.blocks() {
        if b.identifier() != "rule" {
            errs.push(format!("policy `{name}`: unknown block `{}`", b.identifier()));
            continue;
        }
        let Some([rule]) = labels::<1>(b, errs) else { continue };
        let ctx = format!("policy `{name}` rule `{rule}`");
        let (mut condition, mut level, mut message) = (None, Level::default(), None);
        for a in b.body().attributes() {
            match (a.key(), expr(a.expr(), errs)) {
                ("condition", e) => condition = Some(e),
                ("level", Expr::Str(s)) if Level::parse(&s).is_some() => level = Level::parse(&s).unwrap_or_default(),
                ("level", _) => errs.push(format!("{ctx}: `level` must be \"error\" or \"warn\"")),
                ("message", Expr::Str(s)) => message = Some(s),
                ("message", _) => errs.push(format!("{ctx}: `message` must be a plain string")),
                (k, _) => errs.push(format!("{ctx}: unknown attribute `{k}`")),
            }
        }
        for inner in b.body().blocks() {
            errs.push(format!("{ctx}: unexpected block `{}`", inner.identifier()));
        }
        match condition {
            Some(condition) => rules.push(Rule { name: rule, condition, level, message }),
            None => errs.push(format!("{ctx}: missing `condition`")),
        }
    }
    Policy { name, rules }
}

fn step(app: String, name: String, body: &Body, errs: &mut Errors) -> Step {
    let mut recipe = None;
    for a in body.attributes() {
        match a.key() {
            "recipe" => recipe = Some(expr(a.expr(), errs)),
            k => errs.push(format!("step `{name}`: unknown attribute `{k}` (commands go in `command` blocks)")),
        }
    }
    let mut commands = vec![];
    let mut restart = None;
    for inner in body.blocks() {
        match inner.identifier() {
            "command" => {
                if let Some([id]) = labels::<1>(inner, errs) {
                    commands.push(command(&name, id, inner.body(), errs));
                }
            }
            "on_failure" => restart = on_failure(inner, errs),
            other => errs.push(format!("step `{name}`: unknown block `{other}`")),
        }
    }
    if commands.is_empty() && recipe.is_none() {
        errs.push(format!("step `{name}`: needs `command` blocks or a `recipe`"));
    }
    Step { app, name, commands, recipe, restart }
}

/// `command "id" { name = value ... }`, as in command files.
fn command(step: &str, id: String, body: &Body, errs: &mut Errors) -> CommandBlock {
    let mut args = vec![];
    for a in body.attributes() {
        match (a.key(), a.expr()) {
            ("version", _) => errs.push(format!("step `{step}` command `{id}`: {NO_VERSION}")),
            (k, e) => args.push((k.to_string(), expr(e, errs))),
        }
    }
    for b in body.blocks() {
        errs.push(format!("step `{step}` command `{id}`: unexpected block `{}`", b.identifier()));
    }
    CommandBlock { id, args }
}

fn on_failure(block: &Block, errs: &mut Errors) -> Option<RestartPolicy> {
    let restart = block.body().blocks().find(|b| b.identifier() == "restart")?;
    let a = restart.body().attributes().find(|a| a.key() == "attempts")?;
    match a.expr() {
        Expression::Number(n) => n.as_u64().map(|v| RestartPolicy { attempts: v as u32 }),
        _ => {
            errs.push("restart.attempts must be a whole number".into());
            None
        }
    }
}

fn labels<const N: usize>(block: &Block, errs: &mut Errors) -> Option<[String; N]> {
    let ls: Vec<String> = block.labels().iter().map(|l| l.as_str().to_string()).collect();
    match <[String; N]>::try_from(ls) {
        Ok(arr) => Some(arr),
        Err(ls) => {
            errs.push(format!("`{}` block needs {N} label(s), got {}", block.identifier(), ls.len()));
            None
        }
    }
}

fn attrs(body: &Body, errs: &mut Errors) -> BTreeMap<String, Expr> {
    body.attributes().map(|a| (a.key().to_string(), expr(a.expr(), errs))).collect()
}

fn path_to_string(segs: &[PathSeg]) -> String {
    segs.iter()
        .map(|s| match s {
            PathSeg::Attr(a) => a.clone(),
            PathSeg::Index(_) => "[..]".into(),
        })
        .collect::<Vec<_>>()
        .join(".")
}

pub fn expr(e: &Expression, errs: &mut Errors) -> Expr {
    match e {
        Expression::Null => Expr::Null,
        Expression::Bool(b) => Expr::Bool(*b),
        Expression::Number(n) => Expr::Number(n.as_f64().unwrap_or(f64::NAN)),
        Expression::String(s) => Expr::Str(s.clone()),
        Expression::Array(a) => Expr::Array(a.iter().map(|e| expr(e, errs)).collect()),
        Expression::Object(o) => Expr::Object(o.iter().map(|(k, v)| (k.to_string(), expr(v, errs))).collect()),
        Expression::TemplateExpr(t) => {
            let raw = match t.as_ref() {
                hcl::expr::TemplateExpr::QuotedString(s) => s.clone(),
                hcl::expr::TemplateExpr::Heredoc(h) => h.template.clone(),
            };
            match hcl::Template::from_str(&raw) {
                Ok(tpl) => template(&tpl, errs),
                Err(err) => {
                    errs.push(format!("template: {err}"));
                    Expr::Null
                }
            }
        }
        Expression::Variable(v) => Expr::Path(vec![PathSeg::Attr(v.as_str().to_string())]),
        Expression::Traversal(t) => {
            let mut segs = match expr(&t.expr, errs) {
                Expr::Path(p) => p,
                _ => {
                    errs.push("only references like `var.name` can be traversed".into());
                    return Expr::Null;
                }
            };
            for op in &t.operators {
                match op {
                    TraversalOperator::GetAttr(id) => segs.push(PathSeg::Attr(id.to_string())),
                    TraversalOperator::Index(i) => segs.push(PathSeg::Index(expr(i, errs))),
                    TraversalOperator::LegacyIndex(i) => segs.push(PathSeg::Index(Expr::Number(*i as f64))),
                    TraversalOperator::AttrSplat | TraversalOperator::FullSplat => {
                        errs.push("splat expressions are not in workflow v0".into())
                    }
                }
            }
            Expr::Path(segs)
        }
        Expression::FuncCall(f) => {
            if f.name.is_namespaced() || f.expand_final {
                errs.push(format!("function `{}`: namespaces and `...` are not in workflow v0", f.name.name));
            }
            Expr::Call { name: f.name.name.to_string(), args: f.args.iter().map(|a| expr(a, errs)).collect() }
        }
        Expression::Parenthesis(inner) => expr(inner, errs),
        Expression::Conditional(c) => Expr::Cond {
            cond: Box::new(expr(&c.cond_expr, errs)),
            then: Box::new(expr(&c.true_expr, errs)),
            other: Box::new(expr(&c.false_expr, errs)),
        },
        Expression::Operation(op) => match op.as_ref() {
            hcl::expr::Operation::Unary(u) => Expr::Unary {
                op: match u.operator {
                    UnaryOperator::Neg => UnOp::Neg,
                    UnaryOperator::Not => UnOp::Not,
                },
                expr: Box::new(expr(&u.expr, errs)),
            },
            hcl::expr::Operation::Binary(b) => Expr::Binary {
                op: match b.operator {
                    BinaryOperator::Eq => BinOp::Eq,
                    BinaryOperator::NotEq => BinOp::NotEq,
                    BinaryOperator::Less => BinOp::Lt,
                    BinaryOperator::LessEq => BinOp::LtEq,
                    BinaryOperator::Greater => BinOp::Gt,
                    BinaryOperator::GreaterEq => BinOp::GtEq,
                    BinaryOperator::Plus => BinOp::Add,
                    BinaryOperator::Minus => BinOp::Sub,
                    BinaryOperator::Mul => BinOp::Mul,
                    BinaryOperator::Div => BinOp::Div,
                    BinaryOperator::Mod => BinOp::Mod,
                    BinaryOperator::And => BinOp::And,
                    BinaryOperator::Or => BinOp::Or,
                },
                lhs: Box::new(expr(&b.lhs_expr, errs)),
                rhs: Box::new(expr(&b.rhs_expr, errs)),
            },
        },
        Expression::ForExpr(_) => {
            errs.push("`for` expressions are not in workflow v0".into());
            Expr::Null
        }
        // Expression is non_exhaustive upstream.
        _ => {
            errs.push("unsupported expression".into());
            Expr::Null
        }
    }
}

fn template(tpl: &hcl::Template, errs: &mut Errors) -> Expr {
    let mut parts = vec![];
    for el in tpl.elements() {
        match el {
            Element::Literal(s) => parts.push(TemplatePart::Lit(s.clone())),
            Element::Interpolation(i) => parts.push(TemplatePart::Interp(expr(&i.expr, errs))),
            Element::Directive(_) => errs.push("template directives (%{ }) are not in workflow v0".into()),
        }
    }
    match parts.as_slice() {
        [TemplatePart::Lit(s)] => Expr::Str(s.clone()),
        [] => Expr::Str(String::new()),
        _ => Expr::Template(parts),
    }
}
