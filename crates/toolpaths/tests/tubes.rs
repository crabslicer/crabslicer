// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: tests/fff_print/test_perimeters.cpp, those of the order and the direction of walls. They
// read what is made of a model; these begin with its layers, and need fewer.

//! In which order the walls of a tube are printed, and which way around: those of its outline and those of its hole.

use std::f64::consts::PI;

use crabslicer_clipper::{FillRule, Operation, clip_to_regions, unite};
use crabslicer_geometry::{Point, Polygon, Region};
use crabslicer_toolpaths::{
    Flow, Flows, LayerWalls, Length, LoopKind, OverhangReversal, VariableWidth, WallDirection, WallLoop, WallParams,
    WallSequence, make_walls,
};

const UNITS: f64 = 1e6;
/// The outer radius of a round tube, in millimetres.
const RADIUS: f64 = 11.5;
const SEQUENCES: [WallSequence; 3] =
    [WallSequence::InnerOuter, WallSequence::OuterInner, WallSequence::InnerOuterInner];
const DIRECTIONS: [WallDirection; 2] = [WallDirection::CounterClockwise, WallDirection::Clockwise];

/// Which side of a tube a wall is on. With lines of varying width both sides may share one in the middle.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Side {
    Outline,
    Hole,
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Wall {
    side: Side,
    depth: usize,
    is_left: bool,
}

fn polygon(points: impl IntoIterator<Item = (f64, f64)>) -> Polygon {
    let point = |(x, y): (f64, f64)| Point::new((x * UNITS).round() as i64, (y * UNITS).round() as i64);

    Polygon::new(points.into_iter().map(point).collect())
}

fn circle([x, y]: [f64; 2], radius: f64) -> Polygon {
    const CORNERS: u32 = 360;
    let angle = |corner: u32| 2.0 * PI * f64::from(corner) / f64::from(CORNERS);

    polygon((0..CORNERS).map(|corner| (x + radius * angle(corner).cos(), y + radius * angle(corner).sin())))
}

fn rectangle([left, front]: [f64; 2], [right, back]: [f64; 2]) -> Polygon {
    polygon([(left, front), (right, front), (right, back), (left, back)])
}

fn with_hole(outline: Polygon, mut hole: Polygon) -> Vec<Region> {
    hole.points.reverse();

    vec![Region::new(outline, vec![hole])]
}

/// Its wall is `thickness` millimetres thick.
fn round_tube(thickness: f64) -> Vec<Region> {
    with_hole(circle([0.0; 2], RADIUS), circle([0.0; 2], RADIUS - thickness))
}

/// Three walls of one width and three of varying width, all half a millimetre wide. A tube of 1 mm then has room for its
/// two outer walls, and each half millimetre more for another.
fn both_kinds() -> [WallParams; 2] {
    let line = Flow::new(0.5, 0.2).unwrap();
    let usual = WallParams::usual(0.4, 0.2).unwrap();
    let flows = Flows { outer: line, inner: line, ..usual.flows };

    [None, Some(VariableWidth::default())].map(|variable_width| WallParams {
        walls: 3,
        flows,
        first_layer_flows: flows,
        variable_width,
        ..usual
    })
}

fn walls_of(layers: &[Vec<Region>], params: &WallParams) -> Vec<LayerWalls> {
    make_walls(layers, params, &|| false).unwrap()
}

fn walls_in(layer: &LayerWalls) -> impl Iterator<Item = &WallLoop> {
    layer.islands.iter().flatten()
}

/// How far a wall is from the middle, in millimetres.
fn radius_of(wall: &WallLoop) -> f64 {
    let points = || wall.paths.iter().flat_map(|path| &path.points);

    points().map(|point| (point.x as f64).hypot(point.y as f64) / UNITS).sum::<f64>() / points().count() as f64
}

/// The walls of each of `count` layers of a round tube, as they are printed.
fn tube_walls(thickness: f64, count: usize, params: &WallParams) -> Vec<Vec<Wall>> {
    let middle = RADIUS - thickness / 2.0;

    let wall = |wall: &WallLoop| {
        let side = match radius_of(wall) - middle {
            offset if offset > 0.1 => Side::Outline,
            offset if offset < -0.1 => Side::Hole,
            _ => Side::Middle,
        };

        Wall { side, depth: wall.depth, is_left: wall.polygon().is_counter_clockwise() }
    };

    let is_closed = |wall: &&WallLoop| wall.kind != LoopKind::Open;
    let layers = walls_of(&vec![round_tube(thickness); count], params);

    layers.iter().map(|layer| walls_in(layer).filter(is_closed).map(wall).collect()).collect()
}

/// The walls of one side, with what both share.
fn depths(walls: &[Wall], side: Side) -> Vec<usize> {
    walls.iter().filter(|wall| wall.side == side || wall.side == Side::Middle).map(|wall| wall.depth).collect()
}

/// How so many walls of a side are to be printed.
fn order(sequence: WallSequence, is_first_layer: bool, count: usize) -> Vec<usize> {
    let inside_out = || (0..count).rev().collect();

    match sequence {
        WallSequence::InnerOuter => inside_out(),
        // There is nothing to lean on yet.
        WallSequence::InnerOuterInner if is_first_layer => inside_out(),
        WallSequence::InnerOuterInner if count > 2 => (2..count).rev().chain([0, 1]).collect(),
        _ => (0..count).collect(),
    }
}

#[test]
fn each_side_of_a_tube_has_its_walls_in_order() {
    // How thick the tube is, and how many walls a side has of those asked for: of one width, and of varying width.
    for (thickness, walls, found) in
        [(1.5, 3, [1, 2]), (2.0, 2, [2, 2]), (2.5, 3, [2, 3]), (3.0, 3, [3, 3]), (4.0, 4, [4, 4])]
    {
        for (params, found) in both_kinds().into_iter().zip(found) {
            for sequence in SEQUENCES {
                let layers = tube_walls(thickness, 3, &WallParams { walls, sequence, ..params });

                for (number, layer) in layers.iter().enumerate() {
                    for side in [Side::Outline, Side::Hole] {
                        let expected = order(sequence, number == 0, found);

                        assert_eq!(depths(layer, side), expected, "{thickness} {sequence:?} {number} {side:?}");
                    }
                }
            }
        }
    }
}

/// Then the outline leans on it.
#[test]
fn a_hole_that_touches_the_outline_goes_first_unless_outer_walls_do() {
    for params in both_kinds() {
        for sequence in SEQUENCES {
            let sides = match sequence {
                WallSequence::OuterInner => [Side::Outline, Side::Hole],
                _ => [Side::Hole, Side::Outline],
            };

            for layer in tube_walls(1.0, 3, &WallParams { sequence, ..params }) {
                assert_eq!(layer.iter().map(|wall| wall.side).collect::<Vec<_>>(), sides, "{sequence:?}");
            }
        }
    }
}

#[test]
fn what_both_sides_share_goes_last_when_nothing_is_left_to_go_first() {
    let expected =
        [&[(Side::Hole, 0), (Side::Outline, 0)][..], &[(Side::Hole, 0), (Side::Outline, 0), (Side::Middle, 1)]];

    for (params, expected) in both_kinds().into_iter().zip(expected) {
        let params = WallParams { sequence: WallSequence::InnerOuterInner, ..params };

        for layer in &tube_walls(1.5, 3, &params)[1..] {
            assert_eq!(layer.iter().map(|wall| (wall.side, wall.depth)).collect::<Vec<_>>(), expected);
        }
    }
}

/// Two discs that overlap, and a hole that leaves no more than 1 mm where they meet. There the outer walls touch, and
/// inner walls turn around and go back along the other.
#[test]
fn outer_walls_go_between_the_inner_walls_they_share_and_the_rest() {
    let discs = [7.0, -7.0].map(|y| circle([0.0, y], 12.0));
    let outline = unite(&discs, FillRule::NonZero).unwrap();
    let hole = [circle([0.0; 2], 8.75)];
    let outline = outline.iter().flat_map(Region::polygons);
    let tube = clip_to_regions(Operation::Difference, outline, &hole, FillRule::NonZero).unwrap();
    let [_, params] = both_kinds();
    let params = WallParams { sequence: WallSequence::InnerOuterInner, ..params };

    for layer in &walls_of(&vec![tube; 3], &params)[1..] {
        let depths: Vec<usize> = walls_in(layer).map(|wall| wall.depth).collect();
        let first = depths.iter().position(|&depth| depth == 0).unwrap();

        assert_eq!(depths.iter().filter(|&&depth| depth == 0).count(), 2, "{depths:?}");
        assert_eq!(depths[first + 1], 0, "{depths:?}");
        assert!(first > 0 && depths[..first].iter().all(|&depth| depth >= 2), "{depths:?}");
        assert!(first + 2 < depths.len() && depths[first + 2..].iter().all(|&depth| depth == 1), "{depths:?}");
    }
}

/// With one wall around tops, the other walls fill what lies beside the top, and begin at both of its edges. They are
/// still printed by how far they are from the outer wall: around a hole with a collar, and in a cup with a floor.
#[test]
fn walls_beside_a_top_are_in_order_too() {
    let hole = || circle([0.0; 2], 3.0);
    let slab = with_hole(rectangle([-12.0; 2], [12.0; 2]), hole());
    let collar = with_hole(circle([0.0; 2], 5.0), hole());
    let floor = vec![Region::new(circle([0.0; 2], 6.0), Vec::new())];
    let cup = with_hole(circle([0.0; 2], 6.0), circle([0.0; 2], 4.0));
    let [_, params] = both_kinds();

    for (base, above) in [(slab, collar), (floor, cup)] {
        for sequence in SEQUENCES {
            let params = WallParams { sequence, one_wall_on_top: Some(Length::Percent(300.0)), ..params };
            let layers = walls_of(&[base.clone(), base.clone(), base.clone(), above.clone(), above.clone()], &params);

            // Not those around the slab.
            let walls: Vec<_> = walls_in(&layers[2]).filter(|wall| radius_of(wall) <= 8.0).collect();
            let outer = walls.iter().rposition(|wall| wall.depth == 0).unwrap();
            let apart = |index: usize| (radius_of(walls[index]) - radius_of(walls[outer])).abs();
            let others = (0..walls.len()).filter(|&index| index != outer);
            let (third, second): (Vec<_>, Vec<_>) = others.partition(|&index| apart(index) > 0.75);
            let ends = |found: &[usize]| (found[0], found[found.len() - 1]);
            let ((first_third, last_third), (first_second, last_second)) = (ends(&third), ends(&second));

            let is_in_order = match sequence {
                WallSequence::InnerOuter => last_third < first_second && last_second < outer,
                WallSequence::OuterInner => outer < first_second && last_second < first_third,
                WallSequence::InnerOuterInner => last_third < outer && outer < first_second,
            };

            assert!(is_in_order, "{sequence:?}: {outer}, {second:?}, {third:?}");
        }
    }
}

/// So that the inside of a hole keeps its direction where the hole opens to the side, as long as anything fits between
/// its wall and that of the outline.
#[test]
fn holes_run_against_the_outline_unless_they_touch_it() {
    let usual = WallParams::usual(0.4, 0.2).unwrap();
    let flows = Flows { outer: Flow::new(0.42, 0.2).unwrap(), inner: Flow::new(0.45, 0.2).unwrap(), ..usual.flows };

    // Three sides are as thick as the first number says, and the fourth as the second.
    for (near, far, is_against) in [(7.0, 7.0, true), (1.0, 1.0, true), (1.0, 3.0, true), (0.8, 0.8, false)] {
        let hole = rectangle([near, near], [20.0 - near, 20.0 - far]);
        let layers = vec![with_hole(rectangle([0.0; 2], [20.0; 2]), hole); 5];

        for walls in [1, 2] {
            for direction in DIRECTIONS {
                let params = WallParams {
                    walls,
                    direction,
                    flows,
                    first_layer_flows: flows,
                    variable_width: None,
                    has_one_wall_on_first_layer: true,
                    one_wall_on_top: Some(Length::Percent(300.0)),
                    ..usual
                };

                let layers = walls_of(&layers, &params);

                assert_eq!(layers[2].gaps.is_empty(), near != 1.0);

                for (number, layer) in layers.iter().enumerate() {
                    let ways = |is_hole: bool| -> Vec<bool> {
                        walls_in(layer)
                            .filter(|wall| wall.depth == 0 && (wall.kind == LoopKind::Hole) == is_hole)
                            .map(|wall| wall.polygon().is_counter_clockwise())
                            .collect()
                    };

                    let is_left = direction == WallDirection::CounterClockwise;
                    let expected = [vec![is_left], vec![is_left != is_against]];

                    assert_eq!([ways(false), ways(true)], expected, "{near} {far} {walls} {number}");
                }
            }
        }
    }
}

#[test]
fn what_both_sides_share_runs_as_the_outline() {
    for thickness in [1.0, 1.5, 2.0, 3.0] {
        for params in both_kinds() {
            for direction in DIRECTIONS {
                for wall in tube_walls(thickness, 3, &WallParams { direction, ..params }).concat() {
                    let is_as_outline = wall.side != Side::Hole || thickness == 1.0;
                    let is_left = direction == WallDirection::CounterClockwise;

                    assert_eq!(wall.is_left, is_as_outline == is_left, "{thickness} {wall:?}");
                }
            }
        }
    }
}

#[test]
fn every_other_layer_can_run_the_other_way() {
    for thickness in [1.0, 1.5, 3.0] {
        for params in both_kinds() {
            for is_only_inside in [false, true] {
                let reversal = OverhangReversal { threshold: Length::Percent(0.0), is_only_inside };
                let usual = tube_walls(thickness, 4, &params);
                let turned = tube_walls(thickness, 4, &WallParams { overhang_reversal: Some(reversal), ..params });

                let expected: Vec<Vec<Wall>> = usual
                    .iter()
                    .enumerate()
                    .map(|(number, layer)| {
                        let turns = |wall: &Wall| number % 2 == 1 && (!is_only_inside || wall.depth > 0);

                        layer.iter().map(|wall| Wall { is_left: wall.is_left != turns(wall), ..*wall }).collect()
                    })
                    .collect();

                assert_eq!(turned, expected, "{thickness} {is_only_inside}");
            }
        }
    }
}

#[test]
fn beside_a_brim_the_first_layer_begins_at_the_outside() {
    for params in both_kinds() {
        for sequence in [WallSequence::InnerOuter, WallSequence::InnerOuterInner] {
            let params = WallParams { sequence, starts_outside_on_first_layer: true, ..params };

            for (number, layer) in tube_walls(3.0, 2, &params).iter().enumerate() {
                let sequence = if number == 0 { WallSequence::OuterInner } else { sequence };

                for side in [Side::Outline, Side::Hole] {
                    assert_eq!(depths(layer, side), order(sequence, false, 3), "{sequence:?} {number} {side:?}");
                }
            }

            let first_sides = tube_walls(1.0, 2, &params).iter().map(|layer| layer[0].side).collect::<Vec<_>>();

            assert_eq!(first_sides, [Side::Outline, Side::Hole]);
        }
    }
}
