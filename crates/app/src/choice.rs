// SPDX-License-Identifier: AGPL-3.0-only

//! Which printer, process and filament a print is for.

use crabslicer_profiles::{Brand, Plan, Preset, ProfileError};

/// What most people have, in millimetres.
const USUAL_NOZZLE: f64 = 0.4;

/// For printers that say of none that it is usual.
const PLAIN_FILAMENT: &str = "Generic PLA";

/// For when there are no profiles of OrcaSlicer, and until they are there.
const GENERIC: &[u8] = include_bytes!("generic.json");

/// The name of each preset that is wanted. The process says how fine and how fast to print.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choice {
    pub printer: String,
    pub process: String,
    pub filament: String,
}

/// The profiles of one brand of printers, with those of filaments that all brands share.
pub struct Profiles {
    library: Option<Brand>,
    brand: Brand,
}

impl Profiles {
    pub const GENERIC: &str = "Generic";

    pub fn generic() -> Self {
        let brand = Brand::read_packed(Self::GENERIC, None, GENERIC);
        Self { library: None, brand: brand.expect("these profiles are part of the program") }
    }

    /// `files` has the files of `OrcaFilamentLibrary` by their paths, as JSON.
    pub fn open_library(&mut self, files: &[u8]) -> Result<(), String> {
        let library = Brand::read_packed(Brand::FILAMENT_LIBRARY, None, files).map_err(|error| error.to_string())?;
        self.library = Some(library);

        Ok(())
    }

    /// Goes on with another brand. `name` is that of its first file, without the ending.
    pub fn open(&mut self, name: &str, files: &[u8]) -> Result<(), String> {
        self.brand = Brand::read_packed(name, self.library.as_ref(), files).map_err(|error| error.to_string())?;
        Ok(())
    }

    /// The names of the printers that can be chosen.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn printers(&self) -> Vec<String> {
        let can_print = |printer: &&Preset| self.brand.processes_for(printer).next().is_some();

        names(&self.brand.printers.iter().filter(can_print).collect::<Vec<_>>())
    }

    /// The lowest and the highest corner of a printer's bed, in millimetres.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn bed(&self, printer: &str) -> Option<[[f32; 2]; 2]> {
        let (low, high) = self.brand.printers.iter().find(|preset| preset.name == printer)?.settings.bed();
        let bed = [low, high].map(|corner| corner.map(|value| value as f32));

        (0..2).all(|axis| bed[1][axis] > bed[0][axis]).then_some(bed)
    }

    /// Everything that goes with the choice. What the brand does not have, or goes with nothing else, is replaced by
    /// what is usual.
    pub fn choose(&self, wanted: &Choice) -> Result<Choices, String> {
        let can_print = |printer: &&Preset| self.brand.processes_for(printer).next().is_some();
        let printers: Vec<&Preset> = self.brand.printers.iter().filter(can_print).collect();
        let is_usual = |preset: &&&Preset| preset.settings.number("nozzle_diameter", 0) == USUAL_NOZZLE;
        let usual = printers.iter().find(is_usual).map_or("", |preset| &preset.name);

        let printer = pick(&printers, &[&wanted.printer, usual])
            .ok_or("this brand has no printers with profiles for how to print")?;

        let processes: Vec<&Preset> = self.brand.processes_for(printer).collect();
        let half = printer.settings.number("nozzle_diameter", 0) / 2.0;
        let from_half = |preset: &&&Preset| (preset.settings.number("layer_height", 0) - half).abs();
        let middle = processes.iter().min_by(|a, b| from_half(a).total_cmp(&from_half(b)));
        let usual = printer.settings.text("default_print_profile");

        let process = pick(&processes, &[&wanted.process, usual, middle.map_or("", |preset| &preset.name)])
            .ok_or("this printer has no profiles for how to print")?;

        let filaments = self.brand.filaments_for(printer, self.library.as_ref());
        let filaments: Vec<&Preset> = filaments.filter(|filament| filament.is_for_process(process)).collect();
        let usual = printer.settings.texts("default_filament_profile").next().unwrap_or_default();
        let plain = filaments.iter().find(|preset| preset.short_name() == PLAIN_FILAMENT);

        let filament = pick(&filaments, &[&wanted.filament, usual, plain.map_or("", |preset| &preset.name)])
            .ok_or("this printer has no profiles of filaments")?;

        Ok(Choices {
            printers: names(&printers),
            processes: names(&processes),
            filaments: names(&filaments),
            chosen: Choice {
                printer: printer.name.clone(),
                process: process.name.clone(),
                filament: filament.name.clone(),
            },
            plan: Plan::new(printer, process, filament).map_err(in_words),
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

/// What can be chosen, and what is.
pub struct Choices {
    pub printers: Vec<String>,
    pub processes: Vec<String>,
    pub filaments: Vec<String>,
    pub chosen: Choice,

    /// Not every printer can be printed with.
    pub plan: Result<Plan, String>,
}

/// Where in the profile it is says nothing to somebody who has only chosen a printer.
pub fn in_words(error: ProfileError) -> String {
    error.problem
}

/// Whether all the words searched for are in the name, in any order.
pub fn matches(name: &str, search: &str) -> bool {
    let name = name.to_lowercase();
    search.to_lowercase().split_whitespace().all(|word| name.contains(word))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn example() -> Choices {
        let mut profiles = Profiles::generic();
        profiles.open_library(br#"{"OrcaFilamentLibrary.json": {"name": "Library"}}"#).unwrap();
        profiles.open("Example", include_bytes!("../../../tests/data/profiles.json")).unwrap();

        profiles.choose(&Choice { process: "0.20mm Standard @Example".into(), ..Choice::default() }).unwrap()
    }

    #[test]
    fn offers_what_goes_with_the_printer() {
        let mut profiles = Profiles::generic();
        profiles.open("Example", include_bytes!("../../../tests/data/profiles.json")).unwrap();

        let wanted =
            Choice { printer: "nothing like this".into(), process: "0.12mm Fine @Example".into(), ..example().chosen };

        let choices = profiles.choose(&wanted).unwrap();
        let plan = choices.plan.unwrap();

        assert_eq!(choices.printers, ["Example 0.4 nozzle"]);
        assert_eq!(choices.processes.len(), 2);
        assert_eq!(choices.filaments, ["Example PLA"]);
        assert_eq!(choices.chosen, Choice { printer: "Example 0.4 nozzle".into(), ..wanted });
        assert_eq!((plan.infill.layer_height, plan.infill.first_layer_height), (0.12, 0.2));

        // Unless told otherwise, what the printer says is usual, which asks for supports.
        let usual = profiles.choose(&Choice::default()).unwrap();

        assert_eq!(usual.chosen.process, "0.20mm Standard @Example");
        assert!(!usual.plan.unwrap().changes.is_empty());
    }

    #[test]
    fn the_generic_printers_need_no_changes() {
        let profiles = Profiles::generic();
        let choices = profiles.choose(&Choice::default()).unwrap();

        assert_eq!((choices.printers.len(), choices.processes.len(), choices.filaments.len()), (3, 3, 2));

        for printer in choices.printers {
            let plan = profiles.choose(&Choice { printer, ..Choice::default() }).unwrap().plan.unwrap();

            assert_eq!(plan.changes, <[&str; 0]>::default());
            assert_eq!((plan.infill.layer_height, plan.gcode.temperatures.nozzle), (0.2, 210));
        }
    }

    #[test]
    fn says_what_is_wrong() {
        let mut profiles = Profiles::generic();

        assert!(profiles.open_library(b"hello").is_err());
        assert!(profiles.open("Other", b"{}").is_err());

        profiles.open("Empty", br#"{"Empty.json": {}}"#).unwrap();

        assert!(profiles.choose(&Choice::default()).is_err());
    }

    #[test]
    fn settings_survive_as_text() {
        let settings = example().plan.unwrap().settings;

        assert_eq!(crabslicer_profiles::Settings::from_texts(&settings.to_texts()), settings);
    }

    #[test]
    fn a_name_is_found_by_some_of_its_words() {
        let name = "Creality Ender-3 V2 0.4 nozzle";

        assert!(["", " ", "ender", "0.4 ENDER", "v2 creal"].iter().all(|search| matches(name, search)));
        assert!(!matches(name, "ender 0.6"));
    }
}
