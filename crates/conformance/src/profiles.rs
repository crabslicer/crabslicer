// SPDX-License-Identifier: AGPL-3.0-only

//! Reads every profile with the port and with the original, and compares every setting of every preset.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use crabslicer_profiles::{
    Brand, Kind, LocalTime, Memory, Placeholders, PlateName, Preset, PrintFacts, Settings, Values, Variable,
};

use crate::Failure;

/// By brand, kind and name.
type Presets = BTreeMap<String, BTreeMap<String, String>>;

/// Reads the brands of a folder, the shared filaments first.
pub fn read_brands(folder: &Path) -> Result<Vec<Brand>, Failure> {
    let mut read = |path: &str| std::fs::read(folder.join(path)).ok();
    let library = Brand::read(Brand::FILAMENT_LIBRARY, None, &mut read)?;
    let mut names = Vec::new();

    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let is_json = path.extension().is_some_and(|extension| extension == "json");

        if is_json && name != "blacklist" && name != Brand::FILAMENT_LIBRARY {
            names.push(name);
        }
    }

    names.sort();

    let mut brands = Vec::new();

    for name in names {
        brands.push(Brand::read(&name, Some(&library), &mut read)?);
    }

    brands.insert(0, library);

    Ok(brands)
}

fn run_reference(reference: &Path, arguments: &[&str], input: String) -> Result<String, Failure> {
    let mut command = Command::new(reference);
    let mut child = command.args(arguments).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
    let stdin = child.stdin.take();

    // It answers while it still reads.
    let writer = std::thread::spawn(move || stdin.map_or(Ok(()), |mut stdin| stdin.write_all(input.as_bytes())));
    let output = child.wait_with_output()?;

    if !output.status.success() {
        return Err(format!("the reference failed: {}", output.status).into());
    }

    writer.join().map_err(|_| "the reference was not told all")??;

    Ok(String::from_utf8(output.stdout)?)
}

pub fn compare_all(reference: &Path, folder: &Path) -> Result<bool, Failure> {
    let (presets, prints) = (compare(reference, folder)?, compare_prints(reference, folder)?);

    Ok(presets && prints)
}

fn compare(reference: &Path, folder: &Path) -> Result<bool, Failure> {
    let text = run_reference(reference, &["presets", &folder.to_string_lossy()], String::new())?;
    let mut original = Presets::new();
    let mut preset = None;

    for line in text.lines() {
        if let Some(name) = line.strip_prefix("preset\t") {
            preset = Some(original.entry(name.to_owned()).or_default());
        } else if line.starts_with("error\t") {
            return Err(format!("the reference cannot read {line}").into());
        } else if let (Some(preset), Some((key, value))) = (&mut preset, line.split_once('\t')) {
            preset.insert(key.to_owned(), value.to_owned());
        }
    }

    let mut ported = Presets::new();

    for brand in read_brands(folder)? {
        for (kind, presets) in
            [("process", &brand.processes), ("filament", &brand.filaments), ("machine", &brand.printers)]
        {
            for preset in presets {
                ported.insert(format!("{}\t{kind}\t{}", brand.name, preset.name), values(preset));
            }
        }
    }

    let (mut identical, mut settings, mut shown) = (0, 0, 0);

    for (name, expected) in &original {
        let found = ported.remove(name).unwrap_or_default();
        settings += expected.len();

        if found == *expected {
            identical += 1;
            continue;
        }

        let mut keys: Vec<&String> = expected.keys().chain(found.keys()).collect();
        keys.sort();
        keys.dedup();

        for key in keys {
            let (expected, found) = (expected.get(key), found.get(key));

            if expected != found && shown < 20 {
                println!("DIFFER {name}: {key} is {expected:?} in the original, {found:?} in the port");
                shown += 1;
            }
        }
    }

    for name in ported.keys().take(20) {
        println!("DIFFER {name} is not in the original");
    }

    println!("{identical} of {} presets identical, with {settings} settings", original.len());

    Ok(identical == original.len() && identical > 0 && ported.is_empty())
}

/// Escaped once more, as the reference does to keep each on a line.
fn values(preset: &Preset) -> BTreeMap<String, String> {
    in_lines(&preset.settings)
}

fn in_lines(settings: &Settings) -> BTreeMap<String, String> {
    let settings = settings.iter();

    settings.map(|(definition, value)| (definition.key.to_owned(), escaped(&value.to_text(definition)))).collect()
}

pub fn escaped(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "\\r")
}

/// G-code that a print may have, by the setting it is in. Some of it only when filaments are changed.
const TEMPLATES: [&str; 13] = [
    "machine_start_gcode",
    "filament_start_gcode",
    "before_layer_change_gcode",
    "layer_change_gcode",
    "time_lapse_gcode",
    "change_filament_gcode",
    "change_extrusion_role_gcode",
    "printing_by_object_gcode",
    "machine_pause_gcode",
    "template_custom_gcode",
    "filament_end_gcode",
    "machine_end_gcode",
    "filename_format",
];

/// How many prints each printer is tried with, with other processes and filaments each time.
const PRINTS: usize = 3;

/// Of what the original says about its own commands, these are about its window, or about more than one filament.
const NOT_IN_PORT: [&str; 7] = [
    "compatible_machine_expression_group",
    "compatible_process_expression_group",
    "different_settings_to_system",
    "extruder_ams_count",
    "filament_self_index",
    "inherits_group",
    "print_compatible_printers",
];

fn facts() -> PrintFacts {
    PrintFacts {
        name: "calibration cube".to_owned(),
        count: 1,
        layer_tops: (1..100).map(|layer| 0.2 * f64::from(layer)).chain([20.1]).collect(),
        empty_layers: Vec::new(),
        height: 20.1,
        first_layer_outline: vec![[88.25, 87.5], [131.5, 88.0], [132.0, 131.5], [88.0, 132.25]],
        center: [110.0, 110.0],
        first_layer_area: 400.0,
        time: LocalTime { year: 2026, month: 3, day: 14, hour: 15, minute: 9, second: 26 },
        plate: PlateName::default(),
    }
}

/// What G-code is told in the middle of a print, whatever kind it is.
fn here() -> Values {
    let mut here = Values::new();

    for (name, value) in [
        ("layer_num", 7),
        ("previous_extruder", 0),
        ("next_extruder", 0),
        ("filament_extruder_id", 0),
        ("toolchange_count", 1),
        ("current_hotend", 0),
        ("next_hotend", 0),
        ("most_used_physical_extruder_id", 0),
        ("curr_physical_extruder_id", 0),
        ("old_filament_temp", 210),
        ("new_filament_temp", 215),
        ("old_filament_e_feedrate", 200),
        ("new_filament_e_feedrate", 210),
        ("fan_speed", 0),
        ("timelapse_pos_x", 0),
        ("timelapse_pos_y", 0),
    ] {
        here.insert(name.to_owned(), value.into());
    }

    for (name, value) in [
        ("layer_z", 1.6),
        ("max_layer_z", 1.6),
        ("toolchange_z", 1.6),
        ("old_retract_length", 0.8),
        ("new_retract_length", 0.8),
        ("old_retract_length_toolchange", 10.0),
        ("new_retract_length_toolchange", 2.0),
        ("x_after_toolchange", 100.5),
        ("y_after_toolchange", 101.25),
        ("z_after_toolchange", 1.8),
        ("first_flush_volume", 20.0),
        ("second_flush_volume", 20.0),
        ("flush_length", 40.0),
        ("travel_point_1_x", 54.0),
        ("travel_point_1_y", 0.0),
        ("travel_point_2_x", 54.0),
        ("travel_point_2_y", 0.0),
        ("travel_point_3_x", 54.0),
        ("travel_point_3_y", 245.0),
        ("wipe_avoid_pos_x", 0.0),
    ] {
        here.insert(name.to_owned(), value.into());
    }

    for index in 1..=4 {
        here.insert(format!("flush_length_{index}"), 10.0.into());
    }

    for name in ["relative_e_axis", "wipe_avoid_perimeter", "has_timelapse_safe_pos", "is_prime_tower_interface"] {
        here.insert(name.to_owned(), false.into());
    }

    for name in ["extrusion_role", "last_extrusion_role"] {
        here.insert(name.to_owned(), "Outer wall".into());
    }

    here.insert("print_time".to_owned(), "1h2m3s".into());

    here
}

fn type_name(variable: &Variable) -> &'static str {
    match (variable.kind(), variable.is_list()) {
        (Kind::Float, false) => "float",
        (Kind::Float, true) => "floats",
        (Kind::Int, false) => "int",
        (Kind::Int, true) => "ints",
        (Kind::Bool, false) => "bool",
        (Kind::Bool, true) => "bools",
        (Kind::Text, false) => "string",
        (Kind::Text, true) => "strings",
        (Kind::Point, true) => "points",
        _ => "unknown",
    }
}

/// What the port makes of a print, and the same question for the original.
struct Case {
    name: String,
    question: String,
    goes_together: String,
    settings: BTreeMap<String, String>,
    filled: Vec<(String, String, Option<String>)>,
}

impl Case {
    fn new(brand: &Brand, printer: &Preset, process: &Preset, of_filament: &Brand, filament: &Preset) -> Self {
        let settings = Settings::combine(printer, process, filament);
        let (placeholders, mut memory) = Placeholders::for_print(settings.clone(), &facts());
        let here = here();

        let mut case = Self {
            name: format!("{} with {} and {}", printer.name, process.name, filament.name),
            question: format!(
                "print\t{}\t{}\t{}\t{}\t{}\t{}\n",
                brand.name, printer.name, brand.name, process.name, of_filament.name, filament.name
            ),
            goes_together: [
                process.is_for_printer(printer),
                filament.is_for_printer(printer),
                filament.is_for_process(process),
            ]
            .map(|is_so| if is_so { "1" } else { "0" })
            .concat(),
            settings: in_lines(&settings),
            filled: Vec::new(),
        };

        for (kind, values) in [("value", &placeholders.values), ("output", &memory.outputs), ("value", &here)] {
            for (name, variable) in values {
                // Not rounded, as the original has them.
                let numbers = (0..).map_while(|index| variable.number(index)).map(|number| number.to_string());

                let text = match variable.kind() {
                    Kind::Float => numbers.collect::<Vec<_>>().join(","),
                    _ => escaped(&variable.to_text()),
                };

                let _ = writeln!(case.question, "{kind}\t{name}\t{}\t{text}", type_name(variable));
            }
        }

        for key in TEMPLATES {
            // Chance would not be the same.
            let template = settings.text(key).replace("random(", "min(");
            case.fill(key, &template, &placeholders, &here, &mut memory);
        }

        case
    }

    fn fill(&mut self, key: &str, template: &str, placeholders: &Placeholders, here: &Values, memory: &mut Memory) {
        let filled = placeholders.fill(template, 0, here, memory);

        if let (Err(error), true) = (&filled, std::env::var_os("SHOW_PROBLEMS").is_some()) {
            println!("{}: {key}, {error}", self.name);
        }

        let _ = writeln!(self.question, "fill\t{}", escaped(template));
        self.filled.push((key.to_owned(), escaped(template), filled.ok().map(|text| escaped(&text))));
    }
}

/// Puts printers together with processes and filaments, and fills in all of their G-code.
fn compare_prints(reference: &Path, folder: &Path) -> Result<bool, Failure> {
    let brands = read_brands(folder)?;
    let library = &brands[0];
    let mut cases = Vec::new();

    for brand in &brands[1..] {
        for (number, printer) in brand.printers.iter().enumerate() {
            let processes: Vec<&Preset> = brand.processes_for(printer).collect();
            let filaments: Vec<&Preset> = brand.filaments_for(printer, Some(library)).collect();

            for print in 0..PRINTS.min(processes.len()).min(filaments.len()) {
                let place = number * PRINTS + print;
                let filament = filaments[place * 7 % filaments.len()];
                let is_own = brand.filaments.iter().any(|own| own.name == filament.name);
                let of_filament = if is_own { brand } else { library };

                cases.push(Case::new(brand, printer, processes[place % processes.len()], of_filament, filament));
            }

            // One that does not go with the printer, more often than not.
            if let (Some(process), Some(filament)) = (
                brand.processes.get(number * 31 % brand.processes.len().max(1)),
                brand.filaments.get(number * 17 % brand.filaments.len().max(1)),
            ) {
                cases.push(Case::new(brand, printer, process, brand, filament));
            }
        }
    }

    let questions: String = cases.iter().map(|case| case.question.as_str()).collect();
    let text = run_reference(reference, &["prints", &folder.to_string_lossy()], questions)?;
    let mut lines = text.lines().peekable();
    let (mut identical, mut filled, mut failed) = (0, 0, 0);
    let mut shown: BTreeMap<String, usize> = BTreeMap::new();

    for case in &mut cases {
        let mut is_identical = true;

        let mut check = |what: &str, original: &str, port: &str| {
            if original != port {
                is_identical = false;
                let times = shown.entry(what.to_owned()).or_insert(0);
                *times += 1;

                // Of the same kind, a few say enough.
                if *times <= 2 {
                    let same = original.bytes().zip(port.bytes()).take_while(|(a, b)| a == b).count();

                    let near = |text: &str| -> String {
                        let bytes = &text.as_bytes()[same.saturating_sub(40).min(text.len())..];

                        String::from_utf8_lossy(&bytes[..bytes.len().min(160)]).into_owned()
                    };

                    println!("DIFFER {}, {what}:\n  original {}\n  port     {}", case.name, near(original), near(port));
                }
            }
        };

        let header = lines.next().and_then(|line| line.strip_prefix("print\t")).ok_or("the reference ended early")?;
        check("whether they go together", header, &case.goes_together);

        while let Some(line) = lines.next_if(|line| !line.starts_with("filled\t") && !line.starts_with("failed\t")) {
            let (key, value) = line.split_once('\t').ok_or("the reference has a line without a value")?;

            if !NOT_IN_PORT.contains(&key) {
                check(key, value, case.settings.remove(key).as_deref().unwrap_or("nothing"));
            }
        }

        for (key, value) in std::mem::take(&mut case.settings) {
            if !NOT_IN_PORT.contains(&&key[..]) {
                check(&key, "nothing", &value);
            }
        }

        for (key, template, port) in &case.filled {
            let original = lines.next().ok_or("the reference ended early")?;

            let (original, reason) = match original.strip_prefix("failed\t") {
                Some(reason) => ("an error", reason),
                None => (original.strip_prefix("filled\t").unwrap_or_default(), ""),
            };

            let port = port.as_deref().unwrap_or("an error");
            check(&format!("{key} {reason}"), original, port);
            filled += usize::from(!template.is_empty());
            failed += usize::from(port == "an error");
        }

        identical += usize::from(is_identical);
    }

    println!(
        "{identical} of {} prints identical, with {filled} pieces of G-code, of which neither understands {failed}",
        cases.len()
    );

    Ok(identical == cases.len() && identical > 0)
}
