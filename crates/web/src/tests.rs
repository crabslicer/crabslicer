// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

const TIME: [u16; 6] = [2026, 3, 14, 15, 9, 26];

fn cube() -> Model {
    Model::new("Cube.OBJ", include_bytes!("../../../tests/data/20mm_cube.obj")).unwrap()
}

fn profiles() -> Profiles {
    let mut profiles = Profiles::new(br#"{"OrcaFilamentLibrary.json": {"name": "Library"}}"#).unwrap();
    profiles.open("Example", include_bytes!("../../../tests/data/profiles.json")).unwrap();

    profiles
}

/// 0.25 mm for the first layer, and 0.2 mm for the others.
fn settings() -> PrintSettings {
    profiles().choose("", "", "").unwrap().settings().unwrap()
}

#[test]
fn a_model_stands_on_the_middle_of_the_bed() {
    let outlines = cube().slice(&settings()).unwrap().regions();

    assert_eq!(cube().size(), [20.0, 20.0, 20.0]);
    assert_eq!(outlines.layer_ends().len(), 100);
    assert_eq!(outlines.outline_ends().len(), 100);
    assert!(outlines.points().iter().all(|value| (value.abs() - 10.0).abs() < 1e-3 || value.abs() < 10.0));
    assert_eq!(outlines.points().iter().copied().fold(f32::MIN, f32::max), 10.0);
}

#[test]
fn a_cube_has_one_bottom_and_one_top() {
    let mut layers = cube().slice(&settings()).unwrap();
    let kinds = layers.surface_kinds();

    assert_eq!(layers.surfaces().layer_ends(), (1..=100).collect::<Vec<u32>>());
    assert_eq!((kinds[0], kinds[99]), (2, 1));
    assert!(kinds[1..99].iter().all(|&kind| kind == 0));
}

#[test]
fn a_cube_has_walls_in_every_layer() {
    let mut layers = cube().slice(&settings()).unwrap();
    let walls = layers.walls();

    assert_eq!(walls.layer_ends().len(), 100);
    assert_eq!(walls.outline_ends().len(), layers.wall_kinds().len());
    assert!([0, 1].iter().all(|kind| layers.wall_kinds().contains(kind)));
    assert!(layers.wall_widths().iter().all(|width| (width - 0.45).abs() < 1e-6));
}

#[test]
fn a_cube_is_filled() {
    let mut layers = cube().slice(&settings()).unwrap();
    let kinds = layers.infill_kinds();
    let infill = layers.infill();

    assert_eq!(infill.layer_ends().len(), 100);
    assert_eq!((infill.outline_ends().len(), layers.infill_widths().len()), (kinds.len(), kinds.len()));
    assert!(infill.points().iter().all(|value| value.abs() < 10.0));
    assert_eq!((kinds[0], kinds[kinds.len() - 1]), (3, 2));
    assert!([0, 1, 5].iter().all(|kind| kinds.contains(kind)) && !kinds.contains(&4));
}

#[test]
fn offers_what_goes_with_the_printer() {
    let choices = profiles().choose("nothing like this", "0.12mm Fine @Example", "").unwrap();
    let settings = choices.settings().unwrap();

    assert_eq!(choices.printers(), ["Example 0.4 nozzle"]);
    assert_eq!(choices.processes().len(), 2);
    assert_eq!(choices.filaments(), ["Example PLA"]);
    assert_eq!(choices.chosen(), ["Example 0.4 nozzle", "0.12mm Fine @Example", "Example PLA"]);
    assert_eq!((settings.layer_height(), settings.first_layer_height()), (0.12, 0.2));
    assert_eq!((settings.nozzle_temperature(), settings.bed_temperature()), (215, 55));
    assert_eq!(settings.firmware(), "klipper");

    // Unless told otherwise, what the printer says is usual, which asks for supports.
    let usual = profiles().choose("", "", "").unwrap();
    assert_eq!(usual.chosen()[1], "0.20mm Standard @Example");
    assert!(!usual.settings().unwrap().changes().is_empty());
}

#[test]
fn a_cube_can_be_printed() {
    let gcode = cube().gcode("cube", &settings(), &TIME).unwrap();
    let lines: Vec<&str> = gcode.lines().collect();
    let position = |text: &str| lines.iter().position(|line| line.starts_with(text)).unwrap();
    let places = |axis: char| {
        let words = lines.iter().filter(|line| line.starts_with("G1 ")).flat_map(|line| line.split(' '));
        words.filter_map(move |word| word.strip_prefix(axis)?.parse::<f64>().ok())
    };

    // The profile's own commands, filled in.
    assert!(position("G28") < position("M190 S60") && position("M109 S220") < position("G1 X"));
    assert!(position("; layer 0 at 0.25") < position("; layer 99 at 20.05"));
    assert!(position("; 20.05 mm high") < position("TURN_OFF_HEATERS"));
    assert!(lines.iter().any(|line| line.starts_with("SET_VELOCITY_LIMIT")));
    assert_eq!(lines.iter().filter(|line| **line == ";LAYER_CHANGE").count(), 100);

    // In the middle of the bed, with a skirt around it.
    assert!(places('X').all(|x| (95.0..=125.0).contains(&x)));
    assert!(places('Y').all(|y| (85.0..=115.0).contains(&y)));
}

#[test]
fn makes_no_gcode_that_cannot_be_printed() {
    let of_size = |[width, height]: [f64; 2]| {
        let mut cube = cube();
        let size = [width, 1.0, height];
        (0..3).for_each(|axis| cube.to_bed.0[axis].iter_mut().for_each(|value| *value *= size[axis]));
        cube.size[2] *= height as f32;
        cube.gcode("cube", &settings(), &TIME)
    };

    assert!(of_size([1.0, 1.0]).is_ok());
    assert!(of_size([10.0, 1.0]).is_ok());
    // As wide as the bed, but with no room for the skirt.
    assert!(of_size([11.0, 1.0]).unwrap_err().contains("fit"));
    assert!(of_size([1.0, 9.5]).unwrap_err().contains("high"));
    assert!(cube().gcode("cube", &settings(), &TIME[1..]).is_err());
}

#[test]
fn says_what_is_wrong() {
    assert!(Model::new("a.stl", b"hello").is_err());
    assert!(Model::new("a.obj", b"v 0 0 0").is_err());
    assert!(Profiles::new(b"hello").is_err());
    assert!(profiles().open("Other", b"{}").is_err());
    assert!(Profiles::new(br#"{"OrcaFilamentLibrary.json": {}}"#).unwrap().choose("", "", "").is_err());
}
