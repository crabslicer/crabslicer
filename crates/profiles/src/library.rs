// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: PresetBundle.cpp (parse_vendor_json, resolve_vendor_preset), Config.cpp
// (load_from_json), Preset.cpp

//! The presets of a maker of printers. A preset says only how it differs from another, which may do so too.

use std::collections::BTreeMap;

use serde_json::Value as Json;

use crate::ProfileError;
use crate::definitions::{Definition, Kind, definitions};
use crate::legacy::renamed;
use crate::text::{escape, leading_number, unescape_list};
use crate::value::{Item, Settings, Value};

/// A preset that can be chosen, with all of its settings.
#[derive(Clone, Debug)]
pub struct Preset {
    pub name: String,

    /// Of the filament, whoever made it. Empty for other presets.
    pub filament_id: String,
    pub settings: Settings,
}

impl Preset {
    /// What it is called without the printer it is for: “Generic PLA” of “Generic PLA @MyKlipper”.
    pub fn short_name(&self) -> &str {
        match self.name.split_once('@') {
            Some((name, _)) if !name.is_empty() => name.trim_end(),
            _ => &self.name,
        }
    }
}

#[derive(Clone, Debug)]
pub struct PrinterModel {
    pub name: String,

    /// The nozzles it comes with, as presets call them.
    pub variants: Vec<String>,
}

/// What others go on from. It cannot be chosen itself.
#[derive(Clone, Debug, Default)]
struct Bases {
    settings: BTreeMap<String, Settings>,
    filament_ids: BTreeMap<String, String>,

    /// What those that are there to be included say that is not usual.
    included: BTreeMap<String, Settings>,
}

#[derive(Clone, Debug, Default)]
pub struct Brand {
    pub name: String,
    pub models: Vec<PrinterModel>,
    pub processes: Vec<Preset>,
    pub filaments: Vec<Preset>,
    pub printers: Vec<Preset>,

    /// Of the filaments, for the filaments of other brands.
    bases: Bases,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PresetKind {
    Process,
    Filament,
    Printer,
}

impl PresetKind {
    fn has(self, definition: &Definition) -> bool {
        match self {
            Self::Process => definition.is_of_process(),
            Self::Filament => definition.is_of_filament(),
            Self::Printer => definition.is_of_printer(),
        }
    }

    /// What its presets are when they say nothing.
    fn usual(self) -> Settings {
        let mut settings = Settings::default();

        for definition in definitions().filter(|definition| self.has(definition)) {
            settings.put(definition, definition.usual.clone());
        }

        settings
    }
}

impl Brand {
    /// Presets of filaments that others go on from. It is a brand like any other, but has to be read first.
    pub const FILAMENT_LIBRARY: &str = "OrcaFilamentLibrary";

    /// Reads a brand whose files are all in one: a JSON object with the content of each by its path.
    pub fn read_packed(name: &str, library: Option<&Brand>, pack: &[u8]) -> Result<Self, ProfileError> {
        let pack: Json = serde_json::from_slice(pack).map_err(|error| ProfileError::new(name, error.to_string()))?;

        Self::read(name, library, &mut |path| pack.get(path).map(|file| file.to_string().into_bytes()))
    }

    /// Reads `<name>.json` and the files that it names, such as `<name>/machine/fdm_common.json`.
    pub fn read(
        name: &str,
        library: Option<&Brand>,
        read: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
    ) -> Result<Self, ProfileError> {
        let mut read = |path: &str| {
            let bytes = read(path).ok_or_else(|| ProfileError::new(path, "there is no such file"))?;
            // Some editors start a file with a mark of how its letters are written.
            let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);

            let json: Json =
                serde_json::from_slice(bytes).map_err(|error| ProfileError::new(path, error.to_string()))?;

            if json.is_object() { Ok(json) } else { Err(ProfileError::new(path, "it is not a list of settings")) }
        };

        let index = read(&format!("{name}.json"))?;

        let files = |list: &str| -> Vec<(String, String)> {
            let entries = index[list].as_array().into_iter().flatten();
            let entries = entries.filter_map(|entry| Some((entry["name"].as_str()?, entry["sub_path"].as_str()?)));

            entries.map(|(preset, path)| (preset.to_owned(), format!("{name}/{path}"))).collect()
        };

        let mut brand = Self { name: name.to_owned(), ..Self::default() };

        for (model, path) in files("machine_model_list") {
            let file = read(&path)?;
            let variants = unescape_list(file["nozzle_diameter"].as_str().unwrap_or_default());
            let variants = variants.ok_or_else(|| ProfileError::new(&path, "its nozzles are no list"))?;

            brand.models.push(PrinterModel { name: model, variants });
        }

        for (kind, list) in [
            (PresetKind::Process, "process_list"),
            (PresetKind::Filament, "filament_list"),
            (PresetKind::Printer, "machine_list"),
        ] {
            let mut bases = Bases::default();
            let usual = kind.usual();

            for (name, path) in files(list) {
                let mut file = File::read(&path, &read(&path)?)?;
                file.settle_name(name);

                if let Some(preset) = file.resolve(&path, kind, &usual, &mut bases, &brand, library)? {
                    match kind {
                        PresetKind::Process => brand.processes.push(preset),
                        PresetKind::Filament => brand.filaments.push(preset),
                        PresetKind::Printer => brand.printers.push(preset),
                    }
                }
            }

            if kind == PresetKind::Filament {
                brand.bases = bases;
            }
        }

        Ok(brand)
    }
}

impl Settings {
    /// Reads the settings of a project, `Metadata/project_settings.config` in its file. What it does not say is as usual.
    /// Gives the settings too that cannot be understood, and are as usual instead.
    pub fn read_project(json: &[u8]) -> Result<(Self, Vec<String>), ProfileError> {
        let place = "the settings of the project";
        let json: Json = serde_json::from_slice(json).map_err(|error| ProfileError::new(place, error.to_string()))?;
        let entries = json.as_object().ok_or_else(|| ProfileError::new(place, "they are not a list of settings"))?;
        let mut file = File::default();
        let mut unknown = Vec::new();

        for (key, value) in entries {
            if file.read_setting(key, value).is_err() {
                unknown.push(key.clone());
            }
        }

        if file.settle_thumbnails().is_err() {
            file.settings.0.remove("thumbnails");
            unknown.push("thumbnails".to_owned());
        }

        let mut settings = Self::default();

        for definition in definitions() {
            settings.put(definition, definition.usual.clone());
        }

        settings.apply(&file.settings);

        Ok((settings, unknown))
    }
}

/// A preset as its file has it.
#[derive(Default)]
struct File {
    name: String,
    parent: Option<String>,

    /// Whose own settings it takes too, where a later one goes before an earlier one.
    includes: Vec<String>,
    filament_id: String,
    can_be_chosen: Option<bool>,
    settings: Settings,
}

impl File {
    fn read(path: &str, json: &Json) -> Result<Self, ProfileError> {
        let mut file = Self::default();
        let wrong = |key: &str, problem: &str| ProfileError::new(path, format!("{key} {problem}"));

        for (key, value) in json.as_object().into_iter().flatten() {
            let word = || value.as_str().map(str::to_owned).ok_or_else(|| wrong(key, "is not text"));

            match key.to_ascii_lowercase().as_str() {
                "name" => file.name = word()?,
                "inherits" => file.parent = Some(word()?),
                "filament_id" => file.filament_id = word()?,
                "instantiation" => {
                    file.can_be_chosen = Some(word()?).filter(|word| !word.is_empty()).map(|word| word != "false")
                }
                "include" => {
                    let names = value.as_array().map_or(std::slice::from_ref(value), Vec::as_slice);
                    file.includes = names.iter().filter_map(|name| name.as_str().map(str::to_owned)).collect();
                }
                "version" | "is_custom_defined" | "url" | "type" | "setting_id" | "from" | "description"
                | "renamed_from" => (),
                _ => file.read_setting(key, value).map_err(|error| wrong(key, &error.problem))?,
            }
        }

        file.settle_thumbnails().map_err(|error| wrong("thumbnails", &error))?;

        Ok(file)
    }

    fn read_setting(&mut self, key: &str, value: &Json) -> Result<(), ProfileError> {
        let text = match value {
            Json::String(text) => text.clone(),
            Json::Array(items) => {
                let Some((definition, _)) = renamed(key, "") else { return Ok(()) };

                joined(items, definition).ok_or_else(|| ProfileError::new(key, "is not a list of text"))?
            }
            // Nothing else is a setting.
            _ => return Ok(()),
        };

        self.settings.set(key, &text)?;

        self.add_what_else_it_meant(key, &text)
    }

    /// G-code for others to include does not always say that it is no more than that, or what it is called. Then its
    /// name is that in the list of files.
    fn settle_name(&mut self, listed: String) {
        if self.can_be_chosen.is_none() && (self.name.is_empty() || self.name.contains("gcode")) {
            self.can_be_chosen = Some(false);

            if self.name.is_empty() {
                self.name = listed;
            }
        }
    }

    /// Two old values each stand for two settings now.
    fn add_what_else_it_meant(&mut self, key: &str, text: &str) -> Result<(), ProfileError> {
        match (key, text) {
            ("support_type", "hybrid(auto)") => self.settings.set("support_style", "tree_hybrid"),
            ("wall_infill_order", "infill/outer wall/inner wall" | "infill/inner wall/outer wall") => {
                self.settings.set("is_infill_first", "1")
            }
            _ => Ok(()),
        }
    }

    /// Names the kind of image with each size.
    fn settle_thumbnails(&mut self) -> Result<(), String> {
        if !self.settings.contains("thumbnails") {
            return Ok(());
        }

        let Some(format) = crate::definition("thumbnails_format") else { return Ok(()) };
        let own = self.settings.item("thumbnails_format", 0).map(|item| item.to_text(format));
        let usual = own.unwrap_or_else(|| "PNG".to_owned());
        let sizes = self.settings.text("thumbnails").trim_end_matches(',').to_owned();
        let mut settled = Vec::new();

        for size in sizes.split(',').filter(|size| !size.trim().is_empty()) {
            let (width, rest) = size.split_once('x').ok_or("have no width and height")?;
            let mut parts = rest.split('/');

            let side = |text: &str| {
                let side = leading_number(text).map(|(side, _)| side);

                side.filter(|side| *side > 0.0 && *side < 1000.0).ok_or("are too small or too large")
            };

            let (width, height) = (side(width)?, side(parts.next().unwrap_or_default())?);
            let kind = parts.next().filter(|kind| !kind.is_empty()).unwrap_or(&usual).to_ascii_uppercase();

            if !format.names.iter().any(|(name, _)| *name == kind) {
                return Err(format!("cannot be {kind}"));
            }

            let number = crabslicer_gcode::general;
            settled.push(format!("{}x{}/{kind}", number(width), number(height)));
        }

        if !settled.is_empty() {
            self.settings.set("thumbnails", &settled.join(", ")).map_err(|error| error.problem)?;
        }

        Ok(())
    }

    /// Fills in what its parent has. `None` for one that only others go on from.
    fn resolve(
        self,
        path: &str,
        kind: PresetKind,
        usual: &Settings,
        bases: &mut Bases,
        brand: &Brand,
        library: Option<&Brand>,
    ) -> Result<Option<Preset>, ProfileError> {
        let is_filament = kind == PresetKind::Filament;
        let shared = library.map(|library| &library.bases);
        let mut filament_id = self.filament_id;

        let parent = match &self.parent {
            None => usual,
            Some(parent) => {
                let find = |bases: &Bases| bases.filament_ids.get(parent).filter(|id| !id.is_empty()).cloned();

                if is_filament && filament_id.is_empty() {
                    filament_id = find(bases).or_else(|| shared.and_then(find)).unwrap_or_default();
                }

                let settings = bases.settings.get(parent).or_else(|| shared?.settings.get(parent));

                settings
                    .ok_or_else(|| ProfileError::new(path, format!("it goes on from “{parent}”, which is unknown")))?
            }
        };

        let mut settings = parent.clone();

        // One that is not there says nothing.
        for included in self.includes.iter().filter_map(|name| bases.included.get(name)) {
            settings.apply(included);
        }

        settings.apply(&self.settings);

        let can_be_chosen = self.can_be_chosen.unwrap_or(true);

        // Before its lists get as long as its variants ask for, or what fills them would replace what others have.
        if !can_be_chosen {
            let mut included = settings.clone();
            included.0.retain(|key, value| usual.get(key).is_some_and(|usual| *usual != **value));
            bases.included.entry(self.name.clone()).or_insert(included);
        }

        fill_lists(&mut settings, parent);
        // Its own kind of settings is all that a preset can have.
        settings.0.retain(|key, _| parent.contains(key));

        // “Template” has presets to start new ones from.
        if !can_be_chosen && brand.name != "Template" {
            if is_filament && !filament_id.is_empty() {
                bases.filament_ids.entry(self.name.clone()).or_insert(filament_id);
            }

            bases.settings.entry(self.name).or_insert(settings);

            return Ok(None);
        }

        normalize(&mut settings);

        if kind == PresetKind::Printer {
            let (model, variant) = (settings.text("printer_model"), settings.text("printer_variant"));

            let is_known =
                |known: &PrinterModel| known.name == model && known.variants.iter().any(|own| own == variant);

            if !brand.models.iter().any(is_known) {
                return Err(ProfileError::new(path, format!("there is no printer “{model}” with nozzle “{variant}”")));
            }
        }

        if is_filament && filament_id.is_empty() && brand.name != "Template" {
            return Err(ProfileError::new(path, "it has no filament_id"));
        }

        let presets = match kind {
            PresetKind::Process => &brand.processes,
            PresetKind::Filament => &brand.filaments,
            PresetKind::Printer => &brand.printers,
        };

        if presets.iter().any(|preset| preset.name == self.name) {
            return Err(ProfileError::new(path, format!("there are two presets “{}”", self.name)));
        }

        if is_filament {
            bases.filament_ids.entry(self.name.clone()).or_insert_with(|| filament_id.clone());
        }

        // A preset that can be chosen can be gone on from too.
        bases.settings.entry(self.name.clone()).or_insert_with(|| settings.clone());

        Ok(Some(Preset { name: self.name, filament_id, settings }))
    }
}

/// A list as one text, as in files of settings.
fn joined(items: &[Json], definition: &Definition) -> Option<String> {
    let mut parts = Vec::new();

    for item in items {
        match item {
            Json::Array(items) => parts.push(joined(items, definition)?),
            Json::String(text) if definition.kind == Kind::Text && definition.is_list => {
                parts.push(format!("\"{}\"", escape(text)));
            }
            Json::String(text) => parts.push(text.clone()),
            _ => return None,
        }
    }

    Some(parts.join(match definition.kind {
        Kind::Text if definition.is_list => ";",
        Kind::PointGroup => "#",
        _ => ",",
    }))
}

/// Gives every list as many values as there are variants of the process, the filament or the printer.
fn fill_lists(settings: &mut Settings, parent: &Settings) {
    let count = |key: &str, usual: usize| if settings.contains(key) { settings.count(key) } else { usual };
    let process = count("print_extruder_variant", 1);
    let filament = count("filament_extruder_variant", 1);
    let printer = count("printer_extruder_variant", count("nozzle_diameter", 1));

    let keys: Vec<&'static str> = settings.0.keys().copied().collect();

    for definition in keys.into_iter().filter_map(crate::definition) {
        let count = if definition.is_per_process_variant() {
            process
        } else if definition.is_per_filament_variant() {
            filament
        } else if definition.is_per_printer_variant() {
            printer
        } else if definition.is_twice_per_printer_variant() {
            printer * 2
        } else {
            continue;
        };

        let is_unset = settings.get(definition.key).is_some_and(Value::is_nil) && !definition.overrides_printer();

        if is_unset && let Some(value) = parent.get(definition.key) {
            settings.put(definition, value.clone());
        }

        settings.resize(definition.key, count);
    }
}

/// Gives the lists of each extruder, or of each filament, as many values as there are of them.
fn normalize(settings: &mut Settings) {
    let is_shared = settings.item("single_extruder_multi_material", 0).is_none_or(|item| *item == Item::Bool(true));
    let mut filaments = 1;

    if !is_shared && settings.contains("nozzle_diameter") {
        filaments = settings.count("nozzle_diameter");
        set_extruders(settings, filaments);
    } else if is_shared && settings.contains("filament_diameter") {
        filaments = settings.count("filament_diameter");

        for definition in definitions().filter(|definition| definition.is_per_filament()) {
            if definition.key != "default_filament_profile" && !definition.is_per_filament_variant() {
                settings.resize(definition.key, filaments);
            }
        }
    }

    if settings.contains("filament_diameter") {
        for definition in definitions().filter(|definition| definition.is_of_filament() && definition.is_list) {
            let is_own = matches!(definition.key, "compatible_prints" | "compatible_printers")
                || definition.key.starts_with("filament_dev_");

            if !is_own && !definition.is_per_filament_variant() {
                settings.resize(definition.key, filaments);
            }
        }
    }
}

fn set_extruders(settings: &mut Settings, count: usize) {
    if !settings.contains("extruder_variant_list")
        && let Some(definition) = crate::definition("extruder_variant_list")
    {
        settings.put(definition, Item::Text("Direct Drive Standard".to_owned()).into());
    }

    settings.resize("extruder_variant_list", count);

    let lists: Vec<String> = settings.texts("extruder_variant_list").map(str::to_owned).collect();
    let (mut numbers, mut variants) = (Vec::new(), Vec::new());

    for (number, list) in (1..).zip(&lists) {
        // Commas beside each other are as one.
        let parts = list.split(',').enumerate().filter(|(index, part)| *index == 0 || !part.is_empty());

        for (_, variant) in parts {
            numbers.push(Item::Int(number));
            variants.push(Item::Text(variant.to_owned()));
        }
    }

    for (key, items) in [("printer_extruder_id", numbers), ("printer_extruder_variant", variants)] {
        if let Some(definition) = crate::definition(key) {
            settings.put(definition, items.into());
        }
    }

    let printer = settings.count("printer_extruder_variant");

    let is_one = |definition: &&Definition| definition.is_per_extruder() || definition.is_twice_per_printer_variant();

    for definition in definitions().filter(is_one) {
        let count = match definition {
            _ if definition.key == "default_filament_profile" => continue,
            _ if definition.is_per_printer_variant() => printer,
            _ if definition.is_twice_per_printer_variant() => printer * 2,
            _ => count,
        };

        settings.resize(definition.key, count);
    }
}
