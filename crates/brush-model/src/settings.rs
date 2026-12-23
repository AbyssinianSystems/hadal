// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The numbers of a brush that inputs can drive, in one table: names, ranges, defaults and help.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// How a drive changes a setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Joined {
    Multiplied,
    /// 1 on the curve is the setting's largest value. What goes past the range stops at it, or for an
    /// angle or a hue goes around.
    Added,
}

pub struct SettingInfo {
    pub setting: Setting,
    /// In text and commands.
    pub name: &'static str,
    /// The id and the title of its command.
    pub command: &'static str,
    pub title: &'static str,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub joined: Joined,
    pub help: &'static str,
}

macro_rules! settings {
    ($($setting:ident: $name:literal, $title:literal, $min:literal to $max:literal, $default:literal, $joined:ident, $help:literal;)*) => {
        /// What each does is in its [`SettingInfo::help`].
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Schema)]
        pub enum Setting {
            $(#[doc = $help] $setting,)*
        }

        impl Setting {
            pub const COUNT: usize = [$($name),*].len();
        }

        pub static SETTINGS: [SettingInfo; Setting::COUNT] = [$(SettingInfo {
            setting: Setting::$setting,
            name: $name,
            command: concat!("brush.", $name),
            title: concat!("Brush ", $title),
            min: $min,
            max: $max,
            default: $default,
            joined: Joined::$joined,
            help: $help,
        }),*];
    };
}

settings! {
    Size: "size", "Size", 0.1 to 5000.0, 20.0, Multiplied, "Diameter in canvas pixels.";
    Opacity: "opacity", "Opacity", 0.0 to 1.0, 1.0, Multiplied, "The most a stroke covers, however often it crosses itself. With smudge, how much each dab counts.";
    Flow: "flow", "Flow", 0.0 to 1.0, 1.0, Multiplied, "How much each dab adds.";
    Hardness: "hardness", "Hardness", 0.0 to 1.0, 0.8, Multiplied, "How far from the middle a round tip starts to fade. 1 has a sharp, smoothed edge.";
    Spacing: "spacing", "Spacing", 0.01 to 10.0, 0.1, Multiplied, "Distance between dabs, in sizes.";
    Roundness: "roundness", "Roundness", 0.01 to 1.0, 1.0, Multiplied, "Height of the tip against its width.";
    Angle: "angle", "Angle", -360.0 to 360.0, 0.0, Added, "Turns the tip clockwise, in degrees.";
    Scatter: "scatter", "Scatter", 0.0 to 10.0, 0.0, Multiplied, "How far dabs stray from the stroke, in sizes.";
    Count: "count", "Count", 1.0 to 16.0, 1.0, Multiplied, "Dabs at each step, rounded.";
    Grain: "grain", "Grain Depth", 0.0 to 1.0, 1.0, Multiplied, "How much the grain counts, if there is one.";
    Second: "second", "Second Tip Depth", 0.0 to 1.0, 1.0, Multiplied, "How much the second tip counts, if there is one.";
    Hue: "hue", "Hue Shift", -180.0 to 180.0, 0.0, Added, "Turns the paint's hue, in degrees.";
    Saturation: "saturation", "Saturation Shift", -1.0 to 1.0, 0.0, Added, "Added to the paint's saturation.";
    Brightness: "brightness", "Brightness Shift", -1.0 to 1.0, 0.0, Added, "Added to the paint's brightness.";
    ColorMix: "color_mix", "Colour Mix", 0.0 to 1.0, 0.0, Multiplied, "How much of the second colour is in the paint.";
    Smudge: "smudge", "Smudge", 0.0 to 1.0, 0.0, Multiplied, "How much of a dab is colour picked up from the layer instead of the brush's own paint. Above 0 the brush works in the wet: dabs mix with what is there.";
    Drag: "drag", "Drag", 0.0 to 1.0, 0.5, Multiplied, "How much of the picked-up colour is still there after the brush has moved by its own size.";
    Load: "load", "Paint Load", 0.0 to 10000.0, 0.0, Multiplied, "How far the brush goes, in sizes, until half of its paint is used up. 0 never runs out.";
    Thinning: "thinning", "Thinning", 0.0 to 1.0, 0.0, Multiplied, "How much the brush's own paint is thinned. Picked-up colour is not.";
}

impl Setting {
    pub fn info(self) -> &'static SettingInfo {
        &SETTINGS[self as usize]
    }

    pub fn from_name(name: &str) -> Option<Setting> {
        SETTINGS.iter().find(|s| s.name == name).map(|s| s.setting)
    }
}
