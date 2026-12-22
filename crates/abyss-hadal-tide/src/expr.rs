// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Workflow expressions: the model and evaluator of `media-policy`, which policy conditions
//! share, so a workflow and its policies cannot disagree on what an operator means.
//!
//! hcl-rs can evaluate expressions, but its function hook is a plain `fn` pointer, so a
//! function like `file()` cannot capture the workflow's directory. It also cannot leave part of
//! an expression unevaluated. So the parser converts HCL expressions into this model.

pub use media_policy::expr::*;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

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
