// SPDX-License-Identifier: AGPL-3.0-only

//! OrcaSlicer's test of supports in its export (test_support_material.cpp), and some on what a print with them needs.
//! That the G-code is the same as OrcaSlicer's is for the conformance tool.

use crabslicer_gcode::{CustomGcode, Gcode, GcodeParams, Object, PrintedRegion, Solid, make_gcode, plan_layers};
use crabslicer_geometry::{Point, Polygon, Region};
use crabslicer_slicing::{LayerHeights, SurfaceParams, find_surfaces};
use crabslicer_supports::{
    Model, ModelLines, ModelRegion, PrintedSupport, RaftParams, Requests, SupportLine, SupportParams, SupportPart,
    SupportPiece, draw_supports, find_support_areas,
};
use crabslicer_toolpaths::{Flow, InfillParams, WallParams, find_fill_areas, make_infill, make_walls};

const MM: i64 = 1_000_000;

fn rectangle([x1, x2]: [i64; 2], [y1, y2]: [i64; 2]) -> Region {
    let corners = [(x1, y1), (x2, y1), (x2, y2), (x1, y2)];

    Region::new(Polygon::new(corners.map(|(x, y)| Point::new(x * MM, y * MM)).to_vec()), Vec::new())
}

/// A roof of 50 mm by 10 mm from 6 to 7 mm up, on a column of 10 mm by 10 mm below its middle.
fn overhang() -> Vec<Vec<Region>> {
    let column = vec![rectangle([0, 10], [0, 10])];
    let roof = vec![rectangle([-20, 30], [0, 10])];

    [vec![column; 30], vec![roof; 5]].concat()
}

fn without_skirt() -> GcodeParams {
    let mut params = GcodeParams::usual(0.4);
    params.skirt.height = 0;

    params
}

fn print(params: &GcodeParams, supports: Option<&SupportParams>, copies: &[Point]) -> Gcode {
    let draw = |model: &Model| {
        supports.map_or_else(Vec::new, |params| {
            let areas = find_support_areas(model, params, &|| false).unwrap();

            draw_supports(model, areas, params, &|| false).unwrap()
        })
    };

    print_on_raft(params, supports, draw, copies)
}

fn print_with(params: &GcodeParams, draw: impl Fn(&Model) -> Vec<PrintedSupport>, copies: &[Point]) -> Gcode {
    print_on_raft(params, None, draw, copies)
}

/// With the raft that the supports have, if any.
fn print_on_raft(
    params: &GcodeParams,
    supports: Option<&SupportParams>,
    draw: impl Fn(&Model) -> Vec<PrintedSupport>,
    copies: &[Point],
) -> Gcode {
    let raft_layers = supports.and_then(|supports| supports.raft).map_or(0, |raft| raft.layers as usize);
    let model_bottom = supports.map_or(0.0, SupportParams::model_bottom);

    let layers = overhang();
    let heights = LayerHeights::even(0.2, 0.2, layers.len()).raised(model_bottom);
    let print = InfillParams { raft_layers, ..InfillParams::usual(0.4, 0.2) };
    let walls = WallParams { raft_layers, ..WallParams::usual(0.4, 0.2).unwrap() };

    let surfaces = find_surfaces(&layers, &SurfaceParams::default(), &|| false).unwrap();
    let walls = make_walls(&layers, &walls, &|| false).unwrap();
    let areas = find_fill_areas(&layers, &heights, &surfaces, &walls, &print, &|| false).unwrap();
    let infill = make_infill(&areas, &heights, &print, &|| false).unwrap();

    let region = ModelRegion {
        layers: &layers,
        surfaces: &surfaces,
        walls: &walls,
        areas: &areas,
        fills: &infill,
        lines: ModelLines::usual(0.4, 0.2).unwrap(),
    };

    let model = Model {
        heights: &heights,
        layers: &layers,
        regions: &[region],
        bed: &[],
        size: [100_000_000; 2],
        requests: &Requests::default(),
    };

    let supports = draw(&model);

    let solid = Solid {
        layers: &layers,
        heights: &heights,
        model_height: 7.0,
        has_lines_on_bed: true,
        copies,
        supports: &supports,
        ears: &[],
        seams: None,
        surface: None,
        own: None,
    };

    let gcode = make_gcode(
        &[Object { solid, regions: &[PrintedRegion::whole(&walls, &infill)] }],
        &print,
        params,
        &CustomGcode::default(),
        &|| false,
    )
    .unwrap();

    let printed = plan_layers(&[solid]).iter().filter(|layer| layer.is_printed).count();

    assert_eq!(gcode.layers.concat().matches(";LAYER_CHANGE\n").count(), printed);

    gcode
}

fn usual() -> SupportParams {
    SupportParams::usual(0.4, 0.2).unwrap()
}

/// The lines of a kind, in all layers.
fn lines_of<'a>(gcode: &'a Gcode, role: &str) -> Vec<&'a str> {
    let mut is_role = false;
    let mut lines = Vec::new();

    for line in gcode.layers.iter().flat_map(|layer| layer.lines()) {
        if let Some(kind) = line.strip_prefix(";TYPE:") {
            is_role = kind == role;
        } else if is_role && line.starts_with("G1 ") {
            lines.push(line);
        }
    }

    lines
}

fn word(line: &str, letter: char) -> Option<f64> {
    line.split(' ').skip(1).find_map(|word| word.strip_prefix(letter)?.parse().ok())
}

fn is_printed(line: &str) -> bool {
    word(line, 'X').is_some() && word(line, 'E').is_some_and(|fed| fed > 0.0)
}

/// Where the lines of supports go, from left to right.
fn reach(gcode: &Gcode) -> [f64; 2] {
    let places = lines_of(gcode, "Support").into_iter().filter(|line| is_printed(line));

    places.filter_map(|line| word(line, 'X')).fold([f64::MAX, f64::MIN], |[low, high], x| [low.min(x), high.max(x)])
}

#[test]
fn supports_are_printed_each_time() {
    // OrcaSlicer once crashed the second time.
    let [first, second] = [(); 2].map(|()| print(&without_skirt(), Some(&usual()), &[Point::default()]));

    assert!(!lines_of(&first, "Support").is_empty() && !lines_of(&first, "Support interface").is_empty());
    assert_eq!(first.layers, second.layers);
}

#[test]
fn supports_stand_below_the_roof_and_not_in_the_column() {
    let gcode = print(&without_skirt(), Some(&usual()), &[Point::default()]);
    let [left, right] = reach(&gcode);

    assert!((-25.0..-18.0).contains(&left) && (28.0..35.0).contains(&right), "{left} to {right}");

    let is_in_column = |line: &&str| {
        [word(line, 'X'), word(line, 'Y')].iter().all(|place| (0.0..10.0).contains(&place.unwrap_or(-1.0)))
    };

    assert!(!lines_of(&gcode, "Support").iter().filter(|line| is_printed(line)).any(is_in_column));

    let without = print(&without_skirt(), None, &[Point::default()]);

    assert!(lines_of(&without, "Support").is_empty());
}

#[test]
fn each_copy_has_its_supports() {
    let copies = [Point::default(), Point::new(70 * MM, 0)];
    let (one, two) =
        (print(&without_skirt(), Some(&usual()), &copies[..1]), print(&without_skirt(), Some(&usual()), &copies));

    let fed = |gcode: &Gcode| {
        let lines = lines_of(gcode, "Support").into_iter().filter(|line| is_printed(line));

        lines.filter_map(|line| word(line, 'E')).sum::<f64>()
    };

    assert!((fed(&two) / fed(&one) - 2.0).abs() < 1e-3);
    assert!((reach(&two)[1] - reach(&one)[1] - 70.0).abs() < 1e-3);
}

#[test]
fn the_first_support_is_the_nearest_to_the_corner_of_the_bed() {
    let line = |x: i64| {
        let path = [0, 10].map(|y| Point::new(x * MM, y * MM)).to_vec();

        SupportLine {
            is_dense: false,
            is_loop: false,
            pieces: vec![SupportPiece { path, flow: Flow::new(0.4, 0.2).unwrap() }],
        }
    };

    let draw = |_: &Model| {
        let parts = vec![SupportPart { lines: vec![line(-15), line(25)], is_reversible: true, keeps_order: false }];

        vec![PrintedSupport { top: 0.2, height: 0.2, parts, areas: Vec::new(), outline: None }]
    };

    let first_x = |position: i64| {
        let params = GcodeParams { position: Point::new(position * MM, position * MM), ..without_skirt() };
        let gcode = print_with(&params, draw, &[Point::default()]);
        let first = lines_of(&gcode, "Support").into_iter().find(|line| is_printed(line)).unwrap();

        word(first, 'X').unwrap() - position as f64
    };

    // The corner is to the left of the model, and then to the right of it.
    let (from_left, from_right) = (first_x(100), first_x(-100));

    assert_eq!((from_left, from_right), (-15.0, 25.0));
}

#[test]
fn the_wipe_goes_on_around_a_branch() {
    // Around a square, and back to where it began. Along the way it was there already, after a start inside.
    let corners = [(40, 5), (40, 0), (50, 0), (50, 10), (40, 10), (40, 0)];
    let path: Vec<Point> = corners.map(|(x, y)| Point::new(x * MM, y * MM)).to_vec();

    let draw = |_: &Model| {
        let pieces = vec![SupportPiece { path: path.clone(), flow: Flow::new(0.4, 0.2).unwrap() }];
        let lines = vec![SupportLine { is_dense: false, is_loop: false, pieces }];

        vec![PrintedSupport {
            top: 0.2,
            height: 0.2,
            parts: vec![SupportPart { lines, is_reversible: false, keeps_order: false }],
            areas: Vec::new(),
            outline: None,
        }]
    };

    let first_wiped = |has_tree_supports: bool| {
        let mut params = GcodeParams { has_tree_supports, ..without_skirt() };
        params.retraction.wipes = true;
        params.retraction.wipe_length = 2.0;
        let text = print_with(&params, draw, &[Point::default()]).layers.concat();
        let after = text.split(";TYPE:Support\n").nth(1).unwrap().split(";WIPE_START\n").nth(1).unwrap();
        let line = after.lines().find(|line| word(line, 'X').is_some()).unwrap();

        [word(line, 'X').unwrap(), word(line, 'Y').unwrap_or(0.0)]
    };

    // On along the lower side, and not back up the left one.
    assert_eq!(first_wiped(true), [42.0, 0.0]);
    assert_eq!(first_wiped(false), [40.0, 2.0]);
}

#[test]
fn the_fan_can_be_faster_next_to_the_model() {
    let mut params = without_skirt();
    params.cooling.support_interface_fan = Some(100);
    (params.cooling.fan_min, params.cooling.fan_max) = (20.0, 20.0);
    let text = print(&params, Some(&usual()), &[Point::default()]).layers.concat();

    assert!(text.contains("M106 S255\n"));
    assert!(!text.contains("_SUPP_INTERFACE_FAN_START"));
}

#[test]
fn a_raft_is_printed_below_the_model() {
    let raft = RaftParams { layers: 3, first_layer_height: 0.2, gap: 0.1, expansion: 1.5, is_alone: true };
    let supports = SupportParams { raft: Some(raft), ..usual() };
    let gcode = print(&without_skirt(), Some(&supports), &[Point::default()]);
    let has = |layer: usize, role: &str| gcode.layers[layer].contains(&format!(";TYPE:{role}\n"));

    assert_eq!(gcode.layers.len(), 3 + overhang().len());

    assert!(has(0, "Support"));
    assert!(gcode.layers[..3].iter().all(|layer| layer.lines().any(is_printed)));
    assert!((0..3).all(|layer| !has(layer, "Outer wall")));

    for layer in 3..gcode.layers.len() {
        assert!(has(layer, "Outer wall"));
        assert!(!has(layer, "Support") && !has(layer, "Support interface"));
    }
}

#[test]
fn the_first_layer_of_a_model_is_slow_on_a_raft_too() {
    let raft = RaftParams { layers: 3, first_layer_height: 0.2, gap: 0.1, expansion: 1.5, is_alone: true };
    let supports = SupportParams { raft: Some(raft), ..usual() };

    let mut params = without_skirt();
    params.speeds.first_layer = 10.0;
    params.speeds.slow_layers = 0;
    params.cooling.slows_down = false;

    let gcode = print(&params, Some(&supports), &[Point::default()]);

    // The fastest that an outer wall is printed.
    let speed = |layer: usize| {
        let (_, walls) = gcode.layers[layer].split_once(";TYPE:Outer wall\n").unwrap();
        let walls = walls.split(";TYPE:").next().unwrap();
        let speeds = walls.lines().filter(|line| line.starts_with("G1 F")).filter_map(|line| word(line, 'F'));

        speeds.fold(0.0, f64::max)
    };

    assert!(speed(3) < speed(4), "{} {}", speed(3), speed(4));
}
