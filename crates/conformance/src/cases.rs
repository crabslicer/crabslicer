// SPDX-License-Identifier: AGPL-3.0-only

//! What each model is tried with: ordinary layers, planes exactly on its flat faces, turned, and broken.

use orca_mesh::{Transform, TriangleMesh};
use orca_slicing::SlicingMode;

pub struct Case {
    pub name: &'static str,
    pub mesh: TriangleMesh,
    pub transform: Transform,
    pub mode: SlicingMode,
    pub heights: Vec<f32>,
}

pub fn cases_for(mesh: &TriangleMesh) -> Vec<Case> {
    let upright = Transform::IDENTITY;
    let layers = layer_heights(mesh, &upright);
    let on_vertices = vertex_heights(mesh);

    // Neither a right angle nor a round number, moved off the origin.
    let turned = turned(0.7, 0.4, [12.5, -7.25, 3.0]);
    let turned_layers = layer_heights(mesh, &turned);

    let case = |name, mesh: TriangleMesh, transform, mode, heights: &Vec<f32>| Case {
        name,
        mesh,
        transform,
        mode,
        heights: heights.clone(),
    };

    use SlicingMode::*;

    vec![
        case("layers", mesh.clone(), upright, Regular, &layers),
        case("on vertices", mesh.clone(), upright, Regular, &on_vertices),
        case("single plane", mesh.clone(), upright, Regular, &vec![layers[layers.len() / 2]]),
        case("turned", mesh.clone(), turned, Regular, &turned_layers),
        case("positive", mesh.clone(), upright, Positive, &layers),
        case("largest contour", mesh.clone(), upright, PositiveLargestContour, &layers),
        case("missing triangles", without_some_triangles(mesh), upright, Regular, &layers),
        case("flipped triangles", with_some_flipped(mesh), upright, Regular, &layers),
        case("cracked", cracked(mesh), upright, Regular, &layers),
        case("cracked and turned", cracked(mesh), turned, Regular, &turned_layers),
    ]
}

/// The middles of layers: 0.2 mm, or more for a tall model, so that a case stays quick.
fn layer_heights(mesh: &TriangleMesh, transform: &Transform) -> Vec<f32> {
    let row = transform.0[2];
    let heights =
        mesh.vertices.iter().map(|&[x, y, z]| row[0] * x as f64 + row[1] * y as f64 + row[2] * z as f64 + row[3]);
    let (low, high) = heights.fold((f64::MAX, f64::MIN), |(low, high), z| (low.min(z), high.max(z)));
    let step = ((high - low) / 300.0).max(0.2);
    let count = ((high - low) / step).ceil().max(1.0) as usize;

    (0..count).map(|layer| (low + (layer as f64 + 0.5) * step) as f32).collect()
}

/// Exactly the heights of vertices, where flat faces and corners meet the plane.
fn vertex_heights(mesh: &TriangleMesh) -> Vec<f32> {
    let mut heights: Vec<f32> = mesh.vertices.iter().map(|vertex| vertex[2]).collect();
    heights.sort_by(f32::total_cmp);
    heights.dedup();

    let step = heights.len().div_ceil(300);
    heights.into_iter().step_by(step).collect()
}

fn turned(about_z: f64, about_x: f64, [x, y, z]: [f64; 3]) -> Transform {
    let (sz, cz) = about_z.sin_cos();
    let (sx, cx) = about_x.sin_cos();

    Transform([[cz, -sz, 0.0, x], [cx * sz, cx * cz, -sx, y], [sx * sz, sx * cz, cx, z]])
}

fn without_some_triangles(mesh: &TriangleMesh) -> TriangleMesh {
    let kept = mesh.triangles.iter().enumerate().filter(|(index, _)| index % 7 != 3).map(|(_, triangle)| *triangle);

    TriangleMesh::new(mesh.vertices.clone(), kept.collect())
}

fn with_some_flipped(mesh: &TriangleMesh) -> TriangleMesh {
    let mut broken = mesh.clone();
    broken.triangles.iter_mut().step_by(5).for_each(|triangle| triangle.swap(1, 2));

    broken
}

/// Triangles that share no vertices, each corner moved up to 0.05 mm: every contour must be mended across gaps. No two
/// gaps are equal. Between equals, OrcaSlicer's choice is up to the C++ library's sort and so has no right answer.
fn cracked(mesh: &TriangleMesh) -> TriangleMesh {
    let mut broken = TriangleMesh::default();
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;

    let mut shift = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 40) as f32 / (1u64 << 24) as f32 * 0.05
    };

    for triangle in &mesh.triangles {
        let first = broken.vertices.len() as u32;

        for &vertex in triangle {
            let [x, y, z] = mesh.vertices[vertex as usize];
            broken.vertices.push([x + shift(), y + shift(), z + shift()]);
        }

        broken.triangles.push([first, first + 1, first + 2]);
    }

    broken
}
