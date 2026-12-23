// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! What [`formulas`](crate::formulas) are written in: the names WGSL has built in, for Rust, so that one
//! text means the same in both. The few functions WGSL lacks are at the top of `gpu/kernels.wgsl`.

#![allow(non_camel_case_types, non_snake_case)]

pub use crate::maths::{max, min, pow as power};
use std::ops::{Add, Mul, Sub};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct vec3f {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct vec4f {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

#[inline(always)]
pub fn vec3f(x: f32, y: f32, z: f32) -> vec3f {
    vec3f { x, y, z }
}

#[inline(always)]
pub fn vec4f(x: f32, y: f32, z: f32, w: f32) -> vec4f {
    vec4f { x, y, z, w }
}

/// The colour of a pixel, without its alpha.
#[inline(always)]
pub fn rgb(p: vec4f) -> vec3f {
    vec3f(p.x, p.y, p.z)
}

#[inline(always)]
pub fn rgba(c: vec3f, a: f32) -> vec4f {
    vec4f(c.x, c.y, c.z, a)
}

impl Add for vec3f {
    type Output = vec3f;
    #[inline(always)]
    fn add(self, o: vec3f) -> vec3f {
        vec3f(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}

impl Add<f32> for vec3f {
    type Output = vec3f;
    #[inline(always)]
    fn add(self, o: f32) -> vec3f {
        vec3f(self.x + o, self.y + o, self.z + o)
    }
}

impl Sub for vec3f {
    type Output = vec3f;
    #[inline(always)]
    fn sub(self, o: vec3f) -> vec3f {
        vec3f(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}

impl Sub<f32> for vec3f {
    type Output = vec3f;
    #[inline(always)]
    fn sub(self, o: f32) -> vec3f {
        vec3f(self.x - o, self.y - o, self.z - o)
    }
}

impl Mul<f32> for vec3f {
    type Output = vec3f;
    #[inline(always)]
    fn mul(self, by: f32) -> vec3f {
        vec3f(self.x * by, self.y * by, self.z * by)
    }
}

impl Add for vec4f {
    type Output = vec4f;
    #[inline(always)]
    fn add(self, o: vec4f) -> vec4f {
        vec4f(self.x + o.x, self.y + o.y, self.z + o.z, self.w + o.w)
    }
}

impl Sub for vec4f {
    type Output = vec4f;
    #[inline(always)]
    fn sub(self, o: vec4f) -> vec4f {
        vec4f(self.x - o.x, self.y - o.y, self.z - o.z, self.w - o.w)
    }
}

impl Mul<f32> for vec4f {
    type Output = vec4f;
    #[inline(always)]
    fn mul(self, by: f32) -> vec4f {
        vec4f(self.x * by, self.y * by, self.z * by, self.w * by)
    }
}

/// `yes` where `choice` holds. Both are worked out, so a division by zero in the other one is fine.
#[inline(always)]
pub fn select<T>(no: T, yes: T, choice: bool) -> T {
    if choice { yes } else { no }
}

#[inline(always)]
pub fn abs(v: f32) -> f32 {
    v.abs()
}

#[inline(always)]
pub fn sqrt(v: f32) -> f32 {
    v.sqrt()
}
