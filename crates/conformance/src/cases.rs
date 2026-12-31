// SPDX-License-Identifier: AGPL-3.0-only

//! What each model is tried with: ordinary layers, planes exactly on its flat faces, turned, and broken.

use crabslicer_mesh::{Transform, TriangleMesh};
use crabslicer_slicing::{RegionParams, SliceParams, SlicingMode, SurfaceParams};

pub struct Case {
    pub name: &'static str,
    pub mesh: TriangleMesh,
    pub stage: Stage,
    pub params: RegionParams,
    pub heights: Vec<f32>,
}

#[derive(Clone, Copy)]
pub enum Stage {
    Contours,
    Regions,
    Surfaces(SurfaceParams),
}

pub fn cases_for(mesh: &TriangleMesh) -> Vec<Case> {
    let upright = Transform::IDENTITY;
    let layers = layer_heights(mesh, &upright);
    let on_vertices = vertex_heights(mesh);

    // Neither a right angle nor a round number, moved off the origin.
    let turned = turned(0.7, 0.4, [12.5, -7.25, 3.0]);
    let turned_layers = layer_heights(mesh, &turned);

    use SlicingMode::*;

    let with_mode = |transform, mode| RegionParams {
        slice: SliceParams { mode, transform, ..SliceParams::default() },
        ..RegionParams::default()
    };
    let case = |name, mesh: TriangleMesh, transform, mode, heights: &Vec<f32>| Case {
        name,
        mesh,
        stage: Stage::Contours,
        params: with_mode(transform, mode),
        heights: heights.clone(),
    };
    let region_case = |name, mesh: TriangleMesh, params, heights: &Vec<f32>| Case {
        name,
        mesh,
        stage: Stage::Regions,
        params,
        heights: heights.clone(),
    };

    let surface_case = |name, mesh: TriangleMesh, params, surfaces, heights: &Vec<f32>| Case {
        name,
        mesh,
        stage: Stage::Surfaces(surfaces),
        params,
        heights: heights.clone(),
    };

    let plain = with_mode(upright, Regular);
    // What OrcaSlicer closes gaps by unless told otherwise.
    let closing = RegionParams { closing_radius: 0.049, ..plain };
    let turned_closing = RegionParams { closing_radius: 0.049, ..with_mode(turned, Regular) };

    let usual = SurfaceParams::default();
    let thin = SurfaceParams { outer_wall_width: 0.1, inner_wall_width: 0.12, walls: 1, ..usual };
    let second_bridge = SurfaceParams { has_second_bridge_layer: true, ..usual };
    let supported = SurfaceParams { is_fully_supported: true, ..second_bridge };
    let vase = |layers| SurfaceParams { vase_bottom_layers: Some(layers), ..usual };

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
        region_case("regions", mesh.clone(), plain, &layers),
        region_case("regions, on vertices", mesh.clone(), closing, &on_vertices),
        region_case("regions, closing", mesh.clone(), closing, &layers),
        region_case("regions, turned", mesh.clone(), turned_closing, &turned_layers),
        region_case("regions, even-odd", mesh.clone(), with_mode(upright, EvenOdd), &layers),
        region_case("regions, positive", mesh.clone(), with_mode(upright, Positive), &layers),
        region_case("regions, largest", mesh.clone(), with_mode(upright, PositiveLargestContour), &layers),
        region_case("regions, grown", mesh.clone(), RegionParams { extra_offset: 0.3, ..closing }, &layers),
        region_case("regions, shrunk", mesh.clone(), RegionParams { extra_offset: -0.3, ..closing }, &layers),
        region_case("regions, simplified", mesh.clone(), RegionParams { resolution: 0.05, ..closing }, &layers),
        region_case("regions, overlapping", overlapping(mesh), plain, &layers),
        region_case("regions, overlapping, even-odd", overlapping(mesh), with_mode(upright, EvenOdd), &layers),
        region_case("regions, missing triangles", without_some_triangles(mesh), closing, &layers),
        region_case("regions, flipped triangles", with_some_flipped(mesh), closing, &layers),
        region_case("regions, cracked and turned", cracked(mesh), turned_closing, &turned_layers),
        surface_case("surfaces", mesh.clone(), closing, usual, &layers),
        surface_case("surfaces, on vertices", mesh.clone(), closing, usual, &on_vertices),
        surface_case("surfaces, turned", mesh.clone(), turned_closing, usual, &turned_layers),
        surface_case("surfaces, single layer", mesh.clone(), closing, usual, &vec![layers[layers.len() / 2]]),
        surface_case("surfaces, thin walls", mesh.clone(), closing, thin, &layers),
        surface_case("surfaces, second bridge", mesh.clone(), closing, second_bridge, &layers),
        surface_case(
            "surfaces, second thin bridge",
            mesh.clone(),
            turned_closing,
            SurfaceParams { has_second_bridge_layer: true, ..thin },
            &turned_layers,
        ),
        surface_case("surfaces, supported", mesh.clone(), closing, supported, &layers),
        surface_case("surfaces, vase", mesh.clone(), closing, vase(3), &layers),
        surface_case("surfaces, vase of one layer", mesh.clone(), closing, vase(1), &layers),
        surface_case("surfaces, vase without a bottom", mesh.clone(), closing, vase(0), &layers),
        surface_case("surfaces, missing triangles", without_some_triangles(mesh), closing, second_bridge, &layers),
        surface_case("surfaces, cracked and turned", cracked(mesh), turned_closing, second_bridge, &turned_layers),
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

/// The model three times, moved a little each time: once along its own sides, and once along nothing.
fn overlapping(mesh: &TriangleMesh) -> TriangleMesh {
    let mut result = TriangleMesh::default();

    for [dx, dy] in [[0.0, 0.0], [1.0, 0.0], [0.37, 0.61]] {
        let first = result.vertices.len() as u32;
        result.vertices.extend(mesh.vertices.iter().map(|&[x, y, z]| [x + dx, y + dy, z]));
        result.triangles.extend(mesh.triangles.iter().map(|triangle| triangle.map(|vertex| vertex + first)));
    }

    result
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
