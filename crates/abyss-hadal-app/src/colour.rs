// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which of a file's colour data describes its pixels (ADR-043).

use abyss_hadal_port_image::{Colour, Depth, ImageInfo};
use colour_convert::{Sample, Space, ToSrgb};

/// How an image's samples are read.
pub struct Picked {
    pub to_srgb: ToSrgb,
    /// The file's colour data that describes them, without the rest. Empty if none does.
    pub used: Colour,
    /// What to tell the user about it, if anything.
    pub notice: Option<String>,
}

/// The conversion for an image, and the colour data behind it.
///
/// The first usable colour data wins, in the PNG specification's order: cICP, ICC, sRGB, gAMA
/// with cHRM. A file without any holds sRGB, or linear light with sRGB primaries if its samples
/// are float.
pub fn pick(info: &ImageInfo) -> Picked {
    let (sample, untagged) = match info.depth {
        Depth::U8 => (Sample::U8, Space::Srgb),
        Depth::U16 => (Sample::U16, Space::Srgb),
        Depth::F32 => (Sample::F32, Space::LinearSrgb),
    };
    let c = &info.colour;
    let spaces = [
        ("cICP colour data", c.cicp.map(Space::Cicp)),
        ("colour profile", c.icc.as_deref().map(Space::Icc)),
        ("sRGB tag", c.srgb_intent.map(|_| Space::Srgb)),
        ("gamma tag", c.gama.map(|gama| Space::Gamma { gama, chrm: c.chrm })),
    ];
    let mut refused = None;
    for (name, space) in spaces.into_iter().filter_map(|(name, space)| Some((name, space?))) {
        match ToSrgb::new(space, sample) {
            Ok(to_srgb) => {
                let hdr = || space.is_hdr().then(|| "It is an HDR image: highlights brighter than white are clipped.".to_string());
                let notice = refused.map(|why| format!("{why}, so its {name} is used instead.")).or_else(hdr);
                return Picked { to_srgb, used: only(c, space), notice };
            }
            // The first is the one that should have described the image.
            Err(why) => refused = refused.or_else(|| Some(format!("Its {name} cannot be used ({why})"))),
        }
    }
    let to_srgb = ToSrgb::new(untagged, sample).expect("needs no colour data");
    Picked { to_srgb, used: Colour::default(), notice: refused.map(|why| format!("{why}, so its colours are shown as sRGB.")) }
}

/// `c` with only what `space` was made from.
fn only(c: &Colour, space: Space<'_>) -> Colour {
    let none = Colour::default();
    match space {
        Space::Cicp(_) => Colour { cicp: c.cicp, ..none },
        Space::Icc(_) => Colour { icc: c.icc.clone(), ..none },
        Space::Srgb | Space::LinearSrgb => Colour { srgb_intent: c.srgb_intent, ..none },
        Space::Gamma { .. } => Colour { gama: c.gama, chrm: c.chrm, ..none },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use abyss_hadal_port_image::{Channels, Format};

    fn shown(depth: Depth, colour: Colour, px: [f32; 4]) -> ([u8; 4], Option<String>) {
        let info = ImageInfo { format: Format::Png, width: 1, height: 1, depth, channels: Channels::Rgba, colour, orientation: 1 };
        let Picked { to_srgb: to, notice, .. } = pick(&info);
        let bytes: Vec<u8> = match depth {
            Depth::U8 => px.map(|v| (v * 255.0).round() as u8).to_vec(),
            Depth::U16 => px.map(|v| ((v * 65535.0).round() as u16).to_ne_bytes()).concat(),
            Depth::F32 => px.map(f32::to_ne_bytes).concat(),
        };
        let mut out = [0; 4];
        to.convert(&bytes, &mut out);
        (out, notice)
    }

    const HALF: [f32; 4] = [0.5, 0.5, 0.5, 0.5];

    #[test]
    fn untagged_samples_are_srgb_and_floats_are_linear() {
        let half = |depth| shown(depth, Colour::default(), HALF);
        assert_eq!(half(Depth::U8), ([128; 4], None));
        assert_eq!(half(Depth::U16), ([128; 4], None));
        assert_eq!(half(Depth::F32), ([188, 188, 188, 128], None));
    }

    #[test]
    fn colour_data_counts_in_the_png_order() {
        // Told apart by what a mid grey becomes: linear light 188, sRGB 128, gamma 1 / 0.8 lighter.
        let linear = Some([1, 8, 0, 1]);
        let all = Colour { cicp: linear, srgb_intent: Some(0), gama: Some(80_000), ..Colour::default() };
        assert_eq!(shown(Depth::U8, all.clone(), HALF).0[0], 188);
        assert_eq!(shown(Depth::U8, Colour { cicp: None, ..all.clone() }, HALF).0[0], 128);
        let gamma = shown(Depth::U8, Colour { cicp: None, srgb_intent: None, ..all }, HALF);
        assert!((160..186).contains(&gamma.0[0]) && gamma.1.is_none(), "{gamma:?}");
    }

    #[test]
    fn unusable_colour_data_falls_back_and_says_so() {
        let bad = Colour { icc: Some(vec![1; 200]), ..Colour::default() };
        let (px, notice) = shown(Depth::U8, bad.clone(), HALF);
        let notice = notice.unwrap();
        assert_eq!(px, [128; 4]);
        assert!(notice.starts_with("Its colour profile cannot be used (") && notice.ends_with("shown as sRGB."), "{notice}");
        let (px, notice) = shown(Depth::U8, Colour { gama: Some(100_000), ..bad }, HALF);
        assert_eq!(px, [188, 188, 188, 128]);
        assert!(notice.unwrap().ends_with("so its gamma tag is used instead."));
    }

    #[test]
    fn only_the_colour_data_in_use_is_named() {
        let used = |colour: &Colour| {
            let info = ImageInfo {
                format: Format::Png,
                width: 1,
                height: 1,
                depth: Depth::U8,
                channels: Channels::Rgb,
                colour: colour.clone(),
                orientation: 1,
            };
            pick(&info).used
        };
        let gamma = Colour { gama: Some(80_000), chrm: None, ..Colour::default() };
        let tagged = Colour { srgb_intent: Some(1), ..Colour::default() };
        let broken = Colour { icc: Some(vec![1; 200]), ..Colour::default() };
        assert_eq!(used(&Colour { srgb_intent: Some(1), ..gamma.clone() }), tagged);
        assert_eq!(used(&Colour { icc: broken.icc.clone(), ..gamma.clone() }), gamma, "a broken profile is not in use");
        assert_eq!(used(&broken), Colour::default());
    }

    #[test]
    fn an_hdr_image_opens_clipped_and_says_so() {
        let (px, notice) = shown(Depth::U16, Colour { cicp: Some([9, 16, 0, 1]), ..Colour::default() }, [1.0; 4]);
        assert_eq!(px, [255; 4]);
        assert!(notice.unwrap().contains("HDR"));
    }
}
