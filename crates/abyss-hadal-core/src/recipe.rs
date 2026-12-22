// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Command files and recipes, in HCL.
//!
//! One grammar for both. A command file is a list of `command "<id>" { args... }` blocks run in
//! order, with a `hadal` header that pins the version of each command set it uses (ADR-007). A
//! recipe is a command file of edits only, with a `recipe` header naming the format and the source
//! document. Example:
//!
//! ```hcl
//! hadal {
//!   required_commands {
//!     stub = 1
//!   }
//! }
//!
//! recipe {
//!   format = 2
//!   source = "photo.png"
//! }
//!
//! command "stub.set_tint" {
//!   color = "#FF8800"
//! }
//! ```

use crate::{SHELL_SET, SHELL_SET_VERSION};
use command_registry::{CommandError, Invocation, Pins, Registry, Value};
use hcl::structure::BodyBuilder;
use hcl::{Block, Body, Expression};
use std::path::Path;

/// 2: versions are pinned in the `hadal` block, not in each command (ADR-007).
pub const FORMAT: u32 = 2;

/// Said about a `version` inside a `command` block, here and in Tide.
pub const NO_VERSION: &str =
    "`version` does not go in a `command` block; pin the command set once, in `hadal { required_commands { ... } }` at the top of the file";

#[derive(Clone, Debug, PartialEq)]
pub struct Header {
    pub format: u32,
    pub source: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommandFile {
    pub header: Option<Header>,
    /// The command set versions the file was written for.
    pub pins: Pins,
    pub commands: Vec<Invocation>,
}

impl CommandFile {
    /// The commands as this build has them, upgraded from the versions the file pins. Every
    /// problem with the pins, or else every command that cannot be upgraded. Arguments are not
    /// checked here.
    pub fn current<C>(&self, registry: &Registry<C>) -> Result<Vec<Invocation>, String> {
        let bad = registry.check_pins(&self.pins, &self.commands);
        if !bad.is_empty() {
            return Err(bad.iter().map(pin_error).collect::<Vec<_>>().join("\n"));
        }
        let (mut out, mut errs) = (vec![], vec![]);
        for c in &self.commands {
            match registry.upgrade(&self.pins, c) {
                Ok(c) => out.push(c),
                Err(e) => errs.push(e.to_string()),
            }
        }
        if errs.is_empty() { Ok(out) } else { Err(errs.join("\n")) }
    }
}

/// A problem with a file's pins, saying where a missing one goes.
pub fn pin_error(e: &CommandError) -> String {
    match e {
        CommandError::Unpinned { .. } => format!("{e} to `hadal {{ required_commands {{ ... }} }}` at the top of the file"),
        e => e.to_string(),
    }
}

/// The pins for commands a program built with this crate writes itself, from [`SHELL_SET`] only.
pub fn shell_pins() -> Pins {
    Pins::from([(SHELL_SET.to_string(), SHELL_SET_VERSION)])
}

/// Parses a command file or recipe. Reports every malformed block, not just the first.
pub fn parse(src: &str) -> Result<CommandFile, String> {
    let body: Body = hcl::parse(src).map_err(|e| e.to_string())?;
    let mut errs = vec![];
    let mut header = None;
    let mut pins = None;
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
            "hadal" if pins.is_none() => {
                pins = Some(parse_pins(b).unwrap_or_else(|e| {
                    errs.push(format!("hadal block: {e}"));
                    Pins::new()
                }))
            }
            "hadal" => errs.push("more than one hadal block".into()),
            "command" => match parse_command(b) {
                Ok(inv) => commands.push(inv),
                Err(e) => errs.push(format!("block {} (`command`): {e}", i + 1)),
            },
            other => errs.push(format!("block {}: unknown block type `{other}` (expected `hadal`, `recipe` or `command`)", i + 1)),
        }
    }
    if errs.is_empty() { Ok(CommandFile { header, pins: pins.unwrap_or_default(), commands }) } else { Err(errs.join("\n")) }
}

/// Reads a `hadal { required_commands { <set> = <version> ... } }` block. Tide's workflows have the
/// same one.
pub fn parse_pins(b: &Block) -> Result<Pins, String> {
    if !b.labels().is_empty() {
        return Err("takes no label".into());
    }
    if let Some(a) = b.body().attributes().next() {
        return Err(format!("unexpected attribute `{}` (pins go in `required_commands`)", a.key()));
    }
    if let Some(other) = b.body().blocks().find(|b| b.identifier() != "required_commands") {
        return Err(format!("unknown block `{}`", other.identifier()));
    }
    let blocks: Vec<&Block> = b.body().blocks().collect();
    let [required] = blocks.as_slice() else {
        return Err("needs exactly one `required_commands` block".into());
    };
    if !required.labels().is_empty() || required.body().blocks().next().is_some() {
        return Err("`required_commands` takes only `<set> = <version>` lines".into());
    }
    let mut pins = Pins::new();
    for a in required.body().attributes() {
        let version = match a.expr() {
            Expression::Number(n) => n.as_u64().and_then(|v| u32::try_from(v).ok()).filter(|v| *v > 0),
            _ => None,
        };
        let version = version.ok_or_else(|| format!("`{}`: the version must be a whole number from 1", a.key()))?;
        if pins.insert(a.key().to_string(), version).is_some() {
            return Err(format!("`{}` is pinned twice", a.key()));
        }
    }
    Ok(pins)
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

pub(crate) fn parse_command(b: &Block) -> Result<Invocation, String> {
    let id = match b.labels() {
        [l] => l.as_str().to_string(),
        _ => return Err("needs exactly one label, the command id".into()),
    };
    if b.body().blocks().next().is_some() {
        return Err(format!("`{id}`: nested blocks are not allowed"));
    }
    let mut inv = Invocation::new(id.clone());
    for a in b.body().attributes() {
        if a.key() == "version" {
            return Err(format!("`{id}`: {NO_VERSION}"));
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
    Ok(inv)
}

/// Writes a recipe: the pins, the header, then one block per edit, in order.
pub fn encode_recipe(pins: &Pins, source: Option<&Path>, edits: &[Invocation]) -> String {
    let mut header = Block::builder("recipe").add_attribute(("format", FORMAT as u64));
    if let Some(s) = source {
        header = header.add_attribute(("source", s.display().to_string()));
    }
    let mut body = pinned(pins).add_block(header.build());
    for inv in edits {
        body = body.add_block(command_block(inv));
    }
    let text = hcl::to_string(&body.build()).expect("recipe serialises");
    format!("# Hadal recipe. Apply with the `recipe.apply` command.\n\n{text}")
}

/// Writes a command file: the pins, then one block per command.
pub fn encode_commands(pins: &Pins, commands: &[Invocation]) -> String {
    let body = commands.iter().fold(pinned(pins), |b, inv| b.add_block(command_block(inv)));
    hcl::to_string(&body.build()).expect("commands serialise")
}

/// The `hadal` block alone, as `hadal commands` prints it to paste into a file.
pub fn encode_pins(pins: &Pins) -> String {
    hcl::to_string(&pinned(pins).build()).expect("pins serialise")
}

/// A body that opens with the `hadal` block; an empty one without pins.
fn pinned(pins: &Pins) -> BodyBuilder {
    if pins.is_empty() {
        return Body::builder();
    }
    let required = pins.iter().fold(Block::builder("required_commands"), |b, (set, v)| b.add_attribute((set.as_str(), *v as u64)));
    Body::builder().add_block(Block::builder("hadal").add_block(required.build()).build())
}

fn command_block(inv: &Invocation) -> Block {
    let mut b = Block::builder("command").add_label(inv.id.as_str());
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
            Invocation::new("stub.invert"),
            Invocation::new("stub.set_tint").arg("color", Value::Text("#FF8800".into())),
            Invocation::new("x.mixed")
                .arg("on", Value::Bool(true))
                .arg("n", Value::Int(-4))
                .arg("f", Value::Float(0.5))
                .arg("quote", Value::Text("say \"hi\"\n".into())),
        ];
        let pins = Pins::from([("stub".to_string(), 1), ("x".to_string(), 3)]);
        let text = encode_recipe(&pins, Some(Path::new("in dir/photo.png")), &edits);
        let parsed = parse(&text).unwrap();
        assert_eq!((&parsed.commands, &parsed.pins), (&edits, &pins), "{text}");
        assert_eq!(text.matches("required_commands").count(), 1, "{text}");
        assert_eq!(parsed.header.unwrap().source.as_deref(), Some("in dir/photo.png"));
    }

    #[test]
    fn malformed_files_report_every_problem() {
        let src = r#"
            command "a.b" { version = 1 }
            command {}
            command "c.d" {
              x = var.y
            }
            step "e" {}
        "#;
        let err = parse(src).unwrap_err();
        assert_eq!(err.lines().count(), 4, "{err}");
        assert!(err.contains("required_commands"), "{err}");
        assert!(err.contains("exactly one label"), "{err}");
        assert!(err.contains("literal"), "{err}");
        assert!(err.contains("unknown block type `step`"), "{err}");
        assert!(parse("recipe {\n format = 1\n}\n").unwrap_err().contains("format 1"));
    }

    #[test]
    fn malformed_pins_are_refused() {
        let err = |body: &str| parse(&format!("hadal {{\n{body}\n}}\n")).unwrap_err();
        let required = |lines: &str| err(&format!("required_commands {{\n{lines}\n}}"));
        assert!(err("").contains("exactly one `required_commands`"));
        assert!(err("stub = 1").contains("pins go in `required_commands`"));
        assert!(err("other {}").contains("unknown block `other`"));
        for bad in ["stub = 0", "stub = \"1\"", "stub = 1.5", "stub = 4294967297"] {
            assert!(required(bad).contains("`stub`: the version must be a whole number"), "{bad}: {}", required(bad));
        }
        let two = "hadal {\n  required_commands {}\n}\n".repeat(2);
        assert_eq!(parse(&two).unwrap_err(), "more than one hadal block");
        assert!(parse("command \"a.b\" {}\n").unwrap().pins.is_empty(), "which sets are needed is the registry's to say");
    }
}
