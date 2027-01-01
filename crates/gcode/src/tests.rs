// SPDX-License-Identifier: AGPL-3.0-only

//! OrcaSlicer's tests of its writer (test_gcodewriter.cpp), and some of the cooling, which cannot be reached from
//! outside.

use crabslicer_geometry::{Point, Scale};

use crate::cooling::{Cooler, LINE_END, OUTER_WALL, OVERHANG_END, OVERHANG_START, SET_SPEED};
use crate::params::{Flavor, GcodeParams, LiftKind};
use crate::writer::Writer;

fn usual() -> GcodeParams {
    GcodeParams::usual(0.4)
}

#[test]
fn speeds_have_a_fixed_point() {
    for (speed, expected) in
        [(99999.123, "G1 F99999.123\n"), (1.0, "G1 F1\n"), (203.200022, "G1 F203.2\n"), (203.200522, "G1 F203.201\n")]
    {
        let mut writer = Writer::new(&usual(), Scale::STANDARD);
        writer.set_speed(speed, "");

        assert_eq!(writer.text, expected);
    }
}

#[test]
fn each_firmware_has_its_own_words() {
    let said = |flavor: Flavor, tell: &dyn Fn(&mut Writer)| {
        let mut writer = Writer::new(&GcodeParams { flavor, ..usual() }, Scale::STANDARD);
        tell(&mut writer);

        writer.text
    };

    let accelerates = |writer: &mut Writer| writer.set_print_acceleration(3000);
    let pushes = |writer: &mut Writer| writer.set_pressure_advance(0.04);

    for (flavor, acceleration, pressure) in [
        (Flavor::MarlinLegacy, "M204 S3000", "M900 K0.04"),
        (Flavor::Marlin, "M204 P3000", "M900 K0.04"),
        (Flavor::Klipper, "SET_VELOCITY_LIMIT ACCEL=3000", "SET_PRESSURE_ADVANCE ADVANCE=0.04 "),
        (Flavor::RepRapFirmware, "M204 P3000", "M572 D0 S0.04"),
        (Flavor::Repetier, "M201 X3000 Y3000", "M233 X0.04 Y0.04 "),
    ] {
        assert_eq!(said(flavor, &accelerates), format!("{acceleration}\n"));
        assert_eq!(said(flavor, &pushes), format!("{pressure}; Override pressure advance value\n"));
    }
}

/// A writer that is on a layer at 1 mm, asked to lift by `lift` before it goes 10 mm to the right.
fn lifted(lift: f64, lift_kind: LiftKind) -> String {
    let mut params = usual();
    params.retraction.lift = lift;
    params.retraction.lift_kind = lift_kind;

    let mut writer = Writer::new(&params, Scale::STANDARD);
    writer.travel_to([0.0, 0.0, 1.0], true);
    writer.lift_next_travel();
    writer.text.clear();
    writer.travel_to([10.0, 0.0, 1.0], false);
    writer.go_to_layer(1.0);

    writer.text
}

#[test]
fn lifts_the_nozzle_when_asked_to() {
    assert_eq!(lifted(0.5, LiftKind::Straight), "G1 Z1.5 F7200\nG1 X10 Y0 Z1.5 F7200\nG1 Z1 F7200\n");
    assert_eq!(lifted(0.0, LiftKind::Straight), "G1 X10 Y0 F7200\nG1 Z1 F7200\n");

    // At three degrees, half a millimetre up takes 9.54 mm.
    assert_eq!(lifted(0.5, LiftKind::Slope), "G1 X9.541 Y0 Z1.5 F7200\nG1 X10 Y0 Z1.5 F7200\nG1 Z1 F7200\n");
    assert_eq!(lifted(0.5, LiftKind::Spiral).lines().count(), 31);
}

#[test]
fn circles_only_where_there_is_room() {
    let lift = |size: i64| {
        let mut params = usual();
        params.retraction.lift = 0.5;
        params.retraction.lift_kind = LiftKind::Spiral;
        let corners = [(-size, -size), (size, -size), (size, size), (-size, size)];
        params.bed = corners.map(|(x, y)| Point::new(x * 1_000_000, y * 1_000_000)).to_vec();

        let mut writer = Writer::new(&params, Scale::STANDARD);
        writer.travel_to([0.0, 0.0, 1.0], true);
        writer.lift_next_travel();
        writer.text.clear();
        writer.travel_to([10.0, 0.0, 1.0], false);

        writer.text
    };

    // The circle is three millimetres wide.
    assert_eq!(lift(2), "G1 Z1.5 F7200\nG1 X10 Y0 Z1.5 F7200\n");
    assert!(lift(4).lines().count() > 9);
}

#[test]
fn precise_commands_add_up_to_what_is_fed() {
    const MOVES: i32 = 100;
    const LENGTH: f64 = 0.0003061;

    let fed = |is_precise: bool| {
        let mut writer = Writer::new(&GcodeParams { is_precise, ..usual() }, Scale::STANDARD);
        (1..=MOVES).for_each(|number| writer.extrude_to([0.1 * f64::from(number), 0.0], LENGTH));

        let lengths = writer.text.lines().filter_map(|line| line.split_once(" E")?.1.parse::<f64>().ok());

        lengths.sum::<f64>()
    };

    assert!((fed(true) - f64::from(MOVES) * LENGTH).abs() < 0.5e-6 + 1e-12);
    // Each is rounded up.
    assert!((fed(false) - f64::from(MOVES) * 0.00031).abs() < 1e-12);
}

#[test]
fn sets_again_what_a_custom_command_changed() {
    let mut writer = Writer::new(&GcodeParams { flavor: Flavor::Marlin, ..usual() }, Scale::STANDARD);

    let set = |writer: &mut Writer| {
        writer.text.clear();
        writer.set_motion(6000, 8.0, false);

        writer.text.clone()
    };

    let all = set(&mut writer);

    assert_eq!((all.lines().count(), set(&mut writer).as_str()), (2, ""));

    writer.forget_motion("M104 S200\n; M204 S100\nM205 Z1");

    assert_eq!(set(&mut writer), "");

    writer.forget_motion("M204 S5000\nm205 x5 y5");

    assert_eq!(set(&mut writer), all);
}

#[test]
fn does_not_say_twice_what_the_printer_knows() {
    let mut params = usual();
    params.flavor = Flavor::Marlin;
    let mut writer = Writer::new(&params, Scale::STANDARD);

    writer.set_print_acceleration(500);
    writer.set_print_acceleration(500);
    writer.set_motion(500, 0.0, true);
    writer.bed_temperature(60, true);
    writer.bed_temperature(60, false);
    writer.retract(0.8);
    writer.retract(0.8);
    writer.unretract();
    writer.unretract();

    assert_eq!(
        writer.text,
        "M204 P500\nM204 T500\nM190 S60 ; set bed temperature and wait for it to be reached\nG1 E-.8 F1800\n\
         G1 E.8 F1800\n"
    );
}

/// A layer with an outer wall at 100 mm/s that takes `seconds`, and an inner one at 50 mm/s that takes as long.
fn layer(seconds: f64) -> String {
    let (far, back) = (100.0 * seconds, 50.0 * seconds);

    format!(
        "G1 F6000{SET_SPEED}{OUTER_WALL}\nG1 X{far} Y0 E1\n{LINE_END}\nG1 F3000{SET_SPEED}\nG1 X{back} Y0 E1\n{LINE_END}\n"
    )
}

fn cooled(text: &str, params: &GcodeParams, layer: usize) -> String {
    Cooler::new(params).cool(text, layer)
}

#[test]
fn slows_short_layers_down() {
    let params = usual();

    // Ten seconds are enough.
    assert_eq!(cooled(&layer(5.0), &params, 0), "M106 S0\nG1 F6000\nG1 X500 Y0 E1\nG1 F3000\nG1 X250 Y0 E1\n");

    // Of two seconds, five are made: the faster line goes as slow as the other, and then both go slower. That would be
    // F1798, but OrcaSlicer counts the filament of the first line as a millimetre of the second.
    assert_eq!(cooled(&layer(1.0), &params, 0), "M106 S0\nG1 F1810\nG1 X100 Y0 E1\nG1 X50 Y0 E1\n");

    // Never slower than is allowed.
    assert_eq!(cooled(&layer(0.1), &params, 0), "M106 S0\nG1 F600\nG1 X10 Y0 E1\nG1 X5 Y0 E1\n");
}

#[test]
fn keeps_the_speed_of_outer_walls_if_told_to() {
    let mut params = usual();
    params.cooling.keeps_outer_wall_speed = true;

    assert_eq!(cooled(&layer(0.1), &params, 0), "M106 S0\nG1 F6000\nG1 X10 Y0 E1\nG1 F600\nG1 X5 Y0 E1\n");

    params.cooling.slows_down = false;

    assert_eq!(cooled(&layer(0.1), &params, 0), "M106 S0\nG1 F6000\nG1 X10 Y0 E1\nG1 F3000\nG1 X5 Y0 E1\n");
}

#[test]
fn blows_harder_at_short_layers_and_overhangs() {
    let fans = |text: &str, layer: usize| -> Vec<String> {
        cooled(text, &usual(), layer).lines().filter(|line| line.starts_with("M106")).map(str::to_owned).collect()
    };

    assert_eq!(fans(&layer(0.1), 1), ["M106 S255"]);
    assert_eq!(fans(&layer(50.0), 1), ["M106 S0"]);
    // Halfway between 5 and 60 seconds, halfway between 20 and 100 percent, down to a whole percent.
    assert_eq!(fans(&layer(16.25), 1), ["M106 S150"]);

    let overhang = format!("{OVERHANG_START}\n{}{OVERHANG_END}\n", layer(50.0));

    assert_eq!(fans(&overhang, 1), ["M106 S0", "M106 S255", "M106 S0"]);
    // Not on the first layer, which has to stick to the bed.
    assert_eq!(fans(&overhang, 0), ["M106 S0"]);
}

#[test]
fn the_fan_rises_from_that_of_the_first_layer() {
    let mut params = usual();
    params.cooling.layers_without_fan = 0;
    params.cooling.first_layer_fan = Some(20);
    params.cooling.full_fan_layer = 5;

    let mut cooler = Cooler::new(&params);
    let mut fan = |layer_number| cooler.cool(&layer(0.1), layer_number).lines().next().unwrap().to_owned();

    // From 20 to 100 percent, in four steps of 20.
    assert_eq!([0, 1, 2, 3, 4].map(&mut fan), ["M106 S51", "M106 S102", "M106 S153", "M106 S204", "M106 S255"]);
}

#[test]
fn a_layer_ends_what_the_one_before_began() {
    let mut cooler = Cooler::new(&usual());
    let overhang = format!("{OVERHANG_START}\n{}", layer(50.0));

    assert!(cooler.cool(&overhang, 1).contains("M106 S255"));
    assert!(cooler.cool(&layer(50.0), 2).starts_with("M106 S0\n"));
}

#[test]
fn a_little_more_is_fed_only_after_pulling_back() {
    let mut params = usual();
    params.retraction.return_extra = 2.0;
    let mut writer = Writer::new(&params, Scale::STANDARD);

    writer.retract(0.0);
    writer.unretract();

    assert_eq!(writer.text, "");

    // Wiping has done all of it.
    writer.extrude_to([1.0, 0.0], -0.8);
    writer.text.clear();
    writer.retract(0.8);

    assert_eq!(writer.text, "");

    writer.unretract();

    assert_eq!(writer.text, "G1 E2.8 F1800\n");
}

#[test]
fn short_lines_of_a_circle_get_what_they_need() {
    const COUNT: u32 = 180;
    const RADIUS: f64 = 4.89;
    const CENTER: [f64; 2] = [66.035532, 54.9999352];
    // So little that the last digit counts.
    let volume = crabslicer_toolpaths::Flow::new(0.22, 0.02).unwrap().area();
    let per_mm = volume / (std::f64::consts::PI * 0.875f64.powi(2));

    let place = |number: u32| {
        let angle = 2.0 * std::f64::consts::PI * f64::from(number) / f64::from(COUNT);

        [CENTER[0] + RADIUS * angle.cos(), CENTER[1] + RADIUS * angle.sin()]
    };

    let apart = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);

    for is_filament_absolute in [false, true] {
        let params = GcodeParams { is_precise: true, is_filament_absolute, ..usual() };
        let mut writer = Writer::new(&params, Scale::STANDARD);

        (1..=COUNT).for_each(|number| {
            writer.extrude_to(place(number), per_mm * apart(place(number - 1), place(number)));
        });

        let (mut from, mut fed) = (place(0), 0.0);

        for line in writer.text.lines() {
            let mut words = line.split(' ').skip(1).map(|word| word[1..].parse::<f64>().unwrap());
            let [x, y, mut filament] = [(); 3].map(|()| words.next().unwrap());

            if is_filament_absolute {
                filament -= std::mem::replace(&mut fed, filament);
            }

            let share = filament / apart(from, [x, y]) / per_mm;

            assert!((share - 1.0).abs() < 0.004, "{line}: {share}");

            from = [x, y];
        }
    }
}

#[test]
fn limits_are_written_as_short_as_they_can_be() {
    let said = |flavor: Flavor, tell: &dyn Fn(&mut Writer)| {
        let mut params = GcodeParams { flavor, ..usual() };
        params.accelerations.limit = 0.0;
        params.accelerations.travel_limit = 0.0;
        params.accelerations.in_short_moves = Some(50.0);
        params.jerks.limits = [0.0; 2];
        let mut writer = Writer::new(&params, Scale::STANDARD);
        tell(&mut writer);

        writer.text
    };

    let motion = |flavor, acceleration, jerk, is_travel| {
        said(flavor, &|writer| writer.set_motion(acceleration, jerk, is_travel))
    };

    assert_eq!(
        motion(Flavor::Klipper, 2_000_000, 25.0 / 3.0, false),
        "SET_VELOCITY_LIMIT ACCEL=2000000 ACCEL_TO_DECEL=1e+06 MINIMUM_CRUISE_RATIO=0.5 SQUARE_CORNER_VELOCITY=8.33333\n"
    );

    assert_eq!(
        motion(Flavor::Klipper, 12345, 0.0, false),
        "SET_VELOCITY_LIMIT ACCEL=12345 ACCEL_TO_DECEL=6172.5 MINIMUM_CRUISE_RATIO=0.5\n"
    );

    assert_eq!(motion(Flavor::Klipper, 0, 0.25, false), "SET_VELOCITY_LIMIT SQUARE_CORNER_VELOCITY=0.25\n");

    assert_eq!(
        said(Flavor::Klipper, &|writer| writer.set_print_acceleration(3001)),
        "SET_VELOCITY_LIMIT ACCEL=3001 ACCEL_TO_DECEL=1500.5 MINIMUM_CRUISE_RATIO=0.5\n"
    );

    assert_eq!(motion(Flavor::Marlin, 2500, 0.0, false), "M204 P2500\n");
    assert_eq!(motion(Flavor::Marlin, 7000, 0.0, true), "M204 T7000\n");
}

#[test]
fn klipper_hears_of_short_moves_in_the_old_and_the_new_way() {
    let said = |in_short_moves: Option<f64>| {
        let mut params = GcodeParams { flavor: Flavor::Klipper, ..usual() };
        params.accelerations.in_short_moves = in_short_moves;
        params.accelerations.limit = 0.0;
        let mut writer = Writer::new(&params, Scale::STANDARD);
        writer.set_print_acceleration(2000);

        writer.text
    };

    assert_eq!(said(Some(25.0)), "SET_VELOCITY_LIMIT ACCEL=2000 ACCEL_TO_DECEL=500 MINIMUM_CRUISE_RATIO=0.75\n");
    assert_eq!(said(Some(100.0)), "SET_VELOCITY_LIMIT ACCEL=2000 ACCEL_TO_DECEL=2000 MINIMUM_CRUISE_RATIO=0\n");
    assert_eq!(said(None), "SET_VELOCITY_LIMIT ACCEL=2000\n");
}

#[test]
fn each_firmware_heats_in_its_own_way() {
    let heats = |flavor: Flavor, waits: bool| {
        let mut writer = Writer::new(&GcodeParams { flavor, ..usual() }, Scale::STANDARD);
        writer.nozzle_temperature(210, waits);

        writer.text
    };

    let codes = |flavor: Flavor| {
        [false, true].map(|waits| {
            let text = heats(flavor, waits);

            text.lines().map(|line| line.split(" ;").next().unwrap().to_owned()).collect::<Vec<_>>()
        })
    };

    assert_eq!(codes(Flavor::Marlin), [vec!["M104 S210"], vec!["M109 S210"]]);
    assert_eq!(codes(Flavor::RepRapFirmware), [vec!["G10 S210"], vec!["G10 S210", "M116"]]);
}

/// From "Z hop follows the lift settings of the filament printing".
#[test]
fn lifts_only_between_the_heights_it_is_told() {
    let does_lift = |above: f64, below: f64, height: f64| {
        let mut params = usual();
        params.retraction.lift = 0.6;
        params.retraction.lift_kind = LiftKind::Straight;
        params.retraction.lift_above = above;
        params.retraction.lift_below = below;

        let mut writer = Writer::new(&params, Scale::STANDARD);
        writer.travel_to([0.0, 0.0, height], true);
        writer.lift_next_travel();
        writer.text.clear();
        writer.travel_to([10.0, 0.0, height], false);

        writer.text.contains('Z')
    };

    assert_eq!([0.2, 0.8, 1.0, 5.0].map(|height| does_lift(1.0, 0.0, height)), [false, false, true, true]);
    assert_eq!([0.2, 0.8, 1.0, 5.0].map(|height| does_lift(0.0, 0.8, height)), [true, true, false, false]);
}

#[test]
fn goes_down_only_where_it_has_arrived() {
    // To the next layer, and to a place below the layer.
    for (height, is_height_new) in [(5.0, true), (4.9, false)] {
        let mut params = usual();
        params.retraction.lift = 0.4;
        params.retraction.lift_kind = LiftKind::Straight;
        let mut writer = Writer::new(&params, Scale::STANDARD);

        writer.travel_to([20.0, 20.0, 5.0], true);
        writer.lift_next_travel();
        writer.travel_to([30.0, 30.0, 5.0], false);
        writer.text.clear();
        writer.travel_to([40.0, 40.0, height], is_height_new);

        assert_eq!(writer.text, format!("G1 X40 Y40 F7200\nG1 Z{height} F7200\n"));

        // Straight down takes one command.
        writer.lift_next_travel();
        writer.travel_to([50.0, 50.0, height], false);
        writer.text.clear();
        writer.travel_to([50.0, 50.0, height], true);

        assert_eq!(writer.text.lines().count(), 1, "{}", writer.text);
    }
}
