// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

// The GPU's kernels: one entry point for each function of `Kernels` that touches pixels. What they do to
// a single pixel is in `formulas.rs`, whose WGSL comes after this text; the loops do what `cpu.rs` does.

struct Params {
    // Pixels of the tile, or places in a list, to work on: x0, y0, x1, y1.
    rect: vec4i,
    // The tip and the second tip (NONE, ROUND or IMAGE), how the second joins, how the grain does.
    tips: vec4u,
    // The depth, the mode, the flags below, the lane.
    style: vec4u,
    // The first stamp or sample and how many; the first word of the result.
    range: vec4u,
    // The paint, and how much of a dab it is.
    paint: vec4f,
    // x: how much of what was picked up before stays.
    keep: vec4f,
}

// `Stamp` in `kernels.rs`.
struct Stamp {
    to: vec4f,
    second_to: vec4f,
    at: vec2f,
    second_at: vec2f,
    color: vec3f,
    hardness: f32,
    flow: f32,
    opacity: f32,
    grain: f32,
    second: f32,
    grain_at: vec2f,
    grain_step: vec2f,
    levels: array<vec4u, 3>,
    part: vec4u,
}

// `Picked` in `cpu.rs`. weight.y is 1 once it has picked up anything.
struct Lane {
    sum: vec4f,
    weight: vec4f,
    carried: vec4f,
    dab: vec4f,
}

@group(0) @binding(0) var<uniform> P: Params;
// In the wet the layer as painted so far, else the stroke alone.
@group(0) @binding(1) var<storage, read_write> tile: array<vec4f>;
@group(0) @binding(2) var<storage, read> stamps: array<Stamp>;
@group(0) @binding(2) var<storage, read> samples: array<vec2u>;
@group(0) @binding(2) var<storage, read> before: array<u32>;
// 8-bit pixels, four to a word.
@group(0) @binding(3) var<storage, read> images: array<u32>;
@group(0) @binding(4) var<storage, read_write> lanes: array<Lane>;
@group(0) @binding(4) var<storage, read_write> result: array<u32>;

const EDGE: i32 = 256;

const ROUND: u32 = 1u;
const IMAGE: u32 = 2u;
// `Join`, plus one.
const NONE: u32 = 0u;
const MULTIPLY: u32 = 1u;
const SUBTRACT: u32 = 2u;
const DARKEN: u32 = 3u;

const U8: u32 = 0u;
const U16: u32 = 1u;

// `Mode`
const PAINT: u32 = 0u;
const BEHIND: u32 = 1u;
const INSIDE: u32 = 3u;

const WET: u32 = 1u;
const PIGMENT: u32 = 2u;
const MASK: u32 = 4u;

fn is(flag: u32) -> bool {
    return (P.style.z & flag) != 0u;
}

// ---- What `vector.rs` has and WGSL does not.

fn rgb(p: vec4f) -> vec3f {
    return p.xyz;
}

fn rgba(c: vec3f, a: f32) -> vec4f {
    return vec4f(c, a);
}

// ---- Dabs.

fn texel(level: vec4u, p: vec2i, repeats: bool) -> f32 {
    let size = vec2i(level.yz);
    var q = p;
    if repeats {
        q = ((p % size) + size) % size;
    }
    if any(q < vec2i(0)) || any(q >= size) { return 0.0; }
    let i = level.x + u32(q.y * size.x + q.x);
    return unpack4x8unorm(images[i / 4u])[i % 4u];
}

fn look(level: vec4u, p: vec2f, repeats: bool) -> f32 {
    let low = floor(p);
    let f = p - low;
    let q = vec2i(clamp(low, vec2f(-1e6), vec2f(1e6)));
    return between(
        texel(level, q, repeats),
        texel(level, q + vec2i(1, 0), repeats),
        texel(level, q + vec2i(0, 1), repeats),
        texel(level, q + vec2i(1, 1), repeats),
        f.x,
        f.y,
    );
}

fn tip(kind: u32, to: vec4f, d: vec2f, hardness: f32, level: vec4u) -> f32 {
    if kind == ROUND { return round_tip(d.x, d.y, to, hardness); }
    let uv = vec2f(d.x * to.x + d.y * to.y, d.x * to.z + d.y * to.w);
    return look(level, (uv + 1.0) * vec2f(level.yz) * 0.5 - 0.5, false);
}

fn joined(t: f32, s: f32, join: u32, depth: f32) -> f32 {
    switch join {
        case MULTIPLY: { return as_deep(t, join_multiply(t, s), depth); }
        case SUBTRACT: { return as_deep(t, join_subtract(t, s), depth); }
        case DARKEN: { return as_deep(t, join_darken(t, s), depth); }
        default: { return as_deep(t, join_lighten(t, s), depth); }
    }
}

@compute @workgroup_size(8, 8)
fn stamp(@builtin(global_invocation_id) id: vec3u) {
    let pixel = P.rect.xy + vec2i(id.xy);
    if any(pixel >= P.rect.zw) { return; }
    let p = vec2f(pixel);
    let i = u32(pixel.y * EDGE + pixel.x);
    var color = tile[i];
    for (var k = P.range.x; k < P.range.x + P.range.y; k++) {
        let part = vec4i(stamps[k].part);
        if any(pixel < part.xy) || any(pixel >= part.zw) { continue; }
        let hardness = stamps[k].hardness;
        var a = tip(P.tips.x, stamps[k].to, p - stamps[k].at, hardness, stamps[k].levels[0]);
        if P.tips.y != NONE {
            let second = tip(P.tips.y, stamps[k].second_to, p - stamps[k].second_at, hardness, stamps[k].levels[1]);
            a = joined(a, second, P.tips.z, stamps[k].second);
        }
        if P.tips.w != NONE {
            let grain = look(stamps[k].levels[2], stamps[k].grain_at + p * stamps[k].grain_step, true);
            a = joined(a, grain, P.tips.w, stamps[k].grain);
        }
        if a == 0.0 { continue; }
        a *= stamps[k].flow;
        let o = stamps[k].opacity;
        if is(WET) {
            let dab = lanes[P.style.w].dab;
            if is(PIGMENT) { color = worked_pigment(color, dab, a * o); } else { color = worked(color, dab, a * o); }
        } else {
            let c = stamps[k].color;
            if is(PIGMENT) { color = laid_pigment(color, c, a, o); } else { color = laid(color, c, a, o); }
        }
    }
    tile[i] = color;
}

@compute @workgroup_size(1)
fn pick_up() {
    var sum = lanes[P.style.w].sum;
    var weight = lanes[P.style.w].weight.x;
    for (var k = P.range.x; k < P.range.x + P.range.y; k++) {
        let w = bitcast<f32>(samples[k].y);
        sum += tile[samples[k].x] * w;
        weight += w;
    }
    lanes[P.style.w].sum = sum;
    lanes[P.style.w].weight.x = weight;
}

@compute @workgroup_size(1)
fn reload() {
    let lane = lanes[P.style.w];
    var found = lane.carried;
    if lane.weight.x > 0.0 { found = lane.sum * (1.0 / lane.weight.x); }
    let carried = lerp(found, lane.carried, select(0.0, P.keep.x, lane.weight.y == 1.0));
    let paint = vec4f(P.paint.xyz, 1.0);
    var dab = worked(carried, paint, P.paint.w);
    if is(PIGMENT) { dab = worked_pigment(carried, paint, P.paint.w); }
    let has = select(lane.weight.y, 1.0, lane.weight.x > 0.0);
    lanes[P.style.w] = Lane(vec4f(0.0), vec4f(0.0, has, 0.0, 0.0), carried, dab);
}

// ---- Tiles in the plane's own form.

// The straight pixel as it was. A mask's value is an opaque grey.
fn was(i: u32) -> vec4f {
    if is(MASK) {
        var v: f32;
        switch P.style.x {
            case U8: { v = unpack4x8unorm(before[i / 4u])[i % 4u]; }
            case U16: { v = unpack2x16unorm(before[i / 2u])[i % 2u]; }
            default: { v = bitcast<f32>(before[i]); }
        }
        return vec4f(v, v, v, 1.0);
    }
    switch P.style.x {
        case U8: { return unpack4x8unorm(before[i]); }
        case U16: { return vec4f(unpack2x16unorm(before[2u * i]), unpack2x16unorm(before[2u * i + 1u])); }
        default: { return bitcast<vec4f>(vec4u(before[4u * i], before[4u * i + 1u], before[4u * i + 2u], before[4u * i + 3u])); }
    }
}

@compute @workgroup_size(8, 8)
fn start(@builtin(global_invocation_id) id: vec3u) {
    let i = id.y * u32(EDGE) + id.x;
    if is(WET) { tile[i] = premultiplied(was(i)); } else { tile[i] = vec4f(0.0); }
}

// The straight pixel with the stroke.
fn settled(i: u32) -> vec4f {
    let b = was(i);
    let s = tile[i];
    let layer = premultiplied(b);
    if is(WET) {
        if all(s == layer) { return b; }
        if P.style.y == INSIDE {
            if b.w == 0.0 || s.w == 0.0 { return b; }
            return inside_wet(b, s);
        }
        return straight(s);
    }
    if s.w == 0.0 { return b; }
    switch P.style.y {
        case PAINT: {
            if is(PIGMENT) { return straight(over_pigment(layer, s)); }
            return straight(over(layer, s));
        }
        case BEHIND: {
            if is(PIGMENT) { return straight(over_pigment(s, layer)); }
            return straight(over(s, layer));
        }
        case INSIDE: {
            if b.w == 0.0 { return b; }
            if is(PIGMENT) { return inside_pigment(b, s); }
            return inside(b, s);
        }
        default: { return straight(erased(layer, s)); }
    }
}

@compute @workgroup_size(8, 8)
fn finish(@builtin(global_invocation_id) id: vec3u) {
    let i = id.y * u32(EDGE) + id.x;
    let p = settled(i);
    let to = P.range.z;
    switch P.style.x {
        case U8: { result[to + i] = pack4x8unorm(p); }
        case U16: {
            result[to + 2u * i] = pack2x16unorm(p.xy);
            result[to + 2u * i + 1u] = pack2x16unorm(p.zw);
        }
        default: {
            let w = bitcast<vec4u>(p);
            result[to + 4u * i] = w.x;
            result[to + 4u * i + 1u] = w.y;
            result[to + 4u * i + 2u] = w.z;
            result[to + 4u * i + 3u] = w.w;
        }
    }
}

// A word of values each.
@compute @workgroup_size(8, 8)
fn finish_mask(@builtin(global_invocation_id) id: vec3u) {
    let word = id.y * u32(EDGE) + id.x;
    let to = P.range.z + word;
    switch P.style.x {
        case U8: {
            let i = 4u * word;
            result[to] = pack4x8unorm(vec4f(settled(i).x, settled(i + 1u).x, settled(i + 2u).x, settled(i + 3u).x));
        }
        case U16: { result[to] = pack2x16unorm(vec2f(settled(2u * word).x, settled(2u * word + 1u).x)); }
        default: { result[to] = bitcast<u32>(settled(word).x); }
    }
}
