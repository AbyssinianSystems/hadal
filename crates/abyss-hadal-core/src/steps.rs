// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Step files: a command file cut into named steps, with a screenshot after any of them (ADR-037).
//!
//! `command` blocks and the `hadal` header are the ones command files use ([`crate::recipe`]).
//! This module only reads the file; the GUI runs it (`hadal --steps FILE --out DIR`). Example:
//!
//! ```hcl
//! hadal {
//!   required_commands {
//!     hadal = 1
//!     stub  = 1
//!   }
//! }
//!
//! project {
//!   files = ["photo.hstb"]
//! }
//!
//! step "Tint the image" {
//!   command "file.open" {
//!     path = "photo.hstb"
//!   }
//!   command "stub.set_tint" {
//!     color = "#ff8800"
//!   }
//!   capture "tinted" {
//!     crop    = "properties"
//!     outline = "Set"
//!   }
//! }
//! ```

use crate::recipe::{parse_command, parse_pins, pin_error};
use command_registry::{Invocation, Pins, Registry};
use hcl::{Block, Body, Expression};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct StepFile {
    /// The command set versions the file was written for.
    pub pins: Pins,
    /// Files copied into the project folder before the first step, relative to the step file.
    pub files: Vec<PathBuf>,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub name: String,
    pub commands: Vec<Invocation>,
    pub capture: Option<Capture>,
}

/// A screenshot, taken once the step's commands are done.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Capture {
    /// The PNG's file name, without the extension.
    pub name: String,
    /// `menu`, `palette` or a panel id; `None` is the whole window.
    pub crop: Option<String>,
    /// The label of a control to draw a line around, as the window shows it.
    pub outline: Option<String>,
    /// Open this menu for the screenshot only.
    pub menu: Option<String>,
    /// Open the command palette with this text for the screenshot only.
    pub palette: Option<String>,
}

impl StepFile {
    /// The steps with their commands as this build has them (ADR-007). On failure, every problem:
    /// with the pins, or else with each command, named by its step.
    pub fn current<C>(&self, registry: &Registry<C>) -> Result<Vec<Step>, String> {
        let all: Vec<Invocation> = self.steps.iter().flat_map(|s| s.commands.iter().cloned()).collect();
        let bad = registry.check_pins(&self.pins, &all);
        if !bad.is_empty() {
            return Err(bad.iter().map(pin_error).collect::<Vec<_>>().join("\n"));
        }
        let (mut steps, mut errs) = (self.steps.clone(), vec![]);
        for s in &mut steps {
            for c in &mut s.commands {
                match registry.upgrade(&self.pins, c).and_then(|new| registry.validate(&new).map(|_| new.clone())) {
                    Ok(new) => *c = new,
                    Err(e) => errs.push(format!("step \"{}\": {e}", s.name)),
                }
            }
        }
        if errs.is_empty() { Ok(steps) } else { Err(errs.join("\n")) }
    }
}

/// Parses a step file. Reports every malformed block, not just the first.
pub fn parse(src: &str) -> Result<StepFile, String> {
    let body: Body = hcl::parse(src).map_err(|e| e.to_string())?;
    let mut errs = vec![];
    let (mut pins, mut files) = (None, None);
    let mut steps: Vec<Step> = vec![];
    if let Some(a) = body.attributes().next() {
        errs.push(format!("unexpected top-level attribute `{}`", a.key()));
    }
    for (i, b) in body.blocks().enumerate() {
        match b.identifier() {
            "hadal" if pins.is_none() => {
                pins = Some(parse_pins(b).unwrap_or_else(|e| {
                    errs.push(format!("hadal block: {e}"));
                    Pins::new()
                }))
            }
            "project" if files.is_none() => {
                files = Some(parse_project(b).unwrap_or_else(|e| {
                    errs.push(format!("project block: {e}"));
                    vec![]
                }))
            }
            one @ ("hadal" | "project") => errs.push(format!("more than one {one} block")),
            "step" => match parse_step(b) {
                Ok(s) => {
                    if steps.iter().any(|o| o.name == s.name) {
                        errs.push(format!("more than one step \"{}\"", s.name));
                    }
                    // Case-insensitive file systems would let one overwrite the other.
                    let name = |s: &Step| s.capture.as_ref().map(|c| c.name.to_lowercase());
                    if name(&s).is_some() && steps.iter().any(|o| name(o) == name(&s)) {
                        errs.push(format!("step \"{}\": an earlier step has a capture of the same name", s.name));
                    }
                    steps.push(s);
                }
                Err(e) => errs.push(format!("block {} (`step`): {e}", i + 1)),
            },
            other => errs.push(format!("block {}: unknown block type `{other}` (expected `hadal`, `project` or `step`)", i + 1)),
        }
    }
    if errs.is_empty() && steps.is_empty() {
        errs.push("no `step` block".into());
    }
    if !errs.is_empty() {
        return Err(errs.join("\n"));
    }
    Ok(StepFile { pins: pins.unwrap_or_default(), files: files.unwrap_or_default(), steps })
}

fn parse_project(b: &Block) -> Result<Vec<PathBuf>, String> {
    if !b.labels().is_empty() || b.body().blocks().next().is_some() {
        return Err("takes only `files = [...]`".into());
    }
    let mut files: Vec<PathBuf> = vec![];
    for a in b.body().attributes() {
        let ("files", Expression::Array(list)) = (a.key(), a.expr()) else {
            return Err(format!("unexpected `{}` (takes only `files = [...]`)", a.key()));
        };
        for f in list {
            let Expression::String(f) = f else { return Err("`files` must be a list of paths".into()) };
            let f = PathBuf::from(f);
            // Copies go straight into the project folder, so the file name is all that is left.
            let name = f.file_name().ok_or_else(|| format!("`{}` names no file", f.display()))?;
            if files.iter().any(|o| o.file_name() == Some(name)) {
                return Err(format!("two files are called `{}`", Path::new(name).display()));
            }
            files.push(f);
        }
    }
    Ok(files)
}

fn parse_step(b: &Block) -> Result<Step, String> {
    let name = one_label(b, "its name")?;
    let at = |e: String| format!("\"{name}\": {e}");
    if let Some(a) = b.body().attributes().next() {
        return Err(at(format!("unexpected attribute `{}`", a.key())));
    }
    let (mut commands, mut capture) = (vec![], None);
    for inner in b.body().blocks() {
        match inner.identifier() {
            "command" if capture.is_some() => return Err(at("`capture` comes last in a step".into())),
            "command" => commands.push(parse_command(inner).map_err(at)?),
            "capture" if capture.is_none() => capture = Some(parse_capture(inner).map_err(at)?),
            "capture" => return Err(at("more than one `capture`".into())),
            other => return Err(at(format!("unknown block `{other}` (expected `command` or `capture`)"))),
        }
    }
    Ok(Step { name, commands, capture })
}

fn parse_capture(b: &Block) -> Result<Capture, String> {
    let name = one_label(b, "its file name").map_err(|e| format!("capture: {e}"))?;
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(format!("capture `{name}`: a name takes only letters, digits, `-` and `_`"));
    }
    if b.body().blocks().next().is_some() {
        return Err(format!("capture `{name}`: nested blocks are not allowed"));
    }
    let mut c = Capture { name, ..Capture::default() };
    for a in b.body().attributes() {
        let slot = match a.key() {
            "crop" => &mut c.crop,
            "outline" => &mut c.outline,
            "menu" => &mut c.menu,
            "palette" => &mut c.palette,
            other => return Err(format!("capture `{}`: unexpected attribute `{other}`", c.name)),
        };
        let Expression::String(v) = a.expr() else {
            return Err(format!("capture `{}`: `{}` must be a string", c.name, a.key()));
        };
        *slot = Some(v.clone());
    }
    if c.menu.is_some() && c.palette.is_some() {
        return Err(format!("capture `{}`: `menu` and `palette` cannot both be open", c.name));
    }
    c.crop = c.crop.filter(|r| r != "window");
    Ok(c)
}

fn one_label(b: &Block, what: &str) -> Result<String, String> {
    match b.labels() {
        [l] => Ok(l.as_str().to_string()),
        _ => Err(format!("needs exactly one label, {what}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use command_registry::Value;

    #[test]
    fn steps_hold_commands_and_a_capture() {
        let src = r##"
            hadal {
              required_commands {
                stub = 1
              }
            }
            project {
              files = ["in/photo.hstb"]
            }
            step "Tint it" {
              command "stub.set_tint" {
                color = "#ff8800"
              }
              capture "tinted" {
                crop    = "properties"
                outline = "Set"
              }
            }
            step "Look" {
              capture "all" {
                crop    = "window"
                palette = "inv"
              }
            }
            step "Quiet" {
              command "stub.invert" {}
            }
        "##;
        let f = parse(src).unwrap();
        assert_eq!((f.pins.get("stub"), f.files), (Some(&1), vec![PathBuf::from("in/photo.hstb")]));
        let [tint, look, quiet] = f.steps.as_slice() else { panic!("{:?}", f.steps) };
        assert_eq!(tint.commands, [Invocation::new("stub.set_tint").arg("color", Value::Text("#ff8800".into()))]);
        let c = tint.capture.as_ref().unwrap();
        assert_eq!((c.name.as_str(), c.crop.as_deref(), c.outline.as_deref()), ("tinted", Some("properties"), Some("Set")));
        let c = look.capture.as_ref().unwrap();
        assert_eq!((&c.crop, c.palette.as_deref()), (&None, Some("inv")), "`window` is the default");
        assert!(quiet.capture.is_none() && quiet.commands.len() == 1);
    }

    #[test]
    fn malformed_files_report_every_problem() {
        let cases = [
            ("", "no `step` block"),
            ("command \"a.b\" {}", "unknown block type `command`"),
            ("step {}", "exactly one label"),
            ("step \"a\" {}\nstep \"a\" {}", "more than one step \"a\""),
            ("step \"a\" {\n  capture \"x\" {}\n}\nstep \"b\" {\n  capture \"X\" {}\n}", "step \"b\": an earlier step"),
            ("step \"a\" {\n  capture \"x\" {}\n  command \"a.b\" {}\n}", "`capture` comes last"),
            ("step \"a\" {\n  capture \"../x\" {}\n}", "only letters"),
            ("step \"a\" {\n  capture \"x\" {\n    crop = 1\n  }\n}", "`crop` must be a string"),
            ("step \"a\" {\n  capture \"x\" {\n    zoom = \"1\"\n  }\n}", "unexpected attribute `zoom`"),
            ("step \"a\" {\n  capture \"x\" {\n    menu = \"File\"\n    palette = \"\"\n  }\n}", "cannot both be open"),
            ("step \"a\" {\n  command \"a.b\" {\n    version = 1\n  }\n}", "\"a\": `a.b`: `version` does not go"),
            ("project {\n  files = [\"a/x.png\", \"b/x.png\"]\n}\nstep \"a\" {}", "two files are called `x.png`"),
            ("project {\n  files = [\"..\"]\n}\nstep \"a\" {}", "names no file"),
        ];
        for (src, want) in cases {
            let e = parse(src).unwrap_err();
            assert!(e.contains(want), "{src}\n{e}");
        }
        assert_eq!(parse("x = 1\nstep {}\nother {}").unwrap_err().lines().count(), 3);
    }
}
