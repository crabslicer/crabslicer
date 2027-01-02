// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: PresetBundle.cpp (full_fff_config), PrintConfig.cpp (normalize_fdm_1,
// normalize_fdm_2, update_values_to_printer_extruders), PrintApply.cpp, Preset.cpp (is_compatible_with_printer)

//! Which presets go together, and what a printer, a process and a filament make together.

use std::collections::BTreeMap;

use crate::ProfileError;
use crate::definitions::{Definition, definition, definitions};
use crate::library::{Brand, Preset};
use crate::placeholders::{Placeholders, Variable};
use crate::value::{Item, Settings, Value};

/// The number of a bed that is smooth and may get hot, which most printers have.
const HOT_PLATE: i32 = 3;

impl Preset {
    /// Whether a filament or a process is for this printer.
    pub fn is_for_printer(&self, printer: &Preset) -> bool {
        let extruders = printer.settings.count("nozzle_diameter") as i32;

        self.is_for(
            printer,
            "compatible_printers",
            "compatible_printers_condition",
            &[("printer_preset", printer.name.as_str().into()), ("num_extruders", extruders.into())],
        )
    }

    /// Whether a filament goes with this process.
    pub fn is_for_process(&self, process: &Preset) -> bool {
        self.is_for(process, "compatible_prints", "compatible_prints_condition", &[])
    }

    fn is_for(&self, other: &Preset, names: &str, condition: &str, values: &[(&str, Variable)]) -> bool {
        let condition = self.settings.text(condition);

        if self.settings.count(names) > 0 {
            return self.settings.texts(names).any(|name| name == other.name);
        }

        let mut placeholders = Placeholders::new(other.settings.clone());

        for (name, value) in values {
            placeholders.set(name, value.clone());
        }

        // One that cannot be understood keeps nothing out.
        condition.is_empty() || placeholders.is_true(condition).unwrap_or(true)
    }
}

impl Brand {
    pub fn processes_for<'a>(&'a self, printer: &'a Preset) -> impl Iterator<Item = &'a Preset> {
        self.processes.iter().filter(|process| process.is_for_printer(printer))
    }

    /// Those of the brand, and then those of the library that the brand has none of its own for.
    pub fn filaments_for<'a>(
        &'a self,
        printer: &'a Preset,
        library: Option<&'a Brand>,
    ) -> impl Iterator<Item = &'a Preset> {
        let own: Vec<&Preset> = self.filaments.iter().filter(|filament| filament.is_for_printer(printer)).collect();

        let is_replaced = {
            let named = own.iter().filter(|filament| filament.settings.count("compatible_printers") > 0);
            let names: Vec<&str> = named.map(|filament| filament.short_name()).collect();

            move |filament: &Preset| {
                filament.settings.count("compatible_printers") == 0 && names.contains(&filament.short_name())
            }
        };

        let shared = library.into_iter().flat_map(|library| &library.filaments);
        let shared = shared.filter(move |filament| !is_replaced(filament) && filament.is_for_printer(printer));

        own.into_iter().chain(shared)
    }
}

impl Settings {
    /// All that a print with one filament is made with.
    pub fn combine(printer: &Preset, process: &Preset, filament: &Preset) -> Self {
        let mut settings = Self::default();

        for definition in definitions() {
            settings.put(definition, definition.usual.clone());
        }

        settings.apply(&process.settings);

        // Where these are of a process too, the filament has the last word.
        for definition in definitions().filter(|definition| definition.is_of_filament()) {
            settings.put(definition, definition.usual.clone());
        }

        settings.apply(&printer.settings);

        for definition in definitions().filter(|definition| definition.is_of_project()) {
            settings.put(definition, definition.usual.clone());
        }

        settings.apply(&filament.settings);
        settings.resize("filament_map", 1);

        let text = |text: &str| Item::Text(text.to_owned());
        settings.replace("print_settings_id", vec![text(&process.name)]);
        settings.replace("printer_settings_id", vec![text(&printer.name)]);
        settings.replace("filament_settings_id", vec![text(&filament.name)]);
        settings.replace("filament_ids", vec![text(&filament.filament_id)]);

        // Of printers with several kinds of beds, this says which one is usual. Its text starts with a number.
        let bed = crate::text::leading_integer(printer.settings.text("default_bed_type")).filter(|bed| *bed > 0);
        settings.replace("curr_bed_type", vec![Item::Choice(bed.unwrap_or(HOT_PLATE))]);

        settings.settle_all();

        settings
    }

    /// The same of a project, `Metadata/project_settings.config` in its file, with its first filament. Gives the
    /// settings too that cannot be understood, and are as usual instead.
    pub fn of_project(json: &[u8]) -> Result<(Self, Vec<String>), ProfileError> {
        let (mut settings, unknown) = Self::read_project(json)?;
        settings.resize("filament_map", 1);
        settings.settle_all();

        Ok((settings, unknown))
    }

    fn settle_all(&mut self) {
        // These say something else of a process than of a filament.
        for key in [
            "compatible_prints",
            "compatible_prints_condition",
            "compatible_printers",
            "compatible_printers_condition",
            "inherits",
        ] {
            self.0.remove(key);
        }

        self.keep_to_one_filament();
        self.settle();
        self.choose_variants();
        self.override_printer();
    }

    pub(crate) fn replace(&mut self, key: &str, items: Vec<Item>) {
        if let Some(definition) = definition(key) {
            self.put(definition, items.into());
        }
    }

    pub fn is(&self, key: &str) -> bool {
        self.item(key, 0) == Some(&Item::Bool(true))
    }

    fn integer(&self, key: &str) -> i32 {
        match self.item(key, 0) {
            Some(Item::Int(value) | Item::Choice(value)) => *value,
            _ => 0,
        }
    }

    /// The name that a choice has.
    pub fn choice(&self, key: &str) -> &'static str {
        let (Some(definition), number) = (definition(key), self.integer(key)) else { return "" };
        let name = definition.names.iter().find(|(_, own)| *own == number);

        name.map_or("", |(name, _)| *name)
    }

    /// Parts that want another filament get the one there is.
    fn keep_to_one_filament(&mut self) {
        for key in ["support_filament", "support_interface_filament", "wipe_tower_filament"] {
            self.replace(key, vec![Item::Int(self.integer(key).clamp(0, 1))]);
        }

        for key in [
            "outer_wall_filament_id",
            "inner_wall_filament_id",
            "sparse_infill_filament_id",
            "internal_solid_filament_id",
            "top_surface_filament_id",
            "bottom_surface_filament_id",
        ] {
            if !(0..=1).contains(&self.integer(key)) {
                self.replace(key, vec![Item::Int(0)]);
            }
        }
    }

    /// Settings that follow from others.
    fn settle(&mut self) {
        if self.is("spiral_mode") {
            for key in ["retract_when_changing_layer", "filament_retract_when_changing_layer"] {
                self.replace(key, vec![Item::Bool(false); self.count(key)]);
            }

            self.replace("wall_loops", vec![Item::Int(1)]);
            self.replace("alternate_extra_wall", vec![Item::Bool(false)]);
            self.replace("top_shell_layers", vec![Item::Int(0)]);
            self.replace("sparse_infill_density", vec![Item::Percent(0.0)]);
        }

        if let Some(Item::Number(resolution)) = self.item("resolution", 0) {
            self.replace("resolution", vec![Item::Number(resolution.max(0.001))]);
        }

        // With one filament there is nothing to clean the nozzle from.
        let is_needed = self.choice("timelapse_type") == "1" || self.is("enable_wrapping_detection");

        if self.is("enable_prime_tower") && is_needed {
            self.replace("independent_support_layer_height", vec![Item::Bool(false)]);
        } else {
            self.replace("enable_prime_tower", vec![Item::Bool(false)]);
        }

        if self.choice("seam_slope_type") != "none" {
            self.replace("has_scarf_joint_seam", vec![Item::Bool(true)]);
        }
    }

    /// Some settings have a value for each kind of extruder and nozzle. This takes those of the kind the printer has.
    fn choose_variants(&mut self) {
        let extruders = self.count("nozzle_diameter");
        let lists = || (0..extruders).filter_map(|index| Some((index, self.item("extruder_variant_list", index)?)));
        let mut kinds: Vec<(usize, &str)> = Vec::new();

        for (extruder, list) in lists() {
            let Item::Text(list) = list else { continue };
            kinds.extend(list.split(',').map(|kind| (extruder, kind)));
        }

        let own: Vec<String> = (0..extruders).map(|extruder| self.variant_of(extruder)).collect();
        let every: Vec<(i32, String)> = (1..).zip(own).collect();

        if extruders < 2 && kinds.iter().all(|(_, kind)| *kind == kinds[0].1) {
            // The filament may be for more kinds than the printer has.
            if self.count("filament_extruder_variant") > self.count("filament_diameter") {
                self.choose("", "filament_extruder_variant", &every[..1], 1, Definition::is_per_filament_variant);
            }

            return;
        }

        // Of a process that does not tell them apart, all kinds are alike.
        let of_process =
            (self.count("print_extruder_id") == 1 && self.count("print_extruder_variant") == 1).then(|| {
                let lists = (1..).zip(self.texts("extruder_variant_list"));
                let kinds = lists.flat_map(|(number, list)| list.split(',').map(move |kind| (number, kind.trim())));
                let kinds = kinds.filter(|(_, kind)| !kind.is_empty());

                kinds.map(|(number, kind)| (Item::Int(number), Item::Text(kind.to_owned()))).unzip()
            });

        let of_process: Option<(Vec<Item>, Vec<Item>)> = of_process.filter(|(ids, _): &(Vec<_>, Vec<_>)| ids.len() > 1);

        // First those that have two, as after the others the printer has only the variants that were chosen.
        self.choose(
            "printer_extruder_id",
            "printer_extruder_variant",
            &every,
            2,
            Definition::is_twice_per_printer_variant,
        );

        self.choose("printer_extruder_id", "printer_extruder_variant", &every, 1, Definition::is_per_printer_variant);

        if let Some((numbers, variants)) = of_process {
            self.replace("print_extruder_id", numbers);
            self.replace("print_extruder_variant", variants);
        }

        self.choose("print_extruder_id", "print_extruder_variant", &every, 1, Definition::is_per_process_variant);

        // The one filament is in the first extruder.
        self.choose("", "filament_extruder_variant", &every[..1], 1, Definition::is_per_filament_variant);
    }

    /// As it is called in lists of variants: “Direct Drive High Flow”.
    fn variant_of(&self, extruder: usize) -> String {
        let name = |key: &str| {
            let (Some(definition), Some(item)) = (definition(key), self.item(key, extruder)) else {
                return String::new();
            };

            item.to_text(definition)
        };

        format!("{} {}", name("extruder_type"), name("nozzle_volume_type"))
    }

    /// `numbers` has the extruder of each of the `variants`, if they are not all of the same.
    fn choose(
        &mut self,
        numbers: &str,
        variants: &str,
        wanted: &[(i32, String)],
        times: usize,
        is_one: fn(&Definition) -> bool,
    ) {
        let names: Vec<&str> = self.texts(variants).collect();
        let numbers = self.get(numbers).map(Value::items);

        let find = |(number, name): &(i32, String)| {
            let is_of = |index: usize| numbers.is_none_or(|all| all.get(index) == Some(&Item::Int(*number)));
            let is_wanted = |index: &usize| names[*index] == name && is_of(*index);

            (0..names.len()).find(is_wanted).unwrap_or(0)
        };

        let chosen: Vec<usize> = wanted.iter().map(find).collect();

        for definition in definitions().filter(|definition| is_one(definition)) {
            let Some(items) = self.get(definition.key).map(Value::items) else { continue };
            let places = chosen.iter().flat_map(|index| (0..times).map(move |time| index * times + time));
            let picked: Option<Vec<Item>> = places.map(|place| items.get(place).or(items.first()).cloned()).collect();

            if let Some(picked) = picked {
                self.put(definition, picked.into());
            }
        }
    }

    /// A filament may say how it wants to be retracted, whatever the printer says.
    fn override_printer(&mut self) {
        let is_cut_by_filament = self.integer("enable_long_retraction_when_cut") == 2;

        for definition in definitions().filter(|definition| definition.overrides_printer()) {
            let Some(own) = definition.key.strip_prefix("filament_").and_then(crate::definition) else { continue };
            let is_of_cut = matches!(own.key, "long_retractions_when_cut" | "retraction_distances_when_cut");
            let (Some(wanted), Some(usual)) = (self.get(definition.key), self.get(own.key)) else { continue };

            if is_of_cut && !is_cut_by_filament || wanted.items().is_empty() || usual.items().is_empty() {
                continue;
            }

            let first = &usual.items()[0];
            let items = wanted.items().iter().map(|item| if *item == Item::Nil { first } else { item });
            let items: Vec<Item> = items.cloned().collect();
            self.put(own, items.into());
        }
    }
}

/// What the G-code of a print is told besides the settings.
pub type Values = BTreeMap<String, Variable>;
