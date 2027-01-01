// SPDX-License-Identifier: AGPL-3.0-only

//! Puts all the files of each brand's profiles into one, so that a program or a page can load a brand.
//!
//!     cargo run --release -p crabslicer-profiles --example pack -- FROM TO

use std::error::Error;
use std::fs;
use std::path::Path;

use crabslicer_profiles::Brand;
use serde_json::{Map, Value as Json};

/// Bambu Lab's printers take a kind of file that is not made here. The other is no brand.
const LEFT_OUT: [&str; 2] = ["BBL", "blacklist"];
const LISTS: [&str; 4] = ["machine_model_list", "process_list", "filament_list", "machine_list"];

fn main() -> Result<(), Box<dyn Error>> {
    let folders: Vec<String> = std::env::args().skip(1).collect();
    let [from, to] = &folders[..] else { return Err("from which folder, and to which?".into()) };
    let (from, to) = (Path::new(from), Path::new(to));

    let read = |path: &str| -> Result<Json, Box<dyn Error>> {
        let bytes = fs::read(from.join(path)).map_err(|error| format!("{path}: {error}"))?;
        // Some editors start a file with a mark of how its letters are written.
        let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);

        Ok(serde_json::from_slice(bytes).map_err(|error| format!("{path}: {error}"))?)
    };

    let mut brands = Vec::new();
    fs::create_dir_all(to)?;

    for entry in fs::read_dir(from)? {
        let file = entry?.file_name().to_string_lossy().into_owned();
        let Some(id) = file.strip_suffix(".json").filter(|id| !LEFT_OUT.contains(id)) else { continue };
        let index = read(&file)?;
        let mut pack = Map::new();

        for entry in LISTS.iter().filter_map(|list| index[list].as_array()).flatten() {
            let path = format!("{id}/{}", entry["sub_path"].as_str().unwrap_or_default());

            if from.join(&path).is_file() {
                pack.insert(path.clone(), read(&path)?);
            }
        }

        if id != Brand::FILAMENT_LIBRARY && index["machine_list"].as_array().is_some_and(|list| !list.is_empty()) {
            brands.push((id.to_owned(), index["name"].as_str().unwrap_or(id).to_owned()));
        }

        pack.insert(file.clone(), index);
        fs::write(to.join(&file), serde_json::to_vec(&pack)?)?;
    }

    brands.sort_by_key(|(_, name)| name.to_lowercase());
    fs::write(to.join("index.json"), serde_json::to_vec(&brands)?)?;
    println!("Packed the profiles of {} brands.", brands.len());

    Ok(())
}
