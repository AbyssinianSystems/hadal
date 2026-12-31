// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a brush and a stroke are, for the app that edits them, the port that carries them and the
//! engine that paints them. Nothing here paints.
//!
//! - A [`Brush`] has [`Setting`]s, each a number that inputs such as pressure can drive ([`Drive`]),
//!   and a few choices.
//! - A [`Stroke`] is a brush, a seed and the points a pen or a mouse went through. The same stroke
//!   paints the same on the same device, so it is what a recipe stores: see [`text`].
//! - `commands` (feature) has a typed command for every setting.

#[cfg(feature = "commands")]
pub mod commands;
mod settings;
pub mod text;

pub use settings::{Joined, SETTINGS, Setting, SettingInfo};

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// What drives a setting. Each is 0 to 1 before its curve.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Schema)]
pub enum Input {
    Pressure,
    /// 0 for an upright pen, 1 for a flat one.
    Tilt,
    /// Where the pen leans, in turns.
    TiltDirection,
    /// The pen turned around its own axis, in turns.
    Rotation,
    /// 1 at [`Drive::span`] pixels a second.
    Speed,
    /// Where the stroke goes, in turns: 0 to the right, a quarter down.
    Direction,
    /// Along the stroke. 1 from `span` pixels on.
    Distance,
    /// Since the stroke began. 1 from `span` milliseconds on.
    Time,
    /// Another number for each dab.
    Random,
    /// One number for the whole stroke.
    StrokeRandom,
}

impl Input {
    pub const ALL: [Input; 10] = [
        Input::Pressure,
        Input::Tilt,
        Input::TiltDirection,
        Input::Rotation,
        Input::Speed,
        Input::Direction,
        Input::Distance,
        Input::Time,
        Input::Random,
        Input::StrokeRandom,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Input::Pressure => "pressure",
            Input::Tilt => "tilt",
            Input::TiltDirection => "tilt_direction",
            Input::Rotation => "rotation",
            Input::Speed => "speed",
            Input::Direction => "direction",
            Input::Distance => "distance",
            Input::Time => "time",
            Input::Random => "random",
            Input::StrokeRandom => "stroke_random",
        }
    }

    pub fn from_name(name: &str) -> Option<Input> {
        Input::ALL.into_iter().find(|i| i.name() == name)
    }

    /// Whether [`Drive::span`] means anything for it.
    pub const fn has_span(self) -> bool {
        matches!(self, Input::Speed | Input::Distance | Input::Time)
    }
}

/// Straight lines between points, by rising x. Flat before the first and after the last.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct Curve(pub Vec<[f32; 2]>);

pub const MAX_CURVE_POINTS: usize = 16;
pub const MAX_DRIVES: usize = 64;

impl Curve {
    /// From 0 to 1.
    pub fn rising() -> Curve {
        Curve(vec![[0.0, 0.0], [1.0, 1.0]])
    }

    pub fn at(&self, x: f32) -> f32 {
        let after = self.0.iter().position(|p| p[0] > x);
        match after {
            Some(0) => self.0[0][1],
            Some(i) => {
                let ([x0, y0], [x1, y1]) = (self.0[i - 1], self.0[i]);
                y0 + (y1 - y0) * ((x - x0) / (x1 - x0))
            }
            None => self.0.last().map_or(1.0, |p| p[1]),
        }
    }

    fn validate(&self) -> Result<(), String> {
        let points = &self.0;
        if points.is_empty() || points.len() > MAX_CURVE_POINTS {
            return Err(format!("a curve has 1 to {MAX_CURVE_POINTS} points, not {}", points.len()));
        }
        if points.iter().any(|[x, y]| !(0.0..=1.0).contains(x) || !(-1.0..=1.0).contains(y)) {
            return Err("a curve's points go from 0 to 1 across and -1 to 1 up".into());
        }
        if points.windows(2).any(|p| p[0][0] > p[1][0]) {
            return Err("a curve's points must be in order".into());
        }
        Ok(())
    }
}

/// An input that changes a setting. What the curve gives multiplies the setting, or for one that is
/// [`Joined::Added`] is added to it, 1 being the whole range.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct Drive {
    pub setting: Setting,
    pub input: Input,
    /// What counts as 1 for speed, distance and time.
    pub span: f32,
    pub curve: Curve,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum Mode {
    Paint,
    /// Only where the layer is transparent, under what is there. Not on masks.
    Behind,
    /// Takes paint away. On a mask it paints 0, which hides.
    Erase,
    /// Only on what is there, whose transparency stays as it is. Not on masks.
    Inside,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Mode::Paint, Mode::Behind, Mode::Erase, Mode::Inside];

    pub const fn name(self) -> &'static str {
        match self {
            Mode::Paint => "paint",
            Mode::Behind => "behind",
            Mode::Erase => "erase",
            Mode::Inside => "inside",
        }
    }
}

/// How a second tip or a grain joins the tip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum Join {
    Multiply,
    /// Takes away what the other lacks: `tip - (1 - other)`. Bites harder into soft edges.
    Subtract,
    /// The smaller of the two.
    Darken,
    /// The larger, so the second tip can reach past the first.
    Lighten,
}

impl Join {
    pub const ALL: [Join; 4] = [Join::Multiply, Join::Subtract, Join::Darken, Join::Lighten];

    pub const fn name(self) -> &'static str {
        match self {
            Join::Multiply => "multiply",
            Join::Subtract => "subtract",
            Join::Darken => "darken",
            Join::Lighten => "lighten",
        }
    }
}

/// A second tip on every dab. [`Setting::Second`] says how much it counts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct SecondTip {
    /// An image's name. `None`: round, with the first tip's hardness.
    pub image: Option<String>,
    /// Against the size of the first, 0.01 to 10.
    pub size: f32,
    /// Turned against the first, in turns.
    pub angle: f32,
    /// How far it strays from the middle of the first, in sizes of the first, 0 to 5.
    pub scatter: f32,
    pub join: Join,
}

impl Default for SecondTip {
    /// Breaks a stroke up, so that it shows at once. A round one that lies on the first and is as large
    /// or larger takes next to nothing away.
    fn default() -> SecondTip {
        SecondTip { image: None, size: 0.5, angle: 0.0, scatter: 0.5, join: Join::Multiply }
    }
}

/// Paper, or another texture, repeated without end. [`Setting::Grain`] says how much it counts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct Grain {
    pub image: String,
    /// Canvas pixels for each of the image's, 0.05 to 50.
    pub scale: f32,
    /// Not [`Join::Lighten`].
    pub join: Join,
    /// Goes along with the dabs instead of lying still on the canvas.
    pub moves: bool,
}

/// Images are 8-bit grey, 0 leaving no paint, and at most this many pixels across and down.
pub const MAX_IMAGE_EDGE: u32 = 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct Brush {
    /// By [`Setting`], in the order of [`SETTINGS`].
    /// By [`Setting`]: `get`, `set` and `with` read better.
    pub values: [f32; Setting::COUNT],
    pub drives: Vec<Drive>,
    pub mode: Mode,
    /// In the document's own numbers, straight. Masks take its brightness.
    pub color: [f32; 3],
    /// What [`Setting::ColorMix`] mixes in.
    pub second_color: [f32; 3],
    /// Mixes like paint instead of like light, so that blue and yellow make green. Only paint that lets
    /// some of the layer through mixes with it: see [`Brush::covers`].
    pub pigment: bool,
    /// An image's name. `None`: round.
    pub tip: Option<String>,
    pub second_tip: Option<SecondTip>,
    pub grain: Option<Grain>,
    /// Averages the points over time, 0 to 1.
    pub smoothing: f32,
    /// The brush hangs on a string this many pixels long, 0 to 1000.
    pub string: f32,
    /// Pixels over which the stroke comes in and goes out, 0 to 10,000.
    pub taper_in: f32,
    pub taper_out: f32,
    /// How much of the size, and of the opacity, a taper takes away at its tip, 0 to 1.
    pub taper_size: f32,
    pub taper_opacity: f32,
}

impl Default for Brush {
    /// Round, black, 20 pixels, and does not react to the pen.
    fn default() -> Brush {
        Brush {
            values: SETTINGS.each_ref().map(|s| s.default),
            drives: vec![],
            mode: Mode::Paint,
            color: [0.0; 3],
            second_color: [1.0; 3],
            pigment: false,
            tip: None,
            second_tip: None,
            grain: None,
            smoothing: 0.0,
            string: 0.0,
            taper_in: 0.0,
            taper_out: 0.0,
            taper_size: 1.0,
            taper_opacity: 0.0,
        }
    }
}

impl Brush {
    pub fn get(&self, setting: Setting) -> f32 {
        self.values[setting as usize]
    }

    pub fn set(&mut self, setting: Setting, value: f32) {
        self.values[setting as usize] = value;
    }

    pub fn with(mut self, setting: Setting, value: f32) -> Brush {
        self.set(setting, value);
        self
    }

    /// Adds a drive, or replaces the one with the same setting and input.
    pub fn drive(&mut self, drive: Drive) {
        match self.drives.iter_mut().find(|d| (d.setting, d.input) == (drive.setting, drive.input)) {
            Some(old) => *old = drive,
            None => self.drives.push(drive),
        }
    }

    pub fn driven(mut self, setting: Setting, input: Input, span: f32, curve: Curve) -> Brush {
        self.drive(Drive { setting, input, span, curve });
        self
    }

    /// Whether its paint lets nothing of the layer through but at the edges of a stroke, so that
    /// [`Brush::pigment`] has nothing to mix with.
    pub fn covers(&self) -> bool {
        let thins = |s: Setting| self.drives.iter().any(|d| d.setting == s);
        matches!(self.mode, Mode::Paint | Mode::Inside)
            && [Setting::Opacity, Setting::Flow].into_iter().all(|s| self.get(s) >= 1.0 && !thins(s))
            && [Setting::Smudge, Setting::Load, Setting::Thinning].into_iter().all(|s| self.get(s) == 0.0)
    }

    /// The names of its images: the tip's, the second tip's and the grain's.
    pub fn images(&self) -> [Option<&str>; 3] {
        let second = self.second_tip.as_ref().and_then(|s| s.image.as_deref());
        [self.tip.as_deref(), second, self.grain.as_ref().map(|g| &g.image[..])]
    }

    /// The same names, to change them.
    pub fn images_mut(&mut self) -> [Option<&mut String>; 3] {
        let second = self.second_tip.as_mut().and_then(|s| s.image.as_mut());
        [self.tip.as_mut(), second, self.grain.as_mut().map(|g| &mut g.image)]
    }

    /// Whether everything is in its stated range.
    pub fn validate(&self) -> Result<(), String> {
        for info in &SETTINGS {
            within(info.name, self.get(info.setting), info.min, info.max)?;
        }
        if self.drives.len() > MAX_DRIVES {
            return Err(format!("{} drives, the most is {MAX_DRIVES}", self.drives.len()));
        }
        for (i, d) in self.drives.iter().enumerate() {
            d.curve.validate()?;
            within("a drive's span", d.span, 1.0, 1e6)?;
            if self.drives[..i].iter().any(|o| (o.setting, o.input) == (d.setting, d.input)) {
                return Err(format!("{} drives {} twice", d.input.name(), d.setting.info().name));
            }
        }
        for v in self.color.iter().chain(&self.second_color) {
            within("a colour", *v, -1e6, 1e6)?;
        }
        if let Some(second) = &self.second_tip {
            within("the second tip's size", second.size, 0.01, 10.0)?;
            within("the second tip's angle", second.angle, -1.0, 1.0)?;
            within("the second tip's scatter", second.scatter, 0.0, 5.0)?;
        }
        if let Some(grain) = &self.grain {
            within("the grain's scale", grain.scale, 0.05, 50.0)?;
            if grain.join == Join::Lighten {
                return Err("a grain cannot lighten: it would paint outside the tip".into());
            }
        }
        within("smoothing", self.smoothing, 0.0, 1.0)?;
        within("string", self.string, 0.0, 1000.0)?;
        within("taper_in", self.taper_in, 0.0, 10_000.0)?;
        within("taper_out", self.taper_out, 0.0, 10_000.0)?;
        within("taper_size", self.taper_size, 0.0, 1.0)?;
        within("taper_opacity", self.taper_opacity, 0.0, 1.0)
    }
}

fn within(what: &str, v: f32, min: f32, max: f32) -> Result<(), String> {
    // Never for NaN.
    if v >= min && v <= max { Ok(()) } else { Err(format!("{what} is {v}, outside {min} to {max}")) }
}

/// Copies of a stroke around a point: `sectors` of them turned evenly, each with a mirrored one if
/// `mirrored`. One sector and no mirror is no symmetry; two mirrored sectors are four quadrants.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct Symmetry {
    /// In canvas pixels.
    pub center: [f32; 2],
    /// Of the mirror's line, in turns: 0 lies flat, a quarter stands upright.
    pub angle: f32,
    pub sectors: u32,
    pub mirrored: bool,
}

pub const MAX_SECTORS: u32 = 32;

impl Default for Symmetry {
    fn default() -> Symmetry {
        Symmetry { center: [0.0; 2], angle: 0.0, sectors: 1, mirrored: false }
    }
}

impl Symmetry {
    pub fn validate(&self) -> Result<(), String> {
        within("the symmetry's centre", self.center[0], -MAX_POSITION, MAX_POSITION)?;
        within("the symmetry's centre", self.center[1], -MAX_POSITION, MAX_POSITION)?;
        within("the symmetry's angle", self.angle, -1.0, 1.0)?;
        if self.sectors == 0 || self.sectors > MAX_SECTORS {
            return Err(format!("{} sectors, outside 1 to {MAX_SECTORS}", self.sectors));
        }
        Ok(())
    }
}

/// How far from the canvas origin a point may be, in pixels.
pub const MAX_POSITION: f32 = (1 << 23) as f32;

/// Where the pen was.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct Point {
    /// In canvas pixels. The middle of the first pixel is at (0.5, 0.5).
    pub x: f32,
    pub y: f32,
    /// 0 to 1. A mouse has 1.
    pub pressure: f32,
    /// As the [`Input`]s of the same names.
    pub tilt: f32,
    pub tilt_direction: f32,
    pub rotation: f32,
    /// In milliseconds, from any start. Never falls.
    pub time: f32,
}

impl Point {
    pub fn new(x: f32, y: f32, time: f32) -> Point {
        Point { x, y, pressure: 1.0, tilt: 0.0, tilt_direction: 0.0, rotation: 0.0, time }
    }

    pub fn validate(&self) -> Result<(), String> {
        within("a point's x", self.x, -MAX_POSITION, MAX_POSITION)?;
        within("a point's y", self.y, -MAX_POSITION, MAX_POSITION)?;
        within("a point's pressure", self.pressure, 0.0, 1.0)?;
        within("a point's tilt", self.tilt, 0.0, 1.0)?;
        within("a point's tilt direction", self.tilt_direction, 0.0, 1.0)?;
        within("a point's rotation", self.rotation, 0.0, 1.0)?;
        within("a point's time", self.time, 0.0, 1e9)
    }
}

/// Everything about a stroke but its points, which may still be coming in.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Schema)]
pub struct Setup {
    pub brush: Brush,
    pub symmetry: Symmetry,
    /// Where random numbers start.
    pub seed: u64,
}

impl Setup {
    pub fn validate(&self) -> Result<(), String> {
        self.brush.validate()?;
        self.symmetry.validate()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Schema)]
pub struct Stroke {
    pub setup: Setup,
    pub points: Vec<Point>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_are_straight_between_points_and_flat_past_them() {
        let c = Curve(vec![[0.2, 0.0], [0.6, 1.0], [0.6, 0.5], [0.8, -1.0]]);
        assert_eq!([0.0, 0.2, 0.4, 0.6, 1.0].map(|x| (c.at(x) * 1000.0).round()), [0.0, 0.0, 500.0, 500.0, -1000.0]);
        assert_eq!(Curve(vec![[0.5, 0.3]]).at(0.9), 0.3);
    }

    #[test]
    fn the_table_is_in_order_and_its_defaults_are_allowed() {
        for (i, s) in SETTINGS.iter().enumerate() {
            assert_eq!(s.setting as usize, i, "{}", s.name);
            assert_eq!(Setting::from_name(s.name), Some(s.setting));
        }
        Brush::default().validate().unwrap();
    }

    #[test]
    fn what_is_out_of_range_is_refused() {
        let bad = |change: fn(&mut Brush)| {
            let mut b = Brush::default();
            change(&mut b);
            b.validate().unwrap_err()
        };
        assert!(bad(|b| b.set(Setting::Size, 0.0)).contains("size"));
        assert!(bad(|b| b.set(Setting::Flow, f32::NAN)).contains("flow"));
        assert!(bad(|b| b.smoothing = 1.5).contains("smoothing"));
        assert!(bad(|b| b.color[1] = f32::INFINITY).contains("colour"));
        let twice = Drive { setting: Setting::Size, input: Input::Tilt, span: 1.0, curve: Curve::rising() };
        let b = Brush { drives: vec![twice.clone(), twice], ..Brush::default() };
        assert!(b.validate().unwrap_err().contains("twice"));
        let b = Brush::default().driven(Setting::Size, Input::Tilt, 1.0, Curve(vec![[0.5, 0.0], [0.4, 0.0]]));
        assert!(b.validate().unwrap_err().contains("order"));
        assert!(Symmetry { sectors: 0, ..Symmetry::default() }.validate().is_err());
        assert!(Point { pressure: -0.1, ..Point::new(0.0, 0.0, 0.0) }.validate().is_err());
    }
}
