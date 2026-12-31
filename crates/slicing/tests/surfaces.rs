// SPDX-License-Identifier: AGPL-3.0-only
// OrcaSlicer 2.4.2 has no tests for this stage by itself; the conformance tool compares it with the original.

use crabslicer_geometry::{Point, Polygon, Region};
use crabslicer_slicing::SurfaceKind::{self, *};
use crabslicer_slicing::{SliceError, Surface, SurfaceParams, find_surfaces};

/// A rectangle, in millimetres.
fn block(x: f64, y: f64, width: f64, depth: f64) -> Region {
    let corners = [(x, y), (x + width, y), (x + width, y + depth), (x, y + depth)];
    let points = corners.map(|(x, y)| Point::new((x * 1e6) as i64, (y * 1e6) as i64));

    Region::new(Polygon::new(points.to_vec()), Vec::new())
}

fn find(layers: &[Vec<Region>], params: &SurfaceParams) -> Vec<Vec<Surface>> {
    find_surfaces(layers, params, &|| false).unwrap()
}

/// The area of each kind in mm², where there is any.
fn areas(surfaces: &[Surface]) -> Vec<(SurfaceKind, f64)> {
    let area = |kind| {
        let of_kind = surfaces.iter().filter(|surface| surface.kind == kind);
        (of_kind.map(|surface| surface.region.area()).sum::<f64>() / 1e10).round() / 100.0
    };

    [Top, Bottom, Bridge, Internal].map(|kind| (kind, area(kind))).into_iter().filter(|(_, area)| *area > 0.0).collect()
}

#[test]
fn a_block_has_a_bottom_an_inside_and_a_top() {
    let layers = vec![vec![block(0.0, 0.0, 10.0, 10.0)]; 4];
    let surfaces = find(&layers, &SurfaceParams::default());

    let kinds: Vec<_> = surfaces.iter().map(|layer| areas(layer)).collect();
    assert_eq!(kinds, [[(Bottom, 100.0)], [(Internal, 100.0)], [(Internal, 100.0)], [(Top, 100.0)]]);
}

#[test]
fn a_step_is_a_top_and_an_overhang_a_bridge() {
    let (narrow, wide) = (vec![block(0.0, 0.0, 10.0, 10.0)], vec![block(0.0, 0.0, 30.0, 10.0)]);
    let layers = [wide.clone(), wide.clone(), narrow.clone(), narrow, wide.clone(), wide];
    let surfaces = find(&layers, &SurfaceParams::default());

    assert_eq!(areas(&surfaces[1]), [(Top, 200.0), (Internal, 100.0)]);
    assert_eq!(areas(&surfaces[4]), [(Bridge, 200.0), (Internal, 100.0)]);

    let supported = SurfaceParams { is_fully_supported: true, ..SurfaceParams::default() };
    assert_eq!(areas(&find(&layers, &supported)[4]), [(Bottom, 200.0), (Internal, 100.0)]);
}

#[test]
fn a_thin_plate_in_the_air_is_a_bridge_but_a_narrow_ledge_a_top() {
    let post = || block(0.0, 0.0, 10.0, 10.0);
    let layers = |width| [vec![post()], vec![post(), block(20.0, 0.0, width, 10.0)], vec![post()]];
    let params = SurfaceParams::default();

    assert_eq!(areas(&find(&layers(5.0), &params)[1]), [(Bridge, 50.0), (Internal, 100.0)]);
    // Less than three walls wide.
    assert_eq!(areas(&find(&layers(1.0), &params)[1]), [(Top, 10.0), (Internal, 100.0)]);
}

#[test]
fn a_slope_too_slight_to_matter_is_left_alone() {
    let layers =
        [vec![block(0.0, 0.0, 10.0, 10.0)], vec![block(0.0, 0.0, 10.05, 10.0)], vec![block(0.0, 0.0, 10.0, 10.0)]];

    assert_eq!(areas(&find(&layers, &SurfaceParams::default())[1]), [(Internal, 100.5)]);
}

#[test]
fn a_second_bridge_layer_is_only_where_there_is_infill() {
    let (narrow, wide) = (vec![block(0.0, 0.0, 10.0, 10.0)], vec![block(0.0, 0.0, 30.0, 10.0)]);
    let layers = [narrow, wide.clone(), wide.clone(), wide.clone(), wide];
    let params = SurfaceParams { has_second_bridge_layer: true, ..SurfaceParams::default() };

    assert_eq!(areas(&find(&layers, &SurfaceParams::default())[2]), [(Internal, 300.0)]);
    assert_eq!(areas(&find(&layers, &params)[2]), [(Bridge, 200.0), (Internal, 100.0)]);
    assert_eq!(areas(&find(&layers, &params)[3]), [(Internal, 300.0)]);

    let thick_walls = SurfaceParams { walls: 20, ..params };
    assert_eq!(areas(&find(&layers, &thick_walls)[2]), [(Internal, 300.0)]);
}

#[test]
fn a_vase_is_only_filled_at_the_bottom() {
    let layers = vec![vec![block(0.0, 0.0, 10.0, 10.0)]; 5];
    let kinds = |count| {
        let params = SurfaceParams { vase_bottom_layers: Some(count), ..SurfaceParams::default() };
        find(&layers, &params).iter().map(|layer| layer[0].kind).collect::<Vec<_>>()
    };

    assert_eq!(kinds(3), [Bottom, Internal, Top, Internal, Internal]);
    assert_eq!(kinds(1), [Bottom, Internal, Internal, Internal, Internal]);
    assert_eq!(kinds(0), [Internal; 5]);
    assert_eq!(kinds(9), [Bottom, Internal, Internal, Internal, Top]);
}

#[test]
fn layers_may_be_missing_or_empty() {
    let params = SurfaceParams { has_second_bridge_layer: true, ..SurfaceParams::default() };

    assert_eq!(find(&[], &params), Vec::<Vec<Surface>>::new());
    assert_eq!(find(&[vec![], vec![]], &params), [vec![], vec![]]);

    let surfaces = find(&[vec![block(0.0, 0.0, 5.0, 5.0)], vec![], vec![block(0.0, 0.0, 5.0, 5.0)]], &params);
    assert_eq!(areas(&surfaces[0]), [(Bottom, 25.0)]);
    assert_eq!(areas(&surfaces[2]), [(Bridge, 25.0)]);
}

#[test]
fn refuses_widths_that_make_no_sense_and_can_be_stopped() {
    let layers = [vec![block(0.0, 0.0, 5.0, 5.0)]];

    for width in [0.0, -0.4, f32::NAN, f32::INFINITY, 1e30] {
        let params = SurfaceParams { outer_wall_width: width, ..SurfaceParams::default() };
        assert_eq!(find_surfaces(&layers, &params, &|| false), Err(SliceError::OutOfRange), "{width}");
    }

    assert_eq!(find_surfaces(&layers, &SurfaceParams::default(), &|| true), Err(SliceError::Cancelled));
}
