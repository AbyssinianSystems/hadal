// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

// The box blur, one direction at a time. `gpu/mod.rs` puts this text in twice: with VALUE for a pixel
// and for a mask's value.
//
// A window can be a thousand pixels wide. So the sums of 16 pixels at a time are made first, and a
// window takes those that lie in it whole, then the pixels left at its ends. Where the 16 start counts
// from the canvas edge, not the picture's, so a pixel adds up the same numbers in the same order
// whatever part of the canvas is worked on.

// codes.x: 0 across, 1 down. covers: the input.

fn along_VALUE(p: vec2i, i: i32) -> vec2i {
    return select(vec2i(i, p.y), vec2i(p.x, i), P.codes.x == 1u);
}

// Works on blocks: along the blur, a pixel stands for 16. One that is not whole is never used.
@compute @workgroup_size(8, 8)
fn sums_VALUE(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    let down = P.codes.x;
    let start = 16 * p[down];
    var sum = TYPE(0.0);
    if start >= P.covers[down] && start + 15 < P.covers[down + 2u] {
        for (var i = start; i < start + 16; i++) {
            sum += a_VALUE[at(P.a_at, along_VALUE(p, i))];
        }
    }
    out_VALUE[at(P.out_at, p)] = sum;
}

// b: the sums. codes.y: `Window::whole`; u: `Window::part` and `Window::share`.
@compute @workgroup_size(8, 8)
fn blur_VALUE(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    let down = P.codes.x;
    let whole = i32(P.codes.y);
    let first = P.covers[down];
    let last = P.covers[down + 2u] - 1;
    let start = p[down] - whole;
    let end = p[down] + whole;
    // Past the edges the nearest value repeats.
    var sum = a_VALUE[at(P.a_at, along_VALUE(p, first))] * f32(max(first - start, 0))
        + a_VALUE[at(P.a_at, along_VALUE(p, last))] * f32(max(end - last, 0));
    let stop = min(end, last);
    var i = max(start, first);
    while i <= stop {
        if i % 16 == 0 && i + 15 <= stop {
            sum += b_VALUE[at(P.b_at, along_VALUE(p, i / 16))];
            i += 16;
        } else {
            sum += a_VALUE[at(P.a_at, along_VALUE(p, i))];
            i += 1;
        }
    }
    if P.u.x > 0.0 {
        let before = a_VALUE[at(P.a_at, along_VALUE(p, max(start - 1, first)))];
        let after = a_VALUE[at(P.a_at, along_VALUE(p, min(end + 1, last)))];
        sum += (before + after) * P.u.x;
    }
    out_VALUE[at(P.out_at, p)] = sum * P.u.y;
}
