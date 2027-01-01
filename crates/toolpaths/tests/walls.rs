// SPDX-License-Identifier: AGPL-3.0-only

//! What the walls are for. OrcaSlicer's own tests of them are in `tubes.rs` and `grown_tops.rs`; that they are the same
//! as OrcaSlicer's to the last digit is for the conformance tool.

use std::sync::atomic::{AtomicBool, Ordering};

use crabslicer_geometry::{Point, Polygon, Region, path_length};
use crabslicer_toolpaths::{
    Flow, LayerWalls, Length, LoopKind, OverhangReversal, ToolpathError, VariableWidth, WallDirection, WallKind,
    WallLoop, WallParams, WallSequence, make_walls,
};

const MM: i64 = 1_000_000;

fn rectangle(x: i64, y: i64, width: i64, height: i64) -> Polygon {
    let corners = [(x, y), (x + width, y), (x + width, y + height), (x, y + height)];

    Polygon::new(corners.map(|(x, y)| Point::new(x, y)).to_vec())
}

fn block(x: i64, y: i64, width: i64, height: i64) -> Region {
    Region::new(rectangle(x * MM, y * MM, width * MM, height * MM), Vec::new())
}

fn ring() -> Region {
    let mut hole = rectangle(8 * MM, 8 * MM, 4 * MM, 4 * MM);
    hole.points.reverse();

    Region::new(rectangle(0, 0, 20 * MM, 20 * MM), vec![hole])
}

/// With lines of one width.
fn usual() -> WallParams {
    WallParams { variable_width: None, ..WallParams::usual(0.4, 0.2).unwrap() }
}

fn variable() -> WallParams {
    WallParams::usual(0.4, 0.2).unwrap()
}

fn walls_of(layers: &[Vec<Region>], params: &WallParams) -> Vec<LayerWalls> {
    make_walls(layers, params, &|| false).unwrap()
}

fn depths(walls: &[WallLoop]) -> Vec<usize> {
    walls.iter().map(|wall| wall.depth).collect()
}

fn area(regions: &[Region]) -> f64 {
    regions.iter().map(Region::area).sum::<f64>() / (MM * MM) as f64
}

fn width(polygon: &Polygon) -> i64 {
    let x = || polygon.points.iter().map(|point| point.x);

    x().max().unwrap() - x().min().unwrap()
}

#[test]
fn a_block_has_its_walls_inside_each_other() {
    let layers = walls_of(&[vec![block(0, 0, 20, 20)]], &usual());

    let [island] = &layers[0].islands[..] else {
        panic!("one island");
    };

    let line = usual().flows.outer;

    assert_eq!(depths(island), [1, 0]);
    assert_eq!([island[0].kind, island[1].kind], [LoopKind::InnermostOutline, LoopKind::Outline]);
    assert_eq!([island[0].paths[0].kind, island[1].paths[0].kind], [WallKind::Inner, WallKind::Outer]);

    // The outer edge of the outer line is the edge of the block. A precise outer wall only touches the next.
    let half_width = (f64::from(line.width()) / 2.0 * MM as f64) as i64;

    assert!((width(&island[1].polygon()) - (20 * MM - 2 * half_width)).abs() <= 2);
    assert!((width(&island[0].polygon()) - (20 * MM - 6 * half_width)).abs() <= 4);

    for wall in island {
        let points = &wall.paths[0].points;

        assert_eq!(points.first(), points.last());
        assert!(wall.polygon().is_counter_clockwise());
    }

    assert!(area(&layers[0].infill) > area(&layers[0].infill_without_overlap));
    assert!(layers[0].gaps.is_empty());
}

#[test]
fn holes_have_walls_that_run_the_other_way() {
    for (direction, is_outline_left) in [(WallDirection::CounterClockwise, true), (WallDirection::Clockwise, false)] {
        let layers = walls_of(&[vec![ring()]], &WallParams { direction, ..usual() });
        let island = &layers[0].islands[0];

        assert_eq!(island.iter().filter(|wall| wall.kind == LoopKind::Hole).count(), 2);

        for wall in island {
            let is_left = wall.polygon().is_counter_clockwise();

            assert_eq!(is_left, is_outline_left == (wall.kind != LoopKind::Hole));
        }
    }
}

#[test]
fn walls_are_printed_in_the_order_asked_for() {
    let layers = vec![vec![block(0, 0, 20, 20)]; 2];

    let order = |sequence, layer: usize| {
        depths(&walls_of(&layers, &WallParams { sequence, walls: 4, ..usual() })[layer].islands[0])
    };

    assert_eq!(order(WallSequence::InnerOuter, 1), [3, 2, 1, 0]);
    assert_eq!(order(WallSequence::OuterInner, 1), [0, 1, 2, 3]);
    assert_eq!(order(WallSequence::InnerOuterInner, 1), [3, 2, 0, 1]);
    // The first layer has nothing to lean on.
    assert_eq!(order(WallSequence::InnerOuterInner, 0), [3, 2, 1, 0]);

    let beside_brim = WallParams { starts_outside_on_first_layer: true, ..usual() };
    let layers = walls_of(&layers, &beside_brim);

    assert_eq!([depths(&layers[0].islands[0]), depths(&layers[1].islands[0])], [[0, 1], [1, 0]]);
}

#[test]
fn a_wall_beyond_the_layer_below_is_an_overhang() {
    let layers = [vec![block(0, 0, 20, 20)], vec![block(0, 0, 25, 20)]];

    let over = |params: &WallParams, layer: usize| {
        let layers = walls_of(&layers, params);
        let paths = layers[layer].islands[0].iter().flat_map(|wall| &wall.paths);

        paths.filter(|path| path.kind == WallKind::Overhang).cloned().collect::<Vec<_>>()
    };

    assert!(over(&usual(), 0).is_empty());
    assert!(over(&WallParams { finds_overhangs: false, ..usual() }, 1).is_empty());

    let over = over(&usual(), 1);

    assert_eq!(over.len(), 2);

    for path in over {
        assert!(path.points.iter().all(|point| point.x >= 20 * MM));
        assert_eq!(path.flow, usual().flows.overhang);
    }

    // The parts of a loop join.
    for wall in &walls_of(&layers, &usual())[1].islands[0] {
        let ends = |index: usize| wall.paths[index % wall.paths.len()].points.clone();

        for index in 0..wall.paths.len() {
            assert_eq!(ends(index).last(), ends(index + 1).first());
        }
    }
}

/// From OrcaSlicer's test_perimeters.cpp: a slab that lies half on a tower, and on a rib below its far edge.
#[test]
fn what_is_too_thin_to_print_holds_nothing() {
    let rectangle = |[left, front, right, back]: [f64; 4]| {
        let corners = [(left, front), (right, front), (right, back), (left, back)];
        let points = corners.map(|(x, y): (f64, f64)| Point::new((x * 1e6) as i64, (y * 1e6) as i64));

        Region::new(Polygon::new(points.to_vec()), Vec::new())
    };

    for variable_width in [None, Some(VariableWidth::default())] {
        let params = WallParams { variable_width, ..usual() };

        let overhang = |rib: f64| -> f64 {
            let mut below = vec![rectangle([0.0, 0.0, 10.0, 20.0])];
            // Below the middle of the outer wall.
            below.extend((rib > 0.0).then(|| rectangle([19.8 - rib / 2.0, 0.0, 19.8 + rib / 2.0, 20.0])));
            let layers = [below.clone(), below, vec![rectangle([0.0, 0.0, 20.0, 20.0])]];
            let walls = walls_of(&layers, &params);
            let paths = walls[2].islands.iter().flatten().flat_map(|wall| &wall.paths);
            let hanging = paths.filter(|path| path.kind == WallKind::Overhang);

            hanging.map(|path| path_length(&path.points) / 1e6).sum()
        };

        let (nothing, sliver, rib) = (overhang(0.0), overhang(0.08), overhang(0.3));

        assert!(nothing > 30.0, "{nothing}");
        assert!((sliver - nothing).abs() < 1.0, "{sliver} {nothing}");
        assert!(rib < nothing - 15.0, "{rib} {nothing}");
    }
}

#[test]
fn overhangs_turn_the_walls_of_every_other_layer() {
    let wide = block(0, 0, 25, 20);
    let layers = [vec![block(0, 0, 20, 20)], vec![wide.clone()], vec![block(0, 0, 30, 20)], vec![wide]];

    let is_left = |is_only_inside| {
        let reversal = OverhangReversal { threshold: Length::Percent(50.0), is_only_inside };
        let layers = walls_of(&layers, &WallParams { overhang_reversal: Some(reversal), ..usual() });

        let of_layer =
            |layer: &LayerWalls| [0, 1].map(|index| layer.islands[0][index].polygon().is_counter_clockwise());

        layers.iter().map(of_layer).collect::<Vec<_>>()
    };

    // The last layer has nothing that hangs over.
    assert_eq!(is_left(false), [[true, true], [false, false], [true, true], [true, true]]);
    assert_eq!(is_left(true), [[true, true], [false, true], [true, true], [true, true]]);
}

#[test]
fn a_narrow_part_gets_one_narrower_wall() {
    let rib = Region::new(rectangle(0, 0, 5 * MM, 7 * MM / 10), Vec::new());
    let layers = walls_of(&[vec![rib]], &usual());

    let [wall] = &layers[0].islands[0][..] else {
        panic!("one wall");
    };

    assert!(wall.paths[0].flow.width() < usual().flows.outer.width());
    assert!(layers[0].infill.is_empty());
}

#[test]
fn what_is_too_narrow_for_a_wall_is_a_gap() {
    // Between its two outer walls there is room for a third of a line.
    let plate = Region::new(rectangle(0, 0, 20 * MM, 1_100_000), Vec::new());
    let gaps = |finds_gaps| walls_of(&[vec![plate.clone()]], &WallParams { finds_gaps, ..usual() })[0].gaps.clone();

    let [gap] = &gaps(true)[..] else {
        panic!("one gap");
    };

    assert!(gap.outline.points.iter().all(|point| (400_000..700_000).contains(&point.y)));
    assert!(gaps(false).is_empty());
}

#[test]
fn one_wall_is_enough_around_a_top() {
    // A step: half of the first layer is seen from the top.
    let layers = [vec![block(0, 0, 20, 20)], vec![block(0, 0, 10, 20)]];
    let params = WallParams { one_wall_on_top: Some(Length::Percent(300.0)), ..usual() };
    let layers = walls_of(&layers, &params);

    let inner = |layer: usize| {
        let mut inner = layers[layer].islands[0].iter().filter(|wall| wall.depth == 1);

        inner.next().map(|wall| width(&wall.polygon()))
    };

    assert!(inner(0).unwrap() < 12 * MM);
    assert_eq!(inner(1), None);

    let first = [vec![block(0, 0, 20, 20)], vec![block(0, 0, 20, 20)]];
    let layers = walls_of(&first, &WallParams { has_one_wall_on_first_layer: true, ..usual() });

    assert_eq!([layers[0].islands[0].len(), layers[1].islands[0].len()], [1, 2]);
}

#[test]
fn every_other_layer_may_have_one_wall_more() {
    let layers = vec![vec![block(0, 0, 20, 20)]; 4];
    let layers = walls_of(&layers, &WallParams { has_alternate_extra_wall: true, ..usual() });
    let counts: Vec<_> = layers.iter().map(|layer| layer.islands[0].len()).collect();

    assert_eq!(counts, [2, 3, 2, 3]);
}

#[test]
fn a_vase_has_one_outline_above_its_bottom() {
    // Two blocks joined by a neck too thin for a wall come apart.
    let points =
        [(0, 0), (10, 0), (10, 5), (20, 5), (20, 0), (32, 0), (32, 12), (20, 12), (20, 6), (10, 6), (10, 10), (0, 10)];

    let neck = |(x, y): (i64, i64)| {
        let y = if y == 6 && (10..=20).contains(&x) { 5 * MM + MM / 5 } else { y * MM };

        Point::new(x * MM, y)
    };

    let dumbbell = Region::new(Polygon::new(points.map(neck).to_vec()), Vec::new());

    let params = WallParams { walls: 1, vase_bottom_layers: Some(1), ..usual() };
    let layers = walls_of(&[vec![dumbbell.clone()], vec![dumbbell]], &params);
    let counts: Vec<_> = layers.iter().map(|layer| layer.islands[0].len()).collect();

    assert_eq!(counts, [2, 1]);
}

#[test]
fn no_walls_leave_everything_to_infill() {
    let layers = walls_of(&[vec![block(0, 0, 20, 20)], Vec::new()], &WallParams { walls: 0, ..usual() });

    assert!(layers[0].islands.is_empty());
    assert!((area(&layers[0].infill) - 400.0).abs() < 0.01);
    assert_eq!(layers[1], LayerWalls::default());
}

#[test]
fn can_be_cancelled() {
    let is_asked = AtomicBool::new(false);
    let cancel = || is_asked.swap(true, Ordering::Relaxed);
    let layers = vec![vec![block(0, 0, 20, 20)]; 10];

    assert_eq!(make_walls(&layers, &usual(), &cancel), Err(ToolpathError::Cancelled));
}

#[test]
fn settings_that_make_no_sense_are_errors() {
    let layers = [vec![block(0, 0, 20, 20)]];
    let error = |params: WallParams| make_walls(&layers, &params, &|| false).unwrap_err();

    for infill_overlap in [-1.0, 101.0, f64::NAN] {
        assert_eq!(error(WallParams { infill_overlap, ..usual() }), ToolpathError::OutOfRange);
    }

    for resolution in [-1.0, f64::INFINITY, f64::NAN] {
        assert_eq!(error(WallParams { resolution, ..usual() }), ToolpathError::OutOfRange);
    }

    let one_wall_on_top = Some(Length::Millimetres(-1.0));

    assert_eq!(error(WallParams { one_wall_on_top, ..usual() }), ToolpathError::OutOfRange);

    // Lines this thin would give walls without end.
    let mut params = usual();
    params.flows.inner = Flow::new(1e-5, 1e-6).unwrap();

    assert_eq!(error(params), ToolpathError::LineTooNarrow);
}

/// In square millimetres, the area that is filled by lines.
fn covered(walls: &[WallLoop]) -> f64 {
    let paths = walls.iter().flat_map(|wall| &wall.paths);

    paths.map(|path| path_length(&path.points) / MM as f64 * path.flow.area() / f64::from(path.flow.height())).sum()
}

#[test]
fn lines_get_wider_to_fill_what_is_too_narrow_for_another() {
    // Two lines are 0.9 mm wide at most, three at least 1.1 mm.
    for width in [700_000, 900_000, 1_000_000, 1_200_000] {
        let rib = Region::new(rectangle(0, 0, 20 * MM, width), Vec::new());
        let area = rib.area() / (MM * MM) as f64;

        let [classic, fitted] = [usual(), variable()].map(|params| {
            let layers = walls_of(&[vec![rib.clone()]], &params);

            covered(&layers[0].islands[0]) / area
        });

        assert!((0.8..1.03).contains(&fitted), "{width}: {fitted}");
        assert!((fitted - 1.0).abs() < (classic - 1.0).abs() + 0.03, "{width}: {fitted} {classic}");
    }
}

#[test]
fn a_part_as_thin_as_a_line_is_one_open_line() {
    let rib = Region::new(rectangle(0, 0, 20 * MM, 350_000), Vec::new());

    assert!(walls_of(&[vec![rib.clone()]], &usual())[0].islands.iter().all(Vec::is_empty));

    let layers = walls_of(&[vec![rib]], &variable());

    let [wall] = &layers[0].islands[0][..] else {
        panic!("one line");
    };

    let length: f64 = wall.paths.iter().map(|path| path_length(&path.points)).sum();

    assert_eq!(wall.kind, LoopKind::Open);
    assert_eq!(wall.paths[0].kind, WallKind::Outer);
    assert!((18.0..20.0).contains(&(length / MM as f64)));
}

#[test]
fn a_wedge_has_lines_that_change_width() {
    let points = [(0, 0), (30 * MM, 0), (30 * MM, 2 * MM)].map(|(x, y)| Point::new(x, y));
    let layers = walls_of(&[vec![Region::new(Polygon::new(points.to_vec()), Vec::new())]], &variable());
    let paths = || layers[0].islands[0].iter().flat_map(|wall| &wall.paths);
    let widths = || paths().map(|path| path.flow.width());

    let (least, most) = (widths().fold(f32::MAX, f32::min), widths().fold(0.0, f32::max));

    assert!(most - least > 0.1, "{least} to {most}");
}

#[test]
fn refuses_widths_that_no_lines_fit() {
    for broken in [
        VariableWidth { transition_angle: 0.5, ..VariableWidth::default() },
        VariableWidth { transition_length: f64::NAN, ..VariableWidth::default() },
        VariableWidth { spread: 0, ..VariableWidth::default() },
    ] {
        let params = WallParams { variable_width: Some(broken), ..variable() };

        assert_eq!(make_walls(&[], &params, &|| false), Err(ToolpathError::OutOfRange));
    }
}
