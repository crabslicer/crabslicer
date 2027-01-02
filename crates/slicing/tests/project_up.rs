// SPDX-License-Identifier: AGPL-3.0-only

use crabslicer_geometry::{Bounds, Polygon};
use crabslicer_mesh::TriangleMesh;
use crabslicer_slicing::{Projection, SliceError, SliceParams, project_up};

const HEIGHTS: [f32; 4] = [0.5, 1.5, 2.5, 3.5];

fn project(vertices: &[[f32; 3]], triangles: &[[u32; 3]]) -> Projection {
    let mesh = TriangleMesh { vertices: vertices.to_vec(), triangles: triangles.to_vec() };

    project_up(&mesh, &HEIGHTS, &SliceParams::default(), &|| false).unwrap()
}

/// A square of ten millimetres that rises from one side to the other, and looks down.
fn slope(low: f32, high: f32) -> Projection {
    project(&[[0.0, 0.0, low], [10.0, 0.0, high], [10.0, 10.0, high], [0.0, 10.0, low]], &[[0, 2, 1], [0, 3, 2]])
}

/// From where to where each layer reaches from left to right, in millimetres.
fn reach(projection: &Projection) -> Vec<Option<[i64; 2]>> {
    let reach = |polygons: &Vec<Polygon>| {
        Bounds::of_polygons(polygons).map(|Bounds { min, max }| [min.x / 1_000_000, max.x / 1_000_000])
    };

    projection.layers.iter().map(reach).collect()
}

#[test]
fn a_flat_face_goes_to_the_layer_above_it() {
    let projection = slope(1.0, 1.0);

    assert_eq!(reach(&projection), [None, Some([0, 10]), None, None]);

    let area: f64 = projection.layers[1].iter().map(Polygon::area).sum();

    assert_eq!(area, 1e14);
    assert!(projection.upright.is_empty());
}

#[test]
fn a_flat_face_right_in_a_plane_goes_to_the_next_one() {
    assert_eq!(reach(&slope(1.5, 1.5)), [None, None, Some([0, 10]), None]);
}

#[test]
fn a_slope_is_shared_among_the_layers() {
    let projection = slope(0.0, 4.0);

    assert_eq!(reach(&projection), [Some([0, 1]), Some([1, 3]), Some([3, 6]), Some([6, 8])]);
}

#[test]
fn what_looks_up_or_is_above_all_layers_gives_nothing() {
    let corners = [[0.0, 0.0, 1.0], [10.0, 0.0, 1.0], [10.0, 10.0, 1.0]];
    let looks_up = project(&corners, &[[0, 1, 2]]);

    assert_eq!(reach(&looks_up), [None; 4]);
    assert_eq!(reach(&slope(5.0, 5.0)), [None; 4]);
}

#[test]
fn upright_faces_are_told_apart() {
    let projection = project(&[[0.0, 0.0, 0.0], [3.0, 0.0, 0.0], [0.0, 0.0, 3.0]], &[[0, 1, 2]]);

    assert_eq!(reach(&projection), [None; 4]);

    let [face] = projection.upright[..] else { panic!("one face stands upright") };

    assert_eq!(face.middle, [1e6, 0.0, 1.0]);
    assert!(face.normal[1] < 0.0);
}

#[test]
fn a_mirrored_model_looks_the_other_way() {
    let mut params = SliceParams::default();
    params.transform.0[0][0] = -1.0;

    let mesh = TriangleMesh {
        vertices: vec![[0.0, 0.0, 1.0], [10.0, 0.0, 1.0], [10.0, 10.0, 1.0]],
        triangles: vec![[0, 2, 1]],
    };

    let projection = project_up(&mesh, &HEIGHTS, &params, &|| false).unwrap();

    assert_eq!(reach(&projection), [None, Some([-10, 0]), None, None]);
}

#[test]
fn nonsense_is_an_error() {
    let mesh = TriangleMesh { vertices: vec![[0.0; 3]; 3], triangles: vec![[0, 1, 7]] };
    let project = |mesh: &TriangleMesh, heights: &[f32], is_cancelled| {
        project_up(mesh, heights, &SliceParams::default(), &|| is_cancelled)
    };

    assert_eq!(project(&mesh, &HEIGHTS, false), Err(SliceError::NoSuchVertex));
    assert_eq!(project(&mesh, &[2.0, 1.0], false), Err(SliceError::HeightsNotAscending));

    let mesh = TriangleMesh { triangles: vec![[0, 1, 2]], ..mesh };

    assert_eq!(project(&mesh, &HEIGHTS, true), Err(SliceError::Cancelled));
    assert_eq!(project(&mesh, &[], false).map(|projection| projection.layers.len()), Ok(0));
}
