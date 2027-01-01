// SPDX-License-Identifier: AGPL-3.0-only

//! From the files of a brand to what a print needs.

use crabslicer_gcode::{Flavor, Solid};
use crabslicer_geometry::{Point, Polygon, Region};
use crabslicer_profiles::{Brand, LocalTime, Plan, Settings};

fn example() -> Brand {
    Brand::read_packed("Example", None, include_bytes!("../../../tests/data/profiles.json")).unwrap()
}

fn settings(process: &str) -> Settings {
    let brand = example();
    let printer = &brand.printers[0];
    let process = brand.processes_for(printer).find(|preset| preset.short_name() == process).unwrap();
    let filament = brand.filaments_for(printer, None).next().unwrap();

    Settings::combine(printer, process, filament)
}

fn plan() -> Plan {
    Plan::from_settings(settings("0.20mm Standard")).unwrap()
}

/// `count` layers of a square of this many millimetres around the origin.
fn blocks(size: f64, count: usize) -> Vec<Vec<Region>> {
    let half = (size * 500_000.0) as i64;
    let corners = [(-half, -half), (half, -half), (half, half), (-half, half)];
    let outline = Polygon::new(corners.map(|(x, y)| Point::new(x, y)).to_vec());

    vec![vec![Region { outline, holes: Vec::new() }]; count]
}

fn alone(layers: &[Vec<Region>]) -> Solid<'_> {
    Solid { layers, copies: &[Point { x: 0, y: 0 }] }
}

#[test]
fn a_brand_has_what_can_be_chosen() {
    let brand = example();

    // Not what others only go on from.
    assert_eq!(brand.printers.iter().map(|preset| &preset.name[..]).collect::<Vec<_>>(), ["Example 0.4 nozzle"]);
    assert_eq!(brand.printers[0].settings.choice("gcode_flavor"), "klipper");
    assert_eq!(brand.processes_for(&brand.printers[0]).count(), 2);
    assert_eq!(brand.filaments_for(&brand.printers[0], None).count(), 1);
}

#[test]
fn a_plan_has_the_settings_of_all_three() {
    let plan = plan();
    let bed_middle = Point::new(110_000_000, 100_000_000);

    assert_eq!(plan.gcode.flavor, Flavor::Klipper);
    assert_eq!((plan.infill.first_layer_height, plan.infill.layer_height), (0.25, 0.2));
    assert_eq!((plan.gcode.temperatures.first_layer_nozzle, plan.gcode.temperatures.nozzle), (220, 215));
    assert_eq!((plan.gcode.temperatures.first_layer_bed, plan.gcode.temperatures.bed), (60, 55));
    assert_eq!(plan.gcode.filament.pressure_advance, Some(0.04));
    assert_eq!(plan.gcode.speeds.outer_wall, 120.0);
    assert_eq!(plan.gcode.position, bed_middle);
}

#[test]
fn says_what_it_does_not_do() {
    let plan = plan();

    assert!(plan.changes.iter().any(|change| change.contains("supports")));
    // Arachne's walls are what is usual.
    assert!(plan.walls.variable_width.is_some());
    assert!(!plan.changes.iter().any(|change| change.contains("Arachne")));
    assert!(!plan.settings.is("enable_support"));

    // The other quality does not ask for them.
    let fine = Plan::from_settings(settings("0.12mm Fine")).unwrap();
    assert!(!fine.changes.iter().any(|change| change.contains("supports")));
}

#[test]
fn layers_are_cut_in_their_middles() {
    let middles: Vec<f32> = plan().layer_middles(1.0).collect();

    assert_eq!(middles.len(), 5);
    assert!(
        middles.iter().zip([0.125, 0.35, 0.55, 0.75, 0.95]).all(|(middle, expected)| (middle - expected).abs() < 1e-6)
    );
    // Something flat still has a layer.
    assert_eq!(plan().layer_middles(0.01).count(), 1);
}

#[test]
fn fills_in_the_printers_own_commands() {
    let plan = plan();
    let layers = blocks(20.0, 3);
    let facts = plan.facts("block", LocalTime::default(), &[alone(&layers)]).unwrap();
    let custom = plan.custom_gcode(&facts).unwrap();

    assert!(custom.start.starts_with("G28\nM190 S60\nM109 S220\n; "));
    assert_eq!(custom.after_layer, ["; layer 0 at 0.25", "; layer 1 at 0.45", "; layer 2 at 0.65"]);
    assert_eq!(custom.before_layer, ["G92 E0"; 3]);
    assert!(custom.timelapse.is_empty());
    assert_eq!(custom.end, "; 0.65 mm high\nTURN_OFF_HEATERS");
    assert!((facts.first_layer_area - 400.0).abs() < 1e-6);
}

#[test]
fn a_print_has_to_fit_the_printer() {
    let check = |plan: &Plan, size: f64, count: usize| {
        let layers = blocks(size, count);
        let facts = plan.facts("block", LocalTime::default(), &[alone(&layers)]).unwrap();
        plan.check_place(&facts, &[alone(&layers)]).map_err(|error| error.place)
    };
    let mut plan = plan();

    assert_eq!(check(&plan, 190.0, 1), Ok(()));
    // It fits, but not its skirt.
    assert_eq!(check(&plan, 198.0, 1).unwrap_err(), "printable_area");
    // 180 mm is the most.
    assert_eq!(check(&plan, 20.0, 899), Ok(()));
    assert_eq!(check(&plan, 20.0, 901).unwrap_err(), "printable_height");

    plan.settings.set("bed_exclude_area", "0x0,30x0,30x30,0x30").unwrap();
    assert_eq!(check(&plan, 100.0, 1), Ok(()));
    assert_eq!(check(&plan, 180.0, 1).unwrap_err(), "bed_exclude_area");
}

#[test]
fn refuses_what_it_cannot_make() {
    let refused = |key: &str, value: &str| {
        let mut settings = settings("0.20mm Standard");
        settings.set(key, value).unwrap();
        Plan::from_settings(settings).unwrap_err().place
    };

    assert_eq!(refused("layer_height", "0.5"), "layer_height");
    assert_eq!(refused("gcode_flavor", "mach3"), "gcode_flavor");
    assert_eq!(refused("printer_model", "Bambu Lab X1 Carbon"), "printer_model");
}

#[test]
fn knows_all_models_of_a_print() {
    let plan = plan();
    let (high, low) = (blocks(20.0, 30), blocks(10.0, 3));
    let at = |x: i64| Point::new(x * 1_000_000, 0);
    let (two, one) = ([at(-40), at(20)], [at(50)]);
    let solids = [Solid { layers: &high, copies: &two }, Solid { layers: &low, copies: &one }];
    let facts = plan.facts("block", LocalTime::default(), &solids).unwrap();

    assert_eq!((facts.count, facts.layer_count), (3, 30));
    assert!((facts.first_layer_area - 900.0).abs() < 1e-6);
    // From -50 to 55, on a bed with its middle at 110 and 100.
    assert!((facts.center[0] - 112.5).abs() < 1e-9 && (facts.center[1] - 100.0).abs() < 1e-9);
    assert_eq!(plan.check_place(&facts, &solids), Ok(()));

    // One copy beside the bed is too much.
    let beside = [Solid { layers: &high, copies: &[at(0), at(105)] }];
    let facts = plan.facts("block", LocalTime::default(), &beside).unwrap();
    assert_eq!(plan.check_place(&facts, &beside).unwrap_err().place, "printable_area");
}
