// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: GCode.cpp (_do_export, PlaceholderParserIntegration), PrintBase.cpp

//! What the G-code of a profile can ask about a print, besides its settings.

use std::collections::BTreeMap;

use crabslicer_toolpaths::Flow;

use crate::placeholders::{Memory, Placeholders, Variable};
use crate::value::{Item, Settings};

/// How many extruders or filaments there may be at most.
const MOST_EXTRUDERS: usize = 256;

/// What is known about a print before its G-code is made. Everything is in millimetres on the bed.
#[derive(Clone, Debug, Default)]
pub struct PrintFacts {
    /// Of the first model, such as that of its file without the ending.
    pub name: String,

    /// How many models are printed, with every copy.
    pub count: usize,

    /// The top of each layer, as it is printed.
    pub layer_tops: Vec<f64>,

    /// Which of these layers have nothing to print, as some of supports. They have no number of their own.
    pub empty_layers: Vec<usize>,

    /// Of the highest model.
    pub height: f64,

    /// The hull around all that the first layer has, also the skirt and the brims.
    pub first_layer_outline: Vec<[f64; 2]>,

    /// The middle of the first layer of the models and their brims, without the skirt.
    pub center: [f64; 2],

    /// In mm².
    pub first_layer_area: f64,

    /// When this is, for the comments of some printers.
    pub time: LocalTime,
    pub plate: PlateName,
}

/// Which plate of a project is printed. Some printers with two print heads go by its name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlateName {
    /// Zero is the first.
    pub index: usize,

    /// Empty for most.
    pub name: String,
}

impl PrintFacts {
    pub fn layer_count(&self) -> usize {
        self.layer_tops.len()
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct LocalTime {
    pub year: u16,

    /// From one to twelve.
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl Settings {
    /// Of a list, or of a single value, whatever way it is a number.
    pub fn number(&self, key: &str, index: usize) -> f64 {
        match self.item(key, index) {
            Some(Item::Number(value) | Item::Percent(value)) => *value,
            Some(Item::Int(value) | Item::Choice(value)) => (*value).into(),
            _ => 0.0,
        }
    }

    pub fn numbers(&self, key: &str) -> Vec<f64> {
        (0..self.count(key)).map(|index| self.number(key, index)).collect()
    }

    fn whole_numbers(&self, key: &str) -> Vec<i32> {
        self.numbers(key).into_iter().map(|value| value as i32).collect()
    }

    /// The setting with the temperature of the kind of bed that the printer has.
    pub(crate) fn bed_temperature_key(&self, is_first_layer: bool) -> &'static str {
        match (self.choice("curr_bed_type"), is_first_layer) {
            ("Supertack Plate", true) => "supertack_plate_temp_initial_layer",
            ("Supertack Plate", false) => "supertack_plate_temp",
            ("Cool Plate", true) => "cool_plate_temp_initial_layer",
            ("Cool Plate", false) => "cool_plate_temp",
            ("Textured Cool Plate", true) => "textured_cool_plate_temp_initial_layer",
            ("Textured Cool Plate", false) => "textured_cool_plate_temp",
            ("Engineering Plate", true) => "eng_plate_temp_initial_layer",
            ("Engineering Plate", false) => "eng_plate_temp",
            ("Textured PEI Plate", true) => "textured_plate_temp_initial_layer",
            ("Textured PEI Plate", false) => "textured_plate_temp",
            (_, true) => "hot_plate_temp_initial_layer",
            (_, false) => "hot_plate_temp",
        }
    }

    /// The corners of the smallest box around the bed.
    pub fn bed(&self) -> ([f64; 2], [f64; 2]) {
        bounds(self.points("printable_area").into_iter())
    }

    pub fn points(&self, key: &str) -> Vec<[f64; 2]> {
        let items = self.get(key).map_or(&[][..], crate::Value::items).iter();

        items.filter_map(|item| if let Item::Point(point) = item { Some(*point) } else { None }).collect()
    }

    /// How many mm³ of the outer wall are printed in a second. OrcaSlicer's own way of it, which takes a percentage of
    /// the filament's diameter.
    fn outer_wall_volume(&self) -> f64 {
        let most = self.number("filament_max_volumetric_speed", 0) as f32;
        let diameter = self.number("filament_diameter", 0);

        let width = |key: &str| match self.item(key, 0) {
            Some(Item::Percent(percent)) => diameter * percent / 100.0,
            Some(Item::Number(width)) => *width,
            _ => 0.0,
        };

        let mut own = width("outer_wall_line_width") as f32;

        if own == 0.0 {
            let usual = width("line_width") as f32;
            own = if usual == 0.0 { diameter as f32 } else { usual };
        }

        let speed = self.number("outer_wall_speed", 0) as f32;
        let volume = Flow::new(own, self.number("layer_height", 0) as f32).map_or(0.0, |flow| flow.area());

        ((f64::from(speed) * volume) as f32).min(most).into()
    }
}

fn bounds(points: impl Iterator<Item = [f64; 2]>) -> ([f64; 2], [f64; 2]) {
    let grow = |(min, max): ([f64; 2], [f64; 2]), [x, y]: [f64; 2]| {
        ([min[0].min(x), min[1].min(y)], [max[0].max(x), max[1].max(y)])
    };

    points.map(|point| (point, point)).reduce(|all, (point, _)| grow(all, point)).unwrap_or_default()
}

impl Placeholders {
    /// For the G-code of a print with one filament. The memory goes from one piece to the next.
    pub fn for_print(settings: Settings, facts: &PrintFacts) -> (Self, Memory) {
        let memory = outputs(&settings);
        let mut placeholders = Self { values: BTreeMap::new(), settings };

        placeholders.describe_print(facts);
        placeholders.describe_filament();
        placeholders.describe_places(facts);

        (placeholders, memory)
    }

    fn set_copy(&mut self, name: &str, key: &str) {
        if let Some(variable) = Variable::of_setting(&self.settings, key) {
            self.values.insert(name.to_owned(), variable);
        }
    }

    fn describe_print(&mut self, facts: &PrintFacts) {
        self.set("version", "2.5.5");
        self.set_copy("print_preset", "print_settings_id");
        self.set_copy("filament_preset", "filament_settings_id");
        self.set_copy("printer_preset", "printer_settings_id");

        let LocalTime { year, month, day, hour, minute, second } = facts.time;
        self.set("timestamp", &format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}")[..]);
        self.set("year", i32::from(year));

        for (name, number) in [("month", month), ("day", day), ("hour", hour), ("minute", minute), ("second", second)] {
            self.set(name, i32::from(number));
        }

        // A copy is an object of its own.
        self.set("num_objects", facts.count as i32);
        self.set("num_instances", facts.count as i32);
        self.set("scale", &vec!["x:100% y:100% z:100%"; facts.count][..]);
        self.set("first_object_name", &facts.name[..]);
        self.set("input_filename", &format!("{}.gcode", facts.name)[..]);
        self.set("input_filename_base", &facts.name[..]);
        self.set("model_name", &facts.name[..]);
        self.set("plate_name", &facts.plate.name[..]);
        self.set("plate_number", &format!("{:02}", facts.plate.index + 1)[..]);
        self.set("total_layer_count", facts.layer_count() as i32);
        self.set("max_print_z", facts.height.ceil() as i32);
        self.set("current_object_idx", 0);

        // With one filament there is no tower that cleans the nozzle.
        self.set("has_wipe_tower", false);

        for place in ["wait", "center"] {
            self.set(&format!("wipe_tower_{place}_pos_x"), 0.0);
            self.set(&format!("wipe_tower_{place}_pos_y"), 0.0);
            self.set(&format!("wipe_tower_{place}_pos_valid"), false);
        }

        self.set("has_single_extruder_multi_material_priming", false);
        self.set("total_toolchanges", 0);
        self.set("enable_high_low_temp_mix", true);

        // Printing something large and flat, the bed bends less when all is warm.
        let is_flat = facts.height > 0.0 && facts.height < 0.3 && facts.first_layer_area > 40_000.0;
        self.set("hold_chamber_temp_for_flat_print", is_flat);

        self.set("extruded_volume", &[0.0][..]);
        self.set("extruded_weight", &[0.0][..]);
        self.set("extruded_volume_total", 0.0);
        self.set("extruded_weight_total", 0.0);
        self.set("zhop", 0.0);

        // Of printing the same thing several times at once.
        self.set("imex_mode", "");
        self.set("imex_mode_index", 0);
        self.set("imex_mode_gcode", "");

        // OrcaSlicer changes them once the G-code is there. A few printers show them.
        for name in [
            "print_time_total_sec",
            "print_time_day",
            "print_time_hour",
            "print_time_minute",
            "print_time_sec",
            "print_time",
            "normal_print_time",
            "silent_print_time",
            "used_filament_length",
            "used_filament",
            "total_weight",
            "total_cost",
            "total_wipe_tower_cost",
            "total_wipe_tower_filament",
        ] {
            self.set(name, Variable::known_later("0"));
        }
    }

    fn describe_filament(&mut self) {
        let extruders = self.settings.count("nozzle_diameter") as i32;
        self.set("num_extruders", extruders);

        for name in [
            "first_tools",
            "first_filaments",
            "first_non_support_tools",
            "first_non_support_filaments",
            "first_non_support_hotend",
        ] {
            self.set(name, &[0][..]);
        }

        for name in [
            "initial_tool",
            "initial_extruder",
            "initial_no_support_tool",
            "initial_no_support_extruder",
            "initial_no_support_hotend",
            "current_extruder",
            "current_hotend",
            "current_filament_id",
            "current_extruder_id",
            "current_nozzle_id",
            "initial_filament_id",
            "initial_no_support_filament_id",
            "initial_nozzle_id",
        ] {
            self.set(name, 0);
        }

        let mut is_used = [false; MOST_EXTRUDERS];
        is_used[0] = true;
        self.set("is_extruder_used", &is_used[..]);

        for (name, key) in [
            ("temperature", "nozzle_temperature"),
            ("first_layer_temperature", "nozzle_temperature_initial_layer"),
            ("retract_length", "retraction_length"),
            ("bed_temperature_initial_layer", self.settings.bed_temperature_key(true)),
            ("first_layer_bed_temperature", self.settings.bed_temperature_key(true)),
            ("bed_temperature", self.settings.bed_temperature_key(false)),
        ] {
            self.set_copy(name, key);
        }

        for (name, key) in [
            ("retraction_distance_when_cut", "retraction_distances_when_cut"),
            ("long_retraction_when_cut", "long_retractions_when_cut"),
            ("retraction_distance_when_ec", "retraction_distances_when_ec"),
            ("long_retraction_when_ec", "long_retractions_when_ec"),
        ] {
            if let Some(variable) = Variable::of_setting(&self.settings, key) {
                self.set(name, variable.first());
            }
        }

        // As nozzles are called, whatever they really measure.
        let called = |diameter: f64| {
            let sizes = [0.2, 0.4, 0.6, 0.8_f64].into_iter();

            sizes.min_by(|a, b| (a - diameter).abs().total_cmp(&(b - diameter).abs())).unwrap_or(diameter)
        };

        let diameters: Vec<f64> = self.settings.numbers("nozzle_diameter").into_iter().map(called).collect();
        self.set("nozzle_diameter_at_nozzle_id", &diameters[..]);
        // Of the nozzles in use.
        let volume = self.settings.choice("nozzle_volume_type");
        self.set("nozzle_volume_types", &[volume][..]);

        let settings = &self.settings;
        let number = |key: &str| settings.number(key, 0) as i32;
        let or = |own: f64, other: f64| if own == 0.0 { other } else { own };
        let speeds = settings.numbers("filament_flush_volumetric_speed").into_iter().enumerate();
        let speeds = speeds.map(|(index, own)| or(own, settings.number("filament_max_volumetric_speed", index)));
        let degrees = settings.numbers("filament_flush_temp").into_iter().enumerate();

        let degrees =
            degrees.map(|(index, own)| or(own, settings.number("nozzle_temperature_range_high", index)) as i32);

        let exhaust = settings.whole_numbers("during_print_exhaust_fan_speed").into_iter();
        let exhaust: Vec<i32> = exhaust.map(|percent| (f64::from(percent) / 100.0 * 255.0) as i32).collect();

        let values: Vec<(&str, Variable)> = vec![
            ("flush_volumetric_speeds", speeds.collect::<Vec<f64>>()[..].into()),
            ("flush_temperatures", degrees.collect::<Vec<i32>>()[..].into()),
            ("during_print_exhaust_fan_speed_num", exhaust[..].into()),
            ("max_additional_fan", settings.number("additional_cooling_fan_speed", 0).into()),
            ("bed_temperature_initial_layer_single", number(settings.bed_temperature_key(true)).into()),
            ("bed_temperature_initial_layer_vector", "".into()),
            ("bbl_bed_temperature_gcode", false.into()),
            ("overall_chamber_temperature", number("chamber_temperature").into()),
            ("min_vitrification_temperature", number("temperature_vitrification").into()),
            ("max_print_height", number("printable_height").into()),
            ("first_layer_height", settings.number("initial_layer_print_height", 0).into()),
            ("is_all_bbl_filament", (settings.text("filament_vendor") == "Bambu Lab").into()),
            ("has_tpu_in_first_layer", (settings.text("filament_type") == "TPU").into()),
            ("outer_wall_volumetric_speed", settings.outer_wall_volume().into()),
        ];

        for (name, variable) in values {
            self.values.insert(name.to_owned(), variable);
        }
    }

    /// The bed, the first layer on it, and the part of the bed whose height is worth measuring.
    fn describe_places(&mut self, facts: &PrintFacts) {
        let size = |min: [f64; 2], max: [f64; 2]| [max[0] - min[0], max[1] - min[1]];
        let settings = &self.settings;
        let point = |key: &str| if let Some(Item::Point(point)) = settings.item(key, 0) { *point } else { [0.0; 2] };

        let bed = settings.bed();
        let first = bounds(facts.first_layer_outline.iter().copied());
        let margin = settings.number("adaptive_bed_mesh_margin", 0);
        let ends = (point("bed_mesh_min"), point("bed_mesh_max"));
        let mesh_min = [0, 1].map(|axis| ends.0[axis].max(first.0[axis] - margin));
        let mesh_max = [0, 1].map(|axis| ends.1[axis].min(first.1[axis] + margin));
        let apart = point("bed_mesh_probe_distance");
        let mesh_size = size(mesh_min, mesh_max);

        let mut probes = [0, 1].map(|axis| ((mesh_size[axis] / apart[axis].max(1.0)).ceil() as i32 + 1).max(3));
        let mut algorithm = "bicubic";

        // For so few there is a simpler curve, and Klipper wants more for the other.
        if probes[0].saturating_mul(probes[1]) <= 6 {
            algorithm = "lagrange";
        } else if settings.choice("gcode_flavor") == "klipper" {
            probes = probes.map(|count| count.max(4));
        }

        // Some printers have a corner where the print must not come loose.
        let zone = settings.points("head_wrap_detect_zone");
        let corner = bounds(zone.iter().copied());
        let overlaps = |axis: usize| corner.0[axis] < first.1[axis] && first.0[axis] < corner.1[axis];
        let is_in_corner = !zone.is_empty() && overlaps(0) && overlaps(1);

        self.set("in_head_wrap_detect_zone", is_in_corner);
        self.set("print_bed_min", &bed.0[..]);
        self.set("print_bed_max", &bed.1[..]);
        self.set("print_bed_size", &size(bed.0, bed.1)[..]);
        self.set("first_layer_print_convex_hull", &facts.first_layer_outline[..]);
        self.set("first_layer_print_min", &first.0[..]);
        self.set("first_layer_print_max", &first.1[..]);
        self.set("first_layer_print_size", &size(first.0, first.1)[..]);
        self.set("first_layer_center_no_wipe_tower", &facts.center[..]);
        self.set("adaptive_bed_mesh_min", &mesh_min[..]);
        self.set("adaptive_bed_mesh_max", &mesh_max[..]);
        self.set("bed_mesh_probe_count", &probes[..]);
        self.set("bed_mesh_algo", algorithm);
    }
}

/// What the G-code may change to say where it leaves the head and the filament.
fn outputs(settings: &Settings) -> Memory {
    let mut memory = Memory::default();
    let zeros = [0.0; MOST_EXTRUDERS];
    memory.outputs.insert("position".to_owned(), (&[0.0; 3][..]).into());
    memory.outputs.insert("e_retracted".to_owned(), (&zeros[..]).into());
    memory.outputs.insert("e_restart_extra".to_owned(), (&zeros[..]).into());

    if !settings.is("use_relative_e_distances") {
        memory.outputs.insert("e_position".to_owned(), (&zeros[..]).into());
    }

    memory
}
