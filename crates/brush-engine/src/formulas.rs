// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a brush does to one pixel, written once for the CPU and the GPU with [`raster_engine::formulas!`],
//! whose rules apply (`docs/raster-engine.md`, "Kernels").
//!
//! Pixels are premultiplied. `a` is how much of a dab lands on a pixel.

#![allow(unused_parens)]

use raster_engine::formulas;
use raster_engine::vector::*;

formulas! {
    fn unit(v: f32) -> f32 {
        return min(max(v, 0.0), 1.0);
    }

    fn straight(p: vec4f) -> vec4f {
        let by = select(0.0, 1.0 / p.w, (p.w > 0.0));
        return rgba(rgb(p) * by, p.w);
    }

    fn premultiplied(p: vec4f) -> vec4f {
        return rgba(rgb(p) * p.w, p.w);
    }

    fn lerp(a: vec4f, b: vec4f, t: f32) -> vec4f {
        return a + (b - a) * t;
    }

    fn smooth_step(v: f32) -> f32 {
        return v * v * (3.0 - 2.0 * v);
    }

    // ---- The shape of a dab.

    /// How much a round tip covers a pixel (dx, dy) from its middle. `to` turns that into the tip's own
    /// coordinates, where its edge is a circle of radius 1: u = to.xy * d, v = to.zw * d. The tip fades
    /// from `hardness` to its edge, over a pixel at least.
    fn round_tip(dx: f32, dy: f32, to: vec4f, hardness: f32) -> f32 {
        let u = dx * to.x + dy * to.y;
        let v = dx * to.z + dy * to.w;
        let r = sqrt(u * u + v * v);
        let gx = u * to.x + v * to.z;
        let gy = u * to.y + v * to.w;
        let pixel = select(1.0, sqrt(gx * gx + gy * gy) / r, (r > 0.0));
        let fade = unit((1.0 + 0.5 * pixel - r) / max(1.0 - hardness + 0.5 * pixel, pixel));
        let softness = unit((1.0 - hardness) / pixel);
        return fade + (smooth_step(fade) - fade) * softness;
    }

    /// Between four neighbours of an image: the upper two, then the lower two.
    fn between(a: f32, b: f32, c: f32, d: f32, fx: f32, fy: f32) -> f32 {
        let upper = a + (b - a) * fx;
        let lower = c + (d - c) * fx;
        return upper + (lower - upper) * fy;
    }

    // The ways a second tip or a grain `s` joins a tip `t`.

    fn join_multiply(t: f32, s: f32) -> f32 {
        return t * s;
    }

    fn join_subtract(t: f32, s: f32) -> f32 {
        return max(t + s - 1.0, 0.0);
    }

    fn join_darken(t: f32, s: f32) -> f32 {
        return min(t, s);
    }

    fn join_lighten(t: f32, s: f32) -> f32 {
        return max(t, s);
    }

    fn as_deep(t: f32, joined: f32, depth: f32) -> f32 {
        return t + (joined - t) * depth;
    }

    // ---- Mixing colours like paint.
    //
    // Kubelka and Munk's theory (1931): a thick layer that absorbs K and scatters S reflects R, with
    // K / S = (1 - R)^2 / 2R, and in a mixture both add up by share (Duncan, 1940). A colour is spread
    // over eight bands of light from 420 to 660 nm, mixed in each, and put together again.
    //
    // The bands of red, green and blue are our own: as smooth as they can be while they stay between
    // 0.03 and 0.94, add up to 1 for white, and look like their colour to the eye of the CIE 1931
    // observer (Wyman, Sloan and Shirley's formulas, 2013). Two pairs of bands came out equal and are
    // one each here, counted twice. `rgb_of` is the way back: exact for a colour that was not mixed.
    //
    // Every paint scatters as much as it is bright. Without that, a trace of black or blue would take
    // over any mixture. The square of a colour value stands for its linear light: close to sRGB's
    // curve, and cheap. Reflection never falls below 1%, as with real paint.

    fn band(light: vec3f, r: f32, g: f32, b: f32) -> f32 {
        return 0.01 + 0.99 * (light.x * r + light.y * g + light.z * b);
    }

    fn absorbs(r: f32) -> f32 {
        return (1.0 - r) * (1.0 - r) / (2.0 * r);
    }

    /// What the mixture of two paints reflects, by what each reflects and scatters.
    fn mixture(a: f32, b: f32, sa: f32, sb: f32) -> f32 {
        let ks = (sa * absorbs(a) + sb * absorbs(b)) / (sa + sb);
        return 1.0 / (1.0 + ks + sqrt(ks * (ks + 2.0)));
    }

    fn stored(light: f32) -> f32 {
        return sqrt(unit((light - 0.01) / 0.99));
    }

    /// `t` of `b` in `a`, both straight colours, clamped to 0 to 1.
    fn pigment(a: vec3f, b: vec3f, t: f32) -> vec3f {
        let ca = vec3f(unit(a.x), unit(a.y), unit(a.z));
        let cb = vec3f(unit(b.x), unit(b.y), unit(b.z));
        let la = vec3f(ca.x * ca.x, ca.y * ca.y, ca.z * ca.z);
        let lb = vec3f(cb.x * cb.x, cb.y * cb.y, cb.z * cb.z);
        let a1 = band(la, 0.03, 0.03, 0.94);
        let a2 = band(la, 0.03, 0.073, 0.897);
        let a3 = band(la, 0.03, 0.586, 0.384);
        let a4 = band(la, 0.03, 0.94, 0.03);
        let a5 = band(la, 0.476, 0.494, 0.03);
        let a6 = band(la, 0.94, 0.03, 0.03);
        let b1 = band(lb, 0.03, 0.03, 0.94);
        let b2 = band(lb, 0.03, 0.073, 0.897);
        let b3 = band(lb, 0.03, 0.586, 0.384);
        let b4 = band(lb, 0.03, 0.94, 0.03);
        let b5 = band(lb, 0.476, 0.494, 0.03);
        let b6 = band(lb, 0.94, 0.03, 0.03);
        let sa = (1.0 - t) * (a1 + a2 + a3 + 2.0 * a4 + a5 + 2.0 * a6);
        let sb = t * (b1 + b2 + b3 + 2.0 * b4 + b5 + 2.0 * b6);
        let m1 = mixture(a1, b1, sa, sb);
        let m2 = mixture(a2, b2, sa, sb);
        let m3 = mixture(a3, b3, sa, sb);
        let m4 = mixture(a4, b4, sa, sb);
        let m5 = mixture(a5, b5, sa, sb);
        let m6 = mixture(a6, b6, sa, sb);
        let red = 0.04615713 * m1 - 0.027240684 * m2 - 0.13668168 * m3 - 0.17186399 * m4 + 0.43871248 * m5 + 0.85091674 * m6;
        let green = 0.17259273 * m3 - 0.08128474 * m1 - 0.0197563 * m2 + 0.87048596 * m4 + 0.17833138 * m5 - 0.120369 * m6;
        let blue = 0.5620951 * m1 + 0.48357254 * m2 + 0.110836305 * m3 - 0.10258244 * m4 - 0.041096088 * m5 - 0.012825434 * m6;
        let mixed = vec3f(stored(red), stored(green), stored(blue));
        return select(select(mixed, a, (t <= 0.0)), b, (t >= 1.0));
    }

    // ---- A dab on the stroke so far, `b`, which is on nothing yet.

    /// Paint `c` brings the stroke towards the opacity `o`, never past it. Where the stroke covers more
    /// than `o` already, only the colour changes.
    fn laid(b: vec4f, c: vec3f, a: f32, o: f32) -> vec4f {
        let t = a * o;
        let keep = select(1.0 - a, 1.0 - t / b.w, (b.w > o));
        return rgba(rgb(b) * keep + c * t, b.w * keep + t);
    }

    fn laid_pigment(b: vec4f, c: vec3f, a: f32, o: f32) -> vec4f {
        let sum = laid(b, c, a, o).w;
        let share = select(0.0, min(a * o / sum, 1.0), (sum > 0.0));
        return rgba(pigment(rgb(straight(b)), c, share) * sum, sum);
    }

    /// A dab of `d` in the wet: `p` is the layer as painted so far. Moves colour and alpha.
    fn worked(p: vec4f, d: vec4f, a: f32) -> vec4f {
        return lerp(p, d, a);
    }

    fn worked_pigment(p: vec4f, d: vec4f, a: f32) -> vec4f {
        let sum = p.w + (d.w - p.w) * a;
        let share = select(0.0, min(a * d.w / sum, 1.0), (sum > 0.0));
        return rgba(pigment(rgb(straight(p)), rgb(straight(d)), share) * sum, sum);
    }

    // ---- The finished stroke `s` and the layer as it was, `b`.

    fn over(b: vec4f, s: vec4f) -> vec4f {
        return s + b * (1.0 - s.w);
    }

    fn over_pigment(b: vec4f, s: vec4f) -> vec4f {
        let sum = s.w + b.w * (1.0 - s.w);
        let share = select(0.0, min(s.w / sum, 1.0), (sum > 0.0));
        return rgba(pigment(rgb(straight(b)), rgb(straight(s)), share) * sum, sum);
    }

    fn erased(b: vec4f, s: vec4f) -> vec4f {
        return b * (1.0 - s.w);
    }

    /// As on an opaque layer, with the alpha that is there. Here `b` is straight.
    fn inside(b: vec4f, s: vec4f) -> vec4f {
        return rgba(rgb(over(rgba(rgb(b), 1.0), s)), b.w);
    }

    fn inside_pigment(b: vec4f, s: vec4f) -> vec4f {
        return rgba(rgb(over_pigment(rgba(rgb(b), 1.0), s)), b.w);
    }

    /// `p` is the layer as painted in the wet.
    fn inside_wet(b: vec4f, p: vec4f) -> vec4f {
        return rgba(rgb(straight(p)), b.w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
        let m = pigment(vec3f(a[0], a[1], a[2]), vec3f(b[0], b[1], b[2]), t);
        [m.x, m.y, m.z]
    }

    #[test]
    fn paints_mix_like_paints() {
        let [r, g, b] = mix([0.05, 0.25, 0.75], [0.98, 0.85, 0.1], 0.5);
        assert!(g > 1.4 * b && g > 1.4 * r, "blue and yellow make green: {r} {g} {b}");
        let [r, g, b] = mix([0.0, 0.0, 1.0], [1.0, 1.0, 0.0], 0.6);
        assert!(g > r && g > b, "pure ones too: {r} {g} {b}");
        let [r, g, b] = mix([1.0, 0.0, 0.0], [1.0, 1.0, 0.0], 0.6);
        assert!(r > 0.9 && g > 0.25 && g < 0.6 && b < 0.25, "red and yellow make orange: {r} {g} {b}");
        let grey = mix([1.0; 3], [0.0; 3], 0.5);
        assert!(grey.iter().all(|v| (v - grey[0]).abs() < 1e-3) && grey[0] > 0.4 && grey[0] < 0.75, "{grey:?}");
    }

    /// 0.004 is a step of 8 bits.
    #[test]
    fn a_colour_mixed_with_itself_or_nothing_stays() {
        let steps = [0.0, 0.1, 0.35, 0.5, 0.9, 1.0];
        for r in steps {
            for g in steps {
                for b in steps {
                    let c = [r, g, b];
                    assert_eq!([mix(c, [0.2; 3], 0.0), mix([0.2; 3], c, 1.0)], [c, c]);
                    for t in [1e-6, 0.4, 0.999_999] {
                        let m = mix(c, c, t);
                        assert!(m.iter().zip(&c).all(|(a, b)| (a * a - b * b).abs() < 2e-6), "{c:?} became {m:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn dabs_reach_their_opacity_and_no_more() {
        let mut b = vec4f(0.0, 0.0, 0.0, 0.0);
        for _ in 0..60 {
            b = laid(b, vec3f(1.0, 0.5, 0.0), 0.3, 0.6);
        }
        assert!((b.w - 0.6).abs() < 1e-6 && (b.x - 0.6).abs() < 1e-6, "{b:?}");
        let less = laid(b, vec3f(0.0, 0.0, 1.0), 0.5, 0.2);
        assert!((less.w - 0.6).abs() < 1e-6 && less.z > 0.09, "only the colour changes: {less:?}");
        let full = laid(b, vec3f(0.0, 0.0, 1.0), 1.0, 1.0);
        assert_eq!(full, vec4f(0.0, 0.0, 1.0, 1.0));
        assert_eq!(laid(vec4f(0.0, 0.0, 0.0, 0.0), vec3f(1.0, 1.0, 1.0), 0.5, 0.0).w, 0.0);
    }

    /// The covered area is the circle's, wherever it lies between pixels.
    #[test]
    fn a_hard_round_tip_covers_its_area() {
        for radius in [0.5f32, 1.0, 3.3, 20.0] {
            for (cx, cy) in [(0.0, 0.0), (0.5, 0.5), (0.3, -0.2)] {
                let to = vec4f(1.0 / radius, 0.0, 0.0, 1.0 / radius);
                let sum: f32 = (-25..=25)
                    .flat_map(|y| (-25..=25).map(move |x| (x, y)))
                    .map(|(x, y)| round_tip(x as f32 - cx, y as f32 - cy, to, 1.0))
                    .sum();
                let area = std::f32::consts::PI * radius * radius;
                let most = if radius < 3.0 { 0.5 / radius / radius } else { 0.06 };
                assert!((sum / area - 1.0).abs() < most, "radius {radius} at {cx}, {cy}: {sum} of {area}");
            }
        }
    }
}
