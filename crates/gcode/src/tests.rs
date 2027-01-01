// SPDX-License-Identifier: AGPL-3.0-only

//! OrcaSlicer's tests of its writer (test_gcodewriter.cpp), and some of the cooling, which cannot be reached from
//! outside.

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
        let mut writer = Writer::new(&usual());
        writer.set_speed(speed, "");
        assert_eq!(writer.text, expected);
    }
}

#[test]
fn each_firmware_has_its_own_words() {
    let said = |flavor: Flavor, tell: &dyn Fn(&mut Writer)| {
        let mut writer = Writer::new(&GcodeParams { flavor, ..usual() });
        tell(&mut writer);
        writer.text
    };
    let accelerates = |writer: &mut Writer| writer.set_print_acceleration(3000);
    let pushes = |writer: &mut Writer| writer.set_pressure_advance(0.04);

    for (flavor, acceleration, pressure) in [
        (Flavor::MarlinLegacy, "M204 S3000", "M900 K0.04"),
        (Flavor::Marlin, "M204 P3000", "M900 K0.04"),
        (Flavor::Klipper, "SET_VELOCITY_LIMIT ACCEL=3000", "SET_PRESSURE_ADVANCE ADVANCE=0.04"),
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

    let mut writer = Writer::new(&params);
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
    assert_eq!(lifted(0.5, LiftKind::Spiral).lines().count(), 11);
}

#[test]
fn does_not_say_twice_what_the_printer_knows() {
    let mut params = usual();
    params.flavor = Flavor::Marlin;
    let mut writer = Writer::new(&params);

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
    assert_eq!(fans(&overhang, 0), ["M106 S0", "M106 S0"]);
}
