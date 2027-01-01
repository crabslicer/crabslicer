// SPDX-License-Identifier: AGPL-3.0-only

//! Puts OrcaSlicer's profiles into the program, and on Windows its icon.

use std::error::Error;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::{env, fs};

use flate2::Compression;
use flate2::write::DeflateEncoder;

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=src/icon.png");
    println!("cargo::rerun-if-env-changed=CRABSLICER_BUILD_PROFILES");

    let out = PathBuf::from(env::var("OUT_DIR")?);

    // The browser app fetches them instead, a brand at a time.
    let in_browser = env::var("CARGO_CFG_TARGET_ARCH")? == "wasm32";
    let folder = env::var_os("CRABSLICER_BUILD_PROFILES").filter(|folder| !folder.is_empty() && !in_browser);

    let list = match folder {
        Some(folder) => pack_profiles(&Path::new(&env::var("CARGO_MANIFEST_DIR")?).join("../..").join(folder), &out)?,
        None => "&[]".into(),
    };

    fs::write(out.join("profiles.rs"), list)?;

    #[cfg(windows)]
    if env::var("CARGO_CFG_TARGET_OS")? == "windows" {
        add_icon(&out)?;
    }

    Ok(())
}

/// Compresses the files that get-profiles.sh made, and gives the list of them in Rust.
fn pack_profiles(folder: &Path, out: &Path) -> Result<String, Box<dyn Error>> {
    println!("cargo::rerun-if-changed={}", folder.display());

    if !folder.join("index.json").is_file() {
        return Err(format!("{} has no profiles: run crates/app/get-profiles.sh", folder.display()).into());
    }

    let mut paths = fs::read_dir(folder)?.map(|entry| Ok(entry?.path())).collect::<Result<Vec<_>, std::io::Error>>()?;
    paths.retain(|path| path.extension().is_some_and(|ending| ending == "json"));
    paths.sort();

    let mut list = String::from("&[\n");

    for (number, path) in paths.iter().enumerate() {
        println!("cargo::rerun-if-changed={}", path.display());

        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let packed = out.join(format!("profiles-{number}"));
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::best());
        encoder.write_all(&fs::read(path)?)?;
        fs::write(&packed, encoder.finish()?)?;

        writeln!(list, "    ({name:?}, include_bytes!({:?})),", packed.display().to_string())?;
    }

    list.push(']');

    Ok(list)
}

/// An icon file may have a PNG in it as it is, after a header that tells its size.
#[cfg(windows)]
fn add_icon(out: &Path) -> Result<(), Box<dyn Error>> {
    let png = fs::read("src/icon.png")?;
    let path = out.join("icon.ico");

    // One picture of 256 × 256, which is written as 0, with 32 bits for each pixel.
    let mut icon = vec![0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0];
    icon.extend(u32::try_from(png.len())?.to_le_bytes());
    icon.extend(22_u32.to_le_bytes());
    icon.extend(png);
    fs::write(&path, icon)?;

    winresource::WindowsResource::new()
        .set_icon(&path.display().to_string())
        .set("ProductName", "CrabSlicer")
        .set("FileDescription", "CrabSlicer")
        .compile()?;

    Ok(())
}
