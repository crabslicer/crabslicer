// SPDX-License-Identifier: AGPL-3.0-only

use std::sync::atomic::{AtomicUsize, Ordering};

use orca_geometry::Scale;
use orca_mesh::{Transform, TriangleMesh};
use orca_slicing::{SliceError, SliceParams, SlicingMode, slice_mesh};

fn cube() -> TriangleMesh {
    TriangleMesh::new(
        vec![
            [20., 20., 0.],
            [20., 0., 0.],
            [0., 0., 0.],
            [0., 20., 0.],
            [20., 20., 20.],
            [0., 20., 20.],
            [0., 0., 20.],
            [20., 0., 20.],
        ],
        vec![
            [0, 1, 2],
            [0, 2, 3],
            [4, 5, 6],
            [4, 6, 7],
            [0, 4, 7],
            [0, 7, 1],
            [1, 7, 6],
            [1, 6, 2],
            [2, 6, 5],
            [2, 5, 3],
            [4, 0, 3],
            [4, 3, 5],
        ],
    )
}

fn areas(mesh: &TriangleMesh, heights: &[f32], params: SliceParams) -> Vec<Vec<f64>> {
    let layers = slice_mesh(mesh, heights, &params, &|| false).unwrap();
    let unit = params.scale.mm_per_unit();

    layers.iter().map(|layer| layer.iter().map(|polygon| (polygon.area() * unit * unit).round()).collect()).collect()
}

// Ported from OrcaSlicer 2.4.2: tests/fff_print/test_trianglemesh.cpp, "TriangleMesh: slice behavior". Its slices also
// pass through Clipper, which is not ported yet; for these shapes the contours are the same. Its list of heights has an
// 8 before the 6, by mistake it seems; heights must ascend here.
mod ported {
    use super::*;

    #[test]
    fn a_cube_gives_one_full_square_on_every_layer() {
        let heights = [0.0001, 2., 4., 6., 8., 8., 10., 12., 14., 16., 18., 20.];

        assert_eq!(areas(&cube(), &heights, SliceParams::default()), vec![vec![400.0]; 12]);
    }

    fn irregular() -> TriangleMesh {
        TriangleMesh::new(
            vec![
                [0., 0., 0.],
                [0., 0., 20.],
                [0., 5., 0.],
                [0., 5., 20.],
                [50., 0., 0.],
                [50., 0., 20.],
                [15., 5., 0.],
                [35., 5., 0.],
                [15., 20., 0.],
                [50., 5., 0.],
                [35., 20., 0.],
                [15., 5., 10.],
                [50., 5., 20.],
                [35., 5., 10.],
                [35., 20., 10.],
                [15., 20., 10.],
            ],
            vec![
                [0, 1, 2],
                [2, 1, 3],
                [1, 0, 4],
                [5, 1, 4],
                [0, 2, 4],
                [4, 2, 6],
                [7, 6, 8],
                [4, 6, 7],
                [9, 4, 7],
                [7, 8, 10],
                [2, 3, 6],
                [11, 3, 12],
                [7, 12, 9],
                [13, 12, 7],
                [6, 3, 11],
                [11, 12, 13],
                [3, 1, 5],
                [12, 3, 5],
                [5, 4, 9],
                [12, 5, 9],
                [13, 7, 10],
                [14, 13, 10],
                [8, 15, 10],
                [10, 15, 14],
                [6, 11, 8],
                [8, 11, 15],
                [15, 11, 13],
                [14, 15, 13],
            ],
        )
    }

    #[test]
    fn a_plane_on_a_top_face_includes_it() {
        assert_eq!(areas(&irregular(), &[5.0, 10.0], SliceParams::default()), [[550.0], [550.0]]);
    }

    #[test]
    fn a_mirrored_model_includes_what_was_its_bottom() {
        // OrcaSlicer's test slices at -5 and then -10.
        let mut mesh = irregular();
        mesh.vertices.iter_mut().for_each(|vertex| vertex[2] = -vertex[2]);
        mesh.triangles.iter_mut().for_each(|triangle| triangle.swap(1, 2));

        for layer in areas(&mesh, &[-10.0, -5.0], SliceParams::default()) {
            assert!(layer[0] > 0.0);
        }
    }
}

#[test]
fn a_plane_on_the_bottom_face_leaves_it_out() {
    assert_eq!(
        areas(&cube(), &[-1.0, 0.0, 0.1, 20.0, 20.1], SliceParams::default()),
        [vec![], vec![], vec![400.0], vec![400.0], vec![],]
    );
}

#[test]
fn a_hole_runs_clockwise_unless_the_mode_closes_it() {
    // A smaller cube inside the first, turned inside out.
    let mut mesh = cube();
    let inner = cube();
    mesh.vertices.extend(inner.vertices.iter().map(|vertex| vertex.map(|value| value * 0.5 + 5.0)));
    mesh.triangles.extend(inner.triangles.iter().map(|&[a, b, c]| [a + 8, c + 8, b + 8]));

    let with_mode = |mode| {
        let mut layers = areas(&mesh, &[10.0], SliceParams { mode, ..SliceParams::default() });
        layers[0].sort_by(f64::total_cmp);
        layers.remove(0)
    };

    assert_eq!(with_mode(SlicingMode::Regular), [-100.0, 400.0]);
    assert_eq!(with_mode(SlicingMode::Positive), [100.0, 400.0]);
    assert_eq!(with_mode(SlicingMode::PositiveLargestContour), [400.0]);
}

#[test]
fn the_scale_belongs_to_the_job() {
    let large = SliceParams { scale: Scale::LARGE_PRINTER, ..SliceParams::default() };
    let coarse = slice_mesh(&cube(), &[5.0, 6.0], &large, &|| false).unwrap();
    let largest = coarse[0][0].points.iter().map(|point| point.x).max();

    assert_eq!(largest, Some(2_000_000));
    assert_eq!(areas(&cube(), &[5.0, 6.0], large), areas(&cube(), &[5.0, 6.0], SliceParams::default()));
}

#[test]
fn the_transform_is_applied_first() {
    let transform = Transform([[2.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 100.0]]);
    let params = SliceParams { transform, ..SliceParams::default() };

    assert_eq!(areas(&cube(), &[10.0, 110.0], params), [vec![], vec![800.0]]);
}

#[test]
fn stops_when_cancelled() {
    let calls = AtomicUsize::new(0);
    let after_the_first = || calls.fetch_add(1, Ordering::Relaxed) > 0;

    let outcome = slice_mesh(&cube(), &[1.0, 2.0], &SliceParams::default(), &after_the_first);
    assert_eq!(outcome, Err(SliceError::Cancelled));
}

#[test]
fn refuses_input_it_cannot_slice() {
    let slice = |mesh: &TriangleMesh, heights: &[f32]| slice_mesh(mesh, heights, &SliceParams::default(), &|| false);

    assert_eq!(slice(&cube(), &[2.0, 1.0]), Err(SliceError::HeightsNotAscending));
    assert_eq!(slice(&cube(), &[f32::NAN]), Err(SliceError::HeightsNotAscending));
    assert_eq!(slice(&TriangleMesh::new(vec![[0.0; 3]], vec![[0, 1, 2]]), &[1.0]), Err(SliceError::NoSuchVertex));
    assert_eq!(slice(&cube(), &[]), Ok(vec![]));
    assert_eq!(slice(&TriangleMesh::default(), &[1.0]), Ok(vec![vec![]]));
}
