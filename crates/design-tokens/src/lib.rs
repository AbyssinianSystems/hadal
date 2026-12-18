// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Load and validate a design token file.
//!
//! The token names are the contract with the design system, so they are struct fields, not
//! string lookups: a missing token is a load error and a misspelt one is a compile error.
//! Unknown tokens in the file are load errors too, so a typo cannot silently drop a value. A file
//! with new tokens needs a new `format` number and a matching build.
//! Values come out toolkit-neutral (sRGB bytes, linear floats, pixels); each UI maps them to its
//! own types.

use serde::Deserialize;
use serde::de::{self, Deserializer};
use std::path::Path;

/// The token file format this crate reads.
pub const FORMAT: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot read {path}: {source}")]
    Io { path: String, source: std::io::Error },
    #[error("token file: {0}")]
    Parse(String),
    #[error("token file format {found} is not supported (this build reads {FORMAT})")]
    Format { found: u32 },
}

/// An sRGB colour with straight (not premultiplied) alpha, 8 bits per channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    /// Parses `#RRGGBB` or `#RRGGBBAA`.
    pub fn parse(v: &str) -> Option<Rgba> {
        let h = v.strip_prefix('#')?;
        if !(h.len() == 6 || h.len() == 8) || !h.is_ascii() {
            return None;
        }
        let b = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
        Some(Rgba { r: b(0)?, g: b(2)?, b: b(4)?, a: if h.len() == 8 { b(6)? } else { 255 } })
    }

    /// sRGB-encoded channels in 0..1, for toolkits that take sRGB colours.
    pub fn srgb_f32(self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a].map(|v| v as f32 / 255.0)
    }

    /// Linear-light channels in 0..1 (alpha unchanged), for renderers that clear or blend in
    /// linear space.
    pub fn linear_f32(self) -> [f32; 4] {
        let [r, g, b, a] = self.srgb_f32();
        [srgb_to_linear(r), srgb_to_linear(g), srgb_to_linear(b), a]
    }

    pub fn hex(self) -> String {
        if self.a == 255 {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }
}

impl<'de> Deserialize<'de> for Rgba {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Rgba::parse(&s).ok_or_else(|| de::Error::custom(format!("`{s}` is not #RRGGBB or #RRGGBBAA")))
    }
}

/// sRGB transfer function, decode direction.
pub fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// sRGB transfer function, encode direction.
pub fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Colors {
    #[serde(rename = "bg.app")]
    pub bg_app: Rgba,
    #[serde(rename = "surface.1")]
    pub surface_1: Rgba,
    #[serde(rename = "surface.2")]
    pub surface_2: Rgba,
    #[serde(rename = "surface.3")]
    pub surface_3: Rgba,
    #[serde(rename = "canvas.surround")]
    pub canvas_surround: Rgba,
    #[serde(rename = "selection.bg")]
    pub selection_bg: Rgba,
    #[serde(rename = "text.primary")]
    pub text_primary: Rgba,
    #[serde(rename = "text.secondary")]
    pub text_secondary: Rgba,
    #[serde(rename = "text.muted")]
    pub text_muted: Rgba,
    #[serde(rename = "text.on-accent")]
    pub text_on_accent: Rgba,
    #[serde(rename = "border.subtle")]
    pub border_subtle: Rgba,
    #[serde(rename = "border.strong")]
    pub border_strong: Rgba,
    pub accent: Rgba,
    #[serde(rename = "accent.pressed")]
    pub accent_pressed: Rgba,
    #[serde(rename = "status.ok")]
    pub status_ok: Rgba,
    #[serde(rename = "status.warn")]
    pub status_warn: Rgba,
    #[serde(rename = "status.error")]
    pub status_error: Rgba,
    #[serde(rename = "status.cached")]
    pub status_cached: Rgba,
    /// Dims the window behind modal overlays (command palette, dialogs).
    pub scrim: Rgba,
}

/// space.1 to space.8.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Space {
    #[serde(rename = "1")]
    pub s1: f32,
    #[serde(rename = "2")]
    pub s2: f32,
    #[serde(rename = "3")]
    pub s3: f32,
    #[serde(rename = "4")]
    pub s4: f32,
    #[serde(rename = "5")]
    pub s5: f32,
    #[serde(rename = "6")]
    pub s6: f32,
    #[serde(rename = "7")]
    pub s7: f32,
    #[serde(rename = "8")]
    pub s8: f32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Radius {
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fonts {
    pub ui: String,
    pub mono: String,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Family {
    Ui,
    Mono,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypeSpec {
    pub size: f32,
    pub weight: u16,
    pub family: Family,
    #[serde(default)]
    pub uppercase: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Type {
    pub display: TypeSpec,
    pub title: TypeSpec,
    pub heading: TypeSpec,
    pub body: TypeSpec,
    pub ui: TypeSpec,
    pub label: TypeSpec,
    pub mono: TypeSpec,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shadow {
    pub shadow: Rgba,
    pub offset_y: f32,
    pub blur: f32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Elevation {
    pub float: Shadow,
}

/// Fixed sizes of the window regions in `design-system.md`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Regions {
    #[serde(rename = "tool-rail.width")]
    pub tool_rail_width: f32,
    #[serde(rename = "title-bar.height")]
    pub title_bar_height: f32,
    #[serde(rename = "status-bar.height")]
    pub status_bar_height: f32,
    #[serde(rename = "document-tabs.height")]
    pub document_tabs_height: f32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tokens {
    pub format: u32,
    pub color: Colors,
    pub space: Space,
    pub radius: Radius,
    pub font: Fonts,
    #[serde(rename = "type")]
    pub type_: Type,
    pub elevation: Elevation,
    pub region: Regions,
}

impl Tokens {
    /// Parses a token file. Every token is required; unknown keys are errors so a typo in the
    /// file cannot silently fall back to nothing.
    pub fn parse(src: &str) -> Result<Tokens, Error> {
        // Check the format first so a future format gets a clear error, not a field error.
        let table: toml::Table = toml::from_str(src).map_err(|e| Error::Parse(e.to_string()))?;
        match table.get("format").and_then(|v| v.as_integer()) {
            Some(f) if f == FORMAT as i64 => {}
            Some(f) => return Err(Error::Format { found: f as u32 }),
            None => return Err(Error::Parse("missing integer `format`".into())),
        }
        toml::from_str(src).map_err(|e| Error::Parse(e.to_string()))
    }

    pub fn load(path: &Path) -> Result<Tokens, Error> {
        let src = std::fs::read_to_string(path).map_err(|source| Error::Io { path: path.display().to_string(), source })?;
        Tokens::parse(&src)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DARK: &str = include_str!("../../../assets/tokens/dark.toml");

    #[test]
    fn dark_set_loads() {
        let t = Tokens::parse(DARK).unwrap();
        assert_eq!(t.color.accent, Rgba { r: 0x5B, g: 0x9B, b: 0xFF, a: 255 });
        assert_eq!(t.color.scrim.a, 0xA6);
        assert_eq!(t.space.s3, 8.0);
        assert_eq!(t.region.tool_rail_width, 48.0);
        assert!(t.type_.label.uppercase);
        assert_eq!(t.type_.mono.family, Family::Mono);
    }

    #[test]
    fn missing_token_is_an_error() {
        let src = DARK.replace("\"accent\" = \"#5B9BFF\"\n", "");
        let err = Tokens::parse(&src).unwrap_err().to_string();
        assert!(err.contains("accent"), "{err}");
    }

    #[test]
    fn unknown_token_is_an_error() {
        let src = DARK.replace("[color]\n", "[color]\n\"accnet\" = \"#000000\"\n");
        let err = Tokens::parse(&src).unwrap_err().to_string();
        assert!(err.contains("accnet"), "{err}");
    }

    #[test]
    fn bad_colour_and_format_are_errors() {
        let src = DARK.replace("\"#5B9BFF\"", "\"#5B9BF\"");
        assert!(Tokens::parse(&src).unwrap_err().to_string().contains("#5B9BF"));
        let src = DARK.replace("format = 1", "format = 2");
        assert!(matches!(Tokens::parse(&src), Err(Error::Format { found: 2 })));
    }

    #[test]
    fn transfer_functions_round_trip() {
        for i in 0..=255u8 {
            let v = i as f32 / 255.0;
            assert!((linear_to_srgb(srgb_to_linear(v)) - v).abs() < 1e-5);
        }
        assert_eq!(Rgba::parse("#2C2C2C").unwrap().hex(), "#2C2C2C");
        assert_eq!(Rgba::parse("#000000A6").unwrap().hex(), "#000000A6");
    }
}
