// SPDX-License-Identifier: AGPL-3.0-only

//! The first five follow OrcaSlicer's `tests/fff_print/test_gcode_timing.cpp`, with one filament and not two.

use std::collections::BTreeMap;

use crabslicer_gcode::{Flavor, MachineLimits};
use crabslicer_simulation::{FirmwareRetraction, Move, MoveKind, Printer, Role, Simulation, SimulationError, simulate};

fn printer(load_time: f64) -> Printer {
    Printer {
        flavor: Flavor::Marlin,
        limits: MachineLimits {
            accelerations: [1000.0, 1000.0, 500.0, 5000.0],
            speeds: [500.0, 500.0, 12.0, 120.0],
            jerks: [10.0, 10.0, 0.2, 2.5],
            printing: 1500.0,
            retracting: 1500.0,
            travel: 0.0,
            junction_deviation: 0.0,
        },
        least_speeds: [0.0; 2],
        filament_diameter: 1.75,
        load_time,
        changer: None,
        retraction: FirmwareRetraction { length: 2.0, speed: 30.0, return_extra: 0.5, return_speed: 20.0 },
        height_offset: 0.0,
    }
}

fn follow(gcode: &str, load_time: f64) -> Simulation {
    simulate(gcode, &printer(load_time), &|| false).expect("nothing is wrong with it")
}

/// Without a loading time, and with ten seconds.
fn without_and_with(gcode: &str) -> [Simulation; 2] {
    [0.0, 10.0].map(|load_time| follow(gcode, load_time))
}

fn time_by_role(simulation: &Simulation) -> BTreeMap<Role, f32> {
    let mut times = BTreeMap::new();

    for step in simulation.moves.iter().filter(|step| step.kind == MoveKind::Extrude) {
        *times.entry(step.role).or_default() += step.time;
    }

    times
}

fn of(simulation: &Simulation, kind: MoveKind) -> Vec<&Move> {
    simulation.moves.iter().filter(|step| step.kind == kind).collect()
}

fn loading_time(simulation: &Simulation) -> f32 {
    of(simulation, MoveKind::ToolChange).iter().map(|step| step.time).sum()
}

fn is_near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

#[test]
fn loading_time_belongs_to_the_loading_and_to_no_line() {
    let [without, with] = without_and_with(
        "M83\n;TYPE:Outer wall\nG1 X10 Y10 Z0.2 F600\nG1 X0 Y0 F6000\nT0\n;TYPE:Outer wall\nG1 X50 Y0 E5 F1800\n\
         G1 X50 Y50 E5\n;TYPE:Sparse infill\nG1 X0 Y50 E5\nG1 X0 Y0 E5\n;TYPE:Inner wall\nG1 X50 Y0 E5\nG1 X50 Y50 E5\n",
    );

    let times = time_by_role(&without);

    assert_eq!(times.len(), 3);
    assert_eq!(times, time_by_role(&with));
    assert!(times.values().all(|time| *time > 0.0));
    assert!(is_near(loading_time(&with), 10.0));
    assert!(is_near(with.first_layer_time - without.first_layer_time, 10.0));
}

#[test]
fn loading_time_after_a_single_move_is_kept() {
    let [without, with] = without_and_with(
        ";TYPE:Outer wall\nG1 X10 Y10 Z0.2 F600\nT0\nG1 X50 Y0 E5 F1800\nG1 X50 Y50 E5\nG1 X0 Y50 E5\nG1 X0 Y0 E5\n",
    );

    assert!(is_near(with.time - without.time, 10.0));
}

#[test]
fn loading_before_any_move_waits_for_one() {
    let [without, with] = without_and_with("T0\nT0\nG1 X10 Y0 Z0.2 F6000\nG1 X10 Y10\nG1 X0 Y10\n");

    assert!(is_near(with.time - without.time, 10.0));
    assert!(is_near(loading_time(&with), 10.0));
    assert_eq!(loading_time(&without), 0.0);
    assert_eq!(of(&with, MoveKind::ToolChange).len(), 1);
}

#[test]
fn loading_at_the_very_end_is_kept() {
    let [without, with] = without_and_with("G1 X10 Y0 Z0.2 F6000\nG1 X10 Y10\nG1 X0 Y10\nG4 S0\nT0\n");

    assert!(is_near(with.time - without.time, 10.0));
    assert!(is_near(loading_time(&with), 10.0));
}

#[test]
fn loading_time_that_finds_no_place_is_in_the_total_only() {
    let [without, with] = without_and_with(
        "M83\nG4 S3\nT0\n;TYPE:Inner wall\nG1 X20 Y0 Z0.2 E5 F1800\nG4 S0\nG1 X20 Y20 E5\nG1 X0 Y20 E5\n",
    );

    assert!(is_near(with.time - without.time, 10.0));
    assert_eq!(time_by_role(&without), time_by_role(&with));
}

/// From standing still to 100 mm/s at 1000 mm/s² takes 0.1 s and 5 mm, and as much to stop, but for what the printer
/// may do at once.
#[test]
fn a_move_speeds_up_and_slows_down() {
    let simulation = follow("G1 X100 F6000\nG1 X100 Y100\n", 0.0);
    let [first, _] = &simulation.moves[..] else { panic!("not two moves") };

    assert!(is_near(first.course.start_speed, 10.0) && is_near(first.course.top_speed, 100.0));
    assert!(is_near(first.course.fast_from, (100.0 * 100.0 - 10.0 * 10.0) / 2000.0));
    assert!(first.time > 1.0 && first.time < 1.2, "{}", first.time);
    assert!((simulation.time - simulation.moves.iter().map(|step| step.time).sum::<f32>()).abs() < 1e-4);
}

#[test]
fn places_follow_the_units_and_what_they_are_counted_from() {
    let simulation = follow("G20\nG1 X1 F60\nG21\nG91\nG1 X1 Y2\nG90\nG92 X0\nG1 X5\nG28 X\n", 0.0);
    let places: Vec<_> = simulation.moves.iter().map(|step| step.to).collect();

    assert_eq!(places[0], [25.4, 0.0, 0.0]);
    assert!(is_near(places[1][0], 26.4) && places[1][1] == 2.0);
    assert!(is_near(places[2][0], 31.4));
}

#[test]
fn a_line_is_as_wide_as_its_filament_makes_it() {
    let simulation =
        follow("M83\n;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\n;TYPE:Inner wall\nG1 Z0.2 F600\nG1 X100 E3\n", 0.0);

    let [line] = of(&simulation, MoveKind::Extrude)[..] else { panic!("not one line") };
    let area = std::f32::consts::PI * 0.875 * 0.875 * 3.0 / 100.0;

    assert!((line.area - area).abs() < 1e-5);
    assert_eq!(line.height, 0.2);
    // Flat above and below, and round at its sides.
    assert!(is_near(0.2 * (line.width - 0.2) + std::f32::consts::PI * 0.01, area));
}

#[test]
fn a_closed_outer_wall_has_a_seam() {
    let gcode = "M83\n;TYPE:Outer wall\nG1 X10 Y10 F3000\nG1 X20 E1\nG1 Y20 E1\nG1 X10 E1\nG1 Y10.1 E1\nG1 X50 F9000\n";
    let simulation = follow(gcode, 0.0);
    let [seam] = of(&simulation, MoveKind::Seam)[..] else { panic!("not one seam") };

    assert!(is_near(seam.to[0], 10.0) && is_near(seam.to[1], 10.05));
    assert_eq!((seam.time, seam.line), (0.0, 7));

    let open = gcode.replace("Y10.1", "Y15");

    assert!(of(&follow(&open, 0.0), MoveKind::Seam).is_empty());
}

#[test]
fn an_arc_is_many_short_moves() {
    let simulation = follow("G1 X10 F3000\nG3 X-10 Y0 I-10 J0\n", 0.0);
    let arc: Vec<_> = simulation.moves.iter().filter(|step| step.line == 2).collect();
    let length: f32 = arc.iter().map(|step| step.course.length).sum();

    assert!(arc.len() > 10);
    assert!((length - 10.0 * std::f32::consts::PI).abs() < 0.1, "{length}");
    assert!(arc.iter().all(|step| is_near(step.to[0].hypot(step.to[1]), 10.0)));
}

#[test]
fn nothing_strange_brings_it_down() {
    for gcode in [
        "",
        "\n\n;\n",
        "G1",
        "G1 X",
        "G1 Xnan Yinf F-1",
        "G1 X1e30 F1e30",
        "G2",
        "G2 I0 J0 E1",
        "G3 R0 X1",
        "M204 S0\nG1 X10 F600\nG1 X20",
        "G1 X10 F0\nG1 X20",
        "M201 X0 Y0\nM203 X0\nM205 X0\nG1 X10 F600\nG1 X20",
        "G4 S-5\nM83\nG1 E-5\nT999999999999\nT",
        "M221 S0\nG1 X10 E5 F600",
        "G1 Xæøå\u{0}\r\nG1 X5 F600\r\n",
    ] {
        let simulation = follow(gcode, 0.0);

        assert!(simulation.time.is_finite() && simulation.time >= 0.0, "{gcode:?}: {}", simulation.time);
        assert!(simulation.moves.iter().all(|step| step.to.iter().all(|place| place.is_finite())), "{gcode:?}");
    }
}

#[test]
fn an_endless_arc_is_an_error() {
    let result = simulate("G1 X1 F600\nG2 X2 J1000000", &printer(0.0), &|| false);

    assert_eq!(result, Err(SimulationError::ArcTooLong(2)));
}

#[test]
fn stops_when_it_is_cancelled() {
    let gcode = "G1 X10 F600\nG1 X0\n".repeat(10_000);

    assert_eq!(simulate(&gcode, &printer(0.0), &|| true), Err(SimulationError::Cancelled));
}
