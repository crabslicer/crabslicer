// SPDX-License-Identifier: AGPL-3.0-only
// Partly ported from OrcaSlicer 2.5.5: test_support_material.cpp, test_tree_support.cpp.

//! Supports with the branches of a tree.

use crabslicer_geometry::{Point, Polygon, path_length};
use crabslicer_supports::{
    Model, PrintedSupport, SupportAreas, SupportLayer, SupportLine, SupportParams, TreeParams, draw_supports,
    find_support_areas,
};
use crabslicer_toolpaths::ToolpathError;

use crate::{Block, MM, heights_of, overhang, table, usual, with_model};

fn trees() -> SupportParams {
    SupportParams { tree: Some(TreeParams::default()), ..usual() }
}

fn with_tree(tree: TreeParams) -> SupportParams {
    SupportParams { tree: Some(tree), ..usual() }
}

fn areas(blocks: &[Block], params: &SupportParams) -> SupportAreas {
    with_model(blocks, &heights_of(blocks, params), params, |model| find_support_areas(model, params, &|| false))
        .unwrap()
}

fn lines(blocks: &[Block], params: &SupportParams) -> Vec<PrintedSupport> {
    with_model(blocks, &heights_of(blocks, params), params, |model| {
        let areas = find_support_areas(model, params, &|| false)?;

        draw_supports(model, areas, params, &|| false)
    })
    .unwrap()
}

fn lines_of(layer: &PrintedSupport) -> impl Iterator<Item = &SupportLine> {
    layer.parts.iter().flat_map(|part| &part.lines)
}

/// The layers with dense lines, and those with others.
fn count(layers: &[PrintedSupport]) -> (usize, usize) {
    let with =
        |is_dense: bool| layers.iter().filter(|layer| lines_of(layer).any(|line| line.is_dense == is_dense)).count();

    (with(true), with(false))
}

/// In square millimetres.
fn area(layer: &SupportLayer) -> f64 {
    layer.areas.iter().map(Polygon::area).sum::<f64>() / (MM * MM)
}

/// In millimetres.
fn length(layers: &[PrintedSupport], is_dense: bool) -> f64 {
    let lines = layers.iter().flat_map(lines_of).filter(|line| line.is_dense == is_dense);

    lines.flat_map(|line| &line.pieces).map(|piece| path_length(&piece.path)).sum::<f64>() / MM
}

#[test]
fn there_are_as_many_dense_layers_below_the_model_as_wanted() {
    for wanted in [0, 1, 3, 4] {
        let params = SupportParams { top_interface_layers: wanted, bottom_interface_layers: 0, ..trees() };
        let (dense, others) = count(&lines(&overhang(), &params));

        assert_eq!(dense, wanted as usize);
        assert!(others > 0);
    }
}

#[test]
fn what_stands_on_the_model_has_dense_layers_too() {
    let with_gap = |bottom_interface_gap: f64| {
        let params =
            SupportParams { top_interface_layers: 0, bottom_interface_layers: 6, bottom_interface_gap, ..trees() };

        length(&lines(&table(), &params), true)
    };

    assert!(with_gap(4.0) > 0.0);
    assert!(with_gap(0.0) > with_gap(4.0) * 1.5);
}

#[test]
fn branches_reach_from_the_bed_to_the_gap_below_a_roof() {
    let supports = areas(&overhang(), &trees());
    let highest = supports.top_contacts.iter().map(|layer| layer.top).fold(0.0, f64::max);

    assert!((highest - 9.8).abs() < 1e-6, "{highest}");
    assert_eq!(supports.between[0].bottom, 0.0);

    for pair in supports.between.windows(2) {
        assert!((pair[1].bottom - pair[0].top).abs() < 1e-6);
    }

    // They take far less than the 200 square millimetres below the roof.
    let middle = supports.between.iter().find(|layer| layer.top > 4.0).unwrap();

    assert!((1.0..100.0).contains(&area(middle)), "{}", area(middle));
}

#[test]
fn every_layer_below_a_low_overhang_is_printed() {
    // Single tips hold the short overhang, and a whole area the long one.
    for reach in [0.5, 2.0] {
        let plate = [[-reach, 10.0 + reach], [-reach, 10.0 + reach], [0.8, 2.8]];
        let blocks = [[[0.0, 10.0], [0.0, 10.0], [0.0, 1.0]], plate];
        let tree = TreeParams { branch_diameter: 2.0, tip_diameter: 2.0, ..TreeParams::default() };

        let params =
            SupportParams { top_gap: 0.2, top_interface_layers: 2, leaves_out_small: false, ..with_tree(tree) };

        let layers = lines(&blocks, &params);

        // There are 0.8 mm below the plate, and the gap takes one layer of 0.2 mm.
        assert_eq!(layers.len(), 3, "{reach}");
        assert!(layers.iter().all(|layer| lines_of(layer).count() > 0), "{reach}");
    }
}

#[test]
fn branches_go_around_the_model() {
    let supports = areas(&overhang(), &trees());

    for point in supports.between.iter().flat_map(|layer| &layer.areas).flat_map(|area| &area.points) {
        let beside = [point.x, point.y].map(|length| length as f64 / MM).map(|at| (at - 10.0).max(-at).max(0.0));

        // Near what hangs over, half the width of the outer wall is enough.
        assert!(beside[0].hypot(beside[1]) > 0.2, "{point:?}");
    }
}

#[test]
fn only_branches_to_the_bed_are_left_if_nothing_may_stand_on_the_model() {
    // The roof is as wide as the foot, and branches from its edge get around that.
    let on_bed = areas(&table(), &SupportParams { is_on_bed_only: true, ..trees() });

    assert!(on_bed.bottom_contacts.is_empty());

    for layer in on_bed.between.iter().filter(|layer| layer.top < 1.9) {
        for point in layer.areas.iter().flat_map(|area| &area.points) {
            let is_in_foot = [point.x, point.y].into_iter().all(|at| (0..40_000_000).contains(&at));

            assert!(!is_in_foot, "{} mm: {point:?}", layer.top);
        }
    }
}

#[test]
fn nothing_is_printed_beside_the_bed() {
    let params = trees();
    let corners = [(-5, -1), (22, -1), (22, 11), (-5, 11)];
    let bed = corners.map(|(x, y)| Point::new(x * 1_000_000, y * 1_000_000));

    let layers = with_model(&overhang(), &heights_of(&overhang(), &params), &params, |model| {
        let model = Model { bed: &bed, ..*model };
        let areas = find_support_areas(&model, &params, &|| false).unwrap();

        draw_supports(&model, areas, &params, &|| false).unwrap()
    });

    let farthest = |layers: &[PrintedSupport]| {
        let pieces = layers.iter().flat_map(lines_of).flat_map(|line| &line.pieces);

        pieces.flat_map(|piece| &piece.path).map(|point| point.x).max().unwrap()
    };

    assert!(farthest(&layers) <= 22_000_000);
    assert!(farthest(&lines(&overhang(), &params)) > 22_000_000);
}

#[test]
fn branches_are_hollow_unless_they_are_to_be_filled() {
    let thick = TreeParams { branch_diameter: 8.0, walls: 1, ..TreeParams::default() };
    let length = |tree: TreeParams| length(&lines(&overhang(), &with_tree(tree)), false);
    let hollow = length(thick);

    assert!(length(TreeParams { walls: 2, ..thick }) > hollow * 1.3);
    assert!(length(TreeParams { is_filled: true, ..thick }) > hollow);
}

#[test]
fn nothing_to_hold_up_gives_nothing_to_print() {
    let block = [[0.0, 10.0], [0.0, 10.0], [0.0, 5.0]];

    assert_eq!(areas(&[block], &trees()), SupportAreas::default());
    assert_eq!(lines(&[block], &trees()), Vec::new());
}

#[test]
fn what_makes_no_sense_is_an_error() {
    let usual = TreeParams::default();

    let senseless = [
        TreeParams { angle: f64::NAN, ..usual },
        TreeParams { slow_angle: -1.0, ..usual },
        TreeParams { diameter_angle: 91.0, ..usual },
        TreeParams { branch_diameter: 0.0, ..usual },
        TreeParams { tip_diameter: f64::INFINITY, ..usual },
        TreeParams { tip_density: 0.0, ..usual },
        TreeParams { resolution: -0.1, ..usual },
    ];

    for tree in senseless {
        let params = with_tree(tree);
        let heights = heights_of(&overhang(), &params);
        let result = with_model(&overhang(), &heights, &params, |model| find_support_areas(model, &params, &|| false));

        assert_eq!(result, Err(ToolpathError::OutOfRange), "{tree:?}");
    }
}

#[test]
fn it_can_be_stopped() {
    let params = trees();
    let heights = heights_of(&overhang(), &params);

    with_model(&overhang(), &heights, &params, |model| {
        assert_eq!(find_support_areas(model, &params, &|| true), Err(ToolpathError::Cancelled));
    });
}
