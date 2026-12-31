// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Brush panel: every setting and choice of the brush in hand, what drives its settings, and the
//! symmetry of strokes. Every change is a `brush.*` command. Only what is not finished yet lives here:
//! a slider on its way, a number being typed, a drag on the picker or on a curve.
//!
//! A command that sets several things at once gets all of them, so changing one keeps the others.

use super::steps::region;
use super::{App, Message, colour};
use abyss_hadal_core::{Invocation, Value};
use brush_model::{Brush, Drive, Grain, Input, Join, Joined, MAX_SECTORS, Mode, SecondTip, Setting, Symmetry, text};
use colour_widgets as cw;
use design_components as dc;
use design_tokens::Rgba;
use iced::widget::{Space, button, column, container, mouse_area, pick_list, row, scrollable, slider, text_input, toggler};
use iced::{Alignment, Border, Element, Length, Task};
use std::path::PathBuf;

/// A number the panel shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Num {
    Setting(Setting),
    SecondSize,
    SecondAngle,
    SecondScatter,
    GrainScale,
    Smoothing,
    String,
    TaperIn,
    TaperOut,
    TaperSize,
    TaperOpacity,
    CenterX,
    CenterY,
    Sectors,
    MirrorAngle,
    /// Of a drive.
    Span(Setting, Input),
}

struct NumInfo {
    label: &'static str,
    command: &'static str,
    min: f32,
    max: f32,
    whole: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Picture {
    Tip,
    Second,
    Grain,
}

/// A group of settings that folds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Section {
    Paint,
    Tip,
    SecondTip,
    Grain,
    Colour,
    Wet,
    Stroke,
    Symmetry,
}

impl Section {
    const ALL: [Section; 8] = [
        Section::Paint,
        Section::Tip,
        Section::SecondTip,
        Section::Grain,
        Section::Colour,
        Section::Wet,
        Section::Stroke,
        Section::Symmetry,
    ];

    fn title(self) -> &'static str {
        match self {
            Section::Paint => "Paint",
            Section::Tip => "Tip",
            Section::SecondTip => "Second tip",
            Section::Grain => "Grain",
            Section::Colour => "Colour changes",
            Section::Wet => "Wet paint",
            Section::Stroke => "Smoothing and tapers",
            Section::Symmetry => "Symmetry",
        }
    }

    fn numbers(self) -> Vec<Num> {
        use Setting as S;
        let settings = |all: &[Setting]| all.iter().copied().map(Num::Setting).collect::<Vec<_>>();
        match self {
            Section::Paint => vec![],
            Section::Tip => {
                settings(&[S::Size, S::Opacity, S::Flow, S::Hardness, S::Spacing, S::Roundness, S::Angle, S::Scatter, S::Count])
            }
            Section::SecondTip => [settings(&[S::Second]), vec![Num::SecondSize, Num::SecondAngle, Num::SecondScatter]].concat(),
            Section::Grain => [settings(&[S::Grain]), vec![Num::GrainScale]].concat(),
            Section::Colour => settings(&[S::ColorMix, S::Hue, S::Saturation, S::Brightness]),
            Section::Wet => settings(&[S::Smudge, S::Drag, S::Load, S::Thinning]),
            Section::Stroke => vec![Num::Smoothing, Num::String, Num::TaperIn, Num::TaperOut, Num::TaperSize, Num::TaperOpacity],
            Section::Symmetry => vec![Num::Sectors, Num::MirrorAngle, Num::CenterX, Num::CenterY],
        }
    }
}

pub struct Panel {
    /// The sections that show what is in them.
    open: Vec<Section>,
    /// Where a slider is until it is let go, and its number runs. Any other command drops it.
    pub sliding: Option<(Num, f32)>,
    typing: Option<(Num, String)>,
    /// The picker shows the second colour, not the paint.
    second: bool,
    picker: cw::Picker,
    /// The picker's colour as text, or what is typed.
    hex: String,
    /// The setting whose drives show, and which of them has its curve on the graph.
    driven: Option<(Setting, Option<Input>)>,
    curve: cw::CurveEditor,
    /// The brush when last looked at ([`follow`]).
    seen: Brush,
}

impl Default for Panel {
    fn default() -> Panel {
        Panel {
            open: vec![Section::Paint, Section::Tip],
            sliding: None,
            typing: None,
            second: false,
            picker: cw::Picker::new(cw::Space::srgb(), [0.0; 3]),
            hex: "#000000".into(),
            driven: None,
            curve: cw::CurveEditor::default(),
            seen: Brush::default(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Msg {
    Fold(Section),
    /// Where along its slider a number is, 0 to 1.
    Slide(Num, f32),
    /// The slider was let go, or the pointer left it after a key or the wheel moved it.
    SlideDone,
    Type(Num, String),
    TypeDone,
    /// The picker shows the second colour (true) or the paint.
    Second(bool),
    Pick(cw::Input),
    Hex(String),
    HexDone,
    /// Show or hide a setting's drives.
    Drives(Setting),
    /// Put this drive's curve on the graph.
    Drive(Input),
    /// Let an input drive the open setting.
    Add(Input),
    Curve(cw::Input),
    /// Take the selected point off the curve.
    RemovePoint,
    /// Ask for an image file.
    Choose(Picture),
    Chosen(Picture, Option<PathBuf>),
}

/// `stroke_random` as "Stroke random".
fn words(name: &str) -> String {
    let name = name.replace('_', " ");
    format!("{}{}", name[..1].to_uppercase(), &name[1..])
}

/// A mode, a join or an input in a list.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Named<T>(T, &'static str);

impl<T> std::fmt::Display for Named<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&words(self.1))
    }
}

/// With the inputs that only a pen has marked: a mouse does not vary them.
fn input_name(i: Input) -> &'static str {
    match i {
        Input::Pressure => "pressure (pen, beta)",
        Input::Tilt => "tilt (pen, beta)",
        Input::TiltDirection => "tilt direction (pen, beta)",
        Input::Rotation => "rotation (pen, beta)",
        _ => i.name(),
    }
}

/// Through text: 0.1 as `f32` is a little more than 0.1 as `f64`, which a range would refuse.
fn float(v: f32) -> Value {
    Value::Float(v.to_string().parse().expect("a number"))
}

fn words_arg(s: &str) -> Value {
    Value::Text(s.into())
}

fn second_tip(s: &SecondTip) -> Invocation {
    Invocation::new("brush.second_tip")
        .arg("image", words_arg(s.image.as_deref().unwrap_or_default()))
        .arg("size", float(s.size))
        .arg("angle", float(s.angle))
        .arg("scatter", float(s.scatter))
        .arg("join", words_arg(s.join.name()))
}

fn grain(g: &Grain) -> Invocation {
    Invocation::new("brush.grain_image")
        .arg("image", words_arg(&g.image))
        .arg("scale", float(g.scale))
        .arg("join", words_arg(g.join.name()))
        .arg("moves", Value::Bool(g.moves))
}

fn smoothing(b: &Brush) -> Invocation {
    Invocation::new("brush.smoothing").arg("amount", float(b.smoothing)).arg("string", float(b.string))
}

fn taper(b: &Brush) -> Invocation {
    Invocation::new("brush.taper")
        .arg("start", float(b.taper_in))
        .arg("end", float(b.taper_out))
        .arg("size", float(b.taper_size))
        .arg("opacity", float(b.taper_opacity))
}

fn symmetry(s: &Symmetry) -> Invocation {
    Invocation::new("brush.symmetry")
        .arg("x", float(s.center[0]))
        .arg("y", float(s.center[1]))
        .arg("sectors", Value::Int(s.sectors.into()))
        .arg("mirrored", Value::Bool(s.mirrored))
        .arg("angle", float(s.angle))
}

fn drive(d: &Drive) -> Invocation {
    Invocation::new("brush.drive")
        .arg("setting", words_arg(d.setting.info().name))
        .arg("input", words_arg(d.input.name()))
        .arg("curve", words_arg(&text::write_curve(&d.curve)))
        .arg("span", float(d.span))
}

fn find(b: &Brush, setting: Setting, input: Input) -> Option<&Drive> {
    b.drives.iter().find(|d| (d.setting, d.input) == (setting, input))
}

impl Num {
    fn info(self) -> NumInfo {
        let of = |label, command, min, max| NumInfo { label, command, min, max, whole: false };
        match self {
            Num::Setting(s) => {
                let i = s.info();
                NumInfo { whole: s == Setting::Count, ..of(i.title.trim_start_matches("Brush "), i.command, i.min, i.max) }
            }
            Num::SecondSize => of("Size", "brush.second_tip", 0.01, 10.0),
            Num::SecondAngle => of("Angle, turns", "brush.second_tip", -1.0, 1.0),
            Num::SecondScatter => of("Scatter", "brush.second_tip", 0.0, 5.0),
            Num::GrainScale => of("Scale", "brush.grain_image", 0.05, 50.0),
            Num::Smoothing => of("Smoothing", "brush.smoothing", 0.0, 1.0),
            Num::String => of("String, px", "brush.smoothing", 0.0, 1000.0),
            Num::TaperIn => of("Taper in, px", "brush.taper", 0.0, 10_000.0),
            Num::TaperOut => of("Taper out, px", "brush.taper", 0.0, 10_000.0),
            Num::TaperSize => of("Taper size", "brush.taper", 0.0, 1.0),
            Num::TaperOpacity => of("Taper opacity", "brush.taper", 0.0, 1.0),
            Num::CenterX => of("Centre x, px", "brush.symmetry", -brush_model::MAX_POSITION, brush_model::MAX_POSITION),
            Num::CenterY => of("Centre y, px", "brush.symmetry", -brush_model::MAX_POSITION, brush_model::MAX_POSITION),
            Num::Sectors => NumInfo { whole: true, ..of("Sectors", "brush.symmetry", 1.0, MAX_SECTORS as f32) },
            Num::MirrorAngle => of("Mirror angle, turns", "brush.symmetry", -1.0, 1.0),
            Num::Span(_, input) => {
                let label = match input {
                    Input::Speed => "Full at, px/s",
                    Input::Time => "Full at, ms",
                    _ => "Full at, px",
                };
                of(label, "brush.drive", 1.0, 1e6)
            }
        }
    }

    /// `None` if the brush has no part with this number now.
    fn get(self, b: &Brush, s: &Symmetry) -> Option<f32> {
        let second = b.second_tip.as_ref();
        Some(match self {
            Num::Setting(s) => b.get(s),
            Num::SecondSize => second?.size,
            Num::SecondAngle => second?.angle,
            Num::SecondScatter => second?.scatter,
            Num::GrainScale => b.grain.as_ref()?.scale,
            Num::Smoothing => b.smoothing,
            Num::String => b.string,
            Num::TaperIn => b.taper_in,
            Num::TaperOut => b.taper_out,
            Num::TaperSize => b.taper_size,
            Num::TaperOpacity => b.taper_opacity,
            Num::CenterX => s.center[0],
            Num::CenterY => s.center[1],
            Num::Sectors => s.sectors as f32,
            Num::MirrorAngle => s.angle,
            Num::Span(setting, input) => find(b, setting, input)?.span,
        })
    }

    /// The command that makes it `v`, which is in range.
    fn set(self, b: &Brush, s: &Symmetry, v: f32) -> Option<Invocation> {
        let mut b = b.clone();
        let mut s = *s;
        match self {
            Num::Setting(s) => return Some(Invocation::new(s.info().command).arg("value", float(v))),
            Num::SecondSize => b.second_tip.as_mut()?.size = v,
            Num::SecondAngle => b.second_tip.as_mut()?.angle = v,
            Num::SecondScatter => b.second_tip.as_mut()?.scatter = v,
            Num::GrainScale => b.grain.as_mut()?.scale = v,
            Num::Smoothing => b.smoothing = v,
            Num::String => b.string = v,
            Num::TaperIn => b.taper_in = v,
            Num::TaperOut => b.taper_out = v,
            Num::TaperSize => b.taper_size = v,
            Num::TaperOpacity => b.taper_opacity = v,
            Num::CenterX => s.center[0] = v,
            Num::CenterY => s.center[1] = v,
            Num::Sectors => s.sectors = v as u32,
            Num::MirrorAngle => s.angle = v,
            Num::Span(setting, input) => return Some(drive(&Drive { span: v, ..find(&b, setting, input)?.clone() })),
        }
        Some(match self.info().command {
            "brush.second_tip" => second_tip(b.second_tip.as_ref()?),
            "brush.grain_image" => grain(b.grain.as_ref()?),
            "brush.smoothing" => smoothing(&b),
            "brush.taper" => taper(&b),
            _ => symmetry(&s),
        })
    }

    /// The number `at` of the way along its slider, to three digits: small numbers get as much of the
    /// slider as large ones where the range is wide.
    fn at(self, at: f32) -> f32 {
        let NumInfo { min, max, whole, .. } = self.info();
        let v = match Scale::of(min, max) {
            Scale::Even => min + (max - min) * at,
            Scale::Log => min * (max / min).powf(at),
            Scale::Cubed => max * at.powi(3),
        };
        let v = if whole { v.round() } else { format!("{v:.2e}").parse().unwrap_or(v) };
        v.clamp(min, max)
    }

    /// The reverse of [`Num::at`].
    fn along(self, v: f32) -> f32 {
        let NumInfo { min, max, .. } = self.info();
        let at = match Scale::of(min, max) {
            Scale::Even => (v - min) / (max - min),
            Scale::Log => (v / min).ln() / (max / min).ln(),
            Scale::Cubed => (v / max).cbrt(),
        };
        at.clamp(0.0, 1.0)
    }

    /// What was typed, if it is a number in range.
    fn parse(self, typed: &str) -> Option<f32> {
        let NumInfo { min, max, whole, .. } = self.info();
        let v: f32 = typed.trim().parse().ok()?;
        (v >= min && v <= max && (!whole || v.fract() == 0.0)).then_some(v)
    }
}

enum Scale {
    Even,
    Log,
    Cubed,
}

impl Scale {
    fn of(min: f32, max: f32) -> Scale {
        match min {
            0.0 if max >= 1000.0 => Scale::Cubed,
            m if m > 0.0 && max / m >= 500.0 => Scale::Log,
            _ => Scale::Even,
        }
    }
}

/// The least distance the curve editor keeps between two points.
const GAP: f32 = 1.0 / 255.0;

/// Whether the graph goes from -1 to 1 instead of from 0 to 1.
fn signed(d: &Drive) -> bool {
    d.setting.info().joined == Joined::Added || d.curve.0.iter().any(|p| p[1] < 0.0)
}

/// A drive's curve for the editor, which needs two points or more, each to the right of the last.
fn to_graph(d: &Drive) -> cw::Curve {
    let up = |y: f32| if signed(d) { (y + 1.0) / 2.0 } else { y };
    let mut points: Vec<_> = d.curve.0.iter().map(|[x, y]| [*x, up(*y)]).collect();
    if let [[_, y]] = points[..] {
        points = vec![[0.0, y], [1.0, y]];
    }
    for i in 1..points.len() {
        points[i][0] = points[i][0].max(points[i - 1][0] + GAP);
    }
    let mut most = 1.0;
    for p in points.iter_mut().rev() {
        p[0] = p[0].min(most);
        most = p[0] - GAP;
    }
    cw::Curve::straight(points).unwrap_or_default()
}

fn from_graph(d: &Drive, curve: &cw::Curve) -> brush_model::Curve {
    // To four digits, as people write them.
    let tidy = |v: f32| (v * 1e4).round() / 1e4;
    let down = |y: f32| if signed(d) { y * 2.0 - 1.0 } else { y };
    brush_model::Curve(curve.points().iter().map(|[x, y]| [tidy(*x), tidy(down(*y))]).collect())
}

/// The drive whose curve is on the graph.
fn shown(app: &App) -> Option<&Drive> {
    let (setting, input) = app.brush.driven?;
    let b = app.shell.brush();
    input.and_then(|i| find(b, setting, i)).or_else(|| b.drives.iter().find(|d| d.setting == setting))
}

fn chosen_colour(app: &App) -> [u8; 3] {
    let b = app.shell.brush();
    let rgb = if app.brush.second { b.second_color } else { b.color };
    rgb.map(|v| (v * 255.0).round() as u8)
}

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

fn show_colour(app: &mut App) {
    if !app.brush.picker.dragging() {
        let rgb = chosen_colour(app);
        app.brush.picker.set_rgb8(rgb);
        app.brush.hex = hex(rgb);
    }
}

/// Puts the drive's curve on the graph, unless it is there already: the same points keep the selected
/// one selected.
fn show_curve(app: &mut App) {
    let Some(d) = shown(app) else { return };
    let curve = to_graph(d);
    if from_graph(d, app.brush.curve.curve()) != from_graph(d, &curve) {
        app.brush.curve.set_curve(curve);
    }
}

/// Shows what a command did to the brush.
pub fn follow(app: &mut App) {
    app.brush.sliding = None;
    if app.brush.seen == *app.shell.brush() {
        return;
    }
    app.brush.seen = app.shell.brush().clone();
    show_colour(app);
    show_curve(app);
}

fn graph(app: &App) -> cw::Rect {
    let g = dc::graph(&app.look.t);
    // Room for a handle on the edge.
    let margin = g.handle_size / 2.0 + 1.0;
    cw::Rect::new(margin, margin, g.size.0, g.size.1)
}

/// Runs the command that makes `n` be `v`, if it is not.
fn set(app: &mut App, n: Num, v: f32) -> Task<Message> {
    let (b, s) = (app.shell.brush(), app.shell.symmetry());
    match n.get(b, s).filter(|now| *now != v).and_then(|_| n.set(b, s, v)) {
        Some(inv) => app.run(inv),
        None => Task::none(),
    }
}

fn set_colour(app: &mut App, rgb: [u8; 3]) -> Task<Message> {
    if chosen_colour(app) == rgb {
        return Task::none();
    }
    let id = if app.brush.second { "brush.second_color" } else { "brush.color" };
    app.run(Invocation::new(id).arg("color", Value::Text(hex(rgb))))
}

fn edit_curve(app: &mut App, input: cw::Input) -> Task<Message> {
    let at = graph(app);
    if app.brush.curve.input(input, at) != Some(cw::Change::Done) {
        return Task::none();
    }
    let Some(d) = shown(app) else { return Task::none() };
    let curve = from_graph(d, app.brush.curve.curve());
    // One with its points on top of each other is drawn a little apart: that is no change.
    if curve == from_graph(d, &to_graph(d)) {
        return Task::none();
    }
    let inv = drive(&Drive { curve, ..d.clone() });
    app.run(inv)
}

fn image(b: &Brush, which: Picture, path: &str) -> Option<Invocation> {
    let path = path.to_string();
    Some(match which {
        Picture::Tip => Invocation::new("brush.tip").arg("image", Value::Text(path)),
        Picture::Second => second_tip(&SecondTip { image: Some(path), ..b.second_tip.clone()? }),
        Picture::Grain => {
            let new = Grain { image: String::new(), scale: 1.0, join: Join::Multiply, moves: false };
            grain(&Grain { image: path, ..b.grain.clone().unwrap_or(new) })
        }
    })
}

fn choose(which: Picture) -> Task<Message> {
    // macOS has no dialogs outside a running app: rfd panics as soon as it is asked for one.
    if cfg!(test) {
        return Task::none();
    }
    let dialog = rfd::AsyncFileDialog::new().add_filter("Image", &["png", "jpg", "jpeg", "tif", "tiff", "webp"]);
    Task::perform(dialog.pick_file(), move |h| Message::Brush(Msg::Chosen(which, h.map(|h| h.path().to_path_buf()))))
}

pub fn update(app: &mut App, m: Msg) -> Task<Message> {
    let p = &mut app.brush;
    match m {
        Msg::Fold(s) => match p.open.iter().position(|o| *o == s) {
            Some(i) => drop(p.open.remove(i)),
            None => p.open.push(s),
        },
        Msg::Slide(n, at) => {
            p.sliding = Some((n, n.at(at)));
            p.typing = None;
        }
        Msg::SlideDone => {
            if let Some((n, v)) = p.sliding.take() {
                return set(app, n, v);
            }
        }
        Msg::Type(n, s) => p.typing = Some((n, s)),
        Msg::TypeDone => {
            // One out of range stays, marked, to be put right.
            if let Some((n, v)) = p.typing.as_ref().and_then(|(n, s)| Some((*n, n.parse(s)?))) {
                p.typing = None;
                return set(app, n, v);
            }
        }
        Msg::Second(second) => {
            p.second = second;
            show_colour(app);
        }
        Msg::Pick(input) => {
            let layout = colour::picker_layout(&app.look);
            let Some(change) = p.picker.input(input, &layout) else { return Task::none() };
            let rgb = p.picker.rgb8();
            p.hex = hex(rgb);
            if change == cw::Change::Done {
                return set_colour(app, rgb);
            }
        }
        Msg::Hex(s) => {
            if let Some(c) = Rgba::parse(&s) {
                p.picker.set_rgb8([c.r, c.g, c.b]);
            }
            p.hex = s;
        }
        Msg::HexDone => {
            if let Some(c) = Rgba::parse(&p.hex) {
                return set_colour(app, [c.r, c.g, c.b]);
            }
        }
        Msg::Drives(s) => {
            p.driven = if p.driven.is_some_and(|(open, _)| open == s) { None } else { Some((s, None)) };
            show_curve(app);
        }
        Msg::Drive(input) => {
            if let Some((_, shown)) = &mut p.driven {
                *shown = Some(input);
            }
            show_curve(app);
        }
        Msg::Add(input) => {
            if let Some((setting, shown)) = &mut p.driven {
                *shown = Some(input);
                let new = Drive { setting: *setting, input, span: 1000.0, curve: brush_model::Curve::rising() };
                return app.run(drive(&new));
            }
        }
        Msg::Curve(input) => return edit_curve(app, input),
        Msg::RemovePoint => return edit_curve(app, cw::Input::Key { key: cw::Key::Delete, coarse: false }),
        Msg::Choose(which) => return choose(which),
        Msg::Chosen(which, path) => {
            if let Some(inv) = path.and_then(|path| image(app.shell.brush(), which, &path.display().to_string())) {
                return app.run(inv);
            }
        }
    }
    Task::none()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let s = &l.t.space;
    let b = app.shell.brush();
    let head = row![
        list(app, "brush.mode", Mode::ALL.map(|m| Named(m, m.name())).to_vec(), Some(Named(b.mode, b.mode.name())), "Mode", |m| {
            Message::Run(Invocation::new("brush.mode").arg("mode", words_arg(m.1)))
        }),
        press(app, "Reset", "brush.reset", Some(Message::Run(Invocation::new("brush.reset")))),
    ]
    .spacing(s.s3)
    .align_y(Alignment::Center);
    let mut all = column![head].spacing(s.s3).padding(s.s5);
    for section in Section::ALL {
        let open = app.brush.open.contains(&section);
        let title = row![app.label(if open { "▾" } else { "▸" }, &l.t.type_.ui), app.label(section.title(), &l.t.type_.heading)];
        all = all.push(
            button(title.spacing(s.s3))
                .width(Length::Fill)
                .padding([s.s2, 0.0])
                .style(l.ghost())
                .on_press(Message::Brush(Msg::Fold(section))),
        );
        if open {
            all = all.push(body(app, section));
        }
    }
    scrollable(all).height(Length::Fill).into()
}

fn body(app: &App, section: Section) -> Element<'_, Message> {
    let l = &app.look;
    let s = &l.t.space;
    let (b, sym) = (app.shell.brush(), app.shell.symmetry());
    let mut all = column![].spacing(s.s3);
    match section {
        Section::Paint => all = all.push(paint(app)),
        Section::Tip => all = all.push(picture(app, Picture::Tip, b.tip.as_deref(), "Round tip")),
        Section::SecondTip => {
            let on = b.second_tip.is_some();
            all = all.push(switch(app, "Second tip", "brush.second_tip", on, |on| {
                if on { second_tip(&SecondTip::default()) } else { Invocation::new("brush.second_tip").arg("on", Value::Bool(false)) }
            }));
            if let Some(tip) = &b.second_tip {
                all = all.push(picture(app, Picture::Second, tip.image.as_deref(), "Round tip")).push(join(app, &Join::ALL, tip.join, {
                    let tip = tip.clone();
                    move |join| second_tip(&SecondTip { join, ..tip.clone() })
                }));
            }
        }
        Section::Grain => {
            all = all.push(picture(app, Picture::Grain, b.grain.as_ref().map(|g| &g.image[..]), "No grain"));
            if let Some(g) = &b.grain {
                let (joined, moving) = (g.clone(), g.clone());
                // A grain cannot lighten.
                all = all.push(join(app, &Join::ALL[..3], g.join, move |join| grain(&Grain { join, ..joined.clone() }))).push(switch(
                    app,
                    "Moves with the brush",
                    "brush.grain_image",
                    g.moves,
                    move |moves| grain(&Grain { moves, ..moving.clone() }),
                ));
            }
        }
        Section::Symmetry => {
            let now = *sym;
            let middle = app.shell.active_doc().and_then(|d| d.image()).map(|i| {
                let [w, h] = i.size();
                Message::Run(symmetry(&Symmetry { center: [w as f32 / 2.0, h as f32 / 2.0], ..now }))
            });
            all = all.push(
                row![
                    container(switch(app, "Mirrored", "brush.symmetry", now.mirrored, move |mirrored| {
                        symmetry(&Symmetry { mirrored, ..now })
                    }))
                    .width(Length::Fill),
                    press(app, "Centre on canvas", "brush.symmetry", middle),
                ]
                .align_y(Alignment::Center),
            );
        }
        Section::Colour | Section::Wet | Section::Stroke => {}
    }
    for n in section.numbers() {
        let Some(v) = n.get(b, sym) else { continue };
        // How much a part counts says nothing without the part.
        if (n == Num::Setting(Setting::Second) && b.second_tip.is_none()) || (n == Num::Setting(Setting::Grain) && b.grain.is_none()) {
            continue;
        }
        all = all.push(number(app, n, v));
        if let Num::Setting(setting) = n
            && app.brush.driven.is_some_and(|(open, _)| open == setting)
        {
            all = all.push(drives(app, setting));
        }
    }
    all.into()
}

fn press<'a>(app: &App, label: &'static str, id: &'static str, msg: Option<Message>) -> Element<'a, Message> {
    let l = &app.look;
    let s = &l.t.space;
    app.tip(button(app.label(label, &l.t.type_.ui)).padding([s.s2, s.s3]).style(l.secondary()).on_press_maybe(msg), id)
}

fn switch<'a>(app: &App, label: &'static str, id: &'static str, on: bool, to: impl Fn(bool) -> Invocation + 'a) -> Element<'a, Message> {
    let l = &app.look;
    let t = toggler(on)
        .label(label)
        .size(l.t.control.toggle_height)
        .text_size(l.t.type_.ui.size)
        .spacing(l.t.space.s3)
        .style(l.toggler())
        .on_toggle(move |on| Message::Run(to(on)));
    app.tip(container(t).id(region(label)), id)
}

fn list<'a, T: Clone + PartialEq + 'a>(
    app: &App,
    id: &'static str,
    all: Vec<Named<T>>,
    now: Option<Named<T>>,
    placeholder: &'static str,
    to: impl Fn(Named<T>) -> Message + 'a,
) -> Element<'a, Message> {
    let l = &app.look;
    let s = &l.t.space;
    let p = pick_list(all, now, to)
        .placeholder(placeholder)
        .text_size(l.t.type_.ui.size)
        .padding([s.s2, s.s3])
        .width(Length::Fill)
        .style(l.pick_list())
        .menu_style(l.pick_menu());
    app.tip(container(p).id(region(placeholder)), id)
}

fn join<'a>(app: &App, all: &[Join], now: Join, to: impl Fn(Join) -> Invocation + 'a) -> Element<'a, Message> {
    let id = if all.len() == Join::ALL.len() { "brush.second_tip" } else { "brush.grain_image" };
    let named = |j: Join| Named(j, j.name());
    let pick = list(app, id, all.iter().copied().map(named).collect(), Some(named(now)), "Join", move |j| Message::Run(to(j.0)));
    line(app, "Join", pick)
}

/// A label with a control beside it.
fn line<'a>(app: &App, label: &'static str, control: Element<'a, Message>) -> Element<'a, Message> {
    let l = &app.look;
    row![
        container(app.label(label, &l.t.type_.ui).color(l.text_secondary)).width(Length::FillPortion(2)),
        container(control).width(Length::FillPortion(3))
    ]
    .spacing(l.t.space.s3)
    .align_y(Alignment::Center)
    .into()
}

fn picture<'a>(app: &App, which: Picture, path: Option<&str>, none: &'static str) -> Element<'a, Message> {
    let l = &app.look;
    let (id, clear) = match which {
        Picture::Tip => ("brush.tip", Invocation::new("brush.tip")),
        Picture::Second => {
            let tip = app.shell.brush().second_tip.clone().map(|t| SecondTip { image: None, ..t });
            ("brush.second_tip", tip.as_ref().map_or_else(|| Invocation::new("brush.second_tip"), second_tip))
        }
        Picture::Grain => ("brush.grain_image", Invocation::new("brush.grain_image")),
    };
    let name = path.map(|p| std::path::Path::new(p).file_name().map_or(p.into(), |n| n.to_string_lossy().into_owned()));
    let colour = if name.is_some() { l.text } else { l.text_muted };
    let name = app.label(name.unwrap_or_else(|| none.into()), &l.t.type_.ui).color(colour).wrapping(iced::widget::text::Wrapping::None);
    row![
        container(name).width(Length::Fill).clip(true),
        press(app, "Choose image", id, Some(Message::Brush(Msg::Choose(which)))),
        press(app, "Remove image", id, path.map(|_| Message::Run(clear))),
    ]
    .spacing(l.t.space.s3)
    .align_y(Alignment::Center)
    .into()
}

const COVERS: &str = "Opaque paint covers what is under it. To see colours mix, lower Opacity or raise Smudge.";

fn paint(app: &App) -> Element<'_, Message> {
    let l = &app.look;
    let s = &l.t.space;
    let ty = &l.t.type_;
    let b = app.shell.brush();
    let choice = |label: &'static str, id: &'static str, [r, g, b]: [f32; 3], second: bool| {
        let line = l.border_strong;
        let radius = l.t.radius.sm;
        let swatch = container(Space::new()).width(s.s5).height(s.s5).style(move |_| container::Style {
            background: Some(iced::Color { r, g, b, a: 1.0 }.into()),
            border: Border { color: line, width: 1.0, radius: radius.into() },
            ..Default::default()
        });
        let pick = button(row![swatch, app.label(label, &ty.ui)].spacing(s.s3).align_y(Alignment::Center))
            .padding([s.s2, s.s3])
            .style(l.menu_button(app.brush.second == second))
            .on_press(Message::Brush(Msg::Second(second)));
        app.tip(pick, id)
    };
    let set = if app.brush.second { "brush.second_color" } else { "brush.color" };
    let field = text_input("RRGGBB", &app.brush.hex)
        .on_input(|t| Message::Brush(Msg::Hex(t)))
        .on_submit(Message::Brush(Msg::HexDone))
        .size(ty.mono.size)
        .font(l.font(&ty.mono))
        .padding(s.s2)
        .width(s.s8 * 2.0)
        .style(l.field(Rgba::parse(&app.brush.hex).is_none()));
    let mut all = column![
        row![choice("Colour", "brush.color", b.color, false), choice("Second colour", "brush.second_color", b.second_color, true)]
            .spacing(s.s2),
        colour::picker(l, &app.brush.picker, &colour::picker_layout(l), Some(Box::new(|i| Message::Brush(Msg::Pick(i))))),
        app.tip(field, set),
        switch(app, "Mix like paint", "brush.pigment", b.pigment, |on| Invocation::new("brush.pigment").arg("on", Value::Bool(on))),
    ]
    .spacing(s.s3);
    if b.pigment && b.covers() {
        all = all.push(app.label(COVERS, &ty.ui).color(l.text_secondary));
    }
    all.into()
}

fn number(app: &App, n: Num, now: f32) -> Element<'_, Message> {
    let l = &app.look;
    let s = &l.t.space;
    let ty = &l.t.type_;
    let info = n.info();
    let v = app.brush.sliding.filter(|(of, _)| *of == n).map_or(now, |(_, v)| v);
    // A place far away on a canvas has no slider.
    let bar: Element<'_, Message> = match n {
        Num::CenterX | Num::CenterY => Space::new().width(Length::Fill).into(),
        _ => mouse_area(
            slider(0.0..=1.0, n.along(v), move |at| Message::Brush(Msg::Slide(n, at)))
                .step(0.001f32)
                .on_release(Message::Brush(Msg::SlideDone))
                .style(l.slider()),
        )
        .on_exit(Message::Brush(Msg::SlideDone))
        .into(),
    };
    let typed = app.brush.typing.as_ref().filter(|(of, _)| *of == n).map(|(_, s)| s.as_str());
    let field = text_input("", typed.unwrap_or(&v.to_string()))
        .on_input(move |t| Message::Brush(Msg::Type(n, t)))
        .on_submit(Message::Brush(Msg::TypeDone))
        .size(ty.mono.size)
        .font(l.font(&ty.mono))
        .padding(s.s1)
        .width(s.s8)
        .style(l.field(typed.is_some_and(|t| n.parse(t).is_none())));
    // As wide on rows that nothing can drive, so the fields line up.
    let drive: Element<'_, Message> = match n {
        Num::Setting(setting) => {
            let count = app.shell.brush().drives.iter().filter(|d| d.setting == setting).count();
            let open = app.brush.driven.is_some_and(|(o, _)| o == setting);
            let label = if count == 0 { "+".to_string() } else { format!("~{count}") };
            let label = container(app.label(label, &ty.mono)).center_x(Length::Fill);
            let b = button(label).padding(s.s1).width(s.s7).style(l.menu_button(open)).on_press(Message::Brush(Msg::Drives(setting)));
            app.tip(b, "brush.drive")
        }
        _ => Space::new().width(s.s7).into(),
    };
    row![
        container(app.label(info.label, &ty.ui).color(l.text_secondary)).width(Length::FillPortion(1)),
        app.tip(container(bar).id(region(info.label)).width(Length::FillPortion(1)), info.command),
        field,
        drive,
    ]
    .spacing(s.s3)
    .align_y(Alignment::Center)
    .into()
}

/// The inputs that drive `setting`, and the curve of one of them.
fn drives(app: &App, setting: Setting) -> Element<'_, Message> {
    let l = &app.look;
    let s = &l.t.space;
    let b = app.shell.brush();
    let on = shown(app);
    let mine: Vec<&Drive> = b.drives.iter().filter(|d| d.setting == setting).collect();
    let mut all = column![].spacing(s.s3).padding(iced::Padding::ZERO.left(s.s5));
    if !mine.is_empty() {
        let tabs = mine.iter().map(|d| {
            let input = d.input;
            button(app.label(words(input_name(input)), &l.t.type_.ui))
                .padding([s.s2, s.s3])
                .style(l.menu_button(on.is_some_and(|o| o.input == input)))
                .on_press(Message::Brush(Msg::Drive(input)))
                .into()
        });
        all = all.push(row(tabs).spacing(s.s2).wrap().vertical_spacing(s.s2));
    }
    if let Some(d) = on {
        let at = graph(app);
        let size = (at.width + at.x * 2.0, at.height + at.y * 2.0);
        let shapes = app.brush.curve.shapes(at, None, &colour::graph_look(l));
        let inner = app.brush.curve.selected().is_some_and(|i| i > 0 && i + 1 < app.brush.curve.curve().points().len());
        let stop = Invocation::new("brush.undrive").arg("setting", words_arg(setting.info().name)).arg("input", words_arg(d.input.name()));
        if d.input.has_span() {
            all = all.push(number(app, Num::Span(setting, d.input), d.span));
        }
        all = all.push(colour::surface(shapes, size, cw::Space::srgb(), Some(Box::new(|i| Message::Brush(Msg::Curve(i)))))).push(
            row![
                press(app, "Remove point", "brush.drive", inner.then_some(Message::Brush(Msg::RemovePoint))),
                press(app, "Remove input", "brush.undrive", Some(Message::Run(stop))),
            ]
            .spacing(s.s2),
        );
    }
    let rest: Vec<_> = Input::ALL.into_iter().filter(|i| mine.iter().all(|d| d.input != *i)).map(|i| Named(i, input_name(i))).collect();
    all.push(list(app, "brush.drive", rest, None, "Add an input", |i| Message::Brush(Msg::Add(i.0)))).into()
}

#[cfg(test)]
mod tests {
    use super::super::tests::app_with;
    use super::*;
    use abyss_hadal_core::Config;
    use brush_model::SETTINGS;
    use iced::Point;
    use iced::mouse::{Button, Event as Mouse};

    fn run(app: &mut App, inv: Invocation) {
        let _ = app.update(Message::Run(inv));
        assert!(!app.status_error, "{}", app.status);
    }

    /// The view in a window tall enough for a whole panel.
    fn ui(app: &App) -> iced_test::Simulator<'_, Message> {
        iced_test::Simulator::with_size(iced::Settings::default(), iced::Size::new(1600.0, 2400.0), app.view())
    }

    fn deliver(app: &mut App, messages: Vec<Message>) -> usize {
        let n = messages.len();
        for m in messages {
            let _ = app.update(m);
        }
        assert!(!app.status_error, "{}", app.status);
        n
    }

    /// Clicks a button by its label; how many messages came of it.
    fn click(app: &mut App, label: &str) -> usize {
        let mut ui = ui(app);
        ui.click(label).unwrap_or_else(|e| panic!("{label}: {e}"));
        let messages = ui.into_messages().collect();
        deliver(app, messages)
    }

    fn shows(app: &App, label: &str) -> bool {
        ui(app).find(label).is_ok()
    }

    /// Where the control with this label is.
    fn place(app: &App, label: &str) -> iced::Rectangle {
        ui(app).find(iced::widget::Id::from(region(label))).unwrap_or_else(|e| panic!("{label}: {e}")).bounds()
    }

    fn send(app: &mut App, m: Msg) {
        let _ = app.update(Message::Brush(m));
        assert!(!app.status_error, "{}", app.status);
    }

    /// The panel with only these sections unfolded.
    fn app(open: &[Section]) -> App {
        let mut app = app_with(Config::default());
        run(&mut app, Invocation::new("layout.select_tab").arg("panel", Value::Text("brush".into())));
        app.brush.open = open.to_vec();
        app
    }

    fn brush(app: &App) -> &Brush {
        app.shell.brush()
    }

    fn all_numbers(app: &App) -> Vec<(Num, Option<f32>)> {
        let of = Section::ALL.into_iter().flat_map(Section::numbers);
        of.map(|n| (n, n.get(app.shell.brush(), app.shell.symmetry()))).collect()
    }

    fn pointer(app: &mut App, at: &[Point]) {
        let mut ui = ui(app);
        for (i, p) in at.iter().enumerate() {
            ui.point_at(*p);
            ui.simulate([iced::Event::Mouse(Mouse::CursorMoved { position: *p })]);
            if i == 0 {
                ui.simulate([iced::Event::Mouse(Mouse::ButtonPressed(Button::Left))]);
            }
        }
        ui.simulate([iced::Event::Mouse(Mouse::ButtonReleased(Button::Left))]);
        let messages = ui.into_messages().collect();
        deliver(app, messages);
    }

    /// Clicks the switch with this label.
    fn toggle(app: &mut App, label: &str) {
        let at = place(app, label).center();
        pointer(app, &[at]);
    }

    /// Opens the list with this label and clicks its option number `n`.
    fn choose(app: &mut App, label: &str, n: u8) {
        let at = place(app, label);
        let mut ui = ui(app);
        for p in [at.center(), Point::new(at.center_x(), at.y + at.height * (f32::from(n) + 1.5))] {
            ui.point_at(p);
            ui.simulate([iced::Event::Mouse(Mouse::CursorMoved { position: p })]);
            ui.simulate(iced_test::simulator::click());
        }
        let messages = ui.into_messages().collect();
        assert_eq!(deliver(app, messages), 1, "{label}");
    }

    #[test]
    fn every_setting_is_in_one_section() {
        for info in &SETTINGS {
            let n = Section::ALL.into_iter().flat_map(Section::numbers).filter(|n| *n == Num::Setting(info.setting)).count();
            assert_eq!(n, 1, "{}", info.name);
        }
    }

    /// A command added to the set needs a control here, or a line in this test.
    #[test]
    fn every_brush_command_has_a_control() {
        let app = app(&[]);
        let code = include_str!("brush.rs").split("#[cfg(test)]").next().unwrap();
        let mut seen = 0;
        for id in app.shell.registry().specs().map(|s| s.id).filter(|id| id.starts_with("brush.")) {
            // A stroke is the pointer's, and a whole brush as text is for command files.
            let elsewhere = ["brush.stroke", "brush.use"].contains(&id);
            let setting = SETTINGS.iter().any(|s| s.command == id);
            assert!(elsewhere || setting || code.contains(&format!("\"{id}\"")), "{id}");
            seen += 1;
        }
        assert!(seen > SETTINGS.len() + 10);
    }

    #[test]
    fn every_number_is_set_by_its_slider_and_its_field_and_changes_no_other() {
        let mut app = app(&Section::ALL);
        run(&mut app, Invocation::new("brush.second_tip"));
        run(&mut app, Invocation::new("brush.grain_image").arg("image", Value::Text("paper.png".into())));
        for (n, before) in all_numbers(&app) {
            assert!(before.is_some(), "{n:?} shows");
            let check = |app: &App, was: &[(Num, Option<f32>)], v: f32| {
                for ((m, old), (_, new)) in was.iter().zip(all_numbers(app)) {
                    assert_eq!(new, if *m == n { Some(v) } else { *old }, "{m:?} after {n:?}");
                }
            };
            let was = all_numbers(&app);
            send(&mut app, Msg::Slide(n, 0.9));
            assert_eq!(all_numbers(&app), was, "nothing runs during the drag");
            send(&mut app, Msg::SlideDone);
            check(&app, &was, n.at(0.9));

            let NumInfo { min, max, .. } = n.info();
            for v in [min, max] {
                let was = all_numbers(&app);
                send(&mut app, Msg::Type(n, v.to_string()));
                send(&mut app, Msg::TypeDone);
                check(&app, &was, v);
            }
            for bad in ["", "wide", "NaN", &(max * 2.0 + 1.0).to_string()] {
                send(&mut app, Msg::Type(n, bad.into()));
                send(&mut app, Msg::TypeDone);
                assert_eq!(n.get(brush(&app), app.shell.symmetry()), Some(max), "{bad:?}");
            }
            assert!(app.brush.typing.take().is_some(), "it stays to be put right");
        }
        assert_eq!(brush(&app).grain.as_ref().unwrap().image, "paper.png");
    }

    #[test]
    fn sliders_go_from_end_to_end_and_back_to_where_a_number_is() {
        let numbers = Section::ALL.into_iter().flat_map(Section::numbers).chain([Num::Span(Setting::Size, Input::Speed)]);
        for n in numbers {
            let NumInfo { min, max, whole, .. } = n.info();
            assert_eq!((n.at(0.0), n.at(1.0)), (min, max), "{n:?}");
            for i in 0..=20 {
                let v = n.at(i as f32 / 20.0);
                let back = n.at(n.along(v));
                assert!((back - v).abs() <= v.abs() * 0.011 + 1e-6, "{n:?}: {v} came back as {back}");
                assert!(!whole || v.fract() == 0.0);
            }
        }
    }

    #[test]
    fn the_pointer_and_the_keys_work_a_row() {
        let mut app = app(&[Section::Tip]);
        let bar = place(&app, "Size");
        pointer(&mut app, &[Point::new(bar.x + bar.width * 0.2, bar.center_y()), Point::new(bar.x + bar.width * 0.75, bar.center_y())]);
        let size = brush(&app).get(Setting::Size);
        assert!((300.0..370.0).contains(&size), "{size}");

        // The field is right of the slider.
        let field = Point::new(bar.x + bar.width + app.look.t.space.s8 / 2.0, bar.center_y());
        let mut ui = ui(&app);
        ui.point_at(field);
        ui.simulate(iced_test::simulator::click());
        ui.typewrite("9");
        let messages = ui.into_messages().collect();
        assert_eq!(deliver(&mut app, messages), 1);
        let typed = app.brush.typing.clone().unwrap();
        assert!(typed.0 == Num::Setting(Setting::Size) && typed.1.contains('9'), "{typed:?}");
        send(&mut app, Msg::Type(typed.0, "64".into()));
        let mut ui = self::ui(&app);
        ui.point_at(field);
        ui.simulate(iced_test::simulator::click());
        ui.tap_key(iced::keyboard::key::Named::Enter);
        let messages = ui.into_messages().collect();
        deliver(&mut app, messages);
        assert_eq!(brush(&app).get(Setting::Size), 64.0);
    }

    #[test]
    fn colours_come_from_the_picker_and_the_field() {
        let mut app = app(&[Section::Paint]);
        let at = |x: f32, y: f32| cw::Point::new(x, y);
        send(&mut app, Msg::Pick(cw::Input::Press(at(40.0, 40.0))));
        send(&mut app, Msg::Pick(cw::Input::Move(at(0.0, 0.0))));
        assert_eq!((app.brush.hex.as_str(), brush(&app).color), ("#FFFFFF", [0.0; 3]), "a preview until it ends");
        send(&mut app, Msg::Pick(cw::Input::Release));
        assert_eq!(brush(&app).color, [1.0; 3]);

        assert_eq!(click(&mut app, "Second colour"), 1);
        send(&mut app, Msg::Hex("#ff0000".into()));
        send(&mut app, Msg::HexDone);
        assert_eq!((brush(&app).color, brush(&app).second_color), ([1.0; 3], [1.0, 0.0, 0.0]));
        assert_eq!(click(&mut app, "Colour"), 1);
        assert_eq!(app.brush.hex, "#FFFFFF");
        send(&mut app, Msg::Hex("00ff00".into()));
        assert_eq!(app.brush.picker.rgb8(), [0, 255, 0], "the # is optional");
        send(&mut app, Msg::HexDone);
        assert_eq!((app.brush.hex.as_str(), brush(&app).color), ("#00FF00", [0.0, 1.0, 0.0]));
        send(&mut app, Msg::Hex("#ff".into()));
        send(&mut app, Msg::HexDone);
        assert_eq!(brush(&app).color, [0.0, 1.0, 0.0]);
        run(&mut app, Invocation::new("brush.color").arg("color", Value::Text("#0000FF".into())));
        assert_eq!((app.brush.hex.as_str(), app.brush.picker.rgb8()), ("#0000FF", [0, 0, 255]), "it follows commands");

        toggle(&mut app, "Mix like paint");
        assert!(brush(&app).pigment);
        assert!(shows(&app, COVERS), "it says why nothing mixes");
        run(&mut app, Invocation::new("brush.opacity").arg("value", float(0.5)));
        assert!(!shows(&app, COVERS));
        assert_eq!(click(&mut app, "Reset"), 1);
        assert_eq!((brush(&app), app.brush.hex.as_str()), (&Brush::default(), "#000000"));
    }

    #[test]
    fn sections_fold() {
        let mut app = app(&[]);
        assert!(!shows(&app, "Smudge"));
        assert_eq!(click(&mut app, "Wet paint"), 1);
        assert!(["Smudge", "Drag", "Paint Load", "Thinning"].iter().all(|n| shows(&app, n)));
        click(&mut app, "Wet paint");
        assert!(!shows(&app, "Smudge"));
    }

    #[test]
    fn tips_and_grain_take_images_and_keep_the_rest() {
        let mut app = app(&[Section::SecondTip]);
        toggle(&mut app, "Second tip");
        assert_eq!(brush(&app).second_tip, Some(SecondTip::default()));
        assert!(shows(&app, "Second Tip Depth"));
        toggle(&mut app, "Second tip");
        assert_eq!(brush(&app).second_tip, None);
        assert!(!shows(&app, "Second Tip Depth"));
        app.brush.open = vec![Section::Tip];
        send(&mut app, Msg::Chosen(Picture::Tip, Some("a/star tip.png".into())));
        assert_eq!(brush(&app).tip.as_deref(), Some("a/star tip.png"));
        assert!(shows(&app, "star tip.png"));
        send(&mut app, Msg::Chosen(Picture::Tip, None));
        assert!(brush(&app).tip.is_some(), "a dialog that was closed");
        assert_eq!(click(&mut app, "Choose image"), 1);
        assert_eq!(click(&mut app, "Remove image"), 1);
        assert_eq!(brush(&app).tip, None);

        run(&mut app, Invocation::new("brush.second_tip").arg("size", float(0.5)).arg("join", words_arg("darken")));
        app.brush.open = vec![Section::SecondTip];
        send(&mut app, Msg::Chosen(Picture::Second, Some("dots.png".into())));
        let want = SecondTip { image: Some("dots.png".into()), size: 0.5, angle: 0.0, scatter: 0.0, join: Join::Darken };
        assert_eq!(brush(&app).second_tip, Some(want.clone()));
        assert_eq!(click(&mut app, "Remove image"), 1);
        assert_eq!(brush(&app).second_tip, Some(SecondTip { image: None, ..want }));

        app.brush.open = vec![Section::Grain];
        assert!(!shows(&app, "Grain Depth"));
        send(&mut app, Msg::Chosen(Picture::Grain, Some("paper.png".into())));
        assert!(shows(&app, "Grain Depth"));
        toggle(&mut app, "Moves with the brush");
        run(&mut app, Invocation::new("brush.size").arg("value", float(50.0)));
        send(&mut app, Msg::Chosen(Picture::Grain, Some("wool.png".into())));
        let want = Grain { image: "wool.png".into(), scale: 1.0, join: Join::Multiply, moves: true };
        assert_eq!(brush(&app).grain, Some(want));
        assert_eq!(click(&mut app, "Remove image"), 1);
        assert_eq!(brush(&app).grain, None);
    }

    #[test]
    fn symmetry_has_its_controls() {
        let mut app = app(&[Section::Symmetry]);
        toggle(&mut app, "Mirrored");
        assert!(app.shell.symmetry().mirrored);
        assert_eq!(click(&mut app, "Centre on canvas"), 0, "there is no canvas");
        app.shell.run(&Invocation::new("doc.new_test")).unwrap();
        let [w, h] = app.shell.active_doc().unwrap().image().unwrap().size();
        click(&mut app, "Centre on canvas");
        assert_eq!(*app.shell.symmetry(), Symmetry { center: [w as f32 / 2.0, h as f32 / 2.0], mirrored: true, ..Symmetry::default() });
    }

    #[test]
    fn inputs_drive_settings_along_their_curves() {
        let mut app = app(&[Section::Tip]);
        send(&mut app, Msg::Drives(Setting::Size));
        send(&mut app, Msg::Add(Input::Speed));
        send(&mut app, Msg::Add(Input::Pressure));
        let of = |app: &App, i: Input| find(brush(app), Setting::Size, i).cloned();
        assert_eq!(shown(&app).unwrap().input, Input::Pressure, "the new one");
        assert!(shows(&app, "Pressure (pen, beta)"));
        assert_eq!(click(&mut app, "Speed"), 1);
        assert_eq!(shown(&app).unwrap().input, Input::Speed);
        let span = Num::Span(Setting::Size, Input::Speed);
        send(&mut app, Msg::Type(span, "250".into()));
        send(&mut app, Msg::TypeDone);

        let g = graph(&app);
        let at = |x: f32, y: f32| cw::Point::new(g.x + g.width * x, g.y + g.height * (1.0 - y));
        send(&mut app, Msg::Curve(cw::Input::Press(at(0.5, 0.9))));
        send(&mut app, Msg::Curve(cw::Input::Move(at(0.5, 0.25))));
        assert_eq!(of(&app, Input::Speed).unwrap().curve.0.len(), 2, "nothing runs during the drag");
        send(&mut app, Msg::Curve(cw::Input::Release));
        let d = of(&app, Input::Speed).unwrap();
        assert_eq!((d.span, d.curve.0), (250.0, vec![[0.0, 0.0], [0.5, 0.25], [1.0, 1.0]]));
        assert_eq!(app.brush.curve.selected(), Some(1), "it can be removed right away");
        assert_eq!(click(&mut app, "Remove point"), 1);
        assert_eq!(of(&app, Input::Speed).unwrap().curve, brush_model::Curve::rising());
        assert_eq!(click(&mut app, "Remove point"), 0);

        assert_eq!(click(&mut app, "Remove input"), 1);
        assert_eq!((of(&app, Input::Speed), brush(&app).drives.len()), (None, 1));
        assert_eq!(shown(&app).unwrap().input, Input::Pressure);
        send(&mut app, Msg::Drives(Setting::Size));
        assert!(shown(&app).is_none() && !shows(&app, "Remove input"));
    }

    #[test]
    fn lists_pick_modes_joins_and_inputs() {
        let mut app = app(&[]);
        choose(&mut app, "Mode", 1);
        assert_eq!(brush(&app).mode, Mode::Behind);
        run(&mut app, Invocation::new("brush.second_tip"));
        app.brush.open = vec![Section::SecondTip];
        choose(&mut app, "Join", 3);
        assert_eq!(brush(&app).second_tip.as_ref().unwrap().join, Join::Lighten);
        run(&mut app, Invocation::new("brush.grain_image").arg("image", words_arg("p.png")));
        app.brush.open = vec![Section::Grain];
        choose(&mut app, "Join", 1);
        assert_eq!(brush(&app).grain.as_ref().unwrap().join, Join::Subtract);
        send(&mut app, Msg::Drives(Setting::Grain));
        choose(&mut app, "Add an input", 4);
        assert_eq!(brush(&app).drives[0].input, Input::Speed);
    }

    /// A curve from a command can be one the graph cannot hold as it is. Looking at it, or clicking a
    /// point, does not change it.
    #[test]
    fn curves_the_graph_cannot_hold_stay_as_they_are() {
        for (setting, curve) in [("size", "0.3:0.5"), ("size", "0:0,0.5:0,0.5:1,1:1"), ("angle", "0:-1,1:1"), ("size", "1:0,1:0.5,1:1")] {
            let mut app = app(&[Section::Tip]);
            let curve = Invocation::new("brush.drive")
                .arg("setting", words_arg(setting))
                .arg("input", words_arg("random"))
                .arg("curve", words_arg(curve));
            run(&mut app, curve);
            let before = brush(&app).clone();
            let setting = before.drives[0].setting;
            send(&mut app, Msg::Drives(setting));
            let shape = app.brush.curve.curve().clone();
            for i in 0..=10 {
                let (x, y) = (i as f32 / 10.0, before.drives[0].curve.at(i as f32 / 10.0));
                let y = if signed(&before.drives[0]) { (y + 1.0) / 2.0 } else { y };
                // Where it jumps, the graph is up to a few steps late.
                let near = [x - 0.01, x, x + 0.01].map(|x| (shape.eval(x) - y).abs()).into_iter().fold(1.0, f32::min);
                assert!(near < 0.02, "{setting:?} at {x}: {y}");
            }
            let g = graph(&app);
            let [x, y] = shape.points()[0];
            send(&mut app, Msg::Curve(cw::Input::Press(cw::Point::new(g.x + g.width * x, g.y + g.height * (1.0 - y)))));
            send(&mut app, Msg::Curve(cw::Input::Release));
            assert_eq!(*brush(&app), before);
        }
    }
}
