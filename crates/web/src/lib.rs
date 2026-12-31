// SPDX-License-Identifier: AGPL-3.0-only

//! The engine for a web page: a file's bytes in, flat arrays of outlines or G-code out.

use crabslicer_gcode::{GcodeParams, Temperatures, make_gcode};
use crabslicer_geometry::{Point, Region, Scale};
use crabslicer_mesh::{Transform, TriangleMesh, read_obj, read_stl};
use crabslicer_slicing::{
    RegionParams, SliceParams, Surface, SurfaceKind, SurfaceParams, find_surfaces, slice_regions,
};
use crabslicer_toolpaths::{
    FillKind, Flow, InfillParams, ToolpathError, WallKind, WallParams, find_fill_areas, make_infill, make_walls,
};
use wasm_bindgen::prelude::*;

/// More than any printer makes of one model, and few enough for a browser tab.
const MAX_LAYERS: f64 = 10_000.0;

/// Gaps up to twice this many millimetres are closed: what OrcaSlicer does unless told otherwise.
const CLOSING_RADIUS: f32 = 0.049;

/// In millimetres, as on most printers.
const NOZZLE_DIAMETER: f32 = 0.4;

/// In millimetres on each side of the model, for the line around it.
const SKIRT_MARGIN: f64 = 3.0;

/// Finds the corner of the printer, and gets the nozzle out of the way while it heats up.
const START: &str =
    "G90 ; absolute coordinates\nG21 ; in millimetres\nG28 ; home all axes\nG1 Z5 F5000 ; lift nozzle\n";

/// Leaves the printer cold, with the nozzle beside the print.
const END: &str = "G91\nG1 Z2 F600 ; lift nozzle\nG90\nM104 S0 ; turn off nozzle heater\nM140 S0 ; turn off bed heater\n\
                   G28 X0 ; home X axis\nM84 ; turn off motors\n";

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
        let mesh = if is_obj { read_obj(&String::from_utf8_lossy(bytes)) } else { read_stl(bytes) }
            .map_err(|error| error.to_string())?;

        if mesh.triangles.is_empty() {
            return Err("the file has no triangles".into());
        }

        let mut low = [f32::MAX; 3];
        let mut high = [f32::MIN; 3];

        for &index in mesh.triangles.iter().flatten() {
            for axis in 0..3 {
                let value = mesh.vertices[index as usize][axis];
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
            mesh,
        })
    }

    /// Width, depth and height in millimetres.
    pub fn size(&self) -> Vec<f32> {
        self.size.to_vec()
    }

    pub fn triangle_count(&self) -> usize {
        self.mesh.triangles.len()
    }

    /// Everything a printer with Marlin firmware and PLA of 1.75 mm needs to print the model in the middle of its bed.
    /// Sizes are in millimetres, temperatures in degrees Celsius.
    pub fn gcode(
        &self,
        layer_height: f64,
        bed_width: f64,
        bed_depth: f64,
        nozzle_temperature: u32,
        bed_temperature: u32,
    ) -> Result<String, String> {
        for (size, bed) in self.size.into_iter().zip([bed_width, bed_depth]) {
            let needed = f64::from(size) + 2.0 * SKIRT_MARGIN;

            if !(bed.is_finite() && needed <= bed) {
                return Err(format!("the model needs {needed:.0} mm of the bed, which has {bed} mm"));
            }
        }

        if !(150..=300).contains(&nozzle_temperature) || bed_temperature > 120 {
            return Err("the nozzle may be 150 to 300 °C, and the bed up to 120 °C".into());
        }

        let words = |error: &dyn std::fmt::Display| error.to_string();
        let layers = self.cut(layer_height)?;
        let surfaces = find_surfaces(&layers, &surface_params(), &|| false).map_err(|error| words(&error))?;
        let walls = WallParams::usual(NOZZLE_DIAMETER, layer_height as f32).map_err(|error| words(&error))?;
        let walls = make_walls(&layers, &walls, &|| false).map_err(|error| words(&error))?;
        let print = InfillParams::usual(NOZZLE_DIAMETER, layer_height);
        let areas = find_fill_areas(&layers, &surfaces, &walls, &print, &|| false).map_err(|error| words(&error))?;
        let infill = make_infill(&areas, &print, &|| false).map_err(|error| words(&error))?;

        if walls.iter().all(|layer| layer.islands.iter().all(Vec::is_empty)) {
            return Err("all of the model is thinner than a line".into());
        }

        let middle = [bed_width, bed_depth].map(|size| print.scale.scaled(size / 2.0) as i64);
        let params = GcodeParams {
            position: Point::new(middle[0], middle[1]),
            temperatures: Temperatures {
                first_layer_nozzle: nozzle_temperature,
                nozzle: nozzle_temperature,
                first_layer_bed: bed_temperature,
                bed: bed_temperature,
            },
            ..GcodeParams::usual(NOZZLE_DIAMETER.into())
        };
        let gcode = make_gcode(&layers, &walls, &infill, &print, &params, &|| false).map_err(|error| words(&error))?;
        let header = format!("; generated by CrabSlicer {}\n", env!("CARGO_PKG_VERSION"));

        Ok([&header, START, &gcode.start, &gcode.layers.concat(), &gcode.end, END].concat())
    }

    /// Cuts the model through the middle of each layer, and lays the lines to print it with.
    pub fn slice(&self, layer_height: f64) -> Result<Layers, String> {
        let layers = self.cut(layer_height)?;
        let scale = SliceParams::default().scale;
        let surfaces = find_surfaces(&layers, &surface_params(), &|| false).map_err(|error| error.to_string())?;
        let walls = WallParams::usual(NOZZLE_DIAMETER, layer_height as f32);
        let mut result = Layers::default();

        for layer in &layers {
            layer.iter().for_each(|region| result.regions.add(region, scale));
            result.regions.end_layer();
        }

        for surface in surfaces.iter().flat_map(|layer| layer.iter().map(Some).chain([None])) {
            let Some(surface) = surface else {
                result.surfaces.end_layer();
                continue;
            };

            result.surfaces.add(&surface.region, scale);

            let kind = match surface.kind {
                SurfaceKind::Internal => 0,
                SurfaceKind::Top => 1,
                SurfaceKind::Bottom => 2,
                SurfaceKind::Bridge => 3,
            };
            result.surface_kinds.resize(result.surfaces.outline_ends.len(), kind);
        }

        // Layers higher than the nozzle can print have no lines.
        if let Err(error) = walls.and_then(|params| result.add_lines(&layers, &surfaces, &params, layer_height)) {
            if error != ToolpathError::LineTooNarrow {
                return Err(error.to_string());
            }

            result.walls = Outlines { layer_ends: vec![0; layers.len()], ..Outlines::default() };
            result.infill = result.walls.clone();
            result.wall_kinds.clear();
            result.wall_widths.clear();
        }

        Ok(result)
    }
}

impl Model {
    /// The solid areas of each layer.
    fn cut(&self, layer_height: f64) -> Result<Vec<Vec<Region>>, String> {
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
        slice_regions(&self.mesh, &heights, &params, &|| false).map_err(|error| error.to_string())
    }
}

fn surface_params() -> SurfaceParams {
    SurfaceParams {
        outer_wall_width: Flow::usual_width(NOZZLE_DIAMETER),
        inner_wall_width: Flow::usual_width(NOZZLE_DIAMETER),
        ..SurfaceParams::default()
    }
}

impl Layers {
    fn add_lines(
        &mut self,
        layers: &[Vec<Region>],
        surfaces: &[Vec<Surface>],
        params: &WallParams,
        layer_height: f64,
    ) -> Result<(), ToolpathError> {
        let walls = make_walls(layers, params, &|| false)?;

        for layer in &walls {
            for path in layer.islands.iter().flatten().flat_map(|wall| &wall.paths) {
                self.walls.add_points(&path.points, params.scale);
                self.wall_widths.push(path.flow.width());
                self.wall_kinds.push(match path.kind {
                    WallKind::Outer => 0,
                    WallKind::Inner => 1,
                    WallKind::Overhang => 2,
                });
            }

            self.walls.end_layer();
        }

        let params = InfillParams::usual(NOZZLE_DIAMETER, layer_height);
        let areas = find_fill_areas(layers, surfaces, &walls, &params, &|| false)?;

        for layer in make_infill(&areas, &params, &|| false)? {
            for infill in layer {
                let kind = match infill.kind {
                    FillKind::Sparse => 0,
                    FillKind::Solid => 1,
                    FillKind::Top => 2,
                    FillKind::Bottom => 3,
                    FillKind::Bridge => 4,
                    FillKind::InternalBridge => 5,
                };

                for path in &infill.paths {
                    self.infill.add_points(path, params.scale);
                    self.infill_widths.push(infill.flow.width());
                    self.infill_kinds.push(kind);
                }
            }

            self.infill.end_layer();
        }

        Ok(())
    }
}

/// Every layer's lines, one after another. Of regions, the outlines: that of a solid area, which runs
/// counter-clockwise, and then those of its holes, which run clockwise.
#[wasm_bindgen]
#[derive(Clone, Default)]
pub struct Outlines {
    points: Vec<f32>,
    outline_ends: Vec<u32>,
    layer_ends: Vec<u32>,
}

impl Outlines {
    fn add(&mut self, region: &Region, scale: Scale) {
        region.polygons().for_each(|polygon| self.add_points(&polygon.points, scale));
    }

    fn add_points(&mut self, points: &[Point], scale: Scale) {
        let coordinates = points.iter().flat_map(|point| [point.x, point.y]);
        self.points.extend(coordinates.map(|value| (value as f64 * scale.mm_per_unit()) as f32));
        self.outline_ends.push(self.points.len() as u32 / 2);
    }

    fn end_layer(&mut self) {
        self.layer_ends.push(self.outline_ends.len() as u32);
    }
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

#[wasm_bindgen]
#[derive(Default)]
pub struct Layers {
    regions: Outlines,
    surfaces: Outlines,
    surface_kinds: Vec<u8>,
    walls: Outlines,
    wall_kinds: Vec<u8>,
    wall_widths: Vec<f32>,
    infill: Outlines,
    infill_kinds: Vec<u8>,
    infill_widths: Vec<f32>,
}

#[wasm_bindgen]
impl Layers {
    /// The solid areas of each layer.
    pub fn regions(&mut self) -> Outlines {
        std::mem::take(&mut self.regions)
    }

    /// The same areas, split by what is above and below them.
    pub fn surfaces(&mut self) -> Outlines {
        std::mem::take(&mut self.surfaces)
    }

    /// For each outline of the surfaces: 0 internal, 1 top, 2 bottom, 3 bridge.
    pub fn surface_kinds(&self) -> Vec<u8> {
        self.surface_kinds.clone()
    }

    /// The middles of the walls' lines, in the order they are printed. Not closed: a wall that is whole ends where it
    /// begins.
    pub fn walls(&mut self) -> Outlines {
        std::mem::take(&mut self.walls)
    }

    /// For each line of the walls: 0 outer, 1 inner, 2 overhang.
    pub fn wall_kinds(&self) -> Vec<u8> {
        self.wall_kinds.clone()
    }

    /// For each line of the walls, in millimetres.
    pub fn wall_widths(&self) -> Vec<f32> {
        self.wall_widths.clone()
    }

    /// The middles of the infill's lines, in the order they are printed.
    pub fn infill(&mut self) -> Outlines {
        std::mem::take(&mut self.infill)
    }

    /// For each line of the infill: 0 sparse, 1 solid, 2 top, 3 bottom, 4 bridge, 5 bridge over sparse infill.
    pub fn infill_kinds(&self) -> Vec<u8> {
        self.infill_kinds.clone()
    }

    /// For each line of the infill, in millimetres.
    pub fn infill_widths(&self) -> Vec<f32> {
        self.infill_widths.clone()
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
        let outlines = cube().slice(0.2).unwrap().regions();

        assert_eq!(cube().size(), [20.0, 20.0, 20.0]);
        assert_eq!(outlines.layer_ends().len(), 100);
        assert_eq!(outlines.outline_ends().len(), 100);
        assert!(outlines.points().iter().all(|value| (value.abs() - 10.0).abs() < 1e-3 || value.abs() < 10.0));
        assert_eq!(outlines.points().iter().copied().fold(f32::MIN, f32::max), 10.0);
    }

    #[test]
    fn the_last_layer_may_be_cut_short() {
        assert_eq!(cube().slice(0.3).unwrap().regions().layer_ends().len(), 67);
        assert_eq!(cube().slice(50.0).unwrap().regions().layer_ends().len(), 1);
    }

    #[test]
    fn a_cube_has_one_bottom_and_one_top() {
        let mut layers = cube().slice(0.2).unwrap();
        let kinds = layers.surface_kinds();

        assert_eq!(layers.surfaces().layer_ends(), (1..=100).collect::<Vec<u32>>());
        assert_eq!((kinds[0], kinds[99]), (2, 1));
        assert!(kinds[1..99].iter().all(|&kind| kind == 0));
    }

    #[test]
    fn a_cube_has_two_walls_in_every_layer() {
        let mut layers = cube().slice(0.2).unwrap();

        assert_eq!(layers.wall_kinds(), [1, 0].repeat(100));
        assert!(layers.wall_widths().iter().all(|width| (width - 0.45).abs() < 1e-6));
        assert_eq!(layers.walls().layer_ends().last(), Some(&200));

        // Too high for the nozzle.
        let mut layers = cube().slice(5.0).unwrap();
        assert_eq!(layers.walls().layer_ends(), [0; 4]);
        assert_eq!(layers.infill().layer_ends(), [0; 4]);
    }

    #[test]
    fn a_cube_is_filled() {
        let mut layers = cube().slice(0.2).unwrap();
        let kinds = layers.infill_kinds();
        let infill = layers.infill();

        assert_eq!(infill.layer_ends().len(), 100);
        assert_eq!((infill.outline_ends().len(), layers.infill_widths().len()), (kinds.len(), kinds.len()));
        assert!(infill.points().iter().all(|value| value.abs() < 10.0));
        assert_eq!((kinds[0], kinds[kinds.len() - 1]), (3, 2));
        assert!([0, 1, 5].iter().all(|kind| kinds.contains(kind)) && !kinds.contains(&4));
    }

    #[test]
    fn a_cube_can_be_printed() {
        let gcode = cube().gcode(0.2, 220.0, 200.0, 210, 60).unwrap();
        let lines: Vec<&str> = gcode.lines().collect();
        let position = |text: &str| lines.iter().position(|line| line.starts_with(text)).unwrap();
        let places = |axis: char| {
            let words = lines.iter().filter(|line| line.starts_with("G1 ")).flat_map(|line| line.split(' '));
            words.filter_map(move |word| word.strip_prefix(axis)?.parse::<f64>().ok())
        };

        // Heats up before it prints.
        assert!(position("G28") < position("M190 S60") && position("M109 S210") < position("G1 X"));
        assert_eq!(lines.iter().filter(|line| **line == ";LAYER_CHANGE").count(), 100);

        // In the middle of the bed.
        assert!(places('X').all(|x| (97.0..=123.0).contains(&x)));
        assert!(places('Y').all(|y| (87.0..=113.0).contains(&y)));

        // Nothing is left hot.
        for heater in ["M104 S", "M140 S"] {
            assert!(lines.iter().rfind(|line| line.starts_with(heater)).unwrap().starts_with(&format!("{heater}0")));
        }
    }

    #[test]
    fn makes_no_gcode_that_cannot_be_printed() {
        assert!(cube().gcode(0.2, 25.0, 200.0, 210, 60).is_err());
        assert!(cube().gcode(0.2, 200.0, f64::NAN, 210, 60).is_err());
        assert!(cube().gcode(0.2, 200.0, 200.0, 20, 60).is_err());
        assert!(cube().gcode(0.2, 200.0, 200.0, 210, 200).is_err());
        assert!(cube().gcode(5.0, 200.0, 200.0, 210, 60).is_err());
        assert!(cube().gcode(f64::NAN, 200.0, 200.0, 210, 60).is_err());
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
