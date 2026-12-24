// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

// The GPU's kernels: one entry point for each kind of work, written by hand. What they do to a single
// pixel is in `formulas.rs`; its WGSL and the `blend` function made in `blend.rs` come after this text.
// Each does what its namesake in `kernels.rs` says and what the CPU's in `cpu.rs` does.

struct Params {
    // The pixels to work on: x0, y0, x1, y1.
    rect: vec4i,
    // Where the pictures lie: x0, y0 and the width of a row. The output, then the inputs.
    out_at: vec4i,
    a_at: vec4i,
    b_at: vec4i,
    // The pixels an input covers: x0, y0, x1, y1.
    covers: vec4i,
    // What each means is said at the kernel.
    codes: vec4u,
    more_codes: vec4u,
    u: vec4f,
    v: vec4f,
    w: vec4f,
    // For each blend range: how much each channel counts, and 1 if it looks at the layer; the band.
    ranges: array<vec4f, 16>,
}

@group(0) @binding(0) var<uniform> P: Params;

// The same three buffers, as pixels, as values of a mask, or as samples packed into words.
@group(0) @binding(1) var<storage, read_write> out_px: array<vec4f>;
@group(0) @binding(1) var<storage, read_write> out_mask: array<f32>;
@group(0) @binding(1) var<storage, read_write> out_words: array<u32>;
@group(0) @binding(2) var<storage, read> a_px: array<vec4f>;
@group(0) @binding(2) var<storage, read> a_mask: array<f32>;
@group(0) @binding(2) var<storage, read> a_words: array<u32>;
@group(0) @binding(3) var<storage, read> b_px: array<vec4f>;
@group(0) @binding(3) var<storage, read> b_mask: array<f32>;

const MOST: f32 = 0x1.fffffep+127f;

// `Depth`
const U8: u32 = 0u;
const U16: u32 = 1u;

fn pixel(id: vec3u) -> vec2i {
    return P.rect.xy + vec2i(id.xy);
}

fn outside(p: vec2i) -> bool {
    return any(p >= P.rect.zw);
}

fn at(lies: vec4i, p: vec2i) -> u32 {
    return u32((p.y - lies.y) * lies.z + p.x - lies.x);
}

// ---- What `vector.rs` has and WGSL does not.

fn rgb(p: vec4f) -> vec3f {
    return p.xyz;
}

fn rgba(c: vec3f, a: f32) -> vec4f {
    return vec4f(c, a);
}

// `maths::pow`: WGSL's own may be off by more than a mask or a gamma can bear.
fn power(x: f32, y: f32) -> f32 {
    return select(0.0, exp2_of(y * log2_of(x)), x > 0.0);
}

fn log2_of(x: f32) -> f32 {
    let shifted = bitcast<u32>(x) - 0x3F3504F3u;
    let e = f32(bitcast<i32>(shifted) >> 23u);
    let m = bitcast<f32>((shifted & 0x007FFFFFu) + 0x3F3504F3u);
    let t = (m - 1.0) / (m + 1.0);
    let q = t * t;
    let atanh = t * (1.0 + q * (1.0 / 3.0 + q * (1.0 / 5.0 + q * (1.0 / 7.0 + q * (1.0 / 9.0)))));
    return e + atanh * (2.0 * 1.4426950408889634);
}

fn exp2_of(x: f32) -> f32 {
    let limited = clamp(x, -126.0, 127.99);
    let n = round(limited);
    let f = (limited - n) * 0.6931471805599453;
    let e = 1.0 + f * (1.0 + f * (0.5 + f * (1.0 / 6.0 + f * (1.0 / 24.0 + f * (1.0 / 120.0 + f * (1.0 / 720.0))))));
    let half = i32(n) >> 1u;
    return e * two_to(half) * two_to(i32(n) - half);
}

fn two_to(n: i32) -> f32 {
    return bitcast<f32>(u32(n + 127) << 23u);
}

// ---- Pictures and masks.

// u: the pixel.
@compute @workgroup_size(8, 8)
fn fill(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    out_px[at(P.out_at, p)] = P.u;
}

// u.x: the value.
@compute @workgroup_size(8, 8)
fn fill_mask(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    out_mask[at(P.out_at, p)] = P.u.x;
}

@compute @workgroup_size(8, 8)
fn copy(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    out_px[at(P.out_at, p)] = a_px[at(P.a_at, p)];
}

@compute @workgroup_size(8, 8)
fn copy_mask(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    out_mask[at(P.out_at, p)] = a_mask[at(P.a_at, p)];
}

// ---- Tiles and smaller copies. codes.x: the depth.

fn unpacked(i: u32) -> vec4f {
    switch P.codes.x {
        case U8: { return unpack4x8unorm(a_words[i]); }
        case U16: { return vec4f(unpack2x16unorm(a_words[2u * i]), unpack2x16unorm(a_words[2u * i + 1u])); }
        default: {
            let w = vec4u(a_words[4u * i], a_words[4u * i + 1u], a_words[4u * i + 2u], a_words[4u * i + 3u]);
            return bitcast<vec4f>(w);
        }
    }
}

fn pack(i: u32, p: vec4f) {
    switch P.codes.x {
        case U8: { out_words[i] = pack4x8unorm(p); }
        case U16: {
            out_words[2u * i] = pack2x16unorm(p.xy);
            out_words[2u * i + 1u] = pack2x16unorm(p.zw);
        }
        default: {
            let w = bitcast<vec4u>(p);
            out_words[4u * i] = w.x;
            out_words[4u * i + 1u] = w.y;
            out_words[4u * i + 2u] = w.z;
            out_words[4u * i + 3u] = w.w;
        }
    }
}

// What a smaller copy has: in 16 bits rounded here, for GPUs differ in how they round halves.
fn rounded(value: f32) -> f32 {
    return select(value, round(kept_steps(value)) / FULL, P.codes.x == U16);
}

fn pack_kept(i: u32, p: vec4f) {
    pack(i, vec4f(rounded(p.x), rounded(p.y), rounded(p.z), rounded(p.w)));
}

// codes.y: 1 if the samples are premultiplied already.
@compute @workgroup_size(8, 8)
fn decode(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    let sample = unpacked(at(P.a_at, p));
    out_px[at(P.out_at, p)] = select(premultiplied(sample), sample, P.codes.y == 1u);
}

@compute @workgroup_size(8, 8)
fn decode_mask(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    let i = at(P.a_at, p);
    var value: f32;
    switch P.codes.x {
        case U8: { value = unpack4x8unorm(a_words[i / 4u])[i % 4u]; }
        case U16: { value = unpack2x16unorm(a_words[i / 2u])[i % 2u]; }
        default: { value = bitcast<f32>(a_words[i]); }
    }
    out_mask[at(P.out_at, p)] = value;
}

// The two by two pixels under `p`: the first and the last, and how much the last counts across and
// down. covers: the larger picture. u.xy: `Shares`.
struct Under {
    first: vec2i,
    last: vec2i,
    share: vec2f,
}

fn under(p: vec2i) -> Under {
    let share = select(vec2f(0.5), P.u.xy, p == P.rect.zw - 1);
    return Under(2 * p, min(2 * p + 1, P.covers.zw - 1), share);
}

@compute @workgroup_size(8, 8)
fn shrink(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    let u = under(p);
    let top = lerp(a_px[at(P.a_at, u.first)], a_px[at(P.a_at, vec2i(u.last.x, u.first.y))], u.share.x);
    let bottom = lerp(a_px[at(P.a_at, vec2i(u.first.x, u.last.y))], a_px[at(P.a_at, u.last)], u.share.x);
    pack_kept(at(P.out_at, p), lerp(top, bottom, u.share.y));
}

// A mask's copy has a word for each value, rounded as if it had 16 bits.
@compute @workgroup_size(8, 8)
fn shrink_mask(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    let u = under(p);
    let top = mix(a_mask[at(P.a_at, u.first)], a_mask[at(P.a_at, vec2i(u.last.x, u.first.y))], u.share.x);
    let bottom = mix(a_mask[at(P.a_at, vec2i(u.first.x, u.last.y))], a_mask[at(P.a_at, u.last)], u.share.x);
    out_mask[at(P.out_at, p)] = rounded(mix(top, bottom, u.share.y));
}

// A finished tile. covers: the picture; what it does not cover becomes 0.
@compute @workgroup_size(8, 8)
fn encode(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    var done = vec4f(0.0);
    if all(p >= P.covers.xy) && all(p < P.covers.zw) {
        done = straight(a_px[at(P.a_at, p)]);
    }
    pack(at(P.out_at, p), done);
}

// ---- Transformed planes: `place::Job`. codes: its middle and origin; u, v and w: the rows of its
// matrix; u.w: its reach. covers: the picture; past it are no pixels, or a mask's value outside.

@compute @workgroup_size(8, 8)
fn keep(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    pack_kept(at(P.out_at, p), a_px[at(P.a_at, p)]);
}

// The pixels of the picture along one axis that a place is made from, how much each counts, and all of
// them together.
struct Taps {
    first: i32,
    count: i32,
    all: f32,
    weights: array<f32, 34>,
}

fn taps_at(place: f32, wide: f32) -> Taps {
    var taps: Taps;
    if P.u.w == 0.0 {
        taps.first = i32(floor(place + NEAREST_TIP));
        taps.count = 1;
        taps.all = 1.0;
        taps.weights[0] = 1.0;
        return taps;
    }
    let middle = place - 0.5;
    let reach = P.u.w * wide;
    taps.first = i32(floor(middle - reach)) + 1;
    taps.count = clamp(i32(ceil(middle + reach)) - taps.first, 0, 34);
    let by = 1.0 / wide;
    for (var i = 0; i < taps.count; i++) {
        let t = (f32(taps.first + i) - middle) * by;
        let weight = select(cubic(t), tent(t), P.u.w == 1.0);
        taps.weights[i] = weight;
        taps.all += weight;
    }
    return taps;
}

// Where a canvas pixel is in the picture, counted from the origin, and how far the filter widens. All
// 0 for one that is behind the viewer.
fn seen(p: vec2i) -> vec4f {
    let d = vec2f(p - bitcast<vec2i>(P.codes.xy)) + 0.5;
    let w = P.w.x * d.x + P.w.y * d.y + P.w.z;
    if w <= 0.0 { return vec4f(0.0); }
    let by = 1.0 / w;
    let u = (P.u.x * d.x + P.u.y * d.y + P.u.z) * by;
    let v = (P.v.x * d.x + P.v.y * d.y + P.v.z) * by;
    let across = widened((P.u.x - u * P.w.x) * by, (P.u.y - u * P.w.y) * by, WIDEST);
    let down = widened((P.v.x - v * P.w.x) * by, (P.v.y - v * P.w.y) * by, WIDEST);
    return vec4f(u, v, across, down);
}

// v.w: 1 to keep colours outside 0 to 1.
@compute @workgroup_size(8, 8)
fn resample(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    let place = seen(p);
    var sum = vec4f(0.0);
    if place.z > 0.0 {
        var across = taps_at(place.x, place.z);
        var down = taps_at(place.y, place.w);
        let first = bitcast<vec2i>(P.codes.zw) + vec2i(across.first, down.first);
        let start = max(P.covers.xy - first, vec2i(0));
        let stop = min(P.covers.zw - first, vec2i(across.count, down.count));
        for (var y = start.y; y < stop.y; y++) {
            var line = vec4f(0.0);
            for (var x = start.x; x < stop.x; x++) {
                line += a_px[at(P.a_at, first + vec2i(x, y))] * across.weights[x];
            }
            sum += line * down.weights[y];
        }
        sum = sum * (1.0 / (across.all * down.all));
    }
    let keeps = P.v.w == 1.0;
    out_px[at(P.out_at, p)] = settled(sum, select(0.0, -MOST, keeps), select(1.0, MOST, keeps));
}

// v.w: the value outside.
@compute @workgroup_size(8, 8)
fn resample_mask(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    let place = seen(p);
    var sum = 0.0;
    if place.z > 0.0 {
        var across = taps_at(place.x, place.z);
        var down = taps_at(place.y, place.w);
        let first = bitcast<vec2i>(P.codes.zw) + vec2i(across.first, down.first);
        let start = max(P.covers.xy - first, vec2i(0));
        let stop = min(P.covers.zw - first, vec2i(across.count, down.count));
        for (var y = start.y; y < stop.y; y++) {
            var line = 0.0;
            for (var x = start.x; x < stop.x; x++) {
                line += (a_mask[at(P.a_at, first + vec2i(x, y))] - P.v.w) * across.weights[x];
            }
            sum += line * down.weights[y];
        }
        sum = sum * (1.0 / (across.all * down.all));
    }
    out_mask[at(P.out_at, p)] = unit(P.v.w + sum);
}

// ---- Operations. codes.x: which one, by `op_codes` in `kernels.rs`; codes.y: 1 to keep colours
// outside 0 to 1; u, v and w: its settings.

fn changed(value: f32, channel: u32) -> f32 {
    switch P.codes.x {
        case 0u: { return invert(value); }
        case 1u: { return levels(value, P.u.x, P.u.y, P.u.z, P.v.x, P.v.y); }
        case 2u: { return even_levels(value, P.u.x, P.u.y, P.v.x, P.v.y); }
        default: { return slope_offset_power(value, P.u[channel], P.v[channel], P.w[channel]); }
    }
}

@compute @workgroup_size(8, 8)
fn tone(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    let s = straight(a_px[at(P.a_at, p)]);
    let keeps = P.codes.y == 1u;
    let c = clamp(
        vec3f(changed(s.x, 0u), changed(s.y, 1u), changed(s.z, 2u)),
        vec3f(select(0.0, -MOST, keeps)),
        vec3f(select(1.0, MOST, keeps)),
    );
    out_px[at(P.out_at, p)] = premultiplied(vec4f(c, s.w));
}

@compute @workgroup_size(8, 8)
fn tone_mask(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    out_mask[at(P.out_at, p)] = unit(changed(a_mask[at(P.a_at, p)], 0u));
}

// u.xy: the range.
@compute @workgroup_size(8, 8)
fn limit_alpha(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    out_px[at(P.out_at, p)] = clamp_alpha(a_px[at(P.a_at, p)], P.u.x, P.u.y);
}

// ---- Masks.

// u: the band.
@compute @workgroup_size(8, 8)
fn brightness(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    out_mask[at(P.out_at, p)] = brightness_mask(a_px[at(P.a_at, p)], P.u);
}

// u: center, width, softness.
@compute @workgroup_size(8, 8)
fn near_hue(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    out_mask[at(P.out_at, p)] = hue_mask(a_px[at(P.a_at, p)], P.u.x, P.u.y, P.u.z);
}

@compute @workgroup_size(8, 8)
fn grey(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    out_mask[at(P.out_at, p)] = detail_grey(a_px[at(P.a_at, p)]);
}

// Turns the values into how far they are from their means. u: the band.
@compute @workgroup_size(8, 8)
fn detail(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    let i = at(P.out_at, p);
    out_mask[i] = detail_mask(out_mask[i], a_mask[at(P.a_at, p)], P.u);
}

// codes.x: `Combine`; u.xy: the slope and offset that turn a shape into 1 minus it, or leave it.
@compute @workgroup_size(8, 8)
fn combine(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    let i = at(P.out_at, p);
    let m = out_mask[i];
    let s = slope_offset(a_mask[at(P.a_at, p)], P.u.x, P.u.y);
    switch P.codes.x {
        case 0u: { out_mask[i] = intersect(m, s); }
        case 1u: { out_mask[i] = add(m, s); }
        case 2u: { out_mask[i] = take_away(m, s); }
        default: { out_mask[i] = exclude(m, s); }
    }
}

// ---- Layers.

// `blend::dissolve_threshold`
fn dissolve_threshold(layer: vec2u, p: vec2u) -> f32 {
    var h = (layer.x ^ layer.y) * 0x9E3779B1u;
    for (var k = 0u; k < 2u; k++) {
        h ^= p[k];
        h = (h ^ (h >> 16u)) * 0x85EBCA6Bu;
        h = (h ^ (h >> 13u)) * 0xC2B2AE35u;
        h ^= h >> 16u;
    }
    return (f32(h >> 16u) + 0.5) / 65536.0;
}

const MASKED: u32 = 1u;
const DISSOLVES: u32 = 2u;
const HAS_ALPHA: u32 = 4u;
const ON_SOLID: u32 = 8u;

fn is(flag: u32) -> bool {
    return (P.codes.z & flag) != 0u;
}

// `Style::join`. codes: the `Way`, the `BlendMode`, the flags above, how many ranges; more_codes.xy:
// the layer's id; u.xy: the opacity and the most a blend mode may give; v and w: the factors and
// the most of `combined`.
@compute @workgroup_size(8, 8)
fn join(@builtin(global_invocation_id) id: vec3u) {
    let p = pixel(id);
    if outside(p) { return; }
    let i = at(P.out_at, p);
    let b = out_px[i];
    let s = a_px[at(P.a_at, p)];
    var m = 1.0;
    if is(MASKED) {
        m = b_mask[at(P.b_at, p)];
    }
    var t = P.u.x;
    for (var k = 0u; k < P.codes.w; k++) {
        let weights = P.ranges[2u * k];
        let own = weights.w == 1.0;
        let looked = select(b, s, own);
        t = allowed(t, looked, select(looked.w, 1.0, own || is(ON_SOLID)), weights.xyz, P.ranges[2u * k + 1u]);
    }
    if is(DISSOLVES) {
        let shows = select(1.0, s.w, is(HAS_ALPHA)) * m * t;
        t = select(0.0, 1.0, shows > dissolve_threshold(P.more_codes.xy, vec2u(p)));
        m = 1.0;
    }
    switch P.codes.x {
        case 0u: { out_px[i] = over(b, rgb(straight(s)), t); return; }
        case 1u: { out_px[i] = cover(b, s, m * t); return; }
        case 2u: { out_px[i] = lerp(b, s, m * t); return; }
        default: {}
    }
    let mixed = blend(P.codes.y, rgb(straight(b)), rgb(straight(s)), P.u.y);
    switch P.codes.x {
        case 3u: { out_px[i] = blended(b, s, mixed, m, t); }
        case 4u: { out_px[i] = combined(b, s, mixed, m, t, P.v, P.w); }
        case 5u: { out_px[i] = adjusted(b, s, mixed, m * t); }
        case 6u: { out_px[i] = tinted(b, mixed, s.w * m * t); }
        default: { out_px[i] = tinted(b, mixed, m * t); }
    }
}
