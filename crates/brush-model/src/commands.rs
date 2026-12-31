// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The command set `brush`: one command for each setting and choice of a brush, and `brush.stroke`,
//! which paints.
//!
//! Changing the brush changes no document, so history does not record it. A stroke names its whole
//! brush, so a recipe of strokes needs nothing else.

use crate::text::{self, read_brush, read_points, read_symmetry, write_brush, write_points, write_symmetry};
use crate::{Brush, Drive, Grain, MAX_SECTORS, SETTINGS, SecondTip, Setup, Stroke, Symmetry};
use command_registry::{Args, CommandSpec, Effect, Invocation, Kind, ParamKind, ParamSpec, Registry, Undo, Value};
use serde::{Deserialize, Serialize};

/// The set's name and version: `docs/commands/brush.md`.
pub const SET: &str = "brush";
pub const VERSION: u32 = 2;

/// What a stroke paints on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Target {
    pub layer: u64,
    /// A painted shape of the layer's mask, instead of its pixels.
    pub mask: Option<u32>,
}

/// What the commands act on.
pub trait BrushHost: Sized + 'static {
    /// The brush in hand.
    fn brush(&mut self) -> &mut Brush;
    fn symmetry(&mut self) -> &mut Symmetry;
    /// Paints a whole stroke. Images are named as the brush names them.
    fn paint(&mut self, target: Target, stroke: Stroke) -> Result<Undo<Self>, String>;
}

/// `brush.stroke` for a stroke that was just painted, as history and recipes keep it.
pub fn stroke_invocation(target: Target, stroke: &Stroke) -> Invocation {
    Invocation::new("brush.stroke")
        .arg("layer", Value::Text(target.layer.to_string()))
        .arg("mask", Value::Int(target.mask.map_or(-1, i64::from)))
        .arg("brush", Value::Text(write_brush(&stroke.setup.brush)))
        .arg("points", Value::Text(write_points(&stroke.points)))
        .arg("symmetry", Value::Text(write_symmetry(&stroke.setup.symmetry)))
        .arg("seed", Value::Text(stroke.setup.seed.to_string()))
}

/// Puts `f` of each image's name in its place in a `brush.stroke`. The names stand in the brush's text, so
/// they are not parameters that a registry knows as paths. Any other command, and one whose brush does not
/// read, stays as it is.
pub fn rename_images<E>(stroke: &mut Invocation, mut f: impl FnMut(&str) -> Result<String, E>) -> Result<(), E> {
    if stroke.id != "brush.stroke" {
        return Ok(());
    }
    let Some(Value::Text(text)) = stroke.args.get_mut("brush") else { return Ok(()) };
    let Ok(mut brush) = read_brush(text) else { return Ok(()) };
    let mut changed = false;
    for name in brush.images_mut().into_iter().flatten() {
        let new = f(name)?;
        changed |= *name != new;
        *name = new;
    }
    if changed {
        *text = write_brush(&brush);
    }
    Ok(())
}

fn float(min: f32, max: f32) -> ParamKind {
    // Through text: 0.1 as `f32` is a little more than 0.1 as `f64`.
    let wide = |v: f32| v.to_string().parse().expect("a number");
    ParamKind::Float { min: Some(wide(min)), max: Some(wide(max)) }
}

fn command(id: &'static str, title: &'static str, help: &'static str) -> CommandSpec {
    CommandSpec::new(id, title, Kind::App).help(help)
}

fn text_param(name: &'static str, default: &str, help: &'static str) -> ParamSpec {
    ParamSpec::optional(name, ParamKind::Text, Value::Text(default.into()), help)
}

fn number(name: &'static str, min: f32, max: f32, default: f64, help: &'static str) -> ParamSpec {
    ParamSpec::optional(name, float(min, max), Value::Float(default), help)
}

fn arg(args: &Args, name: &str) -> f32 {
    args.float(name) as f32
}

fn image(args: &Args) -> Option<String> {
    Some(args.text("image").to_string()).filter(|i| !i.is_empty())
}

/// `#RRGGBB`; an alpha is not used.
fn colour(hex: &str) -> [f32; 3] {
    // The registry has checked the digits.
    let part = |i: usize| f32::from(u8::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0)) / 255.0;
    [part(1), part(3), part(5)]
}

/// Changes the brush if the result is allowed.
fn change<C: BrushHost>(c: &mut C, with: impl FnOnce(&mut Brush) -> Result<(), String>) -> Result<Effect<C>, String> {
    let mut brush = c.brush().clone();
    with(&mut brush)?;
    brush.validate()?;
    *c.brush() = brush;
    Ok(Effect::Done)
}

/// Adds the set. The colours of `brush.color` go into the brush as they are written, so a host whose
/// document is not sRGB converts them.
pub fn register<C: BrushHost>(registry: &mut Registry<C>) {
    let mut set = registry.command_set(SET, VERSION);
    for s in &SETTINGS {
        let value = ParamSpec::required("value", float(s.min, s.max), s.help);
        set.register(command(s.command, s.title, s.help).param(value), move |c, args| {
            c.brush().set(s.setting, arg(args, "value"));
            Ok(Effect::Done)
        });
    }
    set.register(command("brush.reset", "Reset Brush", "Goes back to a round, black brush of 20 pixels."), |c: &mut C, _| {
        *c.brush() = Brush::default();
        Ok(Effect::Done)
    });
    let brush = ParamSpec::required("brush", ParamKind::Text, "The brush as text, for example `size=40 flow=0.5`.");
    set.register(command("brush.use", "Use Brush", "Takes a whole brush.").param(brush), |c, args| {
        *c.brush() = read_brush(args.text("brush"))?;
        Ok(Effect::Done)
    });
    let spec = command("brush.drive", "Drive Brush Setting", "Lets an input change a setting along a curve.")
        .param(ParamSpec::required("setting", ParamKind::Text, "For example `size`."))
        .param(ParamSpec::required("input", ParamKind::Text, "For example `pressure`, `tilt`, `speed` or `random`."))
        .param(text_param("curve", "0:0,1:1", "Points as input:result. The result multiplies the setting; for angle, hue, saturation and brightness it is added, 1 being the whole range."))
        .param(number("span", 1.0, 1e6, 1000.0, "What counts as 1: pixels a second for speed, pixels for distance, milliseconds for time."));
    set.register(spec, |c, args| {
        let (setting, input) = (text::setting(args.text("setting"))?, text::input(args.text("input"))?);
        let drive = Drive { setting, input, span: arg(args, "span"), curve: text::curve(args.text("curve"))? };
        change(c, |b| {
            b.drive(drive);
            Ok(())
        })
    });
    let spec = command("brush.undrive", "Stop Driving Brush Setting", "Takes an input off a setting.")
        .param(ParamSpec::required("setting", ParamKind::Text, "For example `size`."))
        .param(ParamSpec::required("input", ParamKind::Text, "For example `pressure`."));
    set.register(spec, |c, args| {
        let (setting, input) = (text::setting(args.text("setting"))?, text::input(args.text("input"))?);
        let before = c.brush().drives.len();
        c.brush().drives.retain(|d| (d.setting, d.input) != (setting, input));
        if c.brush().drives.len() == before {
            return Err(format!("{} does not drive {}", input.name(), setting.info().name));
        }
        Ok(Effect::Done)
    });
    let spec = command("brush.mode", "Brush Mode", "Paints, paints behind what is there or only on it, or erases.").param(
        ParamSpec::required("mode", ParamKind::Text, "`paint`, `behind`, `erase`, or `inside`, which leaves the transparency as it is."),
    );
    set.register(spec, |c, args| {
        c.brush().mode = text::mode(args.text("mode"))?;
        Ok(Effect::Done)
    });
    let spec =
        command("brush.color", "Brush Colour", "Sets the paint.").param(ParamSpec::required("color", ParamKind::Color, "The paint."));
    set.register(spec, |c, args| {
        c.brush().color = colour(args.text("color"));
        Ok(Effect::Done)
    });
    let spec = command("brush.second_color", "Second Brush Colour", "Sets the colour that the colour mix setting mixes in.")
        .param(ParamSpec::required("color", ParamKind::Color, "The second colour."));
    set.register(spec, |c, args| {
        c.brush().second_color = colour(args.text("color"));
        Ok(Effect::Done)
    });
    let spec = command("brush.pigment", "Mix Like Paint", "Mixes colours like paint, so that blue and yellow make green. It shows where paint is see-through (opacity below 1) or wet (smudge above 0).")
        .param(ParamSpec::optional("on", ParamKind::Bool, Value::Bool(true), "Off mixes like light."));
    set.register(spec, |c, args| {
        c.brush().pigment = args.bool("on");
        Ok(Effect::Done)
    });
    let path = |help| ParamSpec::optional("image", ParamKind::Path, Value::Text(String::new()), help);
    let spec = command("brush.tip", "Brush Tip", "Sets the shape of the dabs.")
        .param(path("A grey image, white where it paints. Empty for a round tip."));
    set.register(spec, |c, args| {
        c.brush().tip = image(args);
        Ok(Effect::Done)
    });
    let join = "`multiply`, `subtract`, `darken`, or for a second tip `lighten`.";
    let spec = command("brush.second_tip", "Second Brush Tip", "Combines every dab with a second tip. A round one shows once it is smaller than the first, strays from it, or lightens and is larger.")
        .param(ParamSpec::optional("on", ParamKind::Bool, Value::Bool(true), "Off takes it away."))
        .param(path("A grey image. Empty for a round tip."))
        .param(number("size", 0.01, 10.0, 1.0, "Against the size of the first tip."))
        .param(number("angle", -1.0, 1.0, 0.0, "Turned against the first tip, in turns."))
        .param(number("scatter", 0.0, 5.0, 0.0, "How far it strays from the first tip, in sizes."))
        .param(text_param("join", "multiply", join));
    set.register(spec, |c, args| {
        let (size, angle, scatter) = (arg(args, "size"), arg(args, "angle"), arg(args, "scatter"));
        let tip = SecondTip { image: image(args), size, angle, scatter, join: text::join(args.text("join"))? };
        c.brush().second_tip = args.bool("on").then_some(tip);
        Ok(Effect::Done)
    });
    let spec = command("brush.grain_image", "Brush Grain", "Paints through a texture, such as paper.")
        .param(path("A grey image that repeats. Empty for none."))
        .param(number("scale", 0.05, 50.0, 1.0, "Canvas pixels for each pixel of the image."))
        .param(text_param("join", "multiply", join))
        .param(ParamSpec::optional("moves", ParamKind::Bool, Value::Bool(false), "Goes along with the brush instead of lying still."));
    set.register(spec, |c, args| {
        let (scale, join, moves) = (arg(args, "scale"), text::join(args.text("join"))?, args.bool("moves"));
        c.brush().grain = image(args).map(|image| Grain { image, scale, join, moves });
        Ok(Effect::Done)
    });
    let spec = command("brush.smoothing", "Stroke Smoothing", "Steadies the hand.")
        .param(number("amount", 0.0, 1.0, 0.0, "How much the points are averaged over time."))
        .param(number("string", 0.0, 1000.0, 0.0, "The brush hangs on a string this many pixels long."));
    set.register(spec, |c, args| {
        (c.brush().smoothing, c.brush().string) = (arg(args, "amount"), arg(args, "string"));
        Ok(Effect::Done)
    });
    let spec = command("brush.taper", "Stroke Taper", "Lets strokes come in and go out.")
        .param(number("start", 0.0, 10_000.0, 0.0, "Pixels at the start."))
        .param(number("end", 0.0, 10_000.0, 0.0, "Pixels at the end. It shows when the stroke ends."))
        .param(number("size", 0.0, 1.0, 1.0, "How much of the size goes."))
        .param(number("opacity", 0.0, 1.0, 0.0, "How much of the opacity goes."));
    set.register(spec, |c, args| {
        let b = c.brush();
        (b.taper_in, b.taper_out) = (arg(args, "start"), arg(args, "end"));
        (b.taper_size, b.taper_opacity) = (arg(args, "size"), arg(args, "opacity"));
        Ok(Effect::Done)
    });
    let position = |name, help| ParamSpec::optional(name, ParamKind::Float { min: None, max: None }, Value::Float(0.0), help);
    let spec = command("brush.symmetry", "Symmetry", "Repeats strokes around a point. One sector without a mirror is none.")
        .param(position("x", "The point, in canvas pixels."))
        .param(position("y", "The point, in canvas pixels."))
        .param(ParamSpec::optional(
            "sectors",
            ParamKind::Int { min: Some(1), max: Some(MAX_SECTORS.into()) },
            Value::Int(1),
            "Copies turned evenly around it.",
        ))
        .param(ParamSpec::optional("mirrored", ParamKind::Bool, Value::Bool(false), "Adds a mirrored copy of each."))
        .param(number("angle", -1.0, 1.0, 0.0, "Of the mirror's line, in turns. 0.25 stands upright."));
    set.register(spec, |c, args| {
        let (center, sectors) = ([arg(args, "x"), arg(args, "y")], args.int("sectors") as u32);
        let symmetry = Symmetry { center, angle: arg(args, "angle"), sectors, mirrored: args.bool("mirrored") };
        symmetry.validate()?;
        *c.symmetry() = symmetry;
        Ok(Effect::Done)
    });
    let spec = CommandSpec::new("brush.stroke", "Paint Stroke", Kind::Edit)
        .help("Paints a stroke. The same stroke paints the same on the same device.")
        .needs_document()
        .param(ParamSpec::required("layer", ParamKind::Text, "The layer's id."))
        .param(ParamSpec::optional(
            "mask",
            ParamKind::Int { min: Some(-1), max: Some(u32::MAX.into()) },
            Value::Int(-1),
            "A painted shape of the layer's mask. -1 paints on its pixels.",
        ))
        .param(ParamSpec::required("brush", ParamKind::Text, "The brush as text, for example `size=40 flow=0.5`."))
        .param(ParamSpec::required(
            "points",
            ParamKind::Text,
            "`x,y,pressure,tilt,tilt direction,rotation,time` for each point, with spaces between points. All after y may be left out.",
        ))
        .param(text_param("symmetry", "", "`x,y/angle/sectors/mirrored`. Empty for none."))
        .param(text_param("seed", "0", "Where random numbers start: a whole number."));
    set.register(spec, |c, args| {
        let whole = |name: &str| args.text(name).parse().map_err(|_| format!("{name}: `{}` is not a whole number", args.text(name)));
        let target = Target { layer: whole("layer")?, mask: u32::try_from(args.int("mask")).ok() };
        let setup = Setup { brush: read_brush(args.text("brush"))?, symmetry: read_symmetry(args.text("symmetry"))?, seed: whole("seed")? };
        c.paint(target, Stroke { setup, points: read_points(args.text("points"))? }).map(Effect::Undoable)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Curve, Input, Join, Mode, Point, Setting};

    #[derive(Default)]
    struct App {
        brush: Brush,
        symmetry: Symmetry,
        painted: Vec<(Target, Stroke)>,
    }

    impl BrushHost for App {
        fn brush(&mut self) -> &mut Brush {
            &mut self.brush
        }
        fn symmetry(&mut self) -> &mut Symmetry {
            &mut self.symmetry
        }
        fn paint(&mut self, target: Target, stroke: Stroke) -> Result<Undo<App>, String> {
            self.painted.push((target, stroke));
            Ok(Box::new(|app| drop(app.painted.pop())))
        }
    }

    fn app() -> (Registry<App>, App) {
        let mut registry = Registry::default();
        register(&mut registry);
        (registry, App::default())
    }

    fn words(text: &str) -> Value {
        Value::Text(text.into())
    }

    #[test]
    fn every_setting_has_a_command() {
        let (registry, mut app) = app();
        for s in &SETTINGS {
            let half = (s.min + s.max) / 2.0;
            registry.execute(&mut app, &Invocation::new(s.command).arg("value", Value::Float(half.into()))).unwrap();
            assert_eq!(app.brush.get(s.setting), half, "{}", s.name);
            let past = Invocation::new(s.command).arg("value", Value::Float(f64::from(s.max) + 1.0));
            assert!(registry.execute(&mut app, &past).is_err(), "{}", s.name);
            let least = Invocation::new(s.command).arg("value", Value::Float(s.min.to_string().parse().unwrap()));
            registry.execute(&mut app, &least).unwrap();
            app.brush.validate().unwrap();
        }
    }

    /// Whatever a brush can hold can be set by commands: building one with them gives the same.
    #[test]
    fn every_choice_has_a_command() {
        let (registry, mut app) = app();
        let run = |app: &mut App, i: Invocation| {
            let _ = registry.execute(app, &i).unwrap();
        };
        let real = |v: f64| Value::Float(v);
        run(&mut app, Invocation::new("brush.mode").arg("mode", words("erase")));
        run(&mut app, Invocation::new("brush.color").arg("color", words("#FF0033")));
        run(&mut app, Invocation::new("brush.second_color").arg("color", words("#003300")));
        run(&mut app, Invocation::new("brush.pigment"));
        run(&mut app, Invocation::new("brush.tip").arg("image", words("a.png")));
        run(&mut app, Invocation::new("brush.second_tip").arg("size", real(0.5)).arg("angle", real(0.25)).arg("scatter", real(1.0)));
        run(
            &mut app,
            Invocation::new("brush.grain_image").arg("image", words("p.png")).arg("scale", real(2.0)).arg("join", words("subtract")),
        );
        run(&mut app, Invocation::new("brush.smoothing").arg("amount", real(0.5)).arg("string", real(9.0)));
        run(
            &mut app,
            Invocation::new("brush.taper").arg("start", real(5.0)).arg("end", real(6.0)).arg("size", real(0.5)).arg("opacity", real(1.0)),
        );
        run(&mut app, Invocation::new("brush.drive").arg("setting", words("size")).arg("input", words("speed")).arg("span", real(50.0)));
        run(&mut app, Invocation::new("brush.drive").arg("setting", words("size")).arg("input", words("tilt")));
        run(&mut app, Invocation::new("brush.undrive").arg("setting", words("size")).arg("input", words("tilt")));
        run(
            &mut app,
            Invocation::new("brush.symmetry").arg("x", real(8.0)).arg("sectors", Value::Int(3)).arg("mirrored", Value::Bool(true)),
        );
        let mut want = Brush::default().driven(Setting::Size, Input::Speed, 50.0, Curve::rising());
        want.mode = Mode::Erase;
        (want.color, want.second_color, want.pigment) = ([1.0, 0.0, 0.2], [0.0, 0.2, 0.0], true);
        want.tip = Some("a.png".into());
        want.second_tip = Some(SecondTip { image: None, size: 0.5, angle: 0.25, scatter: 1.0, join: Join::Multiply });
        want.grain = Some(Grain { image: "p.png".into(), scale: 2.0, join: Join::Subtract, moves: false });
        (want.smoothing, want.string, want.taper_in, want.taper_out) = (0.5, 9.0, 5.0, 6.0);
        (want.taper_size, want.taper_opacity) = (0.5, 1.0);
        assert_eq!(app.brush, want);
        assert_eq!(app.symmetry, Symmetry { center: [8.0, 0.0], angle: 0.0, sectors: 3, mirrored: true });
        let whole = Invocation::new("brush.use").arg("brush", words(&write_brush(&Brush::default().with(Setting::Flow, 0.5))));
        run(&mut app, whole);
        assert_eq!(app.brush, Brush::default().with(Setting::Flow, 0.5));
        run(&mut app, Invocation::new("brush.reset"));
        assert_eq!(app.brush, Brush::default());
        assert!(
            registry
                .execute(&mut app, &Invocation::new("brush.undrive").arg("setting", words("size")).arg("input", words("tilt")))
                .is_err()
        );
        assert!(registry.execute(&mut app, &Invocation::new("brush.mode").arg("mode", words("wipe"))).is_err());
    }

    #[test]
    fn the_images_of_a_stroke_are_renamed_and_nothing_else() {
        let brush = "size=3 tip=a.png second_tip=b%20c.png/0.5/0/0/multiply grain_image=a.png/2/subtract/true";
        let mut stroke = Invocation::new("brush.stroke").arg("brush", words(brush)).arg("points", words("1,2"));
        let other = Invocation::new("brush.use").arg("brush", words(brush));
        let mut seen = vec![];
        rename_images(&mut stroke, |name| {
            seen.push(name.to_string());
            Ok::<_, ()>(format!("x/{name}"))
        })
        .unwrap();
        assert_eq!(seen, ["a.png", "b c.png", "a.png"]);
        let mut want = read_brush(brush).unwrap();
        want.images_mut().into_iter().flatten().for_each(|n| n.insert_str(0, "x/"));
        let Some(Value::Text(got)) = stroke.args.get("brush") else { panic!() };
        assert_eq!((read_brush(got).unwrap(), stroke.args.get("points")), (want, Some(&words("1,2"))));
        for mut same in [other, Invocation::new("brush.stroke").arg("brush", words("size=3 color=1,0,0"))] {
            let before = same.clone();
            rename_images(&mut same, |_| Ok::<_, ()>("no".into())).unwrap();
            assert_eq!(same, before);
        }
        assert_eq!(rename_images(&mut stroke, |_| Err("gone")), Err("gone"));
    }

    #[test]
    fn a_stroke_goes_through_its_command_unchanged_and_can_be_undone() {
        let (registry, mut app) = app();
        let brush = Brush::default().with(Setting::Size, 1.0 / 3.0);
        let setup = Setup { brush, symmetry: Symmetry { sectors: 2, ..Symmetry::default() }, seed: u64::MAX };
        let stroke = Stroke { setup, points: vec![Point::new(0.1, 0.2, 0.3), Point::new(1e6, -4.0, 17.0)] };
        for target in [Target { layer: u64::MAX, mask: None }, Target { layer: 3, mask: Some(0) }] {
            let done = registry.execute(&mut app, &stroke_invocation(target, &stroke)).unwrap();
            assert_eq!(done.invocation, stroke_invocation(target, &stroke), "every parameter is named");
            assert_eq!(app.painted, [(target, stroke.clone())]);
            done.undo.unwrap()(&mut app);
            assert!(app.painted.is_empty());
        }
    }
}
