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
/// Format 2 (ADR-002) adds component tokens: hover colours, focus, control sizes, opacity.
/// Format 3 adds the canvas checkerboard: `canvas.checker.light`, `canvas.checker.dark` and
/// `[canvas] checker.size`.
pub const FORMAT: u32 = 3;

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
    /// Parses `RRGGBB` or `RRGGBBAA`, with or without a leading `#`.
    pub fn parse(v: &str) -> Option<Rgba> {
        let h = v.strip_prefix('#').unwrap_or(v);
        if !(h.len() == 6 || h.len() == 8) || !h.bytes().all(|c| c.is_ascii_hexdigit()) {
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
        Rgba::parse(&s).ok_or_else(|| de::Error::custom(format!("`{s}` is not RRGGBB or RRGGBBAA, with or without #")))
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
    /// Checkerboard behind transparent pixels, the lighter square.
    #[serde(rename = "canvas.checker.light")]
    pub canvas_checker_light: Rgba,
    /// Checkerboard behind transparent pixels, the darker square.
    #[serde(rename = "canvas.checker.dark")]
    pub canvas_checker_dark: Rgba,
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
    /// Primary button hover.
    #[serde(rename = "accent.hover")]
    pub accent_hover: Rgba,
    #[serde(rename = "accent.pressed")]
    pub accent_pressed: Rgba,
    /// Secondary button hover fill.
    #[serde(rename = "control.hover")]
    pub control_hover: Rgba,
    /// Secondary button hover outline.
    #[serde(rename = "border.hover")]
    pub border_hover: Rgba,
    /// Glow around a focused field (translucent accent).
    #[serde(rename = "focus.glow")]
    pub focus_glow: Rgba,
    /// Secondary text on an inverted surface (tooltip shortcut and command id).
    #[serde(rename = "text.inverse-muted")]
    pub text_inverse_muted: Rgba,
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

impl Colors {
    /// Every colour token with its name in the file (`accent`, `surface.1`, ...), in file order.
    pub fn named(&self) -> Vec<(&'static str, Rgba)> {
        vec![
            ("bg.app", self.bg_app),
            ("surface.1", self.surface_1),
            ("surface.2", self.surface_2),
            ("surface.3", self.surface_3),
            ("canvas.surround", self.canvas_surround),
            ("canvas.checker.light", self.canvas_checker_light),
            ("canvas.checker.dark", self.canvas_checker_dark),
            ("selection.bg", self.selection_bg),
            ("text.primary", self.text_primary),
            ("text.secondary", self.text_secondary),
            ("text.muted", self.text_muted),
            ("text.on-accent", self.text_on_accent),
            ("border.subtle", self.border_subtle),
            ("border.strong", self.border_strong),
            ("accent", self.accent),
            ("accent.hover", self.accent_hover),
            ("accent.pressed", self.accent_pressed),
            ("control.hover", self.control_hover),
            ("border.hover", self.border_hover),
            ("focus.glow", self.focus_glow),
            ("text.inverse-muted", self.text_inverse_muted),
            ("status.ok", self.status_ok),
            ("status.warn", self.status_warn),
            ("status.error", self.status_error),
            ("status.cached", self.status_cached),
            ("scrim", self.scrim),
        ]
    }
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

/// Keyboard focus: a ring drawn outside a control, or a glow around a field.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Focus {
    #[serde(rename = "ring.width")]
    pub ring_width: f32,
    #[serde(rename = "ring.offset")]
    pub ring_offset: f32,
    #[serde(rename = "glow.width")]
    pub glow_width: f32,
}

/// Fixed control sizes from the component board.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Controls {
    #[serde(rename = "button.height")]
    pub button_height: f32,
    #[serde(rename = "field.height")]
    pub field_height: f32,
    #[serde(rename = "row.height")]
    pub row_height: f32,
    #[serde(rename = "tab.height")]
    pub tab_height: f32,
    /// Thickness of the active tab's underline.
    #[serde(rename = "tab.indicator")]
    pub tab_indicator: f32,
    #[serde(rename = "toggle.width")]
    pub toggle_width: f32,
    #[serde(rename = "toggle.height")]
    pub toggle_height: f32,
    #[serde(rename = "toggle.knob")]
    pub toggle_knob: f32,
    #[serde(rename = "checkbox.size")]
    pub checkbox_size: f32,
    /// Diameter of a workflow step's status dot.
    #[serde(rename = "step.dot")]
    pub step_dot: f32,
    #[serde(rename = "swatch.height")]
    pub swatch_height: f32,
    #[serde(rename = "picker.sv.width")]
    pub picker_sv_width: f32,
    #[serde(rename = "picker.sv.height")]
    pub picker_sv_height: f32,
    #[serde(rename = "picker.hue.width")]
    pub picker_hue_width: f32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Opacity {
    /// A hidden layer's thumbnail.
    pub hidden: f32,
}

/// The image canvas.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Canvas {
    /// Side of one checkerboard square, in logical px. The squares keep this size at every zoom.
    #[serde(rename = "checker.size")]
    pub checker_size: f32,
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
    pub focus: Focus,
    pub control: Controls,
    pub opacity: Opacity,
    pub canvas: Canvas,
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
        assert_eq!(t.color.focus_glow.a, 0x59);
        assert_eq!(t.focus.ring_width, 2.0);
        assert_eq!(t.control.button_height, 30.0);
        assert_eq!(t.opacity.hidden, 0.4);
        assert_eq!(t.canvas.checker_size, 8.0);
        assert_eq!(t.color.canvas_checker_dark.hex(), "#3A3A3A");
    }

    #[test]
    fn named_lists_every_colour_once() {
        let t = Tokens::parse(DARK).unwrap();
        let named = t.color.named();
        let table: toml::Table = toml::from_str(DARK).unwrap();
        let keys: Vec<&String> = table["color"].as_table().unwrap().keys().collect();
        assert_eq!(named.len(), keys.len());
        for (name, v) in named {
            assert_eq!(table["color"][name].as_str().map(Rgba::parse), Some(Some(v)), "{name}");
        }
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
        let src = DARK.replace("format = 3", "format = 1");
        assert!(matches!(Tokens::parse(&src), Err(Error::Format { found: 1 })));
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

    #[test]
    fn the_hash_is_optional() {
        assert_eq!(Rgba::parse("2c2c2c"), Rgba::parse("#2C2C2C"));
        assert_eq!(Rgba::parse("000000a6").unwrap().hex(), "#000000A6");
        for bad in ["", "#", "##2C2C2C", "2C2C2", "#2C2C2", "2C2C2C2", "+C2C2C", "#+C2C2C", "GG2C2C", "é2C2C"] {
            assert_eq!(Rgba::parse(bad), None, "{bad}");
        }
    }
}
