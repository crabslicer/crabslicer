// SPDX-License-Identifier: AGPL-3.0-only

//! The README's example, on a file: `cargo run -p crabslicer-slicing --example readme -- model.stl`

use crabslicer_mesh::read_stl;
use crabslicer_slicing::{SliceParams, slice_mesh};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("name an STL file")?;
    let bytes = std::fs::read(path)?;

    let mesh = read_stl(&bytes)?;

    // Contours at 0.1, 0.3 and 0.5 mm. The last argument lets you stop a long job.
    let layers = slice_mesh(&mesh, &[0.1, 0.3, 0.5], &SliceParams::default(), &|| false)?;

    for (index, contours) in layers.iter().enumerate() {
        println!("layer {index}: {} contours", contours.len());
    }

    Ok(())
}
