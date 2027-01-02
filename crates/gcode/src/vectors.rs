// SPDX-License-Identifier: AGPL-3.0-only

//! Places and directions in single precision, added up from left to right as Eigen 5 does.

pub fn minus(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub fn length_squared(vector: [f32; 3]) -> f32 {
    dot(vector, vector)
}

pub fn normalized(vector: [f32; 3]) -> [f32; 3] {
    let squared = length_squared(vector);

    if squared > 0.0 { vector.map(|value| value / squared.sqrt()) } else { vector }
}
