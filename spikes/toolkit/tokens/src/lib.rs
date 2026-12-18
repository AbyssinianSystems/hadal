//! Load and validate the design token file. Toolkit-neutral: colours come out as linear and
//! sRGB floats; each slice maps them to its own colour type.

use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Debug, Deserialize)]
pub struct Tokens {
    color: BTreeMap<String, String>,
    space: BTreeMap<String, f32>,
    radius: BTreeMap<String, f32>,
    #[serde(rename = "type")]
    type_: BTreeMap<String, f32>,
}

/// Colour names every slice relies on. Loading fails if any is missing.
pub const REQUIRED_COLORS: &[&str] = &[
    "bg.app", "surface.1", "surface.2", "surface.3", "canvas.surround", "selection.bg", "text.primary",
    "text.secondary", "text.muted", "border.subtle", "border.strong", "accent", "accent.pressed",
];

impl Tokens {
    pub fn parse(src: &str) -> Result<Tokens, String> {
        let t: Tokens = toml::from_str(src).map_err(|e| e.to_string())?;
        let mut errs = vec![];
        for name in REQUIRED_COLORS {
            match t.color.get(*name) {
                None => errs.push(format!("color.{name} missing")),
                Some(v) if parse_hex(v).is_none() => errs.push(format!("color.{name}: `{v}` is not #RRGGBB")),
                _ => {}
            }
        }
        if errs.is_empty() { Ok(t) } else { Err(errs.join("; ")) }
    }

    /// The default file, embedded at build time; slices may reload from disk to hot-swap.
    pub fn builtin() -> Tokens {
        Tokens::parse(include_str!("../../tokens.toml")).expect("builtin tokens are valid")
    }

    /// sRGB colour, 0..1 per channel.
    pub fn color(&self, name: &str) -> [f32; 3] {
        let v = self.color.get(name).unwrap_or_else(|| panic!("unknown colour token `{name}`"));
        parse_hex(v).unwrap()
    }
    pub fn space(&self, n: u8) -> f32 {
        self.space[&n.to_string()]
    }
    pub fn radius(&self, name: &str) -> f32 {
        self.radius[name]
    }
    pub fn text_size(&self, name: &str) -> f32 {
        self.type_[name]
    }
}

fn parse_hex(v: &str) -> Option<[f32; 3]> {
    let h = v.strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    let b = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok().map(|x| x as f32 / 255.0);
    Some([b(0)?, b(2)?, b(4)?])
}

/// sRGB to linear, for renderers that clear in linear space.
pub fn to_linear(c: [f32; 3]) -> [f32; 3] {
    c.map(|v| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn builtin_loads_and_missing_is_an_error() {
        let t = Tokens::builtin();
        assert_eq!(t.color("accent"), [0x5B as f32 / 255.0, 0x9B as f32 / 255.0, 1.0]);
        assert!(Tokens::parse("[color]\n[space]\n[radius]\n[type]\n").unwrap_err().contains("color.accent missing"));
    }
}
