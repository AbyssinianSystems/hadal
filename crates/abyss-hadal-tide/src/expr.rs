// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The suite's own expression model and evaluator.
//!
//! hcl-rs can evaluate expressions, but its function hook is a plain `fn` pointer, so a
//! function like `file()` cannot capture the workflow's directory. It also cannot leave part of
//! an expression unevaluated (policy conditions refer to `output.*`, which exists only at export
//! time). So the parser converts HCL expressions into this model and evaluation happens here.

use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Null,
    Bool(bool),
    Number(f64),
    Str(String),
    Array(Vec<Expr>),
    Object(Vec<(String, Expr)>),
    /// A string with interpolations: literal and expression parts in order.
    Template(Vec<TemplatePart>),
    /// A reference like `var.shoot` or `output.exif.has_gps`.
    Path(Vec<PathSeg>),
    Call {
        name: String,
        args: Vec<Expr>,
    },
    Unary {
        op: UnOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Cond {
        cond: Box<Expr>,
        then: Box<Expr>,
        other: Box<Expr>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum TemplatePart {
    Lit(String),
    Interp(Expr),
}

#[derive(Debug, Clone, PartialEq)]
pub enum PathSeg {
    Attr(String),
    Index(Expr),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BinOp {
    Eq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    And,
    Or,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(f64),
    Str(String),
    Array(Vec<Value>),
    Object(BTreeMap<String, Value>),
}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "bool",
            Value::Number(_) => "number",
            Value::Str(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Null => write!(f, "null"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Number(n) => write!(f, "{n}"),
            // The first 40 chars, cut on a char boundary: slicing at byte 40 panics inside a
            // multi-byte char.
            Value::Str(s) if let Some((cut, _)) = s.char_indices().nth(40) => write!(f, "{:?}... ({} bytes)", &s[..cut], s.len()),
            Value::Str(s) => write!(f, "{s:?}"),
            Value::Array(a) => {
                let parts: Vec<String> = a.iter().map(|v| v.to_string()).collect();
                write!(f, "[{}]", parts.join(", "))
            }
            Value::Object(o) => {
                let parts: Vec<String> = o.iter().map(|(k, v)| format!("{k} = {v}")).collect();
                write!(f, "{{ {} }}", parts.join(", "))
            }
        }
    }
}

/// What an expression can see: named roots (`var`, `output`, ...) and functions.
pub trait Scope {
    /// Value of a root name such as `var`. `None` means the name is not available here.
    fn root(&self, name: &str) -> Option<Value>;
    fn call(&self, name: &str, args: Vec<Value>) -> Result<Value, String>;
}

pub fn eval(expr: &Expr, scope: &dyn Scope) -> Result<Value, String> {
    Ok(match expr {
        Expr::Null => Value::Null,
        Expr::Bool(b) => Value::Bool(*b),
        Expr::Number(n) => Value::Number(*n),
        Expr::Str(s) => Value::Str(s.clone()),
        Expr::Array(items) => Value::Array(items.iter().map(|e| eval(e, scope)).collect::<Result<_, _>>()?),
        Expr::Object(items) => Value::Object(items.iter().map(|(k, e)| Ok((k.clone(), eval(e, scope)?))).collect::<Result<_, String>>()?),
        Expr::Template(parts) => {
            let mut out = String::new();
            for p in parts {
                match p {
                    TemplatePart::Lit(s) => out.push_str(s),
                    TemplatePart::Interp(e) => match eval(e, scope)? {
                        Value::Str(s) => out.push_str(&s),
                        Value::Number(n) => out.push_str(&n.to_string()),
                        Value::Bool(b) => out.push_str(&b.to_string()),
                        v => return Err(format!("cannot interpolate a {} into a string", v.type_name())),
                    },
                }
            }
            Value::Str(out)
        }
        Expr::Path(segs) => eval_path(segs, scope)?,
        Expr::Call { name, args } => {
            let args = args.iter().map(|e| eval(e, scope)).collect::<Result<Vec<_>, _>>()?;
            scope.call(name, args)?
        }
        Expr::Unary { op, expr } => match (op, eval(expr, scope)?) {
            (UnOp::Not, Value::Bool(b)) => Value::Bool(!b),
            (UnOp::Neg, Value::Number(n)) => Value::Number(-n),
            (op, v) => return Err(format!("operator {op:?} does not apply to a {}", v.type_name())),
        },
        Expr::Binary { op, lhs, rhs } => eval_binary(*op, lhs, rhs, scope)?,
        Expr::Cond { cond, then, other } => match eval(cond, scope)? {
            Value::Bool(true) => eval(then, scope)?,
            Value::Bool(false) => eval(other, scope)?,
            v => return Err(format!("condition must be a bool, got a {}", v.type_name())),
        },
    })
}

fn eval_path(segs: &[PathSeg], scope: &dyn Scope) -> Result<Value, String> {
    let Some(PathSeg::Attr(root)) = segs.first() else {
        return Err("reference must start with a name".into());
    };
    let mut cur = scope.root(root).ok_or_else(|| format!("unknown name `{root}` in this context"))?;
    let mut shown = root.clone();
    for seg in &segs[1..] {
        cur = match (seg, cur) {
            (PathSeg::Attr(a), Value::Object(mut o)) => {
                shown = format!("{shown}.{a}");
                o.remove(a).ok_or_else(|| format!("`{shown}` is not defined"))?
            }
            (PathSeg::Index(e), Value::Array(a)) => {
                let i = match eval(e, scope)? {
                    Value::Number(i) => i,
                    v => return Err(format!("index on `{shown}` must be a number, got a {}", v.type_name())),
                };
                // `as usize` saturates: -1 and NaN would read element 0, 1.9 element 1.
                if !(i.is_finite() && i >= 0.0 && i.fract() == 0.0) {
                    return Err(format!("index {i} on `{shown}` must be a whole number from 0"));
                }
                let v = a.get(i as usize).cloned().ok_or_else(|| format!("index {i} out of range on `{shown}` ({} items)", a.len()))?;
                shown = format!("{shown}[{i}]");
                v
            }
            (_, v) => return Err(format!("`{shown}` is a {}, cannot traverse into it", v.type_name())),
        };
    }
    Ok(cur)
}

fn eval_binary(op: BinOp, lhs: &Expr, rhs: &Expr, scope: &dyn Scope) -> Result<Value, String> {
    // Short-circuit logic operators.
    if matches!(op, BinOp::And | BinOp::Or) {
        let Value::Bool(l) = eval(lhs, scope)? else { return Err(format!("{op:?} needs bools")) };
        if (op == BinOp::And && !l) || (op == BinOp::Or && l) {
            return Ok(Value::Bool(l));
        }
        let Value::Bool(r) = eval(rhs, scope)? else { return Err(format!("{op:?} needs bools")) };
        return Ok(Value::Bool(r));
    }
    let (l, r) = (eval(lhs, scope)?, eval(rhs, scope)?);
    Ok(match (op, &l, &r) {
        (BinOp::Eq, _, _) => Value::Bool(l == r),
        (BinOp::NotEq, _, _) => Value::Bool(l != r),
        (_, Value::Number(a), Value::Number(b)) => match op {
            BinOp::Lt => Value::Bool(a < b),
            BinOp::LtEq => Value::Bool(a <= b),
            BinOp::Gt => Value::Bool(a > b),
            BinOp::GtEq => Value::Bool(a >= b),
            BinOp::Add => Value::Number(a + b),
            BinOp::Sub => Value::Number(a - b),
            BinOp::Mul => Value::Number(a * b),
            // Division by zero is an error, not inf or NaN that flows into a command argument.
            BinOp::Div | BinOp::Mod if *b == 0.0 => {
                return Err(format!("{op:?} by zero: {a} {} {b}", if op == BinOp::Div { "/" } else { "%" }));
            }
            BinOp::Div => Value::Number(a / b),
            BinOp::Mod => Value::Number(a % b),
            _ => unreachable!(),
        },
        _ => return Err(format!("{op:?} does not apply to {} and {}", l.type_name(), r.type_name())),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `var` holds a few values; `upper(s)` is the one function.
    struct Vars;
    impl Scope for Vars {
        fn root(&self, name: &str) -> Option<Value> {
            (name == "var").then(|| {
                let mut o = BTreeMap::new();
                o.insert("n".into(), Value::Number(4.0));
                o.insert("s".into(), Value::Str("ab".into()));
                o.insert("ok".into(), Value::Bool(true));
                o.insert("list".into(), Value::Array(vec![Value::Str("a".into()), Value::Str("b".into())]));
                let mut inner = BTreeMap::new();
                inner.insert("deep".into(), Value::Array(vec![Value::Number(7.0)]));
                o.insert("obj".into(), Value::Object(inner));
                Value::Object(o)
            })
        }
        fn call(&self, name: &str, args: Vec<Value>) -> Result<Value, String> {
            match (name, args.as_slice()) {
                ("upper", [Value::Str(s)]) => Ok(Value::Str(s.to_uppercase())),
                _ => Err(format!("no function `{name}` for these arguments")),
            }
        }
    }

    /// Parses `src` as an HCL expression through the workflow front end, then evaluates it.
    fn run(src: &str) -> Result<Value, String> {
        let body = hcl::parse(&format!("x = {src}\n")).map_err(|e| format!("syntax: {e}"))?;
        let attr = body.attributes().next().expect("one attribute");
        let mut errs = vec![];
        let e = crate::parse::expr(attr.expr(), &mut errs);
        if !errs.is_empty() {
            return Err(errs.join("; "));
        }
        eval(&e, &Vars)
    }

    fn num(n: f64) -> Value {
        Value::Number(n)
    }
    fn text(s: &str) -> Value {
        Value::Str(s.into())
    }

    #[test]
    fn every_operator_and_form_evaluates() {
        let cases: &[(&str, Value)] = &[
            ("null", Value::Null),
            ("1 + 2", num(3.0)),
            ("5 - 7", num(-2.0)),
            ("3 * 4", num(12.0)),
            ("9 / 2", num(4.5)),
            ("9 % 4", num(1.0)),
            ("-var.n", num(-4.0)),
            ("!var.ok", Value::Bool(false)),
            ("1 < 2", Value::Bool(true)),
            ("2 <= 2", Value::Bool(true)),
            ("1 > 2", Value::Bool(false)),
            ("2 >= 3", Value::Bool(false)),
            ("\"a\" == \"a\"", Value::Bool(true)),
            ("1 != 1", Value::Bool(false)),
            ("true && false", Value::Bool(false)),
            ("false || true", Value::Bool(true)),
            // Short circuit: the right side would fail.
            ("false && var.missing", Value::Bool(false)),
            ("true || var.missing", Value::Bool(true)),
            ("var.ok ? \"y\" : \"n\"", text("y")),
            ("(1 + 2) * 2", num(6.0)),
            ("upper(var.s)", text("AB")),
            ("\"${var.s}-${var.n}-${var.ok}\"", text("ab-4-true")),
            ("var.list[1]", text("b")),
            ("var.list.0", text("a")),
            ("var.obj.deep[0]", num(7.0)),
            ("[1, \"a\"]", Value::Array(vec![num(1.0), text("a")])),
            ("{ k = 1 }", Value::Object([("k".to_string(), num(1.0))].into())),
        ];
        for (src, want) in cases {
            assert_eq!(run(src).as_ref(), Ok(want), "{src}");
        }
    }

    #[test]
    fn bad_indexes_are_errors() {
        for (src, msg) in [
            ("var.list[-1]", "index -1 on `var.list` must be a whole number from 0"),
            ("var.list[1.9]", "index 1.9 on `var.list` must be a whole number from 0"),
            ("var.list[-0.5 * 2 + 0.5]", "index -0.5 on `var.list` must be a whole number from 0"),
            ("var.list[2]", "index 2 out of range on `var.list` (2 items)"),
            ("var.list[\"0\"]", "index on `var.list` must be a number, got a string"),
            ("var.obj.deep[0][0]", "`var.obj.deep[0]` is a number, cannot traverse into it"),
        ] {
            assert_eq!(run(src), Err(msg.to_string()), "{src}");
        }
    }

    #[test]
    fn type_and_name_errors() {
        for (src, msg) in [
            ("-var.s", "operator Neg does not apply to a string"),
            ("!1", "operator Not does not apply to a number"),
            ("1 + \"a\"", "Add does not apply to number and string"),
            ("\"a\" < \"b\"", "Lt does not apply to string and string"),
            ("1 && true", "And needs bools"),
            ("false || 1", "Or needs bools"),
            ("1 ? 2 : 3", "condition must be a bool, got a number"),
            ("\"${var.list}\"", "cannot interpolate a array into a string"),
            ("var.nope", "`var.nope` is not defined"),
            ("other.x", "unknown name `other` in this context"),
            ("var.s.x", "`var.s` is a string, cannot traverse into it"),
            ("upper(1)", "no function `upper` for these arguments"),
            ("1 / 0", "Div by zero: 1 / 0"),
            ("0 / 0", "Div by zero: 0 / 0"),
            ("var.n / (var.n - 4)", "Div by zero: 4 / 0"),
            ("5 % 0", "Mod by zero: 5 % 0"),
            ("1 / -0", "Div by zero: 1 / 0"),
        ] {
            assert_eq!(run(src), Err(msg.to_string()), "{src}");
        }
    }

    #[test]
    fn display_truncates_long_strings_on_a_char_boundary() {
        // Byte 40 falls inside the two-byte é: slicing there used to panic.
        let s = format!("{}é tail", "x".repeat(39));
        let shown = Value::Str(s.clone()).to_string();
        assert_eq!(shown, format!("\"{}é\"... ({} bytes)", "x".repeat(39), s.len()));
        assert_eq!(Value::Str("short".into()).to_string(), "\"short\"");
        assert_eq!(Value::Str("é".repeat(40)).to_string(), format!("{:?}", "é".repeat(40)), "40 chars is not truncated");
        let v = Value::Array(vec![Value::Null, Value::Bool(true), num(1.5), Value::Object([("k".to_string(), text("v"))].into())]);
        assert_eq!(v.to_string(), "[null, true, 1.5, { k = \"v\" }]");
    }
}
