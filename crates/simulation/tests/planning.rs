// SPDX-License-Identifier: AGPL-3.0-only

//! How fast the head goes around corners, and how Klipper plans. Most follow OrcaSlicer 2.5.5's
//! `tests/fff_print/test_gcode_timing.cpp`, and those of saved states and temperatures its `test_gcodeprocessor.cpp`.

use std::f64::consts::SQRT_2;
use std::fmt::Write;

use crabslicer_gcode::{Flavor, MachineLimits};
use crabslicer_simulation::{FirmwareRetraction, Move, MoveKind, Printer, Simulation, simulate};

const ACCELERATION: f64 = 1000.0;
const STEADY_SHARE: f64 = 0.5;
/// What Klipper keeps to where it speeds up only to slow down again.
const GENTLE: f64 = ACCELERATION * (1.0 - STEADY_SHARE);
/// Where the two moves of [`corner`] meet.
const CORNER: [f64; 2] = [60.0, 60.0];

/// `corner_speed` is Klipper's for square corners, and what an axis may do at once for others.
fn printer(flavor: Flavor, corner_speed: f64, junction_deviation: f64) -> Printer {
    Printer {
        flavor,
        limits: MachineLimits {
            accelerations: [20_000.0; 4],
            speeds: [500.0; 4],
            jerks: [corner_speed, corner_speed, corner_speed, 100.0],
            printing: ACCELERATION,
            retracting: ACCELERATION,
            travel: ACCELERATION,
            junction_deviation,
        },
        least_speeds: [0.0; 2],
        filament_diameter: 1.75,
        load_time: 0.0,
        changer: None,
        retraction: FirmwareRetraction { length: 2.0, speed: 30.0, return_extra: 0.0, return_speed: 20.0 },
        height_offset: 0.0,
    }
}

fn klipper() -> Printer {
    printer(Flavor::Klipper, 5.0, 0.0)
}

fn follow(gcode: &str, printer: &Printer) -> Simulation {
    simulate(gcode, printer, &|| false).expect("nothing is wrong with it")
}

fn follow_klipper(gcode: &str, printer: &Printer) -> Simulation {
    follow(&format!("SET_VELOCITY_LIMIT MINIMUM_CRUISE_RATIO={STEADY_SHARE}\n{gcode}"), printer)
}

fn time_of(gcode: &str) -> f32 {
    follow_klipper(gcode, &klipper()).time
}

/// Two moves of 40 mm, `turn` degrees apart. `heading` is that of the first, and `fed` millimetres of filament go into
/// each millimetre.
fn corner(turn: f64, heading: f64, fed: f64) -> String {
    const LENGTH: f64 = 40.0;
    let [x, y] = CORNER;
    let (before, after) = (heading.to_radians(), (heading + turn).to_radians());
    let filament = if fed > 0.0 { format!(" E{:.4}", LENGTH * fed) } else { String::new() };

    format!(
        "M83\nG1 Z0.2 F1200\nG1 X{:.4} Y{:.4} F6000\nG1 X{x} Y{y}{filament} F9000\nG1 X{:.4} Y{:.4}{filament} F9000\n",
        x - LENGTH * before.cos(),
        y - LENGTH * before.sin(),
        x + LENGTH * after.cos(),
        y + LENGTH * after.sin(),
    )
}

fn speed_at_corner(simulation: &Simulation) -> f64 {
    let is_there = |step: &&Move| (0..2).all(|axis| (f64::from(step.to[axis]) - CORNER[axis]).abs() < 1e-3);
    f64::from(simulation.moves.iter().find(is_there).expect("a move to the corner").course.end_speed)
}

fn planned(flavor: Flavor, corner_speed: f64, junction_deviation: f64, [turn, heading, fed]: [f64; 3]) -> f64 {
    speed_at_corner(&follow(&corner(turn, heading, fed), &printer(flavor, corner_speed, junction_deviation)))
}

/// Of a move that starts and ends at rest.
fn from_rest_to_rest(length: f64, most_speed: f64, acceleration: f64, gentle: f64) -> f64 {
    let squared = (most_speed * most_speed).min(length * gentle);
    let speed = squared.sqrt();

    2.0 * speed / acceleration + (length - squared / acceleration) / speed
}

#[track_caller]
fn assert_near(is: impl Into<f64>, should: f64, share: f64) {
    let is = is.into();
    assert!((is - should).abs() <= share * should.abs().max(1e-3), "{is}, not {should}");
}

#[test]
fn measuring_the_bed_takes_its_time_once() {
    let estimate = |commands: &str| {
        let gcode = format!(
            ";TYPE:Custom\nG1 X10 Y10 Z0.2 F600\nG1 X20 Y10 F600\n{commands}G1 X20 Y20 F600\nG1 X10 Y20 F600\n"
        );

        let simulation = follow(&gcode, &printer(Flavor::Marlin, 10.0, 0.0));

        [simulation.time, simulation.preparation_time]
    };

    let without = estimate("G4 S0\n");
    let once = estimate("G29\n");
    let often = estimate("G29 P9 X10 Y-4 W32 H4\nG29 P1\nG29 P1 X0 Y0 W50 H20 C\nG29 P3.2\nG29 P3.13\nG29 A\n");

    for index in 0..2 {
        assert_near(once[index] - without[index], 260.0, 1e-4);
        assert_near(often[index], f64::from(once[index]), 1e-5);
    }
}

#[test]
fn klipper_slows_down_where_more_filament_is_needed() {
    for jerk in [0.0, 100.0] {
        let mut printer = klipper();
        printer.limits.jerks[3] = jerk;

        let simulation = follow(
            "G90\nM83\nSET_VELOCITY_LIMIT ACCEL=1000 MINIMUM_CRUISE_RATIO=0\nG1 X20 Y60 F6000\nM400\n\
             G1 X60 Y60 E0.8 F6000\nG1 X100 Y60 E1.6 F6000\nM400\n",
            &printer,
        );

        // From 0.02 to 0.04 for each millimetre, and 1 / 0.02 is 50.
        assert_near(speed_at_corner(&simulation), 50.0, 2e-4);
    }
}

#[test]
fn the_older_way_to_brake_gently_does_not_follow_the_acceleration() {
    for (limit, expected) in [("MINIMUM_CRUISE_RATIO=0.75", 0.5 + 0.25 * SQRT_2), ("ACCEL_TO_DECEL=250", 0.95)] {
        let gcode =
            format!("G90\nSET_VELOCITY_LIMIT ACCEL=1000 {limit}\nG1 X40 F30000\nM400\nM204 S2000\nG1 X0\nM400\n");

        assert_near(follow(&gcode, &klipper()).time, expected, 1e-5);
    }
}

#[test]
fn klipper_goes_around_a_square_corner_as_fast_as_it_is_told() {
    assert_near(planned(Flavor::Klipper, 5.0, 0.0, [90.0, 0.0, 0.0]), 5.0, 0.02);
    // And around a slight one much faster than one that looks at each axis.
    assert_near(planned(Flavor::Klipper, 5.0, 0.0, [6.0, 0.0, 0.0]), 86.87, 0.02);
    assert_near(planned(Flavor::MarlinLegacy, 5.0, 0.0, [6.0, 0.0, 0.0]), 47.75, 0.02);
}

#[test]
fn where_the_corner_points_matters_only_to_one_that_looks_at_each_axis() {
    let speeds = |flavor| [0.0, 45.0].map(|heading| planned(flavor, 5.0, 0.0, [6.0, heading, 0.0]));

    let [along, across] = speeds(Flavor::Klipper);
    assert_near(across, along, 0.02);

    let [along, across] = speeds(Flavor::MarlinLegacy);

    assert!(along > 0.0 && across / along > 1.2);
}

#[test]
fn only_marlin_2_plans_by_deviation_and_only_if_it_has_one() {
    let square = [90.0, 0.0, 0.0];
    let by_axis = planned(Flavor::MarlinLegacy, 5.0, 0.0, square);

    assert!(by_axis > 0.0);

    assert_near(planned(Flavor::Marlin, 5.0, 0.0, square), by_axis, 1e-4);
    assert_near(planned(Flavor::MarlinLegacy, 5.0, 0.05, square), by_axis, 1e-4);
    assert_near(planned(Flavor::Marlin, 5.0, 0.05, square), 10.99, 0.02);
}

#[test]
fn how_much_is_fed_does_not_matter_to_a_corner() {
    let speed = |flavor, deviation, fed| planned(flavor, 5.0, deviation, [6.0, 0.0, fed]);

    for fed in [0.029, 0.1] {
        assert_near(speed(Flavor::Klipper, 0.0, fed), speed(Flavor::Klipper, 0.0, 0.0), 0.02);
    }

    assert_near(speed(Flavor::Marlin, 0.05, 0.029), speed(Flavor::Marlin, 0.05, 0.0), 0.02);
}

#[test]
fn a_straight_line_in_many_parts_is_one_move() {
    for parts in [1, 100, 1000] {
        let mut gcode = "SET_VELOCITY_LIMIT ACCEL=10\n".to_owned();

        for part in 1..=parts {
            let _ = writeln!(gcode, "G1 X{:.3} F3000", 100.0 * f64::from(part) / f64::from(parts));
        }

        assert_near(time_of(&gcode), from_rest_to_rest(100.0, 50.0, 10.0, 10.0 * (1.0 - STEADY_SHARE)), 1e-6);
    }
}

#[test]
fn what_came_before_a_stop_does_not_matter() {
    let time_after_it = |before: usize| {
        let after = "G1 X2 F3000\nG1 Y2 F9000\nG1 X2 F1200\nG1 Y-2 F9000\n".repeat(6);
        let gcode = format!("M83\nG91\n{}G1 E-1 F2400\n{after}", "G1 X1 F6000\n".repeat(before));
        let simulation = follow_klipper(&gcode, &klipper());
        let steps = simulation.moves.iter().skip_while(|step| step.kind != MoveKind::Retract).skip(1);

        steps.map(|step| f64::from(step.time)).sum::<f64>()
    };

    let alone = time_after_it(0);

    assert!(alone > 0.0);

    for before in [30, 80, 105, 130] {
        assert!((time_after_it(before) - alone).abs() < 1e-9, "after {before} moves");
    }
}

#[test]
fn a_short_move_limits_the_corner_after_it() {
    let gcode = "G90\nG1 X59 Y60 F6000\nM400\nG1 X60 Y60 F9000\nG1 X60 Y100 F9000\n";
    let simulation = follow_klipper(gcode, &printer(Flavor::Klipper, 50.0, 0.0));
    assert_near(speed_at_corner(&simulation), 500.0_f64.sqrt(), 1e-6);
}

#[test]
fn a_new_acceleration_leaves_the_corner_as_it_is() {
    let gcode = "G90\nG1 X20 Y60 F6000\nM400\nG1 X60 Y60 F9000\nM204 S4000\nG1 X60 Y100 F9000\n";
    assert_near(speed_at_corner(&follow_klipper(gcode, &klipper())), 5.0, 1e-6);
}

#[test]
fn klipper_stops_to_retract() {
    // Without a limit for the filament, the one for retracting counts.
    for (limit, acceleration) in [(20_000.0, 20_000.0), (0.0, 3000.0)] {
        let mut printer = klipper();
        printer.limits.accelerations[3] = limit;
        printer.limits.retracting = 3000.0;

        let gcode = "G90\nM83\nG1 X60 Y60 F9000\nG1 E-1 F2400\nG1 X100 Y60 F9000\n";
        let simulation = follow_klipper(gcode, &printer);

        let expected = from_rest_to_rest(SQRT_2 * 60.0, 150.0, ACCELERATION, GENTLE)
            + from_rest_to_rest(1.0, 40.0, acceleration, GENTLE.min(acceleration))
            + from_rest_to_rest(40.0, 150.0, ACCELERATION, GENTLE);

        assert!(speed_at_corner(&simulation) < 1e-6);

        assert_near(simulation.time, expected, 1e-6);
    }
}

#[test]
fn klipper_limits_an_axis_only_where_it_moves_alone() {
    let mut printer = klipper();
    printer.limits.speeds[2..].copy_from_slice(&[20.0, 10.0]);
    printer.limits.accelerations[2..].copy_from_slice(&[100.0, 10.0]);
    let time = |gcode: &str| follow_klipper(gcode, &printer).time;

    assert_near(time("M83\nG1 X40 E20 F30000\n"), from_rest_to_rest(40.0, 500.0, ACCELERATION, GENTLE), 1e-6);
    assert_near(time("M83\nG1 E-1 F2400\n"), from_rest_to_rest(1.0, 10.0, 10.0, 10.0), 1e-6);
    assert_near(time("G1 Z10 F1200\n"), from_rest_to_rest(10.0, 20.0, 100.0, 100.0), 1e-6);
}

#[test]
fn klipper_takes_the_acceleration_from_the_smaller_of_two() {
    for command in ["M204 S500", "M204 P500 T2000", "M204 P2000 T500"] {
        let time = time_of(&format!("{command}\nG1 X100 F30000\n"));
        assert_near(time, from_rest_to_rest(100.0, 500.0, 500.0, 500.0 * (1.0 - STEADY_SHARE)), 1e-6);
    }
}

#[test]
fn klipper_takes_every_limit_of_a_line_and_none_of_its_comment() {
    let time =
        time_of("SET_VELOCITY_LIMIT VELOCITY=80 ACCEL=500 MINIMUM_CRUISE_RATIO=0.2 ; ACCEL=9999\nG1 X20 F30000\n");

    assert_near(time, from_rest_to_rest(20.0, 80.0, 500.0, 500.0 * 0.8), 1e-6);

    // The older way to say how gently to brake gives way to the newer, wherever it stands.
    let limits = format!("SET_VELOCITY_LIMIT MINIMUM_CRUISE_RATIO={STEADY_SHARE} ACCEL_TO_DECEL=100");
    let time = time_of(&format!("{limits}\nG1 X40 F30000\n"));
    assert_near(time, from_rest_to_rest(40.0, 500.0, ACCELERATION, GENTLE), 1e-6);
}

#[test]
fn klipper_waits_until_all_moves_are_done() {
    let time = time_of("G90\nG1 X40 F30000\nM400\nG1 X80\n");
    assert_near(time, 2.0 * from_rest_to_rest(40.0, 500.0, ACCELERATION, GENTLE), 1e-6);
}

#[test]
fn a_saved_state_brings_back_what_places_are_counted_from() {
    let height = |save: &str, restore: &str| {
        let gcode = format!(
            "G90\nM83\nG1 Z12 F600\nSAVE_GCODE_STATE{save}\nG92 Z0\nRESTORE_GCODE_STATE{restore}\n\
             G1 X10 Y10 Z0.25 F3000\nG1 X30 Y10 E1\n"
        );

        follow(&gcode, &klipper()).moves.last().expect("a line").to[2]
    };

    assert_near(height("", ""), 0.25, 1e-5);
    assert_near(height(" NAME=park", " NAME=park"), 0.25, 1e-5);
    assert_near(height(" NAME=park", " NAME=park;back"), 0.25, 1e-5);
    // Nothing was saved as that.
    assert_near(height(" NAME=a", " NAME=b"), 12.25, 1e-5);
}

#[test]
fn a_saved_state_brings_back_the_head_if_asked() {
    for (at, speed) in [("", 50.0), (" MOVE_SPEED=80", 80.0)] {
        let gcode = format!(
            "G90\nM83\nG1 X20 Y20 Z1 F3000\nSAVE_GCODE_STATE NAME=park\nG1 X100 Y100 Z5 F6000\n\
             RESTORE_GCODE_STATE NAME=park MOVE=1{at}\nG91\nG1 X10 E1\n"
        );

        let simulation = follow(&gcode, &klipper());
        let [.., back, line] = &simulation.moves[..] else { panic!("too few moves") };

        assert_eq!((back.kind, back.to), (MoveKind::Travel, [20.0, 20.0, 1.0]));

        assert_near(back.speed, speed, 1e-5);

        assert_eq!((line.kind, line.to), (MoveKind::Extrude, [30.0, 20.0, 1.0]));

        assert_near(line.speed, 50.0, 1e-5);
    }
}

#[test]
fn the_heat_of_another_tool_is_not_that_of_the_filament() {
    let temperature = |gcode: &str| {
        let gcode = format!("{gcode}\nG90\nM83\nG1 X10 Y10 Z0.2 F3000\nG1 X30 Y10 E1\n");

        follow(&gcode, &printer(Flavor::Marlin, 10.0, 0.0)).moves.last().expect("a line").temperature
    };

    for off in ["M104 S0 T1", "M109 S0 T1", "M109 R0 T1"] {
        assert_eq!(temperature(&format!("M104 S210 T0\n{off}")), 210.0);
    }

    // A printer may use another nozzle for the only filament.
    assert_eq!(temperature("T1\nM109 T1 S215"), 215.0);
}

#[test]
fn nothing_strange_brings_klipper_down() {
    for gcode in [
        "RESTORE_GCODE_STATE MOVE=1",
        "SAVE_GCODE_STATE NAME=\nRESTORE_GCODE_STATE NAME= MOVE= MOVE_SPEED=\nG1 X1 F60",
        "SAVE_GCODE_STATE\nG1 X9 F60\nRESTORE_GCODE_STATE MOVE=1 MOVE_SPEED=inf\nRESTORE_GCODE_STATE MOVE=1 MOVE_SPEED=-1",
        "SET_VELOCITY_LIMIT ACCEL=0 VELOCITY=0 SQUARE_CORNER_VELOCITY=0 MINIMUM_CRUISE_RATIO=1\nG1 X10 F600\nG1 Y10",
        "SET_VELOCITY_LIMIT ACCEL=nan ACCEL_TO_DECEL=nan = == =5\nG1 X10 F600\nG1 X0",
        "M201 X0 Y0 Z0 E0\nM203 X0 Y0 Z0 E0\nG1 X10 Z5 E1 F600\nG1 E-1\nG1 X0",
        "M204 S0\nG1 X10 F0\nM400\nG1 X10\nM400",
        "G1 X1e30 F1e30\nG1 X-1e30",
        "SAVE_GCODE_STATE NAME=æøå\u{0}\nrestore_gcode_state name=æøå\u{0} move=1",
    ] {
        let simulation = follow(gcode, &klipper());

        assert!(simulation.time.is_finite() && simulation.time >= 0.0, "{gcode:?}: {}", simulation.time);
        assert!(simulation.moves.iter().all(|step| step.to.iter().all(|place| place.is_finite())), "{gcode:?}");
    }
}

#[test]
fn a_printer_that_changes_the_filament_itself_says_how_long_it_takes() {
    use crabslicer_simulation::FilamentChanger;

    let time = |model: &str| {
        let printer = Printer { changer: FilamentChanger::of_model(model), ..printer(Flavor::Marlin, 10.0, 0.0) };

        follow("M6211 L200 T0 Q220 R220 S220\nG1 X10 F600\nG1 X0\n", &printer).time
    };

    let without = time("Elegoo Neptune 4");

    assert!((time("Another") - without).abs() < 0.1);
    assert!(time("Elegoo Centauri Carbon") > without + 60.0);
    assert!(time("elegoo centauri 2") > without + 60.0);
}
