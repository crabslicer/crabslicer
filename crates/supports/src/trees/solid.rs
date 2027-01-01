// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TreeSupport3D.cpp (extrude_branch, discretize_circle, triangulate_fan and
// triangulate_strip).

//! Makes a round branch around the places it goes through.

use std::f64::consts::PI;
use std::ops::Range;

use crabslicer_geometry::math;
use crabslicer_mesh::TriangleMesh;

/// How far the surface may be off, in millimetres.
const TOLERANCE: f32 = 0.015;

/// Where the middle of a branch is, and how wide it is there. In millimetres.
#[derive(Clone, Copy, Debug)]
pub struct Joint {
    pub place: [f64; 3],
    pub radius: f32,
}

/// The mesh of a branch through at least two joints, from the lowest up, and between which heights it is.
///
/// Its ends are half balls, or flat on the bed if it stands there.
pub fn round_branch(joints: &[Joint], is_on_bed: bool) -> (TriangleMesh, [f32; 2]) {
    let mut mesh = TriangleMesh::default();
    let mut ring = 0..0;
    let mut heights = [0.0; 2];
    let direction = |index: usize| normalized(minus(joints[index + 1].place, joints[index].place));
    let last = joints.len() - 1;

    for (index, &Joint { place, radius }) in joints.iter().enumerate() {
        if index == 0 && is_on_bed {
            let [x, y, z] = place.map(|part| part as f32);
            let bottom = add_point(&mut mesh, [x, y, 0.0]);
            let below = add_ring(&mut mesh, [x, y, 0.0], [0.0, 0.0, 1.0], radius);
            add_fan(&mut mesh, bottom, &below, false);

            ring = add_ring(&mut mesh, [x, y, z], [0.0, 0.0, 1.0], radius);
            add_strip(&mut mesh, &below, &ring);
        } else if index == 0 {
            let along = direction(0);
            let end = add_point(&mut mesh, moved(place, along, -f64::from(radius)));
            heights[0] = mesh.vertices[end as usize][2];

            let (steps, step) = ball_steps(radius);
            let mut angle = step;

            for index in 1..steps {
                let middle = moved_twice(place, along, -f64::from(radius), math::cosf(angle).into());
                let next = add_ring(&mut mesh, middle, along.map(|part| part as f32), radius * math::sinf(angle));

                if index == 1 {
                    add_fan(&mut mesh, end, &next, false);
                } else {
                    add_strip(&mut mesh, &ring, &next);
                }

                ring = next;
                angle += step;
            }
        } else if index == last {
            let along = direction(index - 1);
            let (steps, step) = ball_steps(radius);
            let mut angle = (PI / 2.0) as f32;

            for _ in 0..steps {
                let middle = moved_twice(place, along, f64::from(radius), math::cosf(angle).into());
                let next = add_ring(&mut mesh, middle, along.map(|part| part as f32), radius * math::sinf(angle));
                add_strip(&mut mesh, &ring, &next);

                ring = next;
                angle -= step;
            }

            let end = add_point(&mut mesh, moved(place, along, f64::from(radius)));
            heights[1] = mesh.vertices[end as usize][2];
            add_fan(&mut mesh, end, &ring, true);
        } else {
            let (before, after) = (direction(index - 1), direction(index));
            let across = normalized([0, 1, 2].map(|axis| before[axis] + after[axis]));
            let next = add_ring(&mut mesh, place.map(|part| part as f32), across.map(|part| part as f32), radius);
            add_strip(&mut mesh, &ring, &next);

            ring = next;
        }
    }

    (mesh, heights)
}

/// How many rings there are from the end of a half ball to its middle, and the angle between them.
fn ball_steps(radius: f32) -> (usize, f32) {
    let steps = (PI / (2.0 * f64::from(angle_step(radius)))).ceil() as usize;

    (steps, (PI / (2.0 * steps as f64)) as f32)
}

fn angle_step(radius: f32) -> f32 {
    (2.0 * math::acos(1.0 - f64::from(TOLERANCE / radius))) as f32
}

fn minus(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn normalized(vector: [f64; 3]) -> [f64; 3] {
    let [x, y, z] = vector;
    let squared = x * x + y * y + z * z;

    if squared > 0.0 { vector.map(|part| part / squared.sqrt()) } else { vector }
}

fn normalized_f32(vector: [f32; 3]) -> [f32; 3] {
    let [x, y, z] = vector;
    let squared = x * x + y * y + z * z;

    if squared > 0.0 { vector.map(|part| part / squared.sqrt()) } else { vector }
}

fn moved(place: [f64; 3], along: [f64; 3], by: f64) -> [f32; 3] {
    [0, 1, 2].map(|axis| (place[axis] + along[axis] * by) as f32)
}

fn moved_twice(place: [f64; 3], along: [f64; 3], by: f64, share: f64) -> [f32; 3] {
    [0, 1, 2].map(|axis| (place[axis] + along[axis] * by * share) as f32)
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn add_point(mesh: &mut TriangleMesh, place: [f32; 3]) -> u32 {
    mesh.vertices.push(place);

    mesh.vertices.len() as u32 - 1
}

fn add_ring(mesh: &mut TriangleMesh, middle: [f32; 3], across: [f32; 3], radius: f32) -> Range<u32> {
    let first = mesh.vertices.len() as u32;
    let steps = (2.0 * PI / f64::from(angle_step(radius))).ceil() as usize;
    let step = (2.0 * PI / steps as f64) as f32;
    let x = normalized_f32(cross(across, [0.0, -1.0, 0.0]));
    let y = normalized_f32(cross(across, x)).map(|part| part * radius);
    let x = x.map(|part| part * radius);
    let mut angle = 0.0f32;

    for _ in 0..steps {
        let (cos, sin) = (math::cosf(angle), math::sinf(angle));
        mesh.vertices.push([0, 1, 2].map(|axis| middle[axis] + x[axis] * cos + y[axis] * sin));
        angle += step;
    }

    first..first + steps as u32
}

fn add_fan(mesh: &mut TriangleMesh, middle: u32, ring: &Range<u32>, is_top: bool) {
    let mut before = ring.end - 1;

    for corner in ring.clone() {
        mesh.triangles.push(if is_top { [middle, before, corner] } else { [middle, corner, before] });
        before = corner;
    }
}

/// Joins two rings, always with the shorter of the two sides that are possible.
fn add_strip(mesh: &mut TriangleMesh, below: &Range<u32>, above: &Range<u32>) {
    let distance = |a: u32, b: u32| {
        let (a, b) = (mesh.vertices[a as usize], mesh.vertices[b as usize]);
        let [x, y, z] = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];

        x * x + y * y + z * z
    };

    let after = |corner: u32, ring: &Range<u32>| if corner + 1 == ring.end { ring.start } else { corner + 1 };
    let mut least = (f32::MAX, above.start);

    for corner in above.clone() {
        let distance = distance(corner, below.start);

        if distance < least.0 {
            least = (distance, corner);
        }
    }

    let (mut lower, mut upper) = (below.start, least.1);
    let (mut lower_left, mut upper_left) = (below.len(), above.len());
    let mut triangles = Vec::with_capacity(lower_left + upper_left);

    while lower_left > 0 || upper_left > 0 {
        let (next_lower, next_upper) = (after(lower, below), after(upper, above));

        let is_lower = upper_left == 0 || (lower_left > 0 && distance(next_lower, upper) < distance(next_upper, lower));

        if is_lower {
            triangles.push([lower, next_lower, upper]);
            lower_left -= 1;
            lower = next_lower;
        } else {
            triangles.push([lower, next_upper, upper]);
            upper_left -= 1;
            upper = next_upper;
        }
    }

    mesh.triangles.extend(triangles);
}
