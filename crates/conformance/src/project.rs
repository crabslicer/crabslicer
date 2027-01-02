// SPDX-License-Identifier: AGPL-3.0-only

//! 3MF files: every number that OrcaSlicer's own reader finds in one.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;
use std::process::Command;

use crabslicer_profiles::{Settings, definition};
use crabslicer_project::{Bed, PartKind, Project, combined};

use crate::Failure;

/// `reference` is made from `reference/project.cpp`.
pub fn compare(reference: &Path, files: &[&str]) -> Result<bool, Failure> {
    let mut different = 0;
    let mut refused = 0;

    for file in files {
        let output = Command::new(reference).args(["read", file]).output()?;
        let original = String::from_utf8_lossy(&output.stdout).into_owned();

        if !output.status.success() {
            return Err(format!("the reference stopped at {file}").into());
        }

        let ours = match Project::read(&std::fs::read(file)?) {
            Ok(project) => listed(&project)?,
            Err(_) => "error\n".to_owned(),
        };

        // Another program's objects are split into one for each copy, in an order of its own.
        let (mut ours, mut original): (Vec<&str>, Vec<&str>) = (ours.lines().collect(), original.lines().collect());
        ours.sort_unstable();
        original.sort_unstable();
        refused += usize::from(original == ["error"]);

        if ours != original {
            different += 1;
            println!("{file} differs:");
            let only = |of: &[&str], other: &[&str]| -> Vec<String> {
                let lines = of.iter().filter(|line| !other.contains(line)).take(3);

                lines.map(|line| line.chars().take(60_000).collect()).collect()
            };

            for (name, lines) in [("port", only(&ours, &original)), ("original", only(&original, &ours))] {
                for line in lines {
                    println!("  {name}: {line}");
                }
            }
        }
    }

    println!("{} files, {different} differ, {refused} are refused by both or one", files.len());

    Ok(different == 0)
}

/// As the reference writes it.
fn listed(project: &Project) -> Result<String, Failure> {
    let mut text = String::new();

    for object in &project.objects {
        for copy in &object.copies {
            write!(text, "copy {}", i32::from(copy.is_printed))?;

            for part in &object.parts {
                let mesh = &part.mesh;
                let corners = mesh.triangles.as_flattened().iter().flat_map(|corner| corner.to_le_bytes());
                let vertices = mesh.vertices.as_flattened().iter().flat_map(|value| (value + 0.0).to_le_bytes());

                let kind = match part.kind {
                    PartKind::Model => 0,
                    PartKind::Negative => 1,
                    PartKind::Modifier => 2,
                    PartKind::SupportBlocked => 3,
                    PartKind::SupportWanted => 4,
                    PartKind::Seam(kind) => 5 + kind as i32,
                };

                let (vertex_count, triangle_count) = (mesh.vertices.len(), mesh.triangles.len());
                write!(
                    text,
                    " | {kind} {vertex_count} {triangle_count} {:016x} {:016x}",
                    hash(corners),
                    hash(vertices)
                )?;

                for value in combined(&copy.transform, &part.transform).0.as_flattened() {
                    write!(text, " {:016x}", (value + 0.0).to_bits())?;
                }

                for (triangle, painted) in part.supports.texts() {
                    write!(text, " {triangle}:{painted}")?;
                }

                for (triangle, painted) in part.seams.texts() {
                    write!(text, " seam {triangle}:{painted}")?;
                }
            }

            for ear in &object.brim_ears {
                let [x, y, z] = ear.at.map(|value| crabslicer_gcode::general(value.into()));
                write!(text, " ear {x} {y} {z} {}", crabslicer_gcode::general(ear.radius.into()))?;
            }

            // Rounding is a little different, and no zero has a sign.
            let rise = (project.rise(object, copy) * 1e5).round() / 1e5 + 0.0;
            writeln!(text, " rise {rise:.5}")?;
        }
    }

    for plate in &project.plates {
        write!(text, "plate {}", plate.name)?;
        let mut copies = plate.copies.clone();

        // OrcaSlicer keeps only the first copy of each object here, and finds the others by where they are.
        copies.sort_by_key(|(object, _)| *object);
        copies.dedup_by_key(|(object, _)| *object);

        for (object, copy) in copies {
            write!(text, " {object}/{copy}")?;
        }

        // The last of several is used.
        let own: BTreeMap<&String, &String> = plate.settings.iter().map(|(key, value)| (key, value)).collect();

        for key in ["curr_bed_type", "print_sequence", "spiral_mode", "skirt_start_angle"] {
            if let Some(value) = own.get(&key.to_owned()) {
                write!(text, " {key}={value}")?;
            }
        }

        writeln!(text)?;
    }

    if let Some(json) = &project.settings {
        let (settings, _) = Settings::read_project(json)?;
        let told: serde_json::Value = serde_json::from_slice(json)?;

        if project.is_project && ["printable_area", "printable_height"].iter().all(|key| told.get(key).is_some()) {
            let (low, high) = settings.bed();
            let bed = Bed { low, high, height: settings.number("printable_height", 0) };

            for (plate, copies) in project.on_plates(&bed).into_iter().enumerate() {
                write!(text, "on {plate}")?;

                for (object, copy) in copies {
                    write!(text, " {object}/{copy}")?;
                }

                writeln!(text)?;
            }
        }

        for (known, value) in settings.iter() {
            if told.get(known.key).is_some() && definition(known.key).is_some() {
                let value = crabslicer_profiles::escape(&value.to_text(known));
                writeln!(text, "setting {} = {value}", known.key)?;
            }
        }
    }

    Ok(text)
}

fn hash(bytes: impl Iterator<Item = u8>) -> u64 {
    bytes.fold(0xcbf29ce484222325, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3))
}
