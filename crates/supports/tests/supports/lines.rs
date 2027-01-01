// SPDX-License-Identifier: AGPL-3.0-only
// Partly ported from OrcaSlicer 2.5.5: test_support_material.cpp.

//! How supports are printed.

use std::f64::consts::PI;

use crabslicer_geometry::Bounds;
use crabslicer_supports::{
    BrimRoom, InterfacePattern, PrintedSupport, ShapeStyle, SupportLine, SupportParams, draw_supports,
    find_support_areas,
};
use crabslicer_toolpaths::ToolpathError;

use crate::{Block, MM, heights_of, overhang, table, usual, with_model};

fn try_lines(
    blocks: &[Block],
    params: &SupportParams,
    is_cancelled: bool,
) -> Result<Vec<PrintedSupport>, ToolpathError> {
    with_model(blocks, &heights_of(blocks, params), params, |model| {
        let areas = find_support_areas(model, params, &|| false).unwrap();

        draw_supports(model, areas, params, &|| is_cancelled)
    })
}

fn lines(blocks: &[Block], params: &SupportParams) -> Vec<PrintedSupport> {
    try_lines(blocks, params, false).unwrap()
}

fn lines_of(layer: &PrintedSupport) -> impl Iterator<Item = &SupportLine> {
    layer.parts.iter().flat_map(|part| &part.lines)
}

/// In millimetres.
fn length<'a>(lines: impl Iterator<Item = &'a SupportLine>) -> f64 {
    let pieces = lines.flat_map(|line| &line.pieces);

    pieces.map(|piece| crabslicer_geometry::path_length(&piece.path)).sum::<f64>() / MM
}

fn dense_length(layers: &[PrintedSupport]) -> f64 {
    length(layers.iter().flat_map(lines_of).filter(|line| line.is_dense))
}

/// The layers with dense lines, and those with others.
fn count(layers: &[PrintedSupport]) -> (usize, usize) {
    let with =
        |is_dense: bool| layers.iter().filter(|layer| lines_of(layer).any(|line| line.is_dense == is_dense)).count();

    (with(true), with(false))
}

/// The mean direction of the dense lines in each layer that has some, from 0 to half a turn.
fn dense_angles(layers: &[PrintedSupport]) -> Vec<f64> {
    let angle = |layer: &PrintedSupport| {
        let (mut x, mut y) = (0.0, 0.0);
        let pieces = lines_of(layer).filter(|line| line.is_dense).flat_map(|line| &line.pieces);

        for step in pieces.flat_map(|piece| piece.path.windows(2)) {
            let [along, up] = [step[1].x - step[0].x, step[1].y - step[0].y].map(|length| length as f64);
            let (length, angle) = (along.hypot(up), up.atan2(along));

            // Twice the angle, as both ways along a line are the same.
            x += length * (2.0 * angle).cos();
            y += length * (2.0 * angle).sin();
        }

        (x != 0.0 || y != 0.0).then(|| (0.5 * y.atan2(x)).rem_euclid(PI))
    };

    layers.iter().filter_map(angle).collect()
}

/// In degrees, up to 90.
fn angle_between(a: f64, b: f64) -> f64 {
    let difference = (a - b).abs() % PI;

    difference.min(PI - difference).to_degrees()
}

#[test]
fn there_are_as_many_dense_layers_below_the_model_as_wanted() {
    for style in [ShapeStyle::Grid, ShapeStyle::Snug] {
        for wanted in [1, 2, 3, 4, 6] {
            let params = SupportParams { style, top_interface_layers: wanted, bottom_interface_layers: 0, ..usual() };

            let (dense, others) = count(&lines(&overhang(), &params));

            assert_eq!(dense, wanted as usize, "{style:?}");
            assert!(others > 0);
        }
    }
}

#[test]
fn there_are_as_many_dense_layers_on_the_model_as_wanted() {
    for wanted in [0, 1, 3, 6] {
        let params = SupportParams { top_interface_layers: 0, bottom_interface_layers: wanted, ..usual() };
        let (dense, others) = count(&lines(&table(), &params));

        assert_eq!(dense, wanted as usize);
        assert!(others > 0);
    }
}

#[test]
fn the_gap_between_lines_makes_dense_layers_denser() {
    let with_gap = |bottom_interface_gap: f64| {
        let params =
            SupportParams { top_interface_layers: 0, bottom_interface_layers: 6, bottom_interface_gap, ..usual() };

        dense_length(&lines(&table(), &params))
    };

    assert!(with_gap(0.0) > with_gap(4.0) * 1.5);
}

#[test]
fn only_interlaced_layers_change_their_direction() {
    let angles = |interface_pattern: InterfacePattern| {
        let params = SupportParams { top_interface_layers: 6, interface_pattern, ..usual() };

        dense_angles(&lines(&overhang(), &params))
    };

    let (straight, interlaced) = (angles(InterfacePattern::Rectilinear), angles(InterfacePattern::Interlaced));

    assert!(straight.len() >= 3 && interlaced.len() >= 3);
    assert!(straight.iter().all(|&angle| angle_between(angle, straight[0]) < 15.0), "{straight:?}");
    assert!(interlaced.windows(2).all(|pair| angle_between(pair[0], pair[1]) > 60.0), "{interlaced:?}");
}

#[test]
fn the_first_layer_is_wider_and_has_a_wall() {
    let layers = lines(&overhang(), &usual());
    let area = |layer: &PrintedSupport| layer.areas.iter().map(|area| area.area()).sum::<f64>() / (MM * MM);

    assert!(area(&layers[0]) > area(&layers[1]) + 50.0);
    assert!(layers[0].parts.iter().all(|part| part.keeps_order));
    assert!(layers[1].parts.iter().all(|part| !part.keeps_order));

    // The wall, which ends right before it starts.
    let wall = &layers[0].parts[0].lines[0].pieces[0].path;

    assert!(wall[0].distance_squared(wall[wall.len() - 1]).sqrt() < 0.1 * MM);
}

#[test]
fn the_first_layer_leaves_room_for_the_brim() {
    let nearest = |brim: Option<BrimRoom>| {
        let layers = lines(&overhang(), &SupportParams { brim, ..usual() });
        let points = layers[0].areas.iter().flat_map(|area| &area.outline.points);

        let distance = |x: i64, y: i64| {
            let [x, y] = [x, y].map(|length| length as f64 / MM).map(|length| (length - 10.0).max(-length).max(0.0));

            x.hypot(y)
        };

        points.map(|point| distance(point.x, point.y)).fold(f64::MAX, f64::min)
    };

    let brim = BrimRoom { is_outside: true, is_inside: false, gap: 1.0 };

    assert!(nearest(None) < 0.9);
    assert!(nearest(Some(brim)) > 0.99);
}

#[test]
fn lines_stay_within_what_the_support_covers() {
    for has_wall in [false, true] {
        for layer in lines(&table(), &SupportParams { has_wall, ..usual() }) {
            let points = lines_of(&layer).flat_map(|line| &line.pieces).flat_map(|piece| &piece.path);
            let bounds: Vec<_> = layer.areas.iter().map(|area| Bounds::of_polygons([&area.outline]).unwrap()).collect();

            for &point in points {
                let is_inside = bounds.iter().any(|bounds| {
                    (bounds.min.x..=bounds.max.x).contains(&point.x) && (bounds.min.y..=bounds.max.y).contains(&point.y)
                });

                assert!(is_inside, "{} mm: {point:?}", layer.top);
            }
        }
    }
}

#[test]
fn lines_are_thinner_over_a_lower_layer_beside_them() {
    // Half of the support stands on a foot, where its layers begin at another height than beside it.
    let mut blocks = overhang().to_vec();
    blocks.push([[20.0, 30.0], [0.0, 10.0], [0.0, 3.0]]);

    let layers = lines(&blocks, &SupportParams { bottom_gap: 0.2, ..SupportParams::usual(0.4, 0.3).unwrap() });
    let broken: Vec<_> = layers.iter().flat_map(lines_of).filter(|line| line.pieces.len() > 1).collect();

    assert!(!broken.is_empty());

    for line in broken {
        let heights = line.pieces.iter().map(|piece| piece.flow.height());

        assert!(heights.clone().fold(0.0, f32::max) > heights.fold(1.0, f32::min));
        assert!(line.pieces.windows(2).all(|pair| pair[0].path.last() == pair[1].path.first()));
    }
}

#[test]
fn nothing_to_hold_up_gives_nothing_to_print() {
    let block = [[0.0, 10.0], [0.0, 10.0], [0.0, 5.0]];

    assert_eq!(lines(&[block], &usual()), Vec::new());
}

#[test]
fn what_makes_no_sense_is_an_error() {
    let with = |params: SupportParams| {
        with_model(&overhang(), &heights_of(&overhang(), &usual()), &usual(), |model| {
            let areas = find_support_areas(model, &usual(), &|| false).unwrap();

            draw_supports(model, areas, &params, &|| false).unwrap_err()
        })
    };

    assert_eq!(with(SupportParams { top_interface_gap: f64::NAN, ..usual() }), ToolpathError::OutOfRange);
    assert_eq!(with(SupportParams { first_layer_density: 0.0, ..usual() }), ToolpathError::OutOfRange);
    assert_eq!(with(SupportParams { first_layer_expansion: -1.0, ..usual() }), ToolpathError::OutOfRange);
}

#[test]
fn it_can_be_stopped() {
    assert_eq!(try_lines(&overhang(), &usual(), true), Err(ToolpathError::Cancelled));
}
