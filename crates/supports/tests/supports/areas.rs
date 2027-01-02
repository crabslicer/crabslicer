// SPDX-License-Identifier: AGPL-3.0-only
// Partly ported from OrcaSlicer 2.5.5: test_support_material.cpp.

//! Where supports are.

use crabslicer_geometry::Polygon;
use crabslicer_slicing::LayerHeights;
use crabslicer_supports::{
    Model, Requests, ShapeStyle, SupportAreas, SupportLayer, SupportParams, Threshold, find_support_areas,
};
use crabslicer_toolpaths::{Length, ToolpathError};

use crate::{Block, MM, heights_of, overhang, table, usual, with_model};

fn try_supports(
    blocks: &[Block],
    heights: &LayerHeights,
    params: &SupportParams,
    is_cancelled: bool,
) -> Result<SupportAreas, ToolpathError> {
    with_model(blocks, heights, params, |model| find_support_areas(model, params, &|| is_cancelled))
}

fn supports(blocks: &[Block], params: &SupportParams) -> SupportAreas {
    try_supports(blocks, &heights_of(blocks, params), params, false).unwrap()
}

fn all(supports: &SupportAreas) -> impl Iterator<Item = &SupportLayer> {
    supports.top_contacts.iter().chain(&supports.bottom_contacts).chain(&supports.between)
}

/// The different tops of layers, from the lowest up.
fn tops(supports: &SupportAreas) -> Vec<f64> {
    let mut tops: Vec<f64> = all(supports).map(|layer| layer.top).collect();
    tops.sort_by(f64::total_cmp);
    tops.dedup_by(|a, b| (*a - *b).abs() < 1e-4);

    tops
}

fn area(layer: &SupportLayer) -> f64 {
    layer.areas.iter().map(Polygon::area).sum::<f64>() / (MM * MM)
}

#[test]
fn heights_of_layers_stay_within_their_limits() {
    // A box of 20 mm with a hole right through it, from 5 to 15 mm.
    let blocks = [
        [[0.0, 20.0], [0.0, 20.0], [0.0, 5.0]],
        [[0.0, 5.0], [0.0, 20.0], [4.0, 16.0]],
        [[15.0, 20.0], [0.0, 20.0], [4.0, 16.0]],
        [[0.0, 20.0], [0.0, 20.0], [15.0, 20.0]],
    ];

    for (layer_height, first) in [(0.2, 0.4), (0.2, 0.3), (0.4, 0.4)] {
        let params = SupportParams { most_height: 0.4, ..SupportParams::usual(0.4, layer_height).unwrap() };
        let count = ((20.0 - first) / layer_height).round() as usize + 1;
        let heights = LayerHeights::even(first, layer_height, count);

        let supports = try_supports(&blocks, &heights, &params, false).unwrap();
        let tops = tops(&supports);

        assert!(tops.len() > 20);
        assert_eq!(tops[0], first);

        for pair in tops.windows(2) {
            assert!(pair[1] - pair[0] > params.least_height - 1e-4, "{first}: {pair:?}");
            assert!(pair[1] - pair[0] < params.most_height + 1e-4, "{first}: {pair:?}");
        }
    }
}

#[test]
fn supports_reach_from_the_bed_to_the_gap_below_a_roof() {
    let supports = supports(&overhang(), &usual());
    let [contact] = &supports.top_contacts[..] else { panic!("one roof has one contact") };

    assert!((contact.top - 9.8).abs() < 1e-9);
    assert!(supports.bottom_contacts.is_empty());
    assert_eq!(supports.between[0].bottom, 0.0);

    // Without a hole on the way, and all as large as the roof.
    for pair in supports.between.windows(2) {
        assert!((pair[1].bottom - pair[0].top).abs() < 1e-9);
    }

    assert!(supports.between.iter().all(|layer| area(layer) > 190.0));
}

#[test]
fn no_support_touches_the_side_of_the_model() {
    for style in [ShapeStyle::Grid, ShapeStyle::Snug] {
        let supports = supports(&overhang(), &SupportParams { style, ..usual() });

        // Cells of the grid may reach around the corners of the column, as far from it as beside it.
        for point in supports.between.iter().flat_map(|layer| &layer.areas).flat_map(|area| &area.points) {
            let [x, y] = [point.x, point.y].map(|length| length as f64 / MM);
            let beside = [x, y].map(|length| (length - 10.0).max(-length).max(0.0));
            let distance = beside[0].hypot(beside[1]);

            assert!(distance > 0.349, "{style:?}: {point:?}");
        }
    }
}

#[test]
fn supports_stand_on_the_model_unless_only_the_bed_is_allowed() {
    let on_model = supports(&table(), &usual());
    let on_bed = supports(&table(), &SupportParams { is_on_bed_only: true, ..usual() });

    assert!(!on_model.top_contacts.is_empty());
    assert!((on_model.bottom_contacts[0].bottom - 2.0).abs() < 1e-9);
    assert!((on_model.bottom_contacts[0].printed_bottom() - 2.2).abs() < 1e-6);

    assert!(on_bed.bottom_contacts.is_empty());
    assert_eq!(all(&on_bed).map(area).sum::<f64>(), 0.0);
}

#[test]
fn the_first_layers_can_be_supported_alone() {
    let none = SupportParams { finds_overhangs: false, ..usual() };
    let enforced = SupportParams { enforced_layers: 100, ..none };

    assert_eq!(supports(&overhang(), &none), SupportAreas::default());
    assert!(!supports(&overhang(), &enforced).top_contacts.is_empty());
    assert_eq!(supports(&overhang(), &SupportParams { enforced_layers: 20, ..none }), SupportAreas::default());
}

#[test]
fn a_column_stays_in_place_beside_a_lower_support() {
    // Two roofs on poles, far apart: a low one and a high one. Above the low one, the grid has other limits.
    let blocks = [
        [[0.0, 4.0], [0.0, 4.0], [0.0, 6.0]],
        [[4.0, 20.0], [0.0, 10.0], [5.0, 6.0]],
        [[0.0, 4.0], [62.0, 66.0], [0.0, 30.0]],
        [[4.0, 20.0], [56.0, 72.0], [29.0, 30.0]],
    ];

    let params = SupportParams { has_own_heights: false, ..SupportParams::usual(0.4, 0.16).unwrap() };
    let supports = supports(&blocks, &params);

    let lowest = |from: f64, to: f64| {
        let layers = supports.between.iter().filter(move |layer| layer.top > from && layer.top < to);
        let points = layers.flat_map(|layer| &layer.areas).flat_map(|area| &area.points).map(|point| point.y);

        points.filter(|&y| y as f64 > 40.0 * MM).min().unwrap()
    };

    assert!((lowest(1.0, 4.0) - lowest(8.0, 25.0)).abs() <= 2);
}

#[test]
fn a_gap_of_nothing_but_rounding_gets_no_layers() {
    // The support of the shelf ends as high as the one on the foot, but for the last digit. OrcaSlicer fills that with
    // layers until the memory is full.
    for foot in 1..30 {
        let foot = f64::from(foot) * 0.2;

        let blocks = [
            [[0.0, 30.0], [0.0, 10.0], [0.0, foot]],
            [[0.0, 5.0], [0.0, 10.0], [0.0, foot + 1.0]],
            [[0.0, 30.0], [0.0, 10.0], [foot + 0.4, foot + 1.0]],
        ];

        let supports = supports(&blocks, &SupportParams { bottom_gap: 0.0, ..usual() });

        assert!(!supports.top_contacts.is_empty());
        assert!(supports.between.iter().all(|layer| layer.height > 0.05), "{foot}");
    }
}

#[test]
fn what_hangs_from_the_model_is_held_from_its_tip() {
    let mut blocks = overhang().to_vec();
    blocks.push([[25.0, 27.0], [4.0, 6.0], [5.0, 10.5]]);

    let params = SupportParams { threshold: Threshold::Overlap(Length::Percent(50.0)), ..usual() };
    let supports = supports(&blocks, &params);

    assert!(supports.top_contacts.iter().any(|contact| (contact.top - 4.8).abs() < 1e-6));
}

#[test]
fn a_steep_slope_needs_none() {
    // Steps of 0.1 mm a layer of 0.2 mm, which is 63 degrees from the bed.
    let step = |index: u32| {
        let index = f64::from(index);

        [[0.0, 10.0 + 0.1 * index], [0.0, 10.0], [0.2 * index, 0.2 * (index + 1.0)]]
    };

    let blocks: Vec<Block> = (0..50).map(step).collect();
    let flatter = SupportParams { threshold: Threshold::Angle(70.0), ..usual() };

    assert_eq!(supports(&blocks, &usual()), SupportAreas::default());
    assert!(!supports(&blocks, &flatter).top_contacts.is_empty());
}

#[test]
fn what_makes_no_sense_is_an_error() {
    let heights = LayerHeights::even(0.2, 0.2, 55);
    let error = |params: SupportParams| try_supports(&overhang(), &heights, &params, false).unwrap_err();

    assert_eq!(error(SupportParams { most_height: 0.0, ..usual() }), ToolpathError::OutOfRange);
    assert_eq!(error(SupportParams { top_gap: f64::NAN, ..usual() }), ToolpathError::OutOfRange);
    assert_eq!(error(SupportParams { threshold: Threshold::Angle(0.0), ..usual() }), ToolpathError::OutOfRange);

    let nothing = Model {
        heights: &heights,
        layers: &[],
        surfaces: &[],
        walls: &[],
        areas: &[],
        fills: &[],
        bed: &[],
        size: [0; 2],
        requests: &Requests::default(),
    };

    assert_eq!(find_support_areas(&nothing, &usual(), &|| false), Err(ToolpathError::LayersDiffer));
}

#[test]
fn it_can_be_stopped() {
    let heights = LayerHeights::even(0.2, 0.2, 55);

    assert_eq!(try_supports(&overhang(), &heights, &usual(), true), Err(ToolpathError::Cancelled));
}
