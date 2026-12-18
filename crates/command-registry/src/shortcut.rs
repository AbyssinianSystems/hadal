// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Keyboard shortcuts as text. `Mod` is the platform's primary modifier: Ctrl on Windows and
//! Linux, Cmd on macOS. One shortcut string means the same verb on every OS.

use std::fmt;
use std::str::FromStr;

/// A key, by its unshifted character (`z`, `=`, `0`) or a lowercase name (`escape`, `f2`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key(String);

impl Key {
    pub fn new(name: &str) -> Key {
        Key(name.to_lowercase())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Shortcut {
    pub primary: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: Key,
}

impl Shortcut {
    /// Label for menus and tooltips on the OS this build targets.
    pub fn label(&self) -> String {
        let primary = if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" };
        self.render(primary)
    }

    fn render(&self, primary: &str) -> String {
        let mut parts = vec![];
        if self.primary {
            parts.push(primary.to_string());
        }
        if self.shift {
            parts.push("Shift".into());
        }
        if self.alt {
            parts.push("Alt".into());
        }
        let k = &self.key.0;
        parts.push(if k.chars().count() == 1 { k.to_uppercase() } else { capitalise(k) });
        parts.join("+")
    }
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

impl fmt::Display for Shortcut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.render("Mod"))
    }
}

impl FromStr for Shortcut {
    type Err = String;
    /// `Mod+Shift+Z`, `Mod+=`, `Escape`. Modifiers first, key last.
    fn from_str(s: &str) -> Result<Self, String> {
        let parts: Vec<&str> = s.split('+').collect();
        let (key, mods) = parts.split_last().ok_or("empty shortcut")?;
        if key.is_empty() {
            return Err(format!("`{s}`: no key"));
        }
        let mut sc = Shortcut { primary: false, shift: false, alt: false, key: Key::new(key) };
        for m in mods {
            let flag = match m.to_lowercase().as_str() {
                "mod" => &mut sc.primary,
                "shift" => &mut sc.shift,
                "alt" => &mut sc.alt,
                other => return Err(format!("`{s}`: unknown modifier `{other}` (use Mod, Shift, Alt)")),
            };
            if *flag {
                return Err(format!("`{s}`: modifier `{m}` repeated"));
            }
            *flag = true;
        }
        Ok(sc)
    }
}
