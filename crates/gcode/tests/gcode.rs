// SPDX-License-Identifier: AGPL-3.0-only

//! OrcaSlicer's tests of its export (test_printgcode.cpp, test_gcode.cpp, test_skirt_brim.cpp, test_cooling.cpp and
//! test_wipe.cpp), as far as they are about what the port does, and some on what a print needs. That the G-code is the same as OrcaSlicer's is for the conformance tool.

use crabslicer_gcode::{
    AutoBrim, Brim, BrimKind, CustomGcode, Ear, Gcode, GcodeError, GcodeParams, Object, OwnSettings, PrintedRegion,
    Solid, make_gcode, measure_first_layer, plan_layers,
};
use crabslicer_geometry::{Point, Polygon, Region};
use crabslicer_slicing::{LayerHeights, SurfaceParams, find_surfaces};
use crabslicer_toolpaths::{InfillParams, WallParams, find_fill_areas, make_infill, make_walls};

const MM: i64 = 1_000_000;

fn block(size: i64) -> Region {
    let corners = [(0, 0), (size, 0), (size, size), (0, size)];

    Region::new(Polygon::new(corners.map(|(x, y)| Point::new(x * MM, y * MM)).to_vec()), Vec::new())
}

fn heights_of(layers: &[Vec<Region>]) -> LayerHeights {
    LayerHeights::even(0.2, 0.2, layers.len())
}

fn try_print(
    layers: &[Vec<Region>],
    print: &InfillParams,
    params: &GcodeParams,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Gcode, GcodeError> {
    let walls = WallParams::usual(print.nozzle_diameter, print.layer_height as f32).unwrap();
    let surfaces = find_surfaces(layers, &SurfaceParams::default(), &|| false).unwrap();
    let walls = make_walls(layers, &walls, &|| false).unwrap();
    let heights = LayerHeights::even(print.first_layer_height, print.layer_height, layers.len());
    let areas = find_fill_areas(layers, &heights, &surfaces, &walls, print, &|| false).unwrap();
    let infill = make_infill(&areas, &heights, print, &|| false).unwrap();

    let solid = Solid {
        layers,
        heights: &heights,
        model_height: heights.tops().last().copied().unwrap_or(0.0),
        has_lines_on_bed: true,
        copies: &[Point::default()],
        supports: &[],
        ears: &[],
        seams: None,
        surface: None,
        own: None,
    };

    make_gcode(
        &[Object { solid, regions: &[PrintedRegion::whole(&walls, &infill)] }],
        print,
        params,
        &CustomGcode::default(),
        is_cancelled,
    )
}

/// A cube of 20 mm, or its lowest layers.
fn print_cube(layers: usize, params: &GcodeParams) -> Gcode {
    try_print(&vec![vec![block(20)]; layers], &InfillParams::usual(0.4, 0.2), params, &|| false).unwrap()
}

/// The number after a letter in a command.
fn word(line: &str, letter: char) -> Option<f64> {
    let command = line.split(';').next().unwrap_or_default();

    command.split(' ').skip(1).find_map(|word| word.strip_prefix(letter)?.parse().ok())
}

fn moves(gcode: &Gcode) -> impl Iterator<Item = &str> {
    gcode.layers.iter().flat_map(|layer| layer.lines()).filter(|line| line.starts_with("G1 "))
}

#[test]
fn prints_a_cube() {
    let gcode = print_cube(100, &GcodeParams::usual(0.4));
    let text = gcode.layers.concat();

    assert_eq!(gcode.layers.len(), 100);

    for role in ["Skirt", "Outer wall", "Inner wall", "Sparse infill", "Bottom surface", "Top surface"] {
        assert!(text.contains(&format!(";TYPE:{role}\n")), "{role}");
    }

    // The markers for the cooling are gone.
    assert!(!text.contains(";_"), "{text}");

    // It ends at the top, and never goes higher or below the first layer.
    let heights: Vec<f64> = moves(&gcode).filter_map(|line| word(line, 'Z')).collect();

    assert_eq!(heights.last(), Some(&20.0));
    assert!(heights.iter().all(|height| (0.2..=20.0).contains(height)));

    // Everything is on the model or its skirt.
    let places = moves(&gcode).flat_map(|line| [word(line, 'X'), word(line, 'Y')]).flatten();

    assert!(places.into_iter().all(|place| (-3.0..=23.0).contains(&place)));
}

#[test]
fn uses_as_much_filament_as_a_solid_block_needs() {
    let mut params = GcodeParams::usual(0.4);
    params.skirt.height = 0;
    let gcode = print_cube(5, &params);

    let filament: f64 = moves(&gcode).filter_map(|line| word(line, 'E')).sum();
    let volume = filament * 1.75f64.powi(2) * std::f64::consts::PI / 4.0;

    assert!((volume / 400.0 - 1.0).abs() < 0.02, "{volume} mm³, not 400 mm³");
}

#[test]
fn pulls_back_and_pushes_forward_as_much() {
    let mut params = GcodeParams::usual(0.4);
    params.retraction.wipes = true;
    params.retraction.before_wipe = 40.0;
    let gcode = print_cube(8, &params);

    let mut missing = 0.0;

    for line in moves(&gcode) {
        let filament = word(line, 'E').unwrap_or(0.0);
        let is_across = word(line, 'X').is_some();

        if filament < 0.0 {
            missing -= filament;
        } else if filament > 0.0 && !is_across {
            assert!((filament - missing).abs() < 1e-4, "{missing} mm were pulled back: {line}");

            missing = 0.0;
        } else if filament > 0.0 {
            assert_eq!(missing, 0.0, "prints with the filament pulled back: {line}");
        }
    }
}

#[test]
fn layers_start_at_their_heights() {
    let print = InfillParams { first_layer_height: 0.3, ..InfillParams::usual(0.4, 0.2) };
    let gcode = try_print(&vec![vec![block(10)]; 4], &print, &GcodeParams::usual(0.4), &|| false).unwrap();

    let heights: Vec<&str> =
        gcode.layers.iter().filter_map(|layer| layer.lines().find_map(|line| line.strip_prefix(";Z:"))).collect();

    assert_eq!(heights, ["0.3", "0.5", "0.7", "0.9"]);
}

#[test]
fn skirt_is_as_high_as_set() {
    let mut params = GcodeParams::usual(0.4);

    for height in [0, 1, 3] {
        params.skirt.height = height;
        let gcode = print_cube(5, &params);
        let with_skirt = gcode.layers.iter().filter(|layer| layer.contains(";TYPE:Skirt")).count();

        assert_eq!(with_skirt, height as usize);
    }
}

#[test]
fn skirt_uses_enough_filament() {
    let mut params = GcodeParams::usual(0.4);
    params.skirt.least_filament = 20.0;
    let gcode = print_cube(1, &params);
    let skirt = gcode.layers[0].split(";TYPE:Skirt").nth(1).unwrap().split(";TYPE:").next().unwrap();
    let filament: f64 = skirt.lines().filter(|line| word(line, 'X').is_some()).filter_map(|line| word(line, 'E')).sum();

    assert!(filament >= 20.0, "only {filament} mm");
}

#[test]
fn seams_of_a_cube_are_in_line() {
    let gcode = print_cube(30, &GcodeParams::usual(0.4));

    let starts: Vec<(f64, f64)> = gcode
        .layers
        .iter()
        .map(|layer| {
            let before = layer.split(";TYPE:Outer wall").next().unwrap();
            let travel = before.lines().rev().find(|line| word(line, 'X').is_some()).unwrap();

            (word(travel, 'X').unwrap(), word(travel, 'Y').unwrap())
        })
        .collect();

    // At one of the corners at the back.
    let (x, y) = starts[0];

    assert!((x < 0.3 || x > 19.7) && y > 19.7, "{starts:?}");
    assert!(starts.iter().all(|&(other_x, other_y)| (x - other_x).abs() < 0.05 && (y - other_y).abs() < 0.05));
}

#[test]
fn position_moves_everything() {
    let mut params = GcodeParams::usual(0.4);
    params.position = Point::new(100 * MM, 50 * MM);
    let places = |gcode: &Gcode, letter| moves(gcode).filter_map(|line| word(line, letter)).collect::<Vec<_>>();
    let moved = print_cube(1, &params);

    assert!(places(&moved, 'X').iter().all(|x| (97.0..=123.0).contains(x)));
    assert!(places(&moved, 'Y').iter().all(|y| (47.0..=73.0).contains(y)));
}

#[test]
fn layers_may_be_empty() {
    let print = InfillParams::usual(0.4, 0.2);
    let params = GcodeParams::usual(0.4);
    let floating = [vec![], vec![block(10)], vec![], vec![block(10), block(5)]];

    assert_eq!(try_print(&floating, &print, &params, &|| false).unwrap().layers.len(), 4);
    assert!(try_print(&[], &print, &params, &|| false).unwrap().layers.is_empty());
}

#[test]
fn refuses_settings_that_make_no_sense() {
    let layers = vec![vec![block(10)]; 2];
    let print = InfillParams::usual(0.4, 0.2);
    let usual = GcodeParams::usual(0.4);

    let refused: [fn(&mut GcodeParams); 11] = [
        |params| params.speeds.travel = 0.0,
        |params| params.speeds.outer_wall = f64::NAN,
        |params| params.speeds.skirt = -10.0,
        |params| params.filament.diameter = 0.0,
        |params| params.retraction.length = f64::INFINITY,
        |params| params.retraction.lift_slope = 90.0,
        |params| params.cooling.overhang_fan = 200,
        |params| params.cooling.least_speed = 0.0,
        |params| params.temperatures.nozzle = 2000,
        |params| params.cooling.overhang_overlap = Some(1.5),
        |params| params.bed = vec![Point::new(i64::MIN, 0)],
    ];

    for (number, spoil) in refused.iter().enumerate() {
        let mut params = usual.clone();
        spoil(&mut params);

        assert_eq!(try_print(&layers, &print, &params, &|| false), Err(GcodeError::OutOfRange), "setting {number}");
    }

    // As fast as the filament melts, but nobody said how fast that is.
    let mut params = usual.clone();
    params.speeds.sparse = 0.0;

    assert!(try_print(&layers, &print, &params, &|| false).is_ok());

    params.filament.max_volume = 0.0;

    assert_eq!(try_print(&layers, &print, &params, &|| false), Err(GcodeError::OutOfRange));
}

#[test]
fn stops_when_cancelled_or_given_other_layers() {
    let layers = vec![vec![block(10)]; 2];
    let print = InfillParams::usual(0.4, 0.2);
    let params = GcodeParams::usual(0.4);

    assert_eq!(try_print(&layers, &print, &params, &|| true), Err(GcodeError::Cancelled));

    let heights = heights_of(&layers);
    let custom = CustomGcode::default();
    let solid = Solid {
        layers: &layers,
        heights: &heights,
        model_height: heights.tops().last().copied().unwrap_or(0.0),
        has_lines_on_bed: true,
        copies: &[Point::default()],
        supports: &[],
        ears: &[],
        seams: None,
        surface: None,
        own: None,
    };

    let object = Object { solid, regions: &[PrintedRegion::whole(&[], &[])] };

    assert_eq!(make_gcode(&[object], &print, &params, &custom, &|| false), Err(GcodeError::LayersDiffer));
}

#[test]
fn finishes_each_copy_before_the_next() {
    let (print, params) = (InfillParams::usual(0.4, 0.2), GcodeParams::usual(0.4));
    let [high, low] = [10, 4].map(|count| vec![vec![block(20)]; count]);

    let lines = |layers: &[Vec<Region>]| {
        let walls = make_walls(layers, &WallParams::usual(0.4, 0.2).unwrap(), &|| false).unwrap();
        let surfaces = find_surfaces(layers, &SurfaceParams::default(), &|| false).unwrap();
        let heights = heights_of(layers);
        let areas = find_fill_areas(layers, &heights, &surfaces, &walls, &print, &|| false).unwrap();
        let infill = make_infill(&areas, &heights, &print, &|| false).unwrap();

        (walls, infill, heights)
    };

    let (of_high, of_low) = (lines(&high), lines(&low));
    let at = |x: i64| Point::new(x * MM, 0);
    let (two, one) = ([at(0), at(100)], [at(50)]);

    let objects = [
        Object {
            solid: Solid {
                layers: &high,
                heights: &of_high.2,
                model_height: 1.0,
                has_lines_on_bed: true,
                copies: &two,
                supports: &[],
                ears: &[],
                seams: None,
                surface: None,
                own: None,
            },
            regions: &[PrintedRegion::whole(&of_high.0, &of_high.1)],
        },
        Object {
            solid: Solid {
                layers: &low,
                heights: &of_low.2,
                model_height: 1.0,
                has_lines_on_bed: true,
                copies: &one,
                supports: &[],
                ears: &[],
                seams: None,
                surface: None,
                own: None,
            },
            regions: &[PrintedRegion::whole(&of_low.0, &of_low.1)],
        },
    ];

    let gcode = make_gcode(&objects, &print, &params, &CustomGcode::default(), &|| false).unwrap();

    assert_eq!(gcode.layers.len(), 10);

    for (number, layer) in gcode.layers.iter().enumerate() {
        // The skirt is around all of them.
        let own = layer.split_once(";TYPE:Inner wall").unwrap().1;
        let lines = own.lines().filter(|line| line.starts_with("G1 X") && line.contains(" E"));
        let mut visits: Vec<i64> = lines.map(|line| (word(line, 'X').unwrap() / 50.0) as i64).collect();
        visits.dedup();

        // The low one is between the others until it is done, and the last is the closest to the corner of the bed.
        assert_eq!(visits, if number < 4 { &[2, 1, 0][..] } else { &[2, 0] }, "{number}");
    }
}

/// The kinds of lines of the first layer of two cubes, each once in a row, and the G-code.
fn kinds_beside_a_brim(gap: i64, is_combined: bool, speed: f64) -> (Vec<String>, String) {
    let layers = vec![vec![block(20)]; 2];
    let print = InfillParams::usual(0.4, 0.2);
    let usual = GcodeParams::usual(0.4);
    let brim = Brim { kind: BrimKind::Outside, width: 5.0, is_combined, ..usual.brim.clone() };
    let speeds = crabslicer_gcode::Speeds { first_layer: speed, ..usual.speeds };
    let skirt = crabslicer_gcode::Skirt { loops: 0, ..usual.skirt };
    let params = GcodeParams { brim, speeds, skirt, ..usual };

    let walls = make_walls(&layers, &WallParams::usual(0.4, 0.2).unwrap(), &|| false).unwrap();
    let heights = heights_of(&layers);
    let infill = vec![Vec::new(); 2];
    let copies = [Point::new(0, 0), Point::new((20 + gap) * MM, 0)];

    let solid = Solid {
        layers: &layers,
        heights: &heights,
        model_height: 0.4,
        has_lines_on_bed: true,
        copies: &copies,
        supports: &[],
        ears: &[],
        seams: None,
        surface: None,
        own: None,
    };

    let object = Object { solid, regions: &[PrintedRegion::whole(&walls, &infill)] };
    let gcode = make_gcode(&[object], &print, &params, &CustomGcode::default(), &|| false).unwrap();

    assert!(!gcode.layers[1].contains(";TYPE:Brim"));

    let kinds = gcode.layers[0].lines().filter_map(|line| line.strip_prefix(";TYPE:"));
    let mut kinds: Vec<String> = kinds.map(|kind| kind.replace("Inner ", "").replace("Outer ", "")).collect();
    kinds.dedup();

    (kinds, gcode.layers[0].clone())
}

#[test]
fn a_brim_comes_before_what_it_is_around() {
    assert_eq!(kinds_beside_a_brim(0, false, 30.0).0, ["Brim", "wall", "Brim", "wall"]);
    assert_eq!(kinds_beside_a_brim(60, true, 30.0).0, ["Brim", "wall", "Brim", "wall"]);
    assert_eq!(kinds_beside_a_brim(5, true, 30.0).0, ["Brim", "wall"]);
}

#[test]
fn a_brim_is_as_fast_as_the_first_layer() {
    let (_, layer) = kinds_beside_a_brim(60, false, 10.0);
    let brim = layer.split_once(";TYPE:Brim").unwrap().1;
    let speed = brim.lines().find_map(|line| word(line, 'F'));

    assert_eq!(speed, Some(600.0));
}

#[test]
fn what_is_printed_first_includes_the_brim() {
    let layers = vec![vec![block(20)]];
    let heights = heights_of(&layers);
    let print = InfillParams::usual(0.4, 0.2);
    let usual = GcodeParams::usual(0.4);
    let copies = [Point::default()];

    let solid = Solid {
        layers: &layers,
        heights: &heights,
        model_height: 0.2,
        has_lines_on_bed: true,
        copies: &copies,
        supports: &[],
        ears: &[],
        seams: None,
        surface: None,
        own: None,
    };

    let measure = |kind, loops| {
        let brim = Brim { kind, width: 5.0, ..usual.brim.clone() };
        let skirt = crabslicer_gcode::Skirt { loops, ..usual.skirt };
        let first = measure_first_layer(&[solid], &print, &GcodeParams { brim, skirt, ..usual.clone() }).unwrap();
        let mm = |value: i64| value as f64 / MM as f64;

        (mm(first.outline.iter().map(|point| point.x).min().unwrap()), mm(first.bounds.unwrap().min.x))
    };

    let (plain, bare) = measure(BrimKind::None, 0);

    assert_eq!((plain, bare), (0.0, 0.0));

    let (outline, bounds) = measure(BrimKind::Outside, 0);

    assert!((-5.0..-4.0).contains(&outline), "{outline}");
    assert!((outline - bounds).abs() < 0.02);

    // The skirt goes around the brim, and is not in the bounds.
    let (outline, bounds) = measure(BrimKind::Outside, 1);
    let (around_model, _) = measure(BrimKind::None, 1);

    assert!(outline < around_model - 4.0 && outline < bounds - 1.0, "{outline} {around_model} {bounds}");
}

#[test]
fn painted_ears_are_where_they_were_put() {
    let layers = vec![vec![block(20)]];
    let heights = heights_of(&layers);
    let print = InfillParams::usual(0.4, 0.2);
    let usual = GcodeParams::usual(0.4);
    let copies = [Point::default()];

    // Where the first layer begins and ends from left to right.
    let measure = |ears: &[Ear], width| {
        let solid = Solid {
            layers: &layers,
            heights: &heights,
            model_height: 0.2,
            has_lines_on_bed: true,
            copies: &copies,
            supports: &[],
            ears,
            seams: None,
            surface: None,
            own: None,
        };

        let brim = Brim { kind: BrimKind::Painted { is_only_outside: false }, width, ..usual.brim.clone() };
        let skirt = crabslicer_gcode::Skirt { loops: 0, ..usual.skirt };
        let params = GcodeParams { brim, skirt, ..usual.clone() };

        measure_first_layer(&[solid], &print, &params).map(|first| {
            let bounds = first.bounds.unwrap();

            [bounds.min.x, bounds.max.x].map(|value| value as f64 / MM as f64)
        })
    };

    let ear = |x, radius| Ear { at: [x, 10.0], radius };
    let is_near = |ears: &[Ear], expected: [f64; 2]| {
        let found = measure(ears, 0.0).unwrap();

        found.iter().zip(expected).all(|(one, other)| (one - other).abs() < 0.05)
    };

    // With or without a width in the settings, which is not that of the ears.
    assert_eq!(measure(&[], 5.0).unwrap(), [0.0, 20.0]);
    assert_eq!(measure(&[], 0.0).unwrap(), [0.0, 20.0]);
    assert!(is_near(&[ear(0.0, 4.0)], [-4.0, 20.0]));
    assert!(is_near(&[ear(0.0, 4.0), ear(20.0, 6.0)], [-4.0, 26.0]));

    // One that touches nothing would come off.
    assert!(is_near(&[ear(-30.0, 4.0)], [0.0, 20.0]));

    for bad in [ear(0.0, -1.0), ear(0.0, f32::NAN), ear(0.0, 1e9), ear(f32::INFINITY, 4.0)] {
        assert_eq!(measure(&[bad], 0.0), Err(GcodeError::OutOfRange));
    }
}

#[test]
fn refuses_brims_that_make_no_sense() {
    let refuses = |kind, width| {
        let usual = GcodeParams::usual(0.4);
        let params = GcodeParams { brim: Brim { kind, width, ..usual.brim.clone() }, ..usual };
        let result = try_print(&vec![vec![block(20)]; 2], &InfillParams::usual(0.4, 0.2), &params, &|| false);

        matches!(result, Err(GcodeError::OutOfRange))
    };

    assert!(!refuses(BrimKind::Outside, 5.0));
    assert!(refuses(BrimKind::Outside, -1.0));
    assert!(refuses(BrimKind::Outside, f64::NAN));
    assert!(refuses(BrimKind::Both, 1e9));
    assert!(refuses(BrimKind::Auto(AutoBrim { adhesion: 1.0, thermal_length: 0.0, speed: 100.0 }), 5.0));
}

#[test]
fn cools_walls_that_hang_over() {
    let print = InfillParams::usual(0.4, 0.2);

    // Each layer hangs over by 0.1 mm, a quarter of a line, on all sides.
    let layers: Vec<_> = (0..10)
        .map(|number| {
            let (from, to) = (-number * MM / 10, 20 * MM + number * MM / 10);
            let corners = [(from, from), (to, from), (to, to), (from, to)];

            vec![Region::new(Polygon::new(corners.map(|(x, y)| Point::new(x, y)).to_vec()), vec![])]
        })
        .collect();

    let has_full_fan = |overlap: Option<f64>| {
        let mut params = GcodeParams::usual(0.4);
        params.cooling.overhang_overlap = overlap;
        params.cooling.slows_down = false;
        params.cooling.fan_max = 20.0;
        let gcode = try_print(&layers, &print, &params, &|| false).unwrap();

        gcode.layers[5].contains("M106 S255")
    };

    assert!(has_full_fan(None));
    assert!(has_full_fan(Some(0.9)));
    assert!(!has_full_fan(Some(0.5)));
}

#[test]
fn islands_of_all_copies_are_one_tour() {
    let (print, params) = (InfillParams::usual(0.4, 0.2), GcodeParams::usual(0.4));

    let moved = |x: i64| {
        let mut region = block(10);
        region.outline.points.iter_mut().for_each(|point| point.x += x * MM);

        region
    };

    // Two copies side by side, each of two blocks far apart, so that the blocks of one lie between those of the other.
    let layers = vec![vec![moved(0), moved(100)]; 3];
    let walls = make_walls(&layers, &WallParams::usual(0.4, 0.2).unwrap(), &|| false).unwrap();
    let surfaces = find_surfaces(&layers, &SurfaceParams::default(), &|| false).unwrap();
    let heights = heights_of(&layers);
    let areas = find_fill_areas(&layers, &heights, &surfaces, &walls, &print, &|| false).unwrap();
    let infill = make_infill(&areas, &heights, &print, &|| false).unwrap();
    let copies = [Point::default(), Point::new(50 * MM, 0)];

    let object = Object {
        solid: Solid {
            layers: &layers,
            heights: &heights,
            model_height: 1.0,
            has_lines_on_bed: true,
            copies: &copies,
            supports: &[],
            ears: &[],
            seams: None,
            surface: None,
            own: None,
        },
        regions: &[PrintedRegion::whole(&walls, &infill)],
    };

    let gcode = make_gcode(&[object], &print, &params, &CustomGcode::default(), &|| false).unwrap();

    for layer in &gcode.layers[1..] {
        let lines = layer.lines().filter(|line| line.starts_with("G1 X") && line.contains(" E"));
        let mut visits: Vec<i64> = lines.map(|line| (word(line, 'X').unwrap() / 50.0).round() as i64).collect();
        visits.dedup();

        let travel: i64 = visits.windows(2).map(|pair| (pair[0] - pair[1]).abs()).sum();

        assert_eq!((visits.len(), *visits.last().unwrap()), (4, 0), "{visits:?}");
        assert!(travel <= 5, "{visits:?}");
    }
}

/// "Fan is held off for the initial layers".
#[test]
fn the_fan_waits_for_the_first_layers() {
    let mut params = GcodeParams::usual(0.4);
    params.cooling.layers_without_fan = 5;
    let gcode = print_cube(8, &params);
    let blows = |layer: &String| layer.lines().filter_map(|line| line.strip_prefix("M106 S")).any(|speed| speed != "0");

    assert!(gcode.layers[0].contains("M106 S0\n"));
    assert!(!gcode.layers[..5].iter().any(blows));
    assert!(gcode.layers[5..].iter().any(blows));
}

/// "The filament flow ratio scales the extruded length once".
#[test]
fn the_flow_ratio_counts_once() {
    let fed = |flow_ratio: f64| -> f64 {
        let mut params = GcodeParams::usual(0.4);
        params.filament.flow_ratio = flow_ratio;
        params.retraction.length = 0.0;

        moves(&print_cube(20, &params)).filter_map(|line| word(line, 'E')).filter(|&filament| filament > 0.0).sum()
    };

    assert!((fed(0.9) / fed(1.0) - 0.9).abs() < 1e-3);
}

/// "Exported moves use the decimal places selected by the G-code precision option".
#[test]
fn precise_commands_have_one_digit_more() {
    let most_digits = |is_precise: bool| {
        let gcode = print_cube(5, &GcodeParams { is_precise, ..GcodeParams::usual(0.4) });

        ['X', 'Y', 'E'].map(|letter| {
            let digits = |line: &str| {
                let word = line.split(' ').find_map(|word| word.strip_prefix(letter))?;

                Some(word.split_once('.').map_or(0, |(_, digits)| digits.len()))
            };

            moves(&gcode).filter_map(digits).max().unwrap()
        })
    };

    assert_eq!(most_digits(false), [3, 3, 5]);
    assert_eq!(most_digits(true), [4, 4, 6]);
}

/// "Wipe retraction preserves fractional speed with inward wipe disabled", from test_wipe.cpp: wiping 2 mm at 100 mm/s
/// takes 20 ms, and what cannot be pulled back in that time is pulled back before.
#[test]
fn what_wiping_has_no_time_for_is_pulled_back_before() {
    for speed in [25.25, 25.5, 25.75] {
        let mut params = GcodeParams::usual(0.4);
        params.retraction.length = 0.8;
        params.retraction.speed = speed;
        params.retraction.wipes = true;
        params.retraction.wipe_length = 2.0;
        params.retraction.wipe_speed = Some(100.0);
        params.retraction.before_wipe = 0.0;
        let gcode = print_cube(4, &params);
        let text = gcode.layers.concat();
        let (before, rest) = text.split_once(";WIPE_START").unwrap();
        let (during, _) = rest.split_once(";WIPE_END").unwrap();
        let pulled = |line: &str| word(line, 'E').filter(|&filament| filament < 0.0);

        let before = before.lines().rev().find_map(pulled).unwrap();
        let during: f64 = during.lines().filter_map(pulled).sum();
        let expected = speed * 2.0 / 100.0;

        assert!((during + expected).abs() < 5e-5, "{speed}: {during}, not {expected}");
        assert!((before + 0.8 - expected).abs() < 5e-5, "{speed}: {before}");
    }
}

#[test]
fn layers_are_printed_where_the_first_object_has_them() {
    let layers = vec![vec![block(20)]; 3];
    let (low, high) = (LayerHeights::even(0.2, 0.2, 2), LayerHeights::even(0.2, 0.200_05, 3));
    let solid = |heights| Solid {
        layers: &layers,
        heights,
        model_height: 1.0,
        has_lines_on_bed: true,
        copies: &[],
        supports: &[],
        ears: &[],
        seams: None,
        surface: None,
        own: None,
    };

    let tops_of = |solids: &[Solid]| plan_layers(solids).iter().map(|layer| layer.top).collect::<Vec<f64>>();
    let tops = [low.top(0), low.top(1), high.top(2)];

    assert_eq!(tops_of(&[solid(&low), solid(&high)]), tops);
    assert_eq!(tops_of(&[solid(&high), solid(&low)]), high.tops());
    assert!(tops_of(&[]).is_empty());
}

/// Each of two blocks has its own speed and flow, and only what the print has once is the same.
#[test]
fn objects_have_their_own_speeds() {
    let layers = vec![vec![block(20)]; 3];
    let print = InfillParams::usual(0.4, 0.2);
    let walls = WallParams::usual(0.4, 0.2).unwrap();
    let heights = LayerHeights::even(0.2, 0.2, 3);
    let surfaces = find_surfaces(&layers, &SurfaceParams::default(), &|| false).unwrap();
    let walls = make_walls(&layers, &walls, &|| false).unwrap();
    let areas = find_fill_areas(&layers, &heights, &surfaces, &walls, &print, &|| false).unwrap();
    let infill = make_infill(&areas, &heights, &print, &|| false).unwrap();

    let mut usual = GcodeParams::usual(0.4);
    usual.cooling.slows_down = false;
    usual.speeds.slow_layers = 0;
    usual.speeds.outer_wall = 11.0;
    usual.speeds.travel = 150.0;

    let mut gcode = usual.clone();
    gcode.speeds.outer_wall = 17.0;
    gcode.speeds.travel = 99.0;

    let places = [0, 40].map(|x| [Point::new(x * 1_000_000, 0)]);

    let regions = [PrintedRegion::whole(&walls, &infill)];

    let object = |number: usize, own| {
        let solid = Solid {
            layers: &layers,
            heights: &heights,
            model_height: 0.6,
            has_lines_on_bed: true,
            copies: &places[number],
            supports: &[],
            ears: &[],
            seams: None,
            surface: None,
            own,
        };

        Object { solid, regions: &regions }
    };

    let own = Some(OwnSettings { print: &print, gcode: &gcode });
    let objects = [object(0, None), object(1, own)];
    let text = make_gcode(&objects, &print, &usual, &CustomGcode::default(), &|| false).unwrap().layers.concat();
    let has_speed = |speed: f64| text.lines().any(|line| word(line, 'F') == Some(speed * 60.0));

    assert!(has_speed(11.0) && has_speed(17.0));
    assert!(has_speed(150.0) && !has_speed(99.0));
}
