// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The command reference: one page per command set, from `hadal commands --json`.

use crate::guide::shortcut;
use abyss_hadal_core::schema::{ParamSchema, Schema, SetSchema};

pub fn page(schema: &Schema, set: &SetSchema) -> String {
    let mut out = format!(
        "# `{0}` commands\n\nEvery command in the `{0}` command set, version {1}. A command file that uses them pins the version:\n\n\
         ```hcl\nhadal {{\n  required_commands {{\n    {0} = {1}\n  }}\n}}\n```\n",
        set.name, set.version
    );
    for c in schema.commands.iter().filter(|c| c.set == set.name) {
        // The id is the anchor that guides link to.
        out.push_str(&format!("\n## {} {{#{}}}\n\n`{}`\n\n", c.title, c.id, c.id));
        if let Some(h) = &c.help {
            out.push_str(&format!("{h}.\n\n"));
        }
        if let Some(m) = &c.menu {
            out.push_str(&format!("- Menu: {m}\n"));
        }
        if let Some(s) = shortcut(c) {
            out.push_str(&format!("- Shortcut: {s}\n"));
        }
        if c.needs_document {
            out.push_str("- Needs an open document\n");
        }
        if !c.params.is_empty() {
            out.push_str("\n| Parameter | Type | Default | What it is |\n| --- | --- | --- | --- |\n");
            for p in &c.params {
                let default = p.default.as_ref().map_or("required".into(), |d| format!("`{d}`"));
                out.push_str(&format!("| `{}` | {} | {} | {} |\n", p.name, kind(p), cell(&default), cell(&p.help)));
            }
        }
    }
    out
}

fn kind(p: &ParamSchema) -> String {
    match (&p.min, &p.max) {
        (Some(a), Some(b)) => format!("{}, {a} to {b}", p.kind),
        (Some(a), None) => format!("{}, from {a}", p.kind),
        (None, Some(b)) => format!("{}, up to {b}", p.kind),
        (None, None) => p.kind.clone(),
    }
}

fn cell(s: &str) -> String {
    s.replace('|', "\\|")
}
