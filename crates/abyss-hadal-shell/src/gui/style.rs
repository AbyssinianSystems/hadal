// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tokens to iced styles. The only place iced colours are made; every one comes from a token.
//! Component states come from `design-components` (ADR-002); this file only maps them to iced.

use design_components as dc;
use design_tokens::{Family, Rgba, Tokens, TypeSpec};
use gpu_canvas::render::LineStyle;
use iced::overlay::menu;
use iced::widget::{button, checkbox, container, pane_grid, pick_list, slider, text_input, toggler};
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
    pub surface_3: Color,
    pub canvas_surround: Color,
    pub text: Color,
    pub text_secondary: Color,
    pub text_muted: Color,
    /// Label of a disabled menu item or palette row (`menu-item.disabled`).
    pub text_disabled: Color,
    pub border_subtle: Color,
    pub border_strong: Color,
    pub accent: Color,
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
            surface_3: color(c.surface_3),
            canvas_surround: color(c.canvas_surround),
            text: color(c.text_primary),
            text_secondary: color(c.text_secondary),
            text_muted: color(c.text_muted),
            text_disabled: color(dc::menu_item(&t, dc::MenuItem::Disabled).text),
            border_subtle: color(c.border_subtle),
            border_strong: color(c.border_strong),
            accent: color(c.accent),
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
        let p = dc::panel(&self.t);
        let shadow = self.float_shadow;
        move |_| container::Style {
            background: bg(p.look.fill),
            border: border(&p.look),
            shadow,
            text_color: Some(color(p.look.text)),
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

    /// A button variant, every state from `design-components`. iced 0.14 buttons take no
    /// keyboard focus, so the focus state (ring) is never drawn.
    pub fn button(&self, variant: dc::Variant) -> impl Fn(&Theme, button::Status) -> button::Style + use<> {
        let t = self.t.clone();
        move |_, status| button_style(&dc::button(&t, variant, state(status)))
    }

    /// A button drawn in one fixed state, whatever the pointer does (component sheet).
    pub fn button_in(&self, variant: dc::Variant, s: dc::State) -> impl Fn(&Theme, button::Status) -> button::Style + use<> {
        let look = dc::button(&self.t, variant, s);
        move |_, _| button_style(&look)
    }

    pub fn ghost(&self) -> impl Fn(&Theme, button::Status) -> button::Style + use<> {
        self.button(dc::Variant::Ghost)
    }

    pub fn secondary(&self) -> impl Fn(&Theme, button::Status) -> button::Style + use<> {
        self.button(dc::Variant::Secondary)
    }

    pub fn primary(&self) -> impl Fn(&Theme, button::Status) -> button::Style + use<> {
        self.button(dc::Variant::Primary)
    }

    /// A top-level menu button: ghost, held in its pressed look while its menu is open.
    pub fn menu_button(&self, open: bool) -> impl Fn(&Theme, button::Status) -> button::Style + use<> {
        let t = self.t.clone();
        move |_, status| button_style(&dc::button(&t, dc::Variant::Ghost, if open { dc::State::Pressed } else { state(status) }))
    }

    /// One option in a dropdown menu: highlighted on hover.
    pub fn menu_item(&self) -> impl Fn(&Theme, button::Status) -> button::Style + use<> {
        let t = self.t.clone();
        move |_, status| {
            let item = match status {
                button::Status::Hovered | button::Status::Pressed => dc::MenuItem::Hover,
                button::Status::Disabled => dc::MenuItem::Disabled,
                button::Status::Active => dc::MenuItem::Idle,
            };
            let mut s = button_style(&dc::menu_item(&t, item));
            if item != dc::MenuItem::Disabled {
                // Menu items run commands: full-strength text, the shortcut column stays muted.
                s.text_color = color(t.color.text_primary);
            }
            s
        }
    }

    /// A selectable list row (`row` in `design-components`).
    pub fn list_row(&self, selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style + use<> {
        let t = self.t.clone();
        move |_, status| {
            let r = match (selected, status) {
                (true, _) => dc::Row::Selected,
                (false, button::Status::Hovered | button::Status::Pressed) => dc::Row::Hover,
                _ => dc::Row::Default,
            };
            button_style(&dc::row(&t, r).look)
        }
    }

    /// A tab's label button. The underline is drawn by the caller ([`Look::tab_indicator`]), since
    /// iced borders cannot draw one side.
    pub fn tab(&self, active: bool) -> impl Fn(&Theme, button::Status) -> button::Style + use<> {
        let t = self.t.clone();
        move |_, status| {
            let s = match (active, status) {
                (true, _) => dc::Tab::Active,
                (false, button::Status::Hovered | button::Status::Pressed) => dc::Tab::Hover,
                _ => dc::Tab::Idle,
            };
            button::Style { background: None, text_color: color(dc::tab(&t, s).text), ..Default::default() }
        }
    }

    /// The active tab's underline colour and thickness (None for an inactive tab).
    pub fn tab_indicator(&self, active: bool) -> Option<(Color, f32)> {
        dc::tab(&self.t, if active { dc::Tab::Active } else { dc::Tab::Idle }).indicator.map(|i| (color(i.color), i.width))
    }

    /// The line around what is selected on the canvas: dashes in the lightest and the darkest colour there is.
    pub fn outline(&self) -> LineStyle {
        let rgb = |c: Rgba| {
            let [r, g, b, _] = c.linear_f32();
            [r, g, b]
        };
        let c = &self.t.color;
        LineStyle { light: rgb(c.text_primary), dark: rgb(c.bg_app), width: 1.0, dash: self.t.space.s2 }
    }

    /// Colour and thickness of the line where a dragged tab would land.
    pub fn drop_line(&self) -> (Color, f32) {
        let line = dc::drop_target(&self.t).line;
        (color(line.color), line.width)
    }

    /// The see-through cover over the part of a panel body a dragged tab would take.
    pub fn drop_overlay(&self) -> Color {
        color(dc::drop_target(&self.t).overlay)
    }

    /// The panel dock: the highlight over where a dragged group would go (`drop-target`).
    pub fn dock(&self) -> impl Fn(&Theme) -> pane_grid::Style + use<> {
        let (line, width) = self.drop_line();
        let cover = self.drop_overlay();
        move |theme| pane_grid::Style {
            hovered_region: pane_grid::Highlight {
                background: Background::Color(cover),
                border: Border { color: line, width, radius: 0.0.into() },
            },
            ..pane_grid::default(theme)
        }
    }

    /// Text field: default, focused (accent outline) or invalid (error outline). The focus glow
    /// is not drawn: iced 0.14 text inputs have no shadow.
    pub fn input(&self) -> impl Fn(&Theme, text_input::Status) -> text_input::Style + use<> {
        self.field(false)
    }

    pub fn field(&self, invalid: bool) -> impl Fn(&Theme, text_input::Status) -> text_input::Style + use<> {
        let t = self.t.clone();
        move |_, status| {
            let s = match (invalid, status) {
                (true, _) => dc::Field::Invalid,
                (false, text_input::Status::Focused { .. }) => dc::Field::Focused,
                _ => dc::Field::Default,
            };
            field_style(&dc::field(&t, s))
        }
    }

    /// A field drawn in one fixed state (component sheet).
    pub fn field_in(&self, s: dc::Field) -> impl Fn(&Theme, text_input::Status) -> text_input::Style + use<> {
        let f = dc::field(&self.t, s);
        move |_, _| field_style(&f)
    }

    pub fn checkbox(&self) -> impl Fn(&Theme, checkbox::Status) -> checkbox::Style + use<> {
        let t = self.t.clone();
        move |_, status| {
            let (checked, disabled) = match status {
                checkbox::Status::Active { is_checked } | checkbox::Status::Hovered { is_checked } => (is_checked, false),
                checkbox::Status::Disabled { is_checked } => (is_checked, true),
            };
            let c = dc::checkbox(&t, checked, disabled);
            checkbox::Style {
                background: bg(c.look.fill).unwrap_or(Background::Color(Color::TRANSPARENT)),
                icon_color: color(c.mark),
                border: border(&c.look),
                text_color: Some(color(c.look.text)),
            }
        }
    }

    pub fn toggler(&self) -> impl Fn(&Theme, toggler::Status) -> toggler::Style + use<> {
        let t = self.t.clone();
        move |_, status| {
            let (on, disabled) = match status {
                toggler::Status::Active { is_toggled } | toggler::Status::Hovered { is_toggled } => (is_toggled, false),
                toggler::Status::Disabled { is_toggled } => (is_toggled, true),
            };
            let g = dc::toggle(&t, on, disabled);
            let b = border(&g.track);
            toggler::Style {
                background: bg(g.track.fill).unwrap_or(Background::Color(Color::TRANSPARENT)),
                background_border_width: b.width,
                background_border_color: b.color,
                foreground: Background::Color(color(g.knob)),
                foreground_border_width: 0.0,
                foreground_border_color: Color::TRANSPARENT,
                text_color: Some(color(g.track.text)),
                border_radius: None,
                // Gap between track and knob, as a share of the track height.
                padding_ratio: (g.size.1 - g.knob_size) / 2.0 / g.size.1,
            }
        }
    }

    /// Every state looks the same.
    pub fn slider(&self) -> impl Fn(&Theme, slider::Status) -> slider::Style + use<> {
        let s = dc::slider(&self.t);
        move |_, _| slider::Style {
            rail: slider::Rail {
                backgrounds: (color(s.filled).into(), color(s.rail).into()),
                width: s.rail_height,
                border: Border { radius: (s.rail_height / 2.0).into(), ..Default::default() },
            },
            handle: slider::Handle {
                shape: slider::HandleShape::Circle { radius: s.knob_size / 2.0 },
                background: color(s.knob).into(),
                border_width: 0.0,
                border_color: Color::TRANSPARENT,
            },
        }
    }

    pub fn pick_list(&self) -> impl Fn(&Theme, pick_list::Status) -> pick_list::Style + use<> {
        let t = self.t.clone();
        move |_, status| {
            let s = match status {
                pick_list::Status::Active => dc::Select::Closed,
                pick_list::Status::Hovered => dc::Select::Hover,
                pick_list::Status::Opened { .. } => dc::Select::Open,
            };
            let l = dc::select(&t, s);
            pick_list::Style {
                text_color: color(l.look.text),
                placeholder_color: color(t.color.text_muted),
                handle_color: color(l.handle),
                background: bg(l.look.fill).unwrap_or(Background::Color(Color::TRANSPARENT)),
                border: border(&l.look),
            }
        }
    }

    /// The open list of a pick list.
    pub fn pick_menu(&self) -> impl Fn(&Theme) -> menu::Style + use<> {
        let (p, item) = (dc::panel(&self.t), dc::menu_item(&self.t, dc::MenuItem::Selected));
        let idle = dc::menu_item(&self.t, dc::MenuItem::Idle);
        let shadow = self.float_shadow;
        move |_| menu::Style {
            background: bg(p.look.fill).unwrap_or(Background::Color(Color::TRANSPARENT)),
            border: border(&p.look),
            text_color: color(idle.text),
            selected_text_color: color(item.text),
            selected_background: bg(item.fill).unwrap_or(Background::Color(Color::TRANSPARENT)),
            shadow,
        }
    }

    /// Tooltip chip: inverted surface. Its shortcut and command id use [`Look::tooltip_meta`].
    pub fn tooltip(&self) -> impl Fn(&Theme) -> container::Style + use<> {
        let l = dc::tooltip(&self.t).look;
        move |_| container::Style { background: bg(l.fill), text_color: Some(color(l.text)), border: border(&l), ..Default::default() }
    }

    pub fn tooltip_meta(&self) -> Color {
        color(dc::tooltip(&self.t).meta)
    }

    /// A container drawn from a neutral [`dc::Look`] (rows, swatches, sheet samples).
    pub fn boxed(&self, look: dc::Look) -> impl Fn(&Theme) -> container::Style + use<> {
        move |_| container::Style {
            background: bg(look.fill),
            text_color: Some(color(look.text)),
            border: border(&look),
            ..Default::default()
        }
    }
}

fn bg(c: Option<Rgba>) -> Option<Background> {
    c.map(|c| Background::Color(color(c)))
}

fn border(l: &dc::Look) -> Border {
    match l.border {
        Some(b) => Border { color: color(b.color), width: b.width, radius: l.radius.into() },
        None => Border { radius: l.radius.into(), ..Default::default() },
    }
}

fn state(s: button::Status) -> dc::State {
    match s {
        button::Status::Active => dc::State::Default,
        button::Status::Hovered => dc::State::Hover,
        button::Status::Pressed => dc::State::Pressed,
        button::Status::Disabled => dc::State::Disabled,
    }
}

fn button_style(l: &dc::Look) -> button::Style {
    button::Style { background: bg(l.fill), text_color: color(l.text), border: border(l), ..Default::default() }
}

fn field_style(f: &dc::FieldLook) -> text_input::Style {
    text_input::Style {
        background: bg(f.input.fill).unwrap_or(Background::Color(Color::TRANSPARENT)),
        border: border(&f.input),
        icon: color(f.input.text),
        placeholder: color(f.placeholder),
        value: color(f.input.text),
        selection: color(f.selection),
    }
}
