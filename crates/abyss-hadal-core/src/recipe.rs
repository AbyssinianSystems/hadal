// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Command files and recipes, in HCL.
//!
//! One grammar for both. A command file is a list of `command "<id>" { version = N, args... }`
//! blocks run in order. A recipe is a command file of edits only, with a `recipe` header naming
//! the format and the source document. Example:
//!
//! ```hcl
//! recipe {
//!   format = 1
//!   source = "photo.png"
//! }
//!
//! command "stub.set_tint" {
//!   version = 1
//!   color   = "#FF8800"
//! }
//! ```

use command_registry::{Invocation, Value};
use hcl::{Block, Body, Expression};
use std::path::Path;

pub const FORMAT: u32 = 1;

#[derive(Clone, Debug, PartialEq)]
pub struct Header {
    pub format: u32,
    pub source: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommandFile {
    pub header: Option<Header>,
    pub commands: Vec<Invocation>,
}

/// Parses a command file or recipe. Reports every malformed block, not just the first.
pub fn parse(src: &str) -> Result<CommandFile, String> {
    let body: Body = hcl::parse(src).map_err(|e| e.to_string())?;
    let mut errs = vec![];
    let mut header = None;
    let mut commands = vec![];
    if let Some(a) = body.attributes().next() {
        errs.push(format!("unexpected top-level attribute `{}`", a.key()));
    }
    for (i, b) in body.blocks().enumerate() {
        match b.identifier() {
            "recipe" if header.is_none() => match parse_header(b) {
                Ok(h) => header = Some(h),
                Err(e) => errs.push(format!("recipe block: {e}")),
            },
            "recipe" => errs.push("more than one recipe block".into()),
            "command" => match parse_command(b) {
                Ok(inv) => commands.push(inv),
                Err(e) => errs.push(format!("block {} (`command`): {e}", i + 1)),
            },
            other => errs.push(format!("block {}: unknown block type `{other}` (expected `command` or `recipe`)", i + 1)),
        }
    }
    if errs.is_empty() { Ok(CommandFile { header, commands }) } else { Err(errs.join("\n")) }
}

fn parse_header(b: &Block) -> Result<Header, String> {
    if !b.labels().is_empty() {
        return Err("takes no label".into());
    }
    let mut format = None;
    let mut source = None;
    for a in b.body().attributes() {
        match (a.key(), a.expr()) {
            ("format", Expression::Number(n)) => format = n.as_u64().map(|v| v as u32),
            ("source", Expression::String(s)) => source = Some(s.clone()),
            (k, _) => return Err(format!("unexpected attribute `{k}`")),
        }
    }
    match format {
        Some(FORMAT) => Ok(Header { format: FORMAT, source }),
        Some(f) => Err(format!("format {f} is not supported (this build reads {FORMAT})")),
        None => Err("needs `format`".into()),
    }
}

fn parse_command(b: &Block) -> Result<Invocation, String> {
    let id = match b.labels() {
        [l] => l.as_str().to_string(),
        _ => return Err("needs exactly one label, the command id".into()),
    };
    if b.body().blocks().next().is_some() {
        return Err(format!("`{id}`: nested blocks are not allowed"));
    }
    let mut version = None;
    let mut inv = Invocation::new(id.clone(), 0);
    for a in b.body().attributes() {
        if a.key() == "version" {
            version = match a.expr() {
                Expression::Number(n) => n.as_u64().filter(|v| *v > 0).map(|v| v as u32),
                _ => None,
            };
            if version.is_none() {
                return Err(format!("`{id}`: version must be a positive integer"));
            }
            continue;
        }
        let v = match a.expr() {
            Expression::Bool(v) => Value::Bool(*v),
            Expression::String(s) => Value::Text(s.clone()),
            Expression::Number(n) if n.is_i64() || n.is_u64() => {
                Value::Int(n.as_i64().ok_or_else(|| format!("`{id}`: {} is too large", a.key()))?)
            }
            Expression::Number(n) => Value::Float(n.as_f64().unwrap()),
            _ => return Err(format!("`{id}`: `{}` must be a literal bool, number or string", a.key())),
        };
        inv.args.insert(a.key().to_string(), v);
    }
    inv.version = version.ok_or_else(|| format!("`{id}`: needs `version`"))?;
    Ok(inv)
}

/// Writes a recipe: header plus one block per edit, in order.
pub fn encode_recipe(source: Option<&Path>, edits: &[Invocation]) -> String {
    let mut header = Block::builder("recipe").add_attribute(("format", FORMAT as u64));
    if let Some(s) = source {
        header = header.add_attribute(("source", s.display().to_string()));
    }
    let mut body = Body::builder().add_block(header.build());
    for inv in edits {
        body = body.add_block(command_block(inv));
    }
    let text = hcl::to_string(&body.build()).expect("recipe serialises");
    format!("# Hadal recipe. Apply with the `recipe.apply` command.\n\n{text}")
}

/// Writes a command file with no header.
pub fn encode_commands(commands: &[Invocation]) -> String {
    let body = commands.iter().fold(Body::builder(), |b, inv| b.add_block(command_block(inv)));
    hcl::to_string(&body.build()).expect("commands serialise")
}

fn command_block(inv: &Invocation) -> Block {
    let mut b = Block::builder("command").add_label(inv.id.as_str()).add_attribute(("version", inv.version as u64));
    for (k, v) in &inv.args {
        b = match v {
            Value::Bool(x) => b.add_attribute((k.as_str(), *x)),
            Value::Int(x) => b.add_attribute((k.as_str(), *x)),
            Value::Float(x) => b.add_attribute((k.as_str(), *x)),
            Value::Text(x) => b.add_attribute((k.as_str(), x.as_str())),
        };
    }
    b.build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipe_round_trips() {
        let edits = vec![
            Invocation::new("stub.invert", 1),
            Invocation::new("stub.set_tint", 1).arg("color", Value::Text("#FF8800".into())),
            Invocation::new("x.mixed", 3)
                .arg("on", Value::Bool(true))
                .arg("n", Value::Int(-4))
                .arg("f", Value::Float(0.5))
                .arg("quote", Value::Text("say \"hi\"\n".into())),
        ];
        let text = encode_recipe(Some(Path::new("in dir/photo.png")), &edits);
        let parsed = parse(&text).unwrap();
        assert_eq!(parsed.commands, edits, "{text}");
        assert_eq!(parsed.header.unwrap().source.as_deref(), Some("in dir/photo.png"));
    }

    #[test]
    fn malformed_files_report_every_problem() {
        let src = r#"
            command "a.b" {}
            command { version = 1 }
            command "c.d" {
              version = 1
              x = var.y
            }
            step "e" {}
        "#;
        let err = parse(src).unwrap_err();
        assert_eq!(err.lines().count(), 4, "{err}");
        assert!(err.contains("needs `version`"), "{err}");
        assert!(err.contains("exactly one label"), "{err}");
        assert!(err.contains("literal"), "{err}");
        assert!(err.contains("unknown block type `step`"), "{err}");
        assert!(parse("recipe {\n format = 2\n}\n").unwrap_err().contains("format 2"));
    }
}
