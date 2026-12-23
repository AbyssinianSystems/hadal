// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

// Five premultiplied half-float layers into one frame, written tile by tile so that each tile is
// one run of memory. PIXEL and PACK are filled in by `gpu.rs`.

@group(0) @binding(0) var<storage, read> l0: array<vec2<u32>>;
@group(0) @binding(1) var<storage, read> l1: array<vec2<u32>>;
@group(0) @binding(2) var<storage, read> l2: array<vec2<u32>>;
@group(0) @binding(3) var<storage, read> l3: array<vec2<u32>>;
@group(0) @binding(4) var<storage, read> l4: array<vec2<u32>>;
@group(0) @binding(5) var<storage, read_write> frame: array<PIXEL>;

const W = 3840u;
const H = 2160u;
const TILE = 256u;
const COLS = 15u;

fn px(v: vec2<u32>) -> vec4<f32> { return vec4(unpack2x16float(v.x), unpack2x16float(v.y)); }
fn over(b: vec4<f32>, s: vec4<f32>) -> vec4<f32> { return s + b * (1.0 - s.a); }
fn multiply(b: vec4<f32>, s: vec4<f32>) -> vec4<f32> { return s * (1.0 - b.a) + b * (1.0 - s.a) + s * b; }
fn screen(b: vec4<f32>, s: vec4<f32>) -> vec4<f32> { return s + b - s * b; }

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= W || id.y >= H) { return; }
    let i = id.y * W + id.x;
    var c = px(l0[i]);
    c = multiply(c, px(l1[i]));
    c = over(c, px(l2[i]));
    c = screen(c, px(l3[i]));
    c = over(c, px(l4[i]));
    let tile = (id.y / TILE) * COLS + id.x / TILE;
    frame[tile * TILE * TILE + (id.y % TILE) * TILE + id.x % TILE] = PACK;
}
