// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: bbs_3mf.cpp (_handle_start_config_object, _handle_start_config_volume,
// _handle_start_config_metadata, _handle_end_config_plater, _handle_end_config_plater_instance,
// _extract_brim_ear_points_from_archive), Model.cpp (ModelVolume::type_from_string).

//! What OrcaSlicer's own files in a project say: the parts of each object, the plates, and the brim ears.

use std::collections::{BTreeMap, HashMap};
use std::io::Read;

use crate::xml::{Step, float, int, leading, walk};
use crate::zip::Archive;
use crate::{BrimEar, PartKind, Plate, Result, SeamKind, error};

const MODEL_SETTINGS: &str = "Metadata/model_settings.config";
const PROJECT_SETTINGS: &str = "Metadata/project_settings.config";
const BRIM_EARS: &str = "Metadata/brim_ear_points.txt";

/// Each key with its value.
pub type Texts = Vec<(String, String)>;

#[derive(Default)]
pub struct ObjectSettings {
    pub texts: Texts,
    pub parts: Vec<PartSettings>,

    /// Whether it is not put down on the bed, if that is said.
    pub keeps_height: Option<bool>,
}

pub struct PartSettings {
    /// The number of its mesh.
    pub id: i32,
    pub kind: PartKind,
    pub texts: Texts,
}

#[derive(Default)]
pub struct ModelSettings {
    pub objects: HashMap<i32, ObjectSettings>,

    /// By their numbers, which start at one.
    pub plates: BTreeMap<i32, Plate>,
}

impl ModelSettings {
    pub fn read(archive: &Archive) -> Result<Self> {
        let mut settings = Self::default();

        if !archive.contains(MODEL_SETTINGS) {
            return Ok(settings);
        }

        let mut object = None;
        let mut part: Option<PartSettings> = None;
        let mut plate: Option<(i32, Plate)> = None;
        let mut copy = (-1, -1);

        walk(archive, MODEL_SETTINGS, |step| {
            let tag = match step {
                Step::Open(tag) => tag,
                Step::Close("object") => {
                    object = None;

                    return Ok(());
                }
                Step::Close("part" | "volume") => {
                    if let (Some(part), Some(id)) = (part.take(), object)
                        && let Some(object) = settings.objects.get_mut(&id)
                    {
                        object.parts.push(part);
                    }

                    return Ok(());
                }
                Step::Close("plate") => {
                    if let Some((number, plate)) = plate.take() {
                        settings.plates.entry(number).or_insert(plate);
                    }

                    return Ok(());
                }
                Step::Close("model_instance") => {
                    let (id, index) = std::mem::replace(&mut copy, (-1, -1));

                    if let (Some((_, plate)), Ok(index)) = (&mut plate, usize::try_from(index))
                        && id != -1
                    {
                        plate.copies.push((id, index));
                    }

                    return Ok(());
                }
                _ => return Ok(()),
            };

            match tag.name {
                "object" => {
                    let id = tag.int("id");

                    let keeps_height = tag.get("auto_drop").map(|text| int(text) == 0);
                    let own = ObjectSettings { keeps_height, ..ObjectSettings::default() };

                    if settings.objects.insert(id, own).is_some() {
                        return error("the settings of an object are there twice");
                    }

                    object = Some(id);
                }
                "part" | "volume" => {
                    let id = tag.int("id");
                    part = Some(PartSettings { id, kind: PartKind::read(tag.text("subtype")), texts: Vec::new() });
                }
                "plate" => plate = Some((0, Plate::default())),
                "metadata" => {
                    let (key, value) = (tag.text("key"), tag.text("value"));

                    if let Some((number, plate)) = &mut plate {
                        match key {
                            "plater_id" => *number = int(value),
                            "plater_name" => plate.name = value.to_owned(),
                            "object_id" => copy.0 = int(value),
                            "instance_id" => copy.1 = int(value),
                            _ => plate.settings.extend(plate_setting(key, value)),
                        }
                    } else if let (false, Some(id)) = (key.is_empty(), object) {
                        let own = part.as_mut().map(|part| &mut part.texts);
                        let texts = own.or_else(|| settings.objects.get_mut(&id).map(|object| &mut object.texts));

                        if let Some(texts) = texts {
                            texts.push((key.to_owned(), value.to_owned()));
                        }
                    }
                }
                _ => (),
            }

            Ok(())
        })?;

        Ok(settings)
    }
}

/// Some are called otherwise on a plate. What is left out here depends on there being several filaments or print heads.
fn plate_setting(key: &str, value: &str) -> Option<(String, String)> {
    const BEDS: [&str; 7] = [
        "Cool Plate",
        "Default Plate",
        "Engineering Plate",
        "High Temp Plate",
        "Supertack Plate",
        "Textured Cool Plate",
        "Textured PEI Plate",
    ];

    let is_angle = || leading(value).parse().is_ok_and(|angle: f64| (-180.0..=180.0).contains(&angle));

    let (key, value) = match key {
        "bed_type" if value == "SuperTack Plate" => ("curr_bed_type", "Supertack Plate"),
        "bed_type" => ("curr_bed_type", if BEDS.contains(&value) { value } else { BEDS[0] }),
        "print_sequence" => (key, if value == "by object" { value } else { "by layer" }),
        "spiral_mode" => (key, if value.trim_start().starts_with("true") { "1" } else { "0" }),
        "skirt_start_angle" if is_angle() => (key, leading(value)),
        _ => return None,
    };

    Some((key.to_owned(), value.to_owned()))
}

/// The settings of the printer, the process and the filaments, as JSON.
pub fn project_settings(archive: &Archive) -> Result<Option<Vec<u8>>> {
    archive.contains(PROJECT_SETTINGS).then(|| bytes(archive, PROJECT_SETTINGS)).transpose()
}

/// By the number of the object, in the order of the bed, counted from one.
pub fn brim_ears(archive: &Archive) -> Result<HashMap<usize, Vec<BrimEar>>> {
    let mut ears = HashMap::new();

    if !archive.contains(BRIM_EARS) {
        return Ok(ears);
    }

    let text = bytes(archive, BRIM_EARS)?;
    let text = String::from_utf8_lossy(&text);

    for line in text.lines() {
        if let Some((_, version)) = line.split_once("brim_points_format_version=") {
            if int(version) != 0 {
                return Ok(ears);
            }

            continue;
        }

        let Some((object, points)) = line.split_once('|') else { continue };
        let number = object.split_once('=').map_or(0, |(_, number)| int(number));
        let numbers: Vec<f32> = points.split(' ').map(|number| float(number) as f32).collect();

        let found: Vec<BrimEar> = numbers
            .as_chunks()
            .0
            .iter()
            .filter(|numbers| numbers.iter().all(|number| number.is_finite()))
            .map(|&[x, y, z, radius]| BrimEar { at: [x, y, z], radius })
            .collect();

        if let Some(number) = usize::try_from(number).ok().filter(|number| *number > 0 && !found.is_empty()) {
            ears.entry(number).or_insert(found);
        }
    }

    Ok(ears)
}

fn bytes(archive: &Archive, path: &str) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();

    match archive.read(path)?.read_to_end(&mut bytes) {
        Ok(_) => Ok(bytes),
        Err(problem) => error(format!("{path} is damaged: {problem}")),
    }
}

impl PartKind {
    pub(crate) fn read(name: &str) -> Self {
        match name {
            "negative_part" => Self::Negative,
            "modifier_part" => Self::Modifier,
            "support_enforcer" => Self::SupportWanted,
            "support_blocker" => Self::SupportBlocked,
            _ => SeamKind::read(name).map_or(Self::Model, Self::Seam),
        }
    }
}

impl SeamKind {
    pub(crate) fn read(name: &str) -> Option<Self> {
        Some(match name {
            "precise_seam_center" => Self::Center,
            "precise_seam_left" => Self::Left,
            "precise_seam_right" => Self::Right,
            "precise_seam_enforced" => Self::Wanted,
            "precise_seam_blocked" => Self::Blocked,
            "precise_seam_neutral" => Self::Neutral,
            _ => return None,
        })
    }
}
