// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tokens to iced styles. The only place iced colours are made; every one comes from a token.

use design_tokens::{Family, Rgba, Tokens, TypeSpec};
use iced::widget::{button, container, text_input};
use iced::{Background, Border, Color, Font, Shadow, Theme, Vector, font};

pub const UI_FONT: Font = Font::with_name("Inter");
pub const MONO_FONT: Font = Font::with_name("JetBrains Mono");

/// Bundled font files, compiled into the binary (OFL-1.1, `assets/fonts`). Only the weights the
/// token file uses: Inter 400, 500 and 600; JetBrains Mono 400.
pub const FONTS: &[&[u8]] = &[
    include_bytes!("../../../../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../../../../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../../../../assets/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../../../../assets/fonts/JetBrainsMono-Regular.ttf"),
];

pub fn color(c: Rgba) -> Color {
    let [r, g, b, a] = c.srgb_f32();
    Color { r, g, b, a }
}

/// Resolved colours and metrics for the GUI.
#[derive(Clone, Debug)]
pub struct Look {
    pub t: Tokens,
    pub bg_app: Color,
    pub surface_1: Color,
    pub surface_2: Color,
    pub surface_3: Color,
    pub canvas_surround: Color,
    pub selection: Color,
    pub text: Color,
    pub text_secondary: Color,
    pub text_muted: Color,
    pub on_accent: Color,
    pub border_subtle: Color,
    pub border_strong: Color,
    pub accent: Color,
    pub accent_pressed: Color,
    pub ok: Color,
    pub warn: Color,
    pub error: Color,
    pub scrim: Color,
    pub float_shadow: Shadow,
}

impl Look {
    pub fn new(t: Tokens) -> Look {
        let c = &t.color;
        let e = &t.elevation.float;
        Look {
            bg_app: color(c.bg_app),
            surface_1: color(c.surface_1),
            surface_2: color(c.surface_2),
            surface_3: color(c.surface_3),
            canvas_surround: color(c.canvas_surround),
            selection: color(c.selection_bg),
            text: color(c.text_primary),
            text_secondary: color(c.text_secondary),
            text_muted: color(c.text_muted),
            on_accent: color(c.text_on_accent),
            border_subtle: color(c.border_subtle),
            border_strong: color(c.border_strong),
            accent: color(c.accent),
            accent_pressed: color(c.accent_pressed),
            ok: color(c.status_ok),
            warn: color(c.status_warn),
            error: color(c.status_error),
            scrim: color(c.scrim),
            float_shadow: Shadow { color: color(e.shadow), offset: Vector::new(0.0, e.offset_y), blur_radius: e.blur },
            t,
        }
    }

    pub fn theme(&self) -> Theme {
        Theme::custom(
            "hadal-dark",
            iced::theme::Palette {
                background: self.bg_app,
                text: self.text,
                primary: self.accent,
                success: self.ok,
                warning: self.warn,
                danger: self.error,
            },
        )
    }

    /// Font for a type token: the UI family is Inter, mono is JetBrains Mono (both bundled, see
    /// [`FONTS`]), at the token's weight.
    pub fn font(&self, spec: &TypeSpec) -> Font {
        let base = match spec.family {
            Family::Ui => UI_FONT,
            Family::Mono => MONO_FONT,
        };
        let weight = match spec.weight {
            0..=349 => font::Weight::Light,
            350..=449 => font::Weight::Normal,
            450..=549 => font::Weight::Medium,
            550..=649 => font::Weight::Semibold,
            _ => font::Weight::Bold,
        };
        Font { weight, ..base }
    }

    pub fn fill(&self, bg: Color) -> impl Fn(&Theme) -> container::Style + use<> {
        move |_| container::Style { background: Some(Background::Color(bg)), ..Default::default() }
    }

    /// Raised surface (elev.2): menus, the palette, dialogs.
    pub fn raised(&self) -> impl Fn(&Theme) -> container::Style + use<> {
        let (bg, border, radius, shadow) = (self.surface_2, self.border_strong, self.t.radius.lg, self.float_shadow);
        move |_| container::Style {
            background: Some(Background::Color(bg)),
            border: Border { color: border, width: 1.0, radius: radius.into() },
            shadow,
            ..Default::default()
        }
    }

    /// Bar along one edge with a divider line (title bar, status bar).
    pub fn bar(&self) -> impl Fn(&Theme) -> container::Style + use<> {
        let (bg, line) = (self.surface_1, self.border_subtle);
        move |_| container::Style {
            background: Some(Background::Color(bg)),
            border: Border { color: line, width: 1.0, radius: 0.0.into() },
            ..Default::default()
        }
    }

    /// Ghost button: no fill until hovered.
    pub fn ghost(&self) -> impl Fn(&Theme, button::Status) -> button::Style + use<> {
        let (hover, pressed, fg, muted, radius) = (self.surface_3, self.selection, self.text, self.text_muted, self.t.radius.md);
        move |_, status| button::Style {
            background: match status {
                button::Status::Hovered => Some(Background::Color(hover)),
                button::Status::Pressed => Some(Background::Color(pressed)),
                _ => None,
            },
            text_color: if status == button::Status::Disabled { muted } else { fg },
            border: Border { radius: radius.into(), ..Default::default() },
            ..Default::default()
        }
    }

    /// Secondary button: control surface with an outline.
    pub fn secondary(&self) -> impl Fn(&Theme, button::Status) -> button::Style + use<> {
        let (bg, hover, pressed, line, focus, fg, muted, radius) = (
            self.surface_3,
            self.border_strong,
            self.selection,
            self.border_strong,
            self.accent,
            self.text,
            self.text_muted,
            self.t.radius.md,
        );
        move |_, status| button::Style {
            background: Some(Background::Color(match status {
                button::Status::Hovered => hover,
                button::Status::Pressed => pressed,
                _ => bg,
            })),
            text_color: if status == button::Status::Disabled { muted } else { fg },
            border: Border { color: if status == button::Status::Pressed { focus } else { line }, width: 1.0, radius: radius.into() },
            ..Default::default()
        }
    }

    /// Primary button: accent fill.
    pub fn primary(&self) -> impl Fn(&Theme, button::Status) -> button::Style + use<> {
        let (bg, pressed, fg, disabled_bg, muted, radius) =
            (self.accent, self.accent_pressed, self.on_accent, self.surface_3, self.text_muted, self.t.radius.md);
        move |_, status| button::Style {
            background: Some(Background::Color(match status {
                button::Status::Pressed => pressed,
                button::Status::Disabled => disabled_bg,
                _ => bg,
            })),
            text_color: if status == button::Status::Disabled { muted } else { fg },
            border: Border { radius: radius.into(), ..Default::default() },
            ..Default::default()
        }
    }

    /// A tab: active tabs sit on the panel surface with an accent underline colour.
    pub fn tab(&self, active: bool) -> impl Fn(&Theme, button::Status) -> button::Style + use<> {
        let (fg, idle_fg, bg, hover, line) = (self.text, self.text_secondary, self.surface_1, self.surface_3, self.accent);
        move |_, status| button::Style {
            background: Some(Background::Color(match (active, status) {
                (true, _) => bg,
                (false, button::Status::Hovered) => hover,
                _ => Color::TRANSPARENT,
            })),
            text_color: if active { fg } else { idle_fg },
            border: Border { color: line, width: if active { 1.0 } else { 0.0 }, radius: 0.0.into() },
            ..Default::default()
        }
    }

    pub fn input(&self) -> impl Fn(&Theme, text_input::Status) -> text_input::Style + use<> {
        let (bg, line, focus, fg, ph, sel, radius) =
            (self.surface_3, self.border_strong, self.accent, self.text, self.text_muted, self.selection, self.t.radius.md);
        move |_, status| text_input::Style {
            background: Background::Color(bg),
            border: Border {
                color: if matches!(status, text_input::Status::Focused { .. }) { focus } else { line },
                width: 1.0,
                radius: radius.into(),
            },
            icon: fg,
            placeholder: ph,
            value: fg,
            selection: sel,
        }
    }
}
