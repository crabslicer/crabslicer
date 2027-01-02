// SPDX-License-Identifier: AGPL-3.0-only

//! Sines and the like. The last digit of the standard library's differs between systems, and results may not: so by
//! default all systems use the same ones.

#[cfg(not(feature = "system-math"))]
pub use libm::{acos, acosf, atan, atan2, atan2f, cos, cosf, exp, expf, powf, sin, sinf, tan, tanf};

#[cfg(feature = "system-math")]
mod system {
    pub fn acos(value: f64) -> f64 {
        value.acos()
    }

    pub fn acosf(value: f32) -> f32 {
        value.acos()
    }

    pub fn atan(value: f64) -> f64 {
        value.atan()
    }

    pub fn atan2(y: f64, x: f64) -> f64 {
        y.atan2(x)
    }

    pub fn atan2f(y: f32, x: f32) -> f32 {
        y.atan2(x)
    }

    pub fn cos(angle: f64) -> f64 {
        angle.cos()
    }

    pub fn cosf(angle: f32) -> f32 {
        angle.cos()
    }

    pub fn exp(value: f64) -> f64 {
        value.exp()
    }

    pub fn expf(value: f32) -> f32 {
        value.exp()
    }

    pub fn powf(value: f32, power: f32) -> f32 {
        value.powf(power)
    }

    pub fn sin(angle: f64) -> f64 {
        angle.sin()
    }

    pub fn sinf(angle: f32) -> f32 {
        angle.sin()
    }

    pub fn tan(angle: f64) -> f64 {
        angle.tan()
    }

    pub fn tanf(angle: f32) -> f32 {
        angle.tan()
    }
}

#[cfg(feature = "system-math")]
pub use system::*;
