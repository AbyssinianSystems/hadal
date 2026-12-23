// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

@group(0) @binding(0) var<storage, read> a: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read> b: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> out: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> weights: array<f32>;

const W = 3840;
const H = 2160;

// Multiply, premultiplied (W3C Compositing and Blending Level 1).
@compute @workgroup_size(256)
fn multiply(@builtin(global_invocation_id) id: vec3<u32>) {
    let s = a[id.x];
    let d = b[id.x];
    out[id.x] = s * (1.0 - d.a) + d * (1.0 - s.a) + s * d;
}

@compute @workgroup_size(8, 8)
fn blur_x(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = vec2<i32>(id.xy);
    let r = i32(arrayLength(&weights)) / 2;
    var sum = vec4(0.0);
    for (var k = -r; k <= r; k++) {
        sum += a[p.y * W + clamp(p.x + k, 0, W - 1)] * weights[k + r];
    }
    out[p.y * W + p.x] = sum;
}

@compute @workgroup_size(8, 8)
fn blur_y(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = vec2<i32>(id.xy);
    let r = i32(arrayLength(&weights)) / 2;
    var sum = vec4(0.0);
    for (var k = -r; k <= r; k++) {
        sum += a[clamp(p.y + k, 0, H - 1) * W + p.x] * weights[k + r];
    }
    out[p.y * W + p.x] = sum;
}
