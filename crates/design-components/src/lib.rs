// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Styles for every shared component state, resolved from design tokens (ADR-002).
//!
//! `docs/design-system.md` lists the shared components and the states each must draw; the
//! Claude Design canvas ("Shared components and states" board) gives the values. This crate is
//! that table as code: one function per component, taking the tokens and a state, returning
//! plain values (sRGB colours, pixels). It has no toolkit dependency, so any UI (the iced shell
//! today, a home-built wgpu toolkit later) maps the same answers to its own types, and the
//! table can be tested and printed without a window.
//!
//! Every colour returned is a colour token. [`catalogue`] lists every component and state, and
//! [`markdown`] prints it with token names, for review (`docs/component-states.md` is its
//! output).

use design_tokens::{Rgba, Tokens};

/// A line of the given colour and width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stroke {
    pub color: Rgba,
    pub width: f32,
}

/// A focus ring drawn `offset` px outside the control's edge (offset 0: a glow hugging it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ring {
    pub color: Rgba,
    pub width: f32,
    pub offset: f32,
}

/// The look of one box-shaped component in one state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// None: transparent.
    pub fill: Option<Rgba>,
    pub text: Rgba,
    /// None: no outline.
    pub border: Option<Stroke>,
    pub radius: f32,
    /// Keyboard focus ring or glow.
    pub ring: Option<Ring>,
}

impl Look {
    fn new(fill: Option<Rgba>, text: Rgba, border: Option<Stroke>, radius: f32) -> Look {
        Look { fill, text, border, radius, ring: None }
    }
}

fn line(color: Rgba) -> Option<Stroke> {
    Some(Stroke { color, width: 1.0 })
}

/// Interaction state shared by buttons and other pressable controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Default,
    Hover,
    Pressed,
    Focus,
    Disabled,
}

impl State {
    pub const ALL: [State; 5] = [State::Default, State::Hover, State::Pressed, State::Focus, State::Disabled];

    pub fn name(self) -> &'static str {
        match self {
            State::Default => "default",
            State::Hover => "hover",
            State::Pressed => "pressed",
            State::Focus => "focus",
            State::Disabled => "disabled",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    /// Accent fill: the one main action in a view.
    Primary,
    /// Control surface with an outline.
    Secondary,
    /// No fill until hovered: menus, toolbars, dismiss actions.
    Ghost,
}

impl Variant {
    pub const ALL: [Variant; 3] = [Variant::Primary, Variant::Secondary, Variant::Ghost];

    pub fn name(self) -> &'static str {
        match self {
            Variant::Primary => "primary",
            Variant::Secondary => "secondary",
            Variant::Ghost => "ghost",
        }
    }
}

fn focus_ring(t: &Tokens) -> Ring {
    Ring { color: t.color.accent, width: t.focus.ring_width, offset: t.focus.ring_offset }
}

fn focus_glow(t: &Tokens) -> Ring {
    Ring { color: t.color.focus_glow, width: t.focus.glow_width, offset: 0.0 }
}

/// Button: 3 variants x 5 states.
pub fn button(t: &Tokens, variant: Variant, state: State) -> Look {
    let c = &t.color;
    let r = t.radius.md;
    let mut look = match (variant, state) {
        (Variant::Primary, State::Hover) => Look::new(Some(c.accent_hover), c.text_on_accent, None, r),
        (Variant::Primary, State::Pressed) => Look::new(Some(c.accent_pressed), c.text_on_accent, None, r),
        (Variant::Primary, State::Disabled) => Look::new(Some(c.surface_3), c.text_muted, None, r),
        (Variant::Primary, _) => Look::new(Some(c.accent), c.text_on_accent, None, r),
        (Variant::Secondary, State::Hover) => Look::new(Some(c.control_hover), c.text_primary, line(c.border_hover), r),
        (Variant::Secondary, State::Pressed) => Look::new(Some(c.surface_2), c.text_primary, line(c.border_strong), r),
        (Variant::Secondary, State::Disabled) => Look::new(Some(c.surface_1), c.text_muted, line(c.border_subtle), r),
        (Variant::Secondary, _) => Look::new(Some(c.surface_3), c.text_primary, line(c.border_strong), r),
        (Variant::Ghost, State::Hover) => Look::new(Some(c.surface_3), c.text_primary, None, r),
        (Variant::Ghost, State::Pressed) => Look::new(Some(c.surface_2), c.text_primary, None, r),
        (Variant::Ghost, State::Disabled) => Look::new(None, c.text_muted, None, r),
        (Variant::Ghost, _) => Look::new(None, c.text_primary, None, r),
    };
    if state == State::Focus {
        look.ring = Some(focus_ring(t));
    }
    look
}

/// Workflow step indicator states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Pending,
    Planned,
    Running,
    Waiting,
    Complete,
    Cached,
    Failed,
}

impl Step {
    pub const ALL: [Step; 7] = [Step::Pending, Step::Planned, Step::Running, Step::Waiting, Step::Complete, Step::Cached, Step::Failed];

    pub fn name(self) -> &'static str {
        match self {
            Step::Pending => "pending",
            Step::Planned => "planned",
            Step::Running => "running",
            Step::Waiting => "waiting",
            Step::Complete => "complete",
            Step::Cached => "cached",
            Step::Failed => "failed",
        }
    }
}

/// A workflow step: a status dot, the step name and a note.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StepLook {
    pub dot: Rgba,
    pub dot_size: f32,
    pub name: Rgba,
    pub note: Rgba,
}

pub fn step(t: &Tokens, s: Step) -> StepLook {
    let c = &t.color;
    let dot = match s {
        Step::Pending => c.text_muted,
        Step::Planned => c.text_secondary,
        Step::Running => c.accent,
        Step::Waiting => c.status_warn,
        Step::Complete => c.status_ok,
        Step::Cached => c.status_cached,
        Step::Failed => c.status_error,
    };
    StepLook { dot, dot_size: t.control.step_dot, name: c.text_primary, note: c.text_secondary }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    /// Scrub by dragging the label.
    Default,
    /// Accent outline and glow; arrows step 1, Shift 10.
    Focused,
    /// Error outline and message.
    Invalid,
}

impl Field {
    pub const ALL: [Field; 3] = [Field::Default, Field::Focused, Field::Invalid];

    pub fn name(self) -> &'static str {
        match self {
            Field::Default => "default",
            Field::Focused => "focused",
            Field::Invalid => "invalid",
        }
    }
}

/// A number (or other text) field: the label, the box, the unit and the note under it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FieldLook {
    pub label: Rgba,
    /// `text` is the value colour; `ring` the focus glow.
    pub input: Look,
    pub unit: Rgba,
    pub placeholder: Rgba,
    pub selection: Rgba,
    pub note: Rgba,
    pub height: f32,
}

pub fn field(t: &Tokens, s: Field) -> FieldLook {
    let c = &t.color;
    let (border, note) = match s {
        Field::Default => (c.border_strong, c.text_muted),
        Field::Focused => (c.accent, c.text_secondary),
        Field::Invalid => (c.status_error, c.status_error),
    };
    let mut input = Look::new(Some(c.surface_3), c.text_primary, line(border), t.radius.md);
    if s == Field::Focused {
        input.ring = Some(focus_glow(t));
    }
    FieldLook {
        label: c.text_secondary,
        input,
        unit: c.text_muted,
        placeholder: c.text_muted,
        selection: c.selection_bg,
        note,
        height: t.control.field_height,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Default,
    Hover,
    Selected,
    /// The layer is hidden: dimmed thumbnail and muted name.
    Hidden,
}

impl Row {
    pub const ALL: [Row; 4] = [Row::Default, Row::Hover, Row::Selected, Row::Hidden];

    pub fn name(self) -> &'static str {
        match self {
            Row::Default => "default",
            Row::Hover => "hover",
            Row::Selected => "selected",
            Row::Hidden => "hidden",
        }
    }
}

/// A layer row (also history entries and other selectable list rows).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowLook {
    /// `text` is the name colour.
    pub look: Look,
    pub meta: Rgba,
    pub thumb_border: Rgba,
    pub thumb_opacity: f32,
    pub height: f32,
}

pub fn row(t: &Tokens, s: Row) -> RowLook {
    let c = &t.color;
    let (fill, name, opacity) = match s {
        Row::Default => (None, c.text_primary, 1.0),
        Row::Hover => (Some(c.surface_3), c.text_primary, 1.0),
        Row::Selected => (Some(c.selection_bg), c.text_primary, 1.0),
        Row::Hidden => (None, c.text_muted, t.opacity.hidden),
    };
    RowLook {
        look: Look::new(fill, name, None, t.radius.md),
        meta: c.text_secondary,
        thumb_border: c.border_strong,
        thumb_opacity: opacity,
        height: t.control.row_height,
    }
}

/// The colour picker's chrome, compact or wheel. The SV square, wheel and strips draw the colour
/// space itself, which is content, not tokens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickerLook {
    pub sv_size: (f32, f32),
    /// Diameter of the wheel.
    pub wheel_size: f32,
    /// Width of the strip beside the square or wheel.
    pub hue_width: f32,
    pub radius: f32,
    /// The ring on the picked colour, and the line around it that shows it on any colour.
    pub marker: Rgba,
    pub marker_edge: Rgba,
    pub marker_size: f32,
    /// Outline around the current colour swatch.
    pub swatch_border: Stroke,
    pub swatch_height: f32,
    /// The hex field.
    pub hex: FieldLook,
    /// The gamut note.
    pub note: Rgba,
}

pub fn picker(t: &Tokens) -> PickerLook {
    let c = &t.color;
    PickerLook {
        sv_size: (t.control.picker_sv_width, t.control.picker_sv_height),
        wheel_size: t.control.picker_sv_height,
        hue_width: t.control.picker_hue_width,
        radius: t.radius.md,
        marker: c.text_primary,
        marker_edge: c.bg_app,
        marker_size: t.control.step_dot,
        swatch_border: Stroke { color: c.border_strong, width: 1.0 },
        swatch_height: t.control.swatch_height,
        hex: field(t, Field::Default),
        note: c.text_muted,
    }
}

/// The graph under curves and levels: a surface with grid, histogram, curve and handles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphLook {
    pub size: (f32, f32),
    /// Height of the levels editor's handle and output rows.
    pub row_height: f32,
    pub fill: Rgba,
    pub border: Rgba,
    pub radius: f32,
    pub grid: Rgba,
    pub histogram: Rgba,
    pub line: Stroke,
    pub handle: Rgba,
    /// The selected or dragged handle.
    pub handle_active: Rgba,
    pub handle_edge: Rgba,
    pub handle_size: f32,
}

pub fn graph(t: &Tokens) -> GraphLook {
    let c = &t.color;
    GraphLook {
        size: (t.control.picker_sv_width, t.control.picker_sv_height),
        row_height: t.control.picker_hue_width,
        fill: c.surface_2,
        border: c.border_strong,
        radius: t.radius.md,
        grid: c.border_subtle,
        histogram: c.border_hover,
        line: Stroke { color: c.text_primary, width: 1.5 },
        handle: c.text_primary,
        handle_active: c.accent,
        handle_edge: c.bg_app,
        handle_size: t.control.step_dot,
    }
}

/// Select (closed button): idle, hovered, or open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Select {
    Closed,
    Hover,
    Open,
}

impl Select {
    pub const ALL: [Select; 3] = [Select::Closed, Select::Hover, Select::Open];

    pub fn name(self) -> &'static str {
        match self {
            Select::Closed => "closed",
            Select::Hover => "hover",
            Select::Open => "open",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectLook {
    /// `text` is the value colour.
    pub look: Look,
    /// The caret.
    pub handle: Rgba,
    pub height: f32,
}

pub fn select(t: &Tokens, s: Select) -> SelectLook {
    let c = &t.color;
    let border = match s {
        Select::Closed => c.border_strong,
        Select::Hover => c.border_hover,
        Select::Open => c.accent,
    };
    SelectLook {
        look: Look::new(Some(c.surface_3), c.text_primary, line(border), t.radius.md),
        handle: c.text_secondary,
        height: t.control.field_height,
    }
}

/// A raised panel (elev.2): menus, select lists, the command palette, dialogs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelLook {
    pub look: Look,
    pub shadow: Rgba,
    pub shadow_offset_y: f32,
    pub shadow_blur: f32,
}

pub fn panel(t: &Tokens) -> PanelLook {
    let c = &t.color;
    let e = &t.elevation.float;
    PanelLook {
        look: Look::new(Some(c.surface_2), c.text_primary, line(c.border_strong), t.radius.lg),
        shadow: e.shadow,
        shadow_offset_y: e.offset_y,
        shadow_blur: e.blur,
    }
}

/// States of one option in an open select list, a menu or the command palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuItem {
    Idle,
    /// Under the pointer: looks like the selected option (ADR-018).
    Hover,
    /// The current value.
    Selected,
    /// A command that cannot run now: listed, muted, no hover fill.
    Disabled,
}

impl MenuItem {
    pub const ALL: [MenuItem; 4] = [MenuItem::Idle, MenuItem::Hover, MenuItem::Selected, MenuItem::Disabled];

    pub fn name(self) -> &'static str {
        match self {
            MenuItem::Idle => "idle",
            MenuItem::Hover => "hover",
            MenuItem::Selected => "selected",
            MenuItem::Disabled => "disabled",
        }
    }
}

/// One option in an open select list or menu.
pub fn menu_item(t: &Tokens, s: MenuItem) -> Look {
    let c = &t.color;
    match s {
        MenuItem::Idle => Look::new(None, c.text_secondary, None, t.radius.md),
        MenuItem::Hover | MenuItem::Selected => Look::new(Some(c.selection_bg), c.text_primary, None, t.radius.md),
        MenuItem::Disabled => Look::new(None, c.text_muted, None, t.radius.md),
    }
}

/// Toggle (switch): a pill track and a round knob.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToggleLook {
    /// `text` is the label colour; radius makes the pill.
    pub track: Look,
    pub knob: Rgba,
    pub size: (f32, f32),
    pub knob_size: f32,
}

pub fn toggle(t: &Tokens, on: bool, disabled: bool) -> ToggleLook {
    let c = &t.color;
    let (h, w) = (t.control.toggle_height, t.control.toggle_width);
    let track = match (on, disabled) {
        (_, true) => Look::new(Some(c.surface_1), c.text_muted, line(c.border_subtle), h / 2.0),
        (true, false) => Look::new(Some(c.accent), c.text_primary, None, h / 2.0),
        (false, false) => Look::new(Some(c.surface_3), c.text_secondary, line(c.border_strong), h / 2.0),
    };
    let knob = if on && !disabled { c.text_on_accent } else { c.text_muted };
    ToggleLook { track, knob, size: (w, h), knob_size: t.control.toggle_knob }
}

/// Checkbox: the box and its check mark.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CheckLook {
    /// `text` is the label colour.
    pub look: Look,
    pub mark: Rgba,
    pub size: f32,
}

pub fn checkbox(t: &Tokens, checked: bool, disabled: bool) -> CheckLook {
    let c = &t.color;
    let r = t.radius.sm;
    let look = match (checked, disabled) {
        (_, true) => Look::new(Some(c.surface_1), c.text_muted, line(c.border_subtle), r),
        (true, false) => Look::new(Some(c.accent), c.text_primary, None, r),
        (false, false) => Look::new(Some(c.surface_3), c.text_primary, line(c.border_strong), r),
    };
    let mark = if disabled { c.text_muted } else { c.text_on_accent };
    CheckLook { look, mark, size: t.control.checkbox_size }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Active,
    Idle,
    Hover,
}

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::Active, Tab::Idle, Tab::Hover];

    pub fn name(self) -> &'static str {
        match self {
            Tab::Active => "active",
            Tab::Idle => "idle",
            Tab::Hover => "hover",
        }
    }
}

/// A tab: text over an underline. Tab bars sit on a 1 px `rule` line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabLook {
    pub text: Rgba,
    /// Underline under the active tab; None for the others.
    pub indicator: Option<Stroke>,
    pub rule: Rgba,
    pub height: f32,
}

pub fn tab(t: &Tokens, s: Tab) -> TabLook {
    let c = &t.color;
    let (text, indicator) = match s {
        Tab::Active => (c.text_primary, Some(Stroke { color: c.accent, width: t.control.tab_indicator })),
        Tab::Hover => (c.text_primary, None),
        Tab::Idle => (c.text_secondary, None),
    };
    TabLook { text, indicator, rule: c.border_subtle, height: t.control.tab_height }
}

/// Slider: a rail, filled up to a round knob.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderLook {
    pub filled: Rgba,
    pub rail: Rgba,
    pub rail_height: f32,
    pub knob: Rgba,
    pub knob_size: f32,
}

pub fn slider(t: &Tokens) -> SliderLook {
    let c = &t.color;
    SliderLook {
        filled: c.accent,
        rail: c.border_strong,
        rail_height: t.control.tab_indicator,
        knob: c.text_primary,
        knob_size: t.control.toggle_knob,
    }
}

/// Where a dragged panel tab or layer would land (issue #171): a line between tabs or rows, or a
/// see-through cover over the part of a panel body or the group it would go into.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropLook {
    pub line: Stroke,
    pub overlay: Rgba,
}

pub fn drop_target(t: &Tokens) -> DropLook {
    let c = &t.color;
    DropLook { line: Stroke { color: c.accent, width: t.control.tab_indicator }, overlay: c.focus_glow }
}

/// Tooltip: an inverted chip with the command name, then its shortcut and command id.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TooltipLook {
    /// `text` is the command name colour.
    pub look: Look,
    /// Shortcut and command id.
    pub meta: Rgba,
}

pub fn tooltip(t: &Tokens) -> TooltipLook {
    let c = &t.color;
    TooltipLook { look: Look::new(Some(c.text_primary), c.bg_app, None, t.radius.md), meta: c.text_inverse_muted }
}

/// One named colour or size of one component state, for [`catalogue`].
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Color(Rgba),
    Px(f32),
    Opacity(f32),
    None,
}

/// One component state: `name` like `button.primary.hover`, and its parts.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub parts: Vec<(&'static str, Value)>,
}

fn color_or_none(c: Option<Rgba>) -> Value {
    c.map(Value::Color).unwrap_or(Value::None)
}

fn look_parts(l: &Look) -> Vec<(&'static str, Value)> {
    let mut p = vec![("fill", color_or_none(l.fill)), ("text", Value::Color(l.text))];
    p.push(("border", color_or_none(l.border.map(|b| b.color))));
    p.push(("radius", Value::Px(l.radius)));
    if let Some(r) = l.ring {
        p.push(("ring", Value::Color(r.color)));
        p.push(("ring width", Value::Px(r.width)));
        p.push(("ring offset", Value::Px(r.offset)));
    }
    p
}

/// Like [`look_parts`], for controls whose `text` is a label beside the box, not on it.
fn label_parts(l: &Look) -> Vec<(&'static str, Value)> {
    look_parts(l).into_iter().map(|(k, v)| (if k == "text" { "label" } else { k }, v)).collect()
}

fn entry(name: String, parts: Vec<(&'static str, Value)>) -> Entry {
    Entry { name, parts }
}

/// Every shared component in every state `design-system.md` requires.
pub fn catalogue(t: &Tokens) -> Vec<Entry> {
    let mut out = Vec::new();
    for v in Variant::ALL {
        for s in State::ALL {
            out.push(entry(format!("button.{}.{}", v.name(), s.name()), look_parts(&button(t, v, s))));
        }
    }
    for s in Step::ALL {
        let l = step(t, s);
        out.push(entry(
            format!("step.{}", s.name()),
            vec![
                ("dot", Value::Color(l.dot)),
                ("dot size", Value::Px(l.dot_size)),
                ("name", Value::Color(l.name)),
                ("note", Value::Color(l.note)),
            ],
        ));
    }
    for s in Field::ALL {
        let f = field(t, s);
        let mut p = vec![("label", Value::Color(f.label))];
        p.extend(look_parts(&f.input));
        p.extend([("unit", Value::Color(f.unit)), ("note", Value::Color(f.note)), ("height", Value::Px(f.height))]);
        out.push(entry(format!("number-field.{}", s.name()), p));
    }
    for s in Row::ALL {
        let r = row(t, s);
        let mut p = look_parts(&r.look);
        p.extend([
            ("meta", Value::Color(r.meta)),
            ("thumb border", Value::Color(r.thumb_border)),
            ("thumb opacity", Value::Opacity(r.thumb_opacity)),
            ("height", Value::Px(r.height)),
        ]);
        out.push(entry(format!("layer-row.{}", s.name()), p));
    }
    let pk = picker(t);
    out.push(entry(
        "colour-picker".into(),
        vec![
            ("sv width", Value::Px(pk.sv_size.0)),
            ("sv height", Value::Px(pk.sv_size.1)),
            ("wheel size", Value::Px(pk.wheel_size)),
            ("hue width", Value::Px(pk.hue_width)),
            ("radius", Value::Px(pk.radius)),
            ("marker", Value::Color(pk.marker)),
            ("marker edge", Value::Color(pk.marker_edge)),
            ("marker size", Value::Px(pk.marker_size)),
            ("swatch border", Value::Color(pk.swatch_border.color)),
            ("swatch height", Value::Px(pk.swatch_height)),
            ("hex fill", color_or_none(pk.hex.input.fill)),
            ("hex border", color_or_none(pk.hex.input.border.map(|b| b.color))),
            ("note", Value::Color(pk.note)),
        ],
    ));
    let g = graph(t);
    out.push(entry(
        "graph-editor".into(),
        vec![
            ("width", Value::Px(g.size.0)),
            ("height", Value::Px(g.size.1)),
            ("row height", Value::Px(g.row_height)),
            ("fill", Value::Color(g.fill)),
            ("border", Value::Color(g.border)),
            ("radius", Value::Px(g.radius)),
            ("grid", Value::Color(g.grid)),
            ("histogram", Value::Color(g.histogram)),
            ("line", Value::Color(g.line.color)),
            ("line width", Value::Px(g.line.width)),
            ("handle", Value::Color(g.handle)),
            ("handle active", Value::Color(g.handle_active)),
            ("handle edge", Value::Color(g.handle_edge)),
            ("handle size", Value::Px(g.handle_size)),
        ],
    ));
    for s in Select::ALL {
        let l = select(t, s);
        let mut p = look_parts(&l.look);
        p.extend([("handle", Value::Color(l.handle)), ("height", Value::Px(l.height))]);
        out.push(entry(format!("select.{}", s.name()), p));
    }
    let pn = panel(t);
    let mut p = look_parts(&pn.look);
    p.extend([
        ("shadow", Value::Color(pn.shadow)),
        ("shadow y", Value::Px(pn.shadow_offset_y)),
        ("shadow blur", Value::Px(pn.shadow_blur)),
    ]);
    out.push(entry("panel".into(), p));
    for s in MenuItem::ALL {
        out.push(entry(format!("menu-item.{}", s.name()), look_parts(&menu_item(t, s))));
    }
    for (on, dis, n) in [(true, false, "on"), (false, false, "off"), (false, true, "disabled")] {
        let l = toggle(t, on, dis);
        let mut p = label_parts(&l.track);
        p.extend([
            ("knob", Value::Color(l.knob)),
            ("width", Value::Px(l.size.0)),
            ("height", Value::Px(l.size.1)),
            ("knob size", Value::Px(l.knob_size)),
        ]);
        out.push(entry(format!("toggle.{n}"), p));
    }
    for (on, dis, n) in [(true, false, "checked"), (false, false, "unchecked"), (false, true, "disabled")] {
        let l = checkbox(t, on, dis);
        let mut p = label_parts(&l.look);
        p.extend([("mark", Value::Color(l.mark)), ("size", Value::Px(l.size))]);
        out.push(entry(format!("checkbox.{n}"), p));
    }
    for s in Tab::ALL {
        let l = tab(t, s);
        out.push(entry(
            format!("tab.{}", s.name()),
            vec![
                ("text", Value::Color(l.text)),
                ("indicator", color_or_none(l.indicator.map(|i| i.color))),
                ("indicator width", l.indicator.map(|i| Value::Px(i.width)).unwrap_or(Value::None)),
                ("rule", Value::Color(l.rule)),
                ("height", Value::Px(l.height)),
            ],
        ));
    }
    let d = drop_target(t);
    out.push(entry(
        "drop-target".into(),
        vec![("line", Value::Color(d.line.color)), ("line width", Value::Px(d.line.width)), ("overlay", Value::Color(d.overlay))],
    ));
    let s = slider(t);
    out.push(entry(
        "slider".into(),
        vec![
            ("filled", Value::Color(s.filled)),
            ("rail", Value::Color(s.rail)),
            ("rail height", Value::Px(s.rail_height)),
            ("knob", Value::Color(s.knob)),
            ("knob size", Value::Px(s.knob_size)),
        ],
    ));
    let tt = tooltip(t);
    let mut p = look_parts(&tt.look);
    p.push(("meta", Value::Color(tt.meta)));
    out.push(entry("tooltip".into(), p));
    out
}

/// The token name(s) for a colour value: every colour token (and the float shadow colour) with
/// exactly that value.
pub fn token_names(t: &Tokens, c: Rgba) -> Vec<&'static str> {
    let mut all = t.color.named();
    all.push(("elevation.float.shadow", t.elevation.float.shadow));
    all.into_iter().filter(|(_, v)| *v == c).map(|(n, _)| n).collect()
}

/// WCAG 2.x contrast ratio between two opaque sRGB colours (1 to 21).
pub fn contrast(a: Rgba, b: Rgba) -> f32 {
    let lum = |c: Rgba| {
        let [r, g, b, _] = c.linear_f32();
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let (la, lb) = (lum(a), lum(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn show(t: &Tokens, v: &Value) -> String {
    match v {
        Value::Color(c) => {
            let names = token_names(t, *c);
            if names.is_empty() { format!("`{}` (not a token)", c.hex()) } else { format!("{} `{}`", names.join(" / "), c.hex()) }
        }
        Value::Px(p) => format!("{p} px"),
        Value::Opacity(o) => format!("{o}"),
        Value::None => "none".into(),
    }
}

/// The catalogue as a Markdown document, with token names, for review.
pub fn markdown(t: &Tokens) -> String {
    let mut s = String::from(
        "<!--\nSPDX-FileCopyrightText: 2026 Abyssinian Systems\nSPDX-License-Identifier: CC-BY-SA-4.0\n-->\n\n\
         # Shared component states\n\n\
         Generated from `assets/tokens/dark.toml` by `cargo run -p design-components --example catalogue > docs/component-states.md`. \
         Do not edit by hand: a test fails when this file and the code disagree.\n\n\
         Each row is one part of one component state, named by the token it comes from. Text contrast is the WCAG ratio of text \
         against fill (against the panel surface, `surface.1`, where the fill is none, or for a label beside the control); disabled \
         states are exempt.\n",
    );
    let mut group = String::new();
    for e in catalogue(t) {
        let g = e.name.split('.').next().unwrap_or("").to_string();
        if g != group {
            s.push_str(&format!("\n## {g}\n"));
            group = g;
        }
        s.push_str(&format!("\n### {}\n\n| Part | Value |\n| --- | --- |\n", e.name));
        for (part, v) in &e.parts {
            s.push_str(&format!("| {part} | {} |\n", show(t, v)));
        }
        if let Some(ratio) = text_contrast(t, &e) {
            s.push_str(&format!("| text contrast | {ratio:.1}:1 |\n"));
        }
    }
    s
}

/// Contrast of an entry's `text` against its `fill` (or `surface.1` when unfilled), or of its
/// `label` (beside the control) against `surface.1`.
pub fn text_contrast(t: &Tokens, e: &Entry) -> Option<f32> {
    let get = |k: &str| e.parts.iter().find(|(n, _)| *n == k).map(|(_, v)| v);
    if let Some(Value::Color(label)) = get("label") {
        return Some(contrast(*label, t.color.surface_1));
    }
    let Some(Value::Color(text)) = get("text") else { return None };
    let fill = match get("fill") {
        Some(Value::Color(f)) => *f,
        _ => t.color.surface_1,
    };
    Some(contrast(*text, fill))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DARK: &str = include_str!("../../../assets/tokens/dark.toml");

    fn tokens() -> Tokens {
        Tokens::parse(DARK).unwrap()
    }

    #[test]
    fn every_colour_is_a_token() {
        let t = tokens();
        for e in catalogue(&t) {
            for (part, v) in &e.parts {
                if let Value::Color(c) = v {
                    assert!(!token_names(&t, *c).is_empty(), "{}.{part} = {} is not a colour token", e.name, c.hex());
                }
            }
        }
    }

    #[test]
    fn covers_every_required_state() {
        // docs/design-system.md, "Shared components and required states".
        let names: Vec<String> = catalogue(&tokens()).into_iter().map(|e| e.name).collect();
        let want = [
            "button.primary.default",
            "button.secondary.focus",
            "button.ghost.disabled",
            "step.pending",
            "step.planned",
            "step.running",
            "step.waiting",
            "step.complete",
            "step.cached",
            "step.failed",
            "number-field.default",
            "number-field.focused",
            "number-field.invalid",
            "layer-row.default",
            "layer-row.hover",
            "layer-row.selected",
            "layer-row.hidden",
            "colour-picker",
            "graph-editor",
            "select.closed",
            "select.hover",
            "select.open",
            "menu-item.idle",
            "menu-item.hover",
            "menu-item.selected",
            "menu-item.disabled",
            "toggle.on",
            "toggle.off",
            "toggle.disabled",
            "checkbox.checked",
            "checkbox.unchecked",
            "checkbox.disabled",
            "tab.active",
            "tab.idle",
            "tab.hover",
            "tooltip",
        ];
        for w in want {
            assert!(names.iter().any(|n| n == w), "missing {w}");
        }
        assert_eq!(names.iter().filter(|n| n.starts_with("button.")).count(), 15);
    }

    #[test]
    fn states_are_distinct() {
        let t = tokens();
        for v in Variant::ALL {
            let looks: Vec<Look> = State::ALL.iter().map(|s| button(&t, v, *s)).collect();
            for i in 0..looks.len() {
                for j in i + 1..looks.len() {
                    assert_ne!(looks[i], looks[j], "{} {} and {} look the same", v.name(), State::ALL[i].name(), State::ALL[j].name());
                }
            }
            assert!(button(&t, v, State::Focus).ring.is_some());
        }
        assert_ne!(field(&t, Field::Default), field(&t, Field::Invalid));
        assert!(field(&t, Field::Focused).input.ring.is_some());
    }

    #[test]
    fn matches_the_canvas() {
        // Spot checks against the "Shared components and states" board.
        let t = tokens();
        let hex = |c: Rgba| c.hex();
        assert_eq!(hex(button(&t, Variant::Primary, State::Hover).fill.unwrap()), "#79AEFF");
        assert_eq!(hex(button(&t, Variant::Secondary, State::Hover).border.unwrap().color), "#4A5059");
        assert_eq!(hex(button(&t, Variant::Secondary, State::Disabled).fill.unwrap()), "#1A1C20");
        assert_eq!(hex(button(&t, Variant::Ghost, State::Pressed).fill.unwrap()), "#22252A");
        assert_eq!(hex(field(&t, Field::Focused).input.ring.unwrap().color), "#5B9BFF59");
        assert_eq!(row(&t, Row::Hidden).thumb_opacity, 0.4);
        assert_eq!(hex(tooltip(&t).meta), "#4A4F57");
    }

    #[test]
    fn confirmed_states_hold() {
        // ADR-018: the states the board did not show at first, confirmed by the owner and now on it.
        let t = tokens();
        let c = &t.color;
        assert_eq!(select(&t, Select::Hover).look.border.unwrap().color, c.border_hover);
        let off = checkbox(&t, false, false).look;
        assert_eq!((off.fill, off.border.unwrap().color), (Some(c.surface_3), c.border_strong));
        for l in [checkbox(&t, false, true).look, toggle(&t, false, true).track] {
            assert_eq!((l.fill, l.border.unwrap().color, l.text), (Some(c.surface_1), c.border_subtle, c.text_muted));
        }
        assert_eq!(checkbox(&t, true, false).look.radius, t.radius.sm);
        let hover = tab(&t, Tab::Hover);
        assert_eq!((hover.text, hover.indicator), (c.text_primary, None));
        assert_eq!(menu_item(&t, MenuItem::Hover), menu_item(&t, MenuItem::Selected));
        assert_eq!(menu_item(&t, MenuItem::Hover).fill, Some(c.selection_bg));
        let off = menu_item(&t, MenuItem::Disabled);
        assert_eq!((off.fill, off.text), (None, c.text_muted));
    }

    #[test]
    fn enabled_text_meets_contrast() {
        // WCAG AA for small text: 4.5:1. Disabled states are exempt.
        let t = tokens();
        for e in catalogue(&t) {
            if e.name.ends_with("disabled") || e.name.ends_with("hidden") {
                continue;
            }
            if let Some(r) = text_contrast(&t, &e) {
                assert!(r >= 4.5, "{}: text contrast {r:.2}:1", e.name);
            }
        }
    }

    #[test]
    fn contrast_known_values() {
        let w = Rgba::parse("#FFFFFF").unwrap();
        let b = Rgba::parse("#000000").unwrap();
        assert!((contrast(w, b) - 21.0).abs() < 0.01);
        assert!((contrast(w, w) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn committed_doc_is_current() {
        let doc = include_str!("../../../docs/component-states.md");
        assert!(
            doc == markdown(&tokens()),
            "docs/component-states.md is stale: run `cargo run -p design-components --example catalogue > docs/component-states.md`"
        );
    }
}
