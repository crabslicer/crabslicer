// SPDX-License-Identifier: AGPL-3.0-only

//! Prints a model on every printer there is a profile for, with the port and with the original.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use crabslicer_gcode::{CustomGcode, Gcode, Object, Solid, make_gcode};
use crabslicer_mesh::TriangleMesh;
use crabslicer_profiles::{Definition, Kind, LocalTime, Plan, Preset, Settings};
use crabslicer_slicing::slice_regions;

use crate::asked::AskedSeams;
use crate::cases::{Case, Job, Part, Stage};
use crate::gcode::MadePart;
use crate::infill::Print;
use crate::profiles::{escaped, read_brands};
use crate::supports::{Place, size_around};
use crate::{Failure, Layers, TOO_FAR, encode, gcode, read_model};

const BEFORE: &str = "before_layer_change_gcode";
const TIMELAPSE: &str = "time_lapse_gcode";
const AFTER: &str = "layer_change_gcode";

/// What is known at these places goes into the G-code too, so that it is compared.
const PLACES: [(&str, &str); 5] = [
    (BEFORE, ";at {layer_num} {layer_z} {max_layer_z}"),
    (TIMELAPSE, ";at {layer_num} {layer_z} {max_layer_z}"),
    (AFTER, ";at {layer_num} {layer_z}"),
    ("filament_end_gcode", ";at {layer_num} {layer_z} {max_layer_z} {filament_extruder_id}"),
    ("machine_end_gcode", ";at {layer_num} {layer_z} {max_layer_z} {filament_extruder_id}"),
];

pub struct Task {
    pub name: String,
    pub settings: Settings,
    pub asks_for_places: bool,
    has_several: bool,

    /// How far the lowest place of the model is above the bed, as a share of its height. Negative below.
    lift: f32,

    /// Of each of several objects.
    own: Vec<Own>,

    /// In which way something is asked of its seams.
    seams: Option<usize>,
}

pub type Own = &'static [(&'static str, &'static str)];

/// What one object may have otherwise. Between them, they reach all that is not as the rest of the print then.
pub const OWN: [Own; 20] = [
    &[("sparse_infill_density", "35%"), ("sparse_infill_pattern", "grid"), ("wall_loops", "4")],
    &[("layer_height", "0.16"), ("outer_wall_speed", "33"), ("seam_gap", "0.3"), ("seam_position", "random")],
    &[("brim_type", "outer_only"), ("brim_width", "6"), ("brim_object_gap", "0.15"), ("brim_flow_ratio", "1.1")],
    &[("raft_layers", "2"), ("brim_type", "outer_only"), ("brim_width", "4")],
    &[("enable_support", "1"), ("support_speed", "44"), ("small_support_perimeter_speed", "60%")],
    &[("brim_type", "auto_brim"), ("inner_wall_speed", "321"), ("seam_position", "nearest")],
    &[("inner_wall_speed", "71"), ("sparse_infill_speed", "62"), ("top_surface_speed", "53"), ("bridge_speed", "17")],
    &[("print_flow_ratio", "0.93"), ("bottom_solid_infill_flow_ratio", "1.05"), ("brim_type", "outer_and_inner")],
    &[("default_acceleration", "1234"), ("travel_acceleration", "2345"), ("default_jerk", "7"), ("travel_jerk", "9")],
    &[("line_width", "0.5"), ("inner_wall_line_width", "0.55"), ("skirt_start_angle", "40")],
    &[
        ("set_other_flow_ratios", "1"),
        ("first_layer_flow_ratio", "1.04"),
        ("inner_wall_flow_ratio", "0.97"),
        ("support_flow_ratio", "0.9"),
        ("enable_support", "1"),
    ],
    &[("wipe_speed", "55"), ("role_based_wipe_speed", "0"), ("small_perimeter_speed", "70%"), ("layer_height", "0.24")],
    &[("enable_support", "1"), ("support_type", "tree(auto)"), ("support_style", "organic"), ("brim_type", "no_brim")],
    &[("top_shell_layers", "1"), ("bottom_shell_layers", "1"), ("sparse_infill_density", "8%")],
    &[("initial_layer_acceleration", "345"), ("initial_layer_jerk", "6"), ("outer_wall_acceleration", "456")],
    &[("brim_type", "brim_ears"), ("brim_width", "8"), ("brim_ears_max_angle", "150"), ("seam_position", "back")],
    &[("raft_layers", "4"), ("enable_support", "1"), ("layer_height", "0.12"), ("default_acceleration", "2222")],
    &[("enable_overhang_speed", "1"), ("overhang_2_4_speed", "21"), ("overhang_3_4_speed", "12"), ("wall_loops", "1")],
    &[("brim_type", "auto_brim"), ("outer_wall_speed", "400"), ("small_perimeter_speed", "150%")],
    &[
        ("brim_type", "inner_only"),
        ("brim_width", "3"),
        ("small_perimeter_threshold", "9"),
        ("print_flow_ratio", "1.2"),
    ],
];

/// Prints on every printer, each with another process and filament that go with it. Every third one has several objects, every third
/// one supports, and every fifth one a raft. Every fourth one has objects with settings of their own. For every third one
/// seams are asked for, or for all with `SEAMS=all`, and for none with `SEAMS=none`. They take turns with where those go that
/// nobody asks for.
pub fn tasks(folder: &Path) -> Result<Vec<Task>, Failure> {
    let brands = read_brands(folder)?;
    let mut tasks = Vec::new();
    let with_seams = std::env::var("SEAMS").unwrap_or_default();

    for brand in &brands[1..] {
        for printer in &brand.printers {
            let number = tasks.len();
            let processes: Vec<&Preset> = brand.processes_for(printer).collect();
            let filaments: Vec<&Preset> = brand.filaments_for(printer, Some(&brands[0])).collect();

            if processes.is_empty() || filaments.is_empty() {
                continue;
            }

            let process = processes[number % processes.len()];
            let filament = filaments[number * 7 % filaments.len()];
            let mut settings = Settings::combine(printer, process, filament);

            for (key, _) in PLACES.into_iter().chain([("machine_start_gcode", ""), ("filament_start_gcode", "")]) {
                // Chance would not be the same twice.
                let template = settings.text(key).replace("random(", "min(");
                settings.set(key, &escape_if_list(key, &template))?;
            }

            // Most have them aligned.
            if let Some(position) =
                [None, Some("nearest"), Some("aligned_back"), Some("random"), Some("back")][number / 5 % 5]
            {
                settings.set("seam_position", position)?;
            }

            if number % 3 == 1 {
                settings.set("enable_support", "1")?;
                settings.set("support_style", ["default", "snug", "grid"][number / 3 % 3])?;
                settings.set("support_on_build_plate_only", ["0", "0", "1", "0"][number / 3 % 4])?;
                settings.set("enforce_support_layers", ["0", "0", "0", "0", "25"][number / 3 % 5])?;

                // As it comes with the profile, or only where it is enforced.
                if number / 3 % 10 == 9 {
                    settings.set("support_type", "normal(manual)")?;
                }

                // Each style of trees has its turn, filled and hollow.
                let style = ["tree_slim", "", "tree_hybrid", "", "tree_strong"][number / 3 % 5];

                if !style.is_empty() {
                    settings.set("support_type", "tree(auto)")?;
                    settings.set("support_style", style)?;
                    settings.set("support_base_pattern", ["default", "rectilinear", "hollow"][number / 15 % 3])?;
                }
            }

            if number % 5 == 3 {
                settings.set("raft_layers", ["3", "1", "2", "6"][number / 5 % 4])?;
                settings.set("raft_contact_distance", ["0.1", "0.25", "0"][number / 5 % 3])?;
                settings.set("slow_down_layers", ["0", "4"][number / 5 % 2])?;
            }

            tasks.push(Task {
                name: format!(
                    "{} with {} and {}, seams {}{}{}",
                    printer.name,
                    process.name,
                    filament.name,
                    settings.choice("seam_position"),
                    if number % 4 == 2 { ", objects with their own settings" } else { "" },
                    ["", "", ", sunk into the bed", "", "", ", above the bed", ""][number % 7]
                ),
                settings,
                asks_for_places: number % 2 == 0,
                has_several: number % 2 == 1 && number % 3 != 0 || number % 4 == 2,
                lift: [0.0, 0.0, -0.3, 0.0, 0.0, 0.25, 0.0][number % 7],
                own: if number % 4 == 2 { own_settings(number / 4) } else { Vec::new() },
                seams: (with_seams == "all" || with_seams != "none" && number % 3 == 2).then_some(number),
            });
        }
    }

    Ok(tasks)
}

/// For as many as [`Part::several`] gives. Each in turn goes without.
fn own_settings(number: usize) -> Vec<Own> {
    let count = OWN.len();
    let without = number % 5;

    (0..3)
        .map(|part| if part == without { &[][..] } else { OWN[(number + part * (1 + number / count)) % count] })
        .collect()
}

/// Settings that are a list are read as texts in quotation marks.
fn escape_if_list(key: &str, text: &str) -> String {
    if key.starts_with("filament_") { format!("\"{}\"", escaped(text)) } else { text.to_owned() }
}

pub enum Outcome {
    Same(usize),
    Different(String),

    /// By neither this nor any other printer of its kind, or not by the original.
    NotMade(String),
}

/// What the port made, and what it made it from.
pub struct Made {
    pub plan: Plan,
    mesh: TriangleMesh,
    heights: Vec<f32>,
    parts: Vec<Part>,
    seams: AskedSeams,
    own: Vec<BTreeMap<String, String>>,
    custom: CustomGcode,
    gcode: Gcode,
}

impl Made {
    pub fn text(&self) -> String {
        [&self.gcode.start[..], &self.gcode.layers.concat(), &self.gcode.end].concat()
    }
}

/// Prints with the port, or says why this printer cannot.
pub fn make(mesh: &TriangleMesh, task: &Task) -> Result<Result<Made, String>, Failure> {
    let plan = match Plan::from_settings(task.settings.clone()) {
        Ok(plan) => plan,
        Err(error) => return Ok(Err(error.to_string())),
    };

    let (low, high) = mesh.vertices.iter().fold((f32::MAX, f32::MIN), |(low, high), v| (low.min(v[2]), high.max(v[2])));
    let mut mesh = mesh.clone();
    let lift = (high - low) * task.lift;
    mesh.vertices.iter_mut().for_each(|vertex| vertex[2] += lift - low);

    let model = f64::from(mesh.vertices.iter().map(|vertex| vertex[2]).fold(f32::MIN, f32::max));
    let never = || false;
    let mut plans = Vec::new();

    for own in &task.own {
        match plan.for_object(own.iter().copied()) {
            Ok(plan) => plans.push(plan),
            Err(error) => return Ok(Err(format!("of an object: {error}"))),
        }
    }

    // Of each object that has layers of its own, one after the other, or of all.
    let mut cuts = Vec::new();
    let mut layers = Vec::new();
    let mut parts = Vec::new();

    for index in 0..plans.len().max(1) {
        let plan = plans.get(index).unwrap_or(&plan);
        let middles = plan.layer_heights(model).middles();
        let first = layers.len();
        layers.extend(slice_regions(&mesh, &middles, &plan.regions, &never)?);

        let all = if task.has_several { Part::several(middles.len()) } else { Part::whole(middles.len()) };

        let moved = |part: Part| Part { layers: part.layers.start + first..part.layers.end + first, ..part };
        let is_own = |part: &usize| plans.is_empty() || *part == index;
        parts.extend(all.into_iter().enumerate().filter(|(part, _)| is_own(part)).map(|(_, part)| moved(part)));
        cuts.extend(middles);
    }

    let seams = task
        .seams
        .map_or_else(AskedSeams::default, |number| AskedSeams::new(&mesh, number / 3 % AskedSeams::WAYS, number));

    let needs_surface = [&plan].into_iter().chain(&plans).any(|plan| plan.gcode.seam_position.needs_surface());
    let surface = if needs_surface { Some(seams.surface(&mesh, &plan.regions.slice)?) } else { None };

    let made: Vec<MadePart> = parts
        .iter()
        .enumerate()
        .map(|(index, part)| {
            let own = plans.get(index);
            let plan = own.unwrap_or(&plan);
            let heights = plan.layer_heights(model);

            // Those that are not as high are as if the model ended on top of their last layer.
            let (heights, height) = match part.layers.len() {
                count if count == heights.count() => (heights, Some(model)),
                count => (plan.layer_heights(heights.top_in_model(count - 1)), None),
            };

            let print = Print { surfaces: plan.surfaces, walls: plan.walls, infill: plan.infill };
            let place = Place { bed: plan.bed_around(&part.copies), size: size_around(&mesh, &plan.regions) };
            let made = MadePart::new(&layers, heights, height, part, &print, plan.supports.as_ref(), &place)?;
            let mut made = made.with_seams(&seams, &mesh, &plan.regions.slice, surface.as_ref())?;

            made.own = own;

            Ok(made)
        })
        .collect::<Result<_, Failure>>()?;

    let own = task.own.iter().zip(&plans).map(|(own, of_object)| own_texts(&plan, of_object, own)).collect();

    let regions: Vec<_> = made.iter().map(MadePart::region).collect();
    let objects: Vec<Object> = made.iter().zip(&regions).map(|(made, regions)| made.object(regions)).collect();
    let solids: Vec<Solid> = objects.iter().map(|object| object.solid).collect();

    let time = LocalTime { year: 2026, month: 3, day: 14, hour: 15, minute: 9, second: 26 };
    let facts = plan.facts("model", time, &solids)?;

    let custom = match plan.custom_gcode(&facts) {
        Ok(custom) => custom,
        Err(error) => return Ok(Err(error.to_string())),
    };

    let custom = if task.asks_for_places { with_places(&plan)?.custom_gcode(&facts)? } else { custom };
    let gcode = make_gcode(&objects, &plan.infill, &plan.gcode, &custom, &never)?;

    Ok(Ok(Made { plan, mesh, heights: cuts, parts, seams, own, custom, gcode }))
}

/// The settings of an object, which was asked for `own`. As the plan has them, which leaves out what the port cannot do.
pub fn own_texts(plan: &Plan, of_object: &Plan, own: Own) -> BTreeMap<String, String> {
    let usual: BTreeMap<&str, String> = texts_of(&plan.settings).collect();

    let is_own = |key: &str, text: &str| {
        own.iter().any(|(own, _)| *own == key) || usual.get(key).is_none_or(|usual| usual != text)
    };

    let texts = texts_of(&of_object.settings).filter(|(key, text)| is_own(key, text));

    texts.map(|(key, text)| (key.to_owned(), text)).collect()
}

/// As the reference reads them.
pub fn own_lines(own: &[BTreeMap<String, String>]) -> String {
    let lines = |(index, own): (usize, &BTreeMap<String, String>)| {
        own.iter().map(|(key, text)| format!("own\t{index} {key}\t{text}\n")).collect::<String>()
    };

    own.iter().enumerate().map(lines).collect()
}

fn compare_task(reference: &Path, job: &Path, mesh: &TriangleMesh, task: &Task) -> Result<Outcome, Failure> {
    let made = match make(mesh, task)? {
        Ok(made) => made,
        Err(why) => return Ok(Outcome::NotMade(why)),
    };

    if std::env::var_os("DUMP").is_some() {
        std::fs::write(job.with_extension("gcode"), made.text())?;
    }

    let Made { plan, mesh, heights, parts, seams, own, custom, gcode: actual } = made;

    let print = Print { surfaces: plan.surfaces, walls: plan.walls, infill: plan.infill };
    let layers = custom.before_layer.len().max(custom.timelapse.len()).max(custom.after_layer.len());
    // Its settings have the supports.
    let stage = Stage::Gcode(Box::new(Job { print, gcode: plan.gcode, supports: None, parts, seams }));
    let case = Case { name: "whole", mesh, stage, params: plan.regions, heights };
    let mut bytes = encode(&case);
    bytes.extend(settings_and_texts(&plan.settings, &custom, layers, task.asks_for_places).into_bytes());

    bytes.extend(own_lines(&own).into_bytes());

    std::fs::write(job, bytes)?;

    let output = Command::new(reference).arg(job).output()?;

    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);

        if message.contains(TOO_FAR) {
            return Ok(Outcome::NotMade(format!("mesh: too far from the origin for OrcaSlicer ({TOO_FAR})")));
        }

        return Ok(Outcome::Different(format!("the reference failed ({}): {message}", output.status)));
    }

    let expected = gcode::decode(std::str::from_utf8(&output.stdout)?);

    Ok(difference(&expected, &gcode::named_gcode(actual)))
}

pub fn with_places(plan: &Plan) -> Result<Plan, Failure> {
    let mut plan = plan.clone();

    for (key, place) in PLACES {
        let template = format!("{place}\n{}", plan.settings.text(key));
        plan.settings.set(key, &escape_if_list(key, &template))?;
    }

    Ok(plan)
}

/// All settings but the profile's G-code, as the reference programs read them.
pub fn texts_of(settings: &Settings) -> impl Iterator<Item = (&str, String)> {
    let is_wanted = |own: &Definition| own.kind != Kind::Text || !own.key.ends_with("_gcode");
    let settings = settings.iter().filter(move |(own, _)| is_wanted(own));

    settings.map(|(own, value)| (own.key, escaped(&value.to_text(own))))
}

/// A setting as the original is to read it. With as many digits as it would write, the corners of a round bed move.
fn exact_text(settings: &Settings, key: &str, text: String) -> String {
    if key != "printable_area" {
        return text;
    }

    settings.points(key).iter().map(|[x, y]| format!("{x}x{y}")).collect::<Vec<_>>().join(",")
}

/// What reference/slice_mesh.cpp reads after the numbers.
pub fn settings_and_texts(settings: &Settings, custom: &CustomGcode, layers: usize, asks_for_places: bool) -> String {
    let mut lines: String = texts_of(settings)
        .map(|(key, text)| format!("setting\t{key}\t{}\n", exact_text(settings, key, text)))
        .collect();

    // The original fills these in once more, unless they are in quotation marks.
    let quoted = |key: &str, text: &str| match settings.text(key) {
        "" => String::new(),
        _ => format!("{{\"{}\"}}", escaped(text)),
    };

    let with_place = |key: &str, text: &str| match PLACES.iter().find(|(own, _)| asks_for_places && *own == key) {
        Some((_, place)) => {
            format!("{place}\n{}", quoted(key, text.split_once('\n').map_or("", |(_, rest)| rest)))
        }
        None => quoted(key, text),
    };

    let mut write = |name: &str, text: String| {
        let _ = writeln!(lines, "text\t{name}\t{}", escaped(&text));
    };

    write("start", custom.start.clone());
    write("filament_start", quoted("filament_start_gcode", &custom.filament_start));
    write("filament_end", with_place("filament_end_gcode", &custom.filament_end));
    write("end", with_place("machine_end_gcode", &custom.end));

    for (name, key, texts) in [
        ("before", BEFORE, &custom.before_layer),
        ("timelapse", TIMELAPSE, &custom.timelapse),
        ("after", AFTER, &custom.after_layer),
    ] {
        for layer in 0..layers {
            write(name, with_place(key, texts.get(layer).map_or("", String::as_str)));
        }
    }

    lines
}

pub fn difference(expected: &Layers, actual: &Layers) -> Outcome {
    if expected.len() != actual.len() {
        return Outcome::Different(format!("{} parts, not {}", actual.len(), expected.len()));
    }

    for (part, (expected, actual)) in expected.iter().zip(actual).enumerate() {
        let same = expected.iter().zip(actual).take_while(|(expected, actual)| expected == actual).count();

        if same < expected.len().max(actual.len()) {
            let near = |lines: &[(String, _)]| -> String {
                let lines = lines.iter().skip(same.saturating_sub(1)).take(4);

                lines.map(|(line, _)| format!("\n      {}", line.chars().take(120).collect::<String>())).collect()
            };

            return Outcome::Different(format!(
                "part {part} of {}, line {same}:\n    original{}\n    port{}",
                expected.len(),
                near(expected),
                near(actual)
            ));
        }
    }

    Outcome::Same(expected.iter().map(Vec::len).sum())
}

pub fn compare(reference: &Path, folder: &Path, model: &Path) -> Result<bool, Failure> {
    let mesh = read_model(model)?;
    let only = std::env::var("ONLY").unwrap_or_default();
    let mut tasks = tasks(folder)?;
    tasks.retain(|task| task.name.contains(&only));

    // With `EVERY=10`, only every tenth printer, for large models.
    let every = std::env::var("EVERY").ok().and_then(|every| every.parse().ok()).unwrap_or(1);
    let tasks: Vec<Task> = tasks.into_iter().step_by(std::cmp::Ord::max(every, 1)).collect();

    let jobs = std::env::temp_dir().join(format!("crabslicer-whole-{}", std::process::id()));
    std::fs::create_dir_all(&jobs)?;

    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(1, |count| count.get().div_ceil(2));

    let work = |worker: usize| {
        let job = jobs.join(format!("{worker}.bin"));
        let mut outcomes = Vec::new();

        while let Some(task) = tasks.get(next.fetch_add(1, Ordering::Relaxed)) {
            let outcome = compare_task(reference, &job, &mesh, task);

            // With `DUMP=folder`, what the original was asked in the last one that differs, and what the port made.
            if let (Some(folder), Ok(Outcome::Different(_)) | Err(_)) = (std::env::var_os("DUMP"), &outcome) {
                for name in ["bin", "gcode"] {
                    let _ =
                        std::fs::copy(job.with_extension(name), Path::new(&folder).join("job").with_extension(name));
                }
            }

            outcomes.push((task, outcome.unwrap_or_else(|failure| Outcome::Different(failure.to_string()))));
        }

        outcomes
    };

    let work = &work;

    let outcomes: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..workers).map(|worker| scope.spawn(move || work(worker))).collect();

        threads.into_iter().flat_map(|thread| thread.join().unwrap_or_default()).collect()
    });

    std::fs::remove_dir_all(&jobs)?;

    let (mut same, mut lines, mut different) = (0, 0, 0);
    let mut not_made = BTreeMap::<String, usize>::new();

    for (task, outcome) in &outcomes {
        match outcome {
            Outcome::Same(count) => {
                same += 1;
                lines += count;
            }
            Outcome::Different(what) => {
                different += 1;

                // What is different is only told of the first ones.
                let what = if different <= 20 { &what[..] } else { "only named, as there are many" };
                println!("DIFFER {}: {what}", task.name);
            }
            Outcome::NotMade(why) => *not_made.entry(why.clone()).or_default() += 1,
        }
    }

    for (why, count) in &not_made {
        println!("{count} not made: {why}");
    }

    println!("{same} of {} prints identical, with {lines} lines of G-code; {different} differ", same + different);

    Ok(different == 0 && same > 0 && outcomes.len() == tasks.len())
}
