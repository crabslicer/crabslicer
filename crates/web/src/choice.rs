// SPDX-License-Identifier: AGPL-3.0-only

//! Which printer, quality and filament a print is for.

use crabslicer_profiles::{Brand, Plan, Preset, ProfileError};
use wasm_bindgen::prelude::*;

/// What most people have, in millimetres.
const USUAL_NOZZLE: f64 = 0.4;

/// For printers that say of none that it is usual.
const PLAIN_FILAMENT: &str = "Generic PLA";

/// The profiles of one brand of printers, with those of filaments that all brands share.
#[wasm_bindgen]
pub struct Profiles {
    library: Brand,
    brand: Brand,
}

#[wasm_bindgen]
impl Profiles {
    /// `library` has the files of `OrcaFilamentLibrary` by their paths, as JSON.
    #[wasm_bindgen(constructor)]
    pub fn new(library: &[u8]) -> Result<Profiles, String> {
        let library = Brand::read_packed(Brand::FILAMENT_LIBRARY, None, library).map_err(|error| error.to_string())?;

        Ok(Profiles { library, brand: Brand::default() })
    }

    /// Goes on with another brand. `name` is that of its first file, without the ending.
    pub fn open(&mut self, name: &str, files: &[u8]) -> Result<(), String> {
        self.brand = Brand::read_packed(name, Some(&self.library), files).map_err(|error| error.to_string())?;

        Ok(())
    }

    /// Everything that goes with the choice. What the brand does not have, or goes with nothing else, is replaced by
    /// what is usual.
    pub fn choose(&self, printer: &str, process: &str, filament: &str) -> Result<Choices, String> {
        let can_print = |printer: &&Preset| self.brand.processes_for(printer).next().is_some();
        let printers: Vec<&Preset> = self.brand.printers.iter().filter(can_print).collect();
        let is_usual = |preset: &&&Preset| preset.settings.number("nozzle_diameter", 0) == USUAL_NOZZLE;
        let usual = printers.iter().find(is_usual).map_or("", |preset| &preset.name);
        let printer =
            pick(&printers, &[printer, usual]).ok_or("this brand has no printers with profiles for how to print")?;

        let processes: Vec<&Preset> = self.brand.processes_for(printer).collect();
        let half = printer.settings.number("nozzle_diameter", 0) / 2.0;
        let from_half = |preset: &&&Preset| (preset.settings.number("layer_height", 0) - half).abs();
        let middle = processes.iter().min_by(|a, b| from_half(a).total_cmp(&from_half(b)));
        let usual = printer.settings.text("default_print_profile");
        let process = pick(&processes, &[process, usual, middle.map_or("", |preset| &preset.name)])
            .ok_or("this printer has no profiles for how to print")?;

        let filaments = self.brand.filaments_for(printer, Some(&self.library));
        let filaments: Vec<&Preset> = filaments.filter(|filament| filament.is_for_process(process)).collect();
        let usual = printer.settings.texts("default_filament_profile").next().unwrap_or_default();
        let plain = filaments.iter().find(|preset| preset.short_name() == PLAIN_FILAMENT);
        let filament = pick(&filaments, &[filament, usual, plain.map_or("", |preset| &preset.name)])
            .ok_or("this printer has no profiles of filaments")?;

        Ok(Choices {
            printers: names(&printers),
            processes: names(&processes),
            filaments: names(&filaments),
            chosen: [printer, process, filament].map(Preset::clone),
        })
    }
}

/// The first of the wanted ones that is there, or else just the first.
fn pick<'a>(presets: &[&'a Preset], wanted: &[&str]) -> Option<&'a Preset> {
    let named = |name: &&str| presets.iter().find(|preset| preset.name == *name);

    wanted.iter().find_map(named).or(presets.first()).copied()
}

fn names(presets: &[&Preset]) -> Vec<String> {
    presets.iter().map(|preset| preset.name.clone()).collect()
}

#[wasm_bindgen]
pub struct Choices {
    printers: Vec<String>,
    processes: Vec<String>,
    filaments: Vec<String>,
    chosen: [Preset; 3],
}

#[wasm_bindgen]
impl Choices {
    pub fn printers(&self) -> Vec<String> {
        self.printers.clone()
    }

    /// How fine and how fast to print.
    pub fn processes(&self) -> Vec<String> {
        self.processes.clone()
    }

    pub fn filaments(&self) -> Vec<String> {
        self.filaments.clone()
    }

    /// The names of the printer, the process and the filament.
    pub fn chosen(&self) -> Vec<String> {
        self.chosen.iter().map(|preset| preset.name.clone()).collect()
    }

    pub fn settings(&self) -> Result<PrintSettings, String> {
        let [printer, process, filament] = &self.chosen;
        let plan = Plan::new(printer, process, filament).map_err(in_words)?;

        Ok(PrintSettings { plan, names: self.chosen() })
    }
}

/// How to print a model.
#[wasm_bindgen]
pub struct PrintSettings {
    pub(crate) plan: Plan,
    pub(crate) names: Vec<String>,
}

#[wasm_bindgen]
impl PrintSettings {
    /// What is not done as the profile says, each in a sentence.
    pub fn changes(&self) -> Vec<String> {
        self.plan.changes.iter().map(|&change| change.to_owned()).collect()
    }

    /// In millimetres.
    pub fn layer_height(&self) -> f64 {
        self.plan.infill.layer_height
    }

    /// In millimetres.
    pub fn first_layer_height(&self) -> f64 {
        self.plan.infill.first_layer_height
    }

    /// In degrees Celsius.
    pub fn nozzle_temperature(&self) -> u32 {
        self.plan.gcode.temperatures.nozzle
    }

    /// In degrees Celsius.
    pub fn bed_temperature(&self) -> u32 {
        self.plan.gcode.temperatures.bed
    }

    /// What runs on the printer, as profiles call it.
    pub fn firmware(&self) -> String {
        self.plan.settings.choice("gcode_flavor").to_owned()
    }
}

/// Where in the profile it is says nothing to somebody who has only chosen a printer.
pub(crate) fn in_words(error: ProfileError) -> String {
    error.problem
}
