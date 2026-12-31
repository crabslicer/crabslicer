// SPDX-License-Identifier: AGPL-3.0-only

//! The engine for a web page: a file's bytes in, flat arrays of outlines out.

use crabslicer_mesh::{Transform, TriangleMesh};
use crabslicer_slicing::{RegionParams, SliceParams, slice_regions};
use wasm_bindgen::prelude::*;

/// More than any printer makes of one model, and few enough for a browser tab.
const MAX_LAYERS: f64 = 10_000.0;

/// Gaps up to twice this many millimetres are closed: what OrcaSlicer does unless told otherwise.
const CLOSING_RADIUS: f32 = 0.049;

/// A model standing on the bed, with the bed's origin under its middle.
#[wasm_bindgen]
pub struct Model {
    mesh: TriangleMesh,
    to_bed: Transform,
    size: [f32; 3],
}

#[wasm_bindgen]
impl Model {
    /// Reads an OBJ file when the name says so, otherwise an STL file.
    #[wasm_bindgen(constructor)]
    pub fn new(name: &str, bytes: &[u8]) -> Result<Model, String> {
        let is_obj = name.to_ascii_lowercase().ends_with(".obj");
        let file = if is_obj { mesh_io::read_obj(&String::from_utf8_lossy(bytes)) } else { mesh_io::read_stl(bytes) }
            .map_err(|error| error.to_string())?;

        if file.triangles.is_empty() {
            return Err("the file has no triangles".into());
        }

        let mut low = [f32::MAX; 3];
        let mut high = [f32::MIN; 3];

        for &index in file.triangles.iter().flatten() {
            for axis in 0..3 {
                let value = file.vertices[index as usize][axis];
                low[axis] = low[axis].min(value);
                high[axis] = high[axis].max(value);
            }
        }

        let middle = |axis: usize| (low[axis] as f64 + high[axis] as f64) / 2.0;

        Ok(Model {
            to_bed: Transform([
                [1.0, 0.0, 0.0, -middle(0)],
                [0.0, 1.0, 0.0, -middle(1)],
                [0.0, 0.0, 1.0, -low[2] as f64],
            ]),
            size: [0, 1, 2].map(|axis| high[axis] - low[axis]),
            mesh: TriangleMesh::new(file.vertices, file.triangles),
        })
    }

    /// Width, depth and height in millimetres.
    pub fn size(&self) -> Vec<f32> {
        self.size.to_vec()
    }

    pub fn triangle_count(&self) -> usize {
        self.mesh.triangles.len()
    }

    /// Cuts the model through the middle of each layer.
    pub fn slice(&self, layer_height: f64) -> Result<Outlines, String> {
        if !(layer_height.is_finite() && layer_height > 0.0) {
            return Err("the layer height must be more than zero".into());
        }

        // A model that is a whole number of layers high should not get one more for a rounding error.
        let count = (self.size[2] as f64 / layer_height - 1e-4).ceil().max(1.0);

        if count > MAX_LAYERS {
            return Err(format!("that would be {count} layers; at most {MAX_LAYERS} are sliced here"));
        }

        let heights: Vec<f32> = (0..count as usize).map(|layer| ((layer as f64 + 0.5) * layer_height) as f32).collect();
        let slice = SliceParams { transform: self.to_bed, ..SliceParams::default() };
        let params = RegionParams { slice, closing_radius: CLOSING_RADIUS, ..RegionParams::default() };
        let layers = slice_regions(&self.mesh, &heights, &params, &|| false).map_err(|error| error.to_string())?;

        let mm_per_unit = slice.scale.mm_per_unit();
        let mut outlines = Outlines { points: Vec::new(), outline_ends: Vec::new(), layer_ends: Vec::new() };

        for layer in layers {
            for polygon in layer.iter().flat_map(|region| region.polygons()) {
                for point in &polygon.points {
                    outlines.points.push((point.x as f64 * mm_per_unit) as f32);
                    outlines.points.push((point.y as f64 * mm_per_unit) as f32);
                }

                outlines.outline_ends.push(outlines.points.len() as u32 / 2);
            }

            outlines.layer_ends.push(outlines.outline_ends.len() as u32);
        }

        Ok(outlines)
    }
}

/// Every layer's outlines, one after another: that of a solid area, which runs counter-clockwise, and then those of its
/// holes, which run clockwise.
#[wasm_bindgen]
pub struct Outlines {
    points: Vec<f32>,
    outline_ends: Vec<u32>,
    layer_ends: Vec<u32>,
}

#[wasm_bindgen]
impl Outlines {
    /// x and y in millimetres, in turn.
    pub fn points(&self) -> Vec<f32> {
        self.points.clone()
    }

    /// For each outline, the number of the first point after it.
    pub fn outline_ends(&self) -> Vec<u32> {
        self.outline_ends.clone()
    }

    /// For each layer, the number of the first outline after it.
    pub fn layer_ends(&self) -> Vec<u32> {
        self.layer_ends.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube() -> Model {
        Model::new("Cube.OBJ", include_bytes!("../../../tests/data/20mm_cube.obj")).unwrap()
    }

    #[test]
    fn a_model_stands_on_the_middle_of_the_bed() {
        let outlines = cube().slice(0.2).unwrap();

        assert_eq!(cube().size(), [20.0, 20.0, 20.0]);
        assert_eq!(outlines.layer_ends().len(), 100);
        assert_eq!(outlines.outline_ends().len(), 100);
        assert!(outlines.points().iter().all(|value| (value.abs() - 10.0).abs() < 1e-3 || value.abs() < 10.0));
        assert_eq!(outlines.points().iter().copied().fold(f32::MIN, f32::max), 10.0);
    }

    #[test]
    fn the_last_layer_may_be_cut_short() {
        assert_eq!(cube().slice(0.3).unwrap().layer_ends().len(), 67);
        assert_eq!(cube().slice(50.0).unwrap().layer_ends().len(), 1);
    }

    #[test]
    fn says_what_is_wrong() {
        assert!(Model::new("a.stl", b"hello").is_err());
        assert!(Model::new("a.obj", b"v 0 0 0").is_err());
        assert!(cube().slice(0.0).is_err());
        assert!(cube().slice(f64::NAN).is_err());
        assert!(cube().slice(0.000001).is_err());
    }
}
