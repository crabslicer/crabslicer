// SPDX-License-Identifier: AGPL-3.0-only

//! From a file to G-code, with nothing of the interface.

use std::sync::Arc;

use crabslicer_gcode::{CustomGcode, GcodeParams, Temperatures, make_gcode};
use crabslicer_geometry::{Point, Scale};
use crabslicer_mesh::{Transform, TriangleMesh, read_obj, read_stl};
use crabslicer_slicing::{RegionParams, SliceParams, SurfaceParams, find_surfaces, slice_regions};
use crabslicer_toolpaths::{
    FillKind, Flow, InfillParams, WallKind, WallParams, find_fill_areas, make_infill, make_walls,
};
use crabslicer_view::{LineKind, Lines};

use crate::settings::Settings;

/// More than any printer makes of one model.
const MAX_LAYERS: f64 = 10_000.0;

/// Gaps up to twice this many millimetres are closed: what OrcaSlicer does unless told otherwise.
const CLOSING_RADIUS: f32 = 0.049;

/// In millimetres, as on most printers.
const NOZZLE_DIAMETER: f32 = 0.4;

/// In millimetres on each side of the model, for the line around it.
const SKIRT_MARGIN: f32 = 3.0;

/// Finds the corner of the printer, and gets the nozzle out of the way while it heats up.
const START: &str =
    "G90 ; absolute coordinates\nG21 ; in millimetres\nG28 ; home all axes\nG1 Z5 F5000 ; lift nozzle\n";

/// Leaves the printer cold, with the nozzle beside the print.
const END: &str = "G91\nG1 Z2 F600 ; lift nozzle\nG90\nM104 S0 ; turn off nozzle heater\nM140 S0 ; turn off bed heater\n\
                   G28 X0 ; home X axis\nM84 ; turn off motors\n";

/// Stands on the bed, with the bed's middle at the origin.
#[derive(Clone)]
pub struct Model {
    /// The file's, without its ending.
    pub name: String,
    pub mesh: Arc<TriangleMesh>,
    /// Width, depth and height in millimetres.
    pub size: [f32; 3],
}

impl Model {
    /// Reads an OBJ file when the name says so, otherwise an STL file.
    pub fn read(name: &str, bytes: &[u8]) -> Result<Self, String> {
        let is_obj = name.to_ascii_lowercase().ends_with(".obj");
        let mut mesh = if is_obj { read_obj(&String::from_utf8_lossy(bytes)) } else { read_stl(bytes) }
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

        let origin = [(low[0] + high[0]) / 2.0, (low[1] + high[1]) / 2.0, low[2]];

        for vertex in &mut mesh.vertices {
            *vertex = [0, 1, 2].map(|axis| vertex[axis] - origin[axis]);
        }

        let name = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
        Ok(Self { name: name.into(), mesh: mesh.into(), size: [0, 1, 2].map(|axis| high[axis] - low[axis]) })
    }

    /// Times its size in the file.
    pub fn scaled(&self, scale: f32) -> Self {
        let vertices = self.mesh.vertices.iter().map(|vertex| vertex.map(|value| value * scale)).collect();
        let mesh = TriangleMesh::new(vertices, self.mesh.triangles.clone());

        Self { name: self.name.clone(), mesh: mesh.into(), size: self.size.map(|length| length * scale) }
    }
}

pub struct Printer {
    /// Width and depth in millimetres.
    pub bed: [f32; 2],
    pub nozzle_temperature: u32,
    pub bed_temperature: u32,
}

pub struct Sliced {
    pub lines: Lines,
    pub layer_height: f32,
    pub gcode: String,
}

/// Everything a printer with Marlin firmware needs to print the model in the middle of its bed, and the lines to show.
pub fn slice(
    model: &Model,
    settings: &Settings,
    printer: &Printer,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Sliced, String> {
    for (size, bed) in model.size.into_iter().zip(printer.bed) {
        let needed = size + 2.0 * SKIRT_MARGIN;

        if !(bed.is_finite() && needed <= bed) {
            return Err(format!("the model needs {needed:.0} mm of the bed, which has {bed} mm"));
        }
    }

    let words = |error: &dyn std::fmt::Display| error.to_string();
    let layer_height = settings.layer_height;

    if !(layer_height.is_finite() && layer_height > 0.0) {
        return Err("the layer height must be more than zero".into());
    }

    // A model that is a whole number of layers high should not get one more for a rounding error.
    let count = (f64::from(model.size[2]) / layer_height - 1e-4).ceil().max(1.0);

    if count > MAX_LAYERS {
        return Err(format!("that would be {count} layers; at most {MAX_LAYERS} are sliced here"));
    }

    let heights: Vec<f32> = (0..count as usize).map(|layer| ((layer as f64 + 0.5) * layer_height) as f32).collect();
    let cut = SliceParams { transform: Transform::IDENTITY, ..SliceParams::default() };
    let cut = RegionParams { slice: cut, closing_radius: CLOSING_RADIUS, ..RegionParams::default() };
    let layers = slice_regions(&model.mesh, &heights, &cut, is_cancelled).map_err(|error| words(&error))?;

    let surfaces = SurfaceParams {
        outer_wall_width: Flow::usual_width(NOZZLE_DIAMETER),
        inner_wall_width: Flow::usual_width(NOZZLE_DIAMETER),
        walls: settings.walls as u32,
        ..SurfaceParams::default()
    };
    let surfaces = find_surfaces(&layers, &surfaces, is_cancelled).map_err(|error| words(&error))?;

    let mut walls = WallParams::usual(NOZZLE_DIAMETER, layer_height as f32).map_err(|error| words(&error))?;
    walls.walls = settings.walls as u32;
    walls.infill_density = settings.density;
    let walls = make_walls(&layers, &walls, is_cancelled).map_err(|error| words(&error))?;

    if walls.iter().all(|layer| layer.islands.iter().all(Vec::is_empty)) {
        return Err("all of the model is thinner than a line".into());
    }

    let print = InfillParams {
        walls: settings.walls as u32,
        top_layers: settings.top_layers as u32,
        bottom_layers: settings.bottom_layers as u32,
        sparse_pattern: settings.sparse_pattern,
        top_pattern: settings.top_pattern,
        sparse_density: settings.density,
        sparse_direction: settings.direction,
        ..InfillParams::usual(NOZZLE_DIAMETER, layer_height)
    };
    let areas = find_fill_areas(&layers, &surfaces, &walls, &print, is_cancelled).map_err(|error| words(&error))?;
    let infill = make_infill(&areas, &print, is_cancelled).map_err(|error| words(&error))?;

    let middle = printer.bed.map(|size| print.scale.scaled(f64::from(size) / 2.0) as i64);
    let mut params = GcodeParams {
        position: Point::new(middle[0], middle[1]),
        temperatures: Temperatures {
            first_layer_nozzle: printer.nozzle_temperature,
            nozzle: printer.nozzle_temperature,
            first_layer_bed: printer.bed_temperature,
            bed: printer.bed_temperature,
            chamber: 0,
        },
        ..GcodeParams::usual(NOZZLE_DIAMETER.into())
    };
    params.speeds.first_layer = settings.first_layer_speed;
    params.speeds.outer_wall = settings.outer_wall_speed;
    params.speeds.inner_wall = settings.inner_wall_speed;
    params.speeds.sparse = settings.sparse_speed;
    params.speeds.solid = settings.solid_speed;
    params.speeds.top = settings.top_speed;
    params.speeds.travel = settings.travel_speed;
    let custom = CustomGcode { start: START.into(), end: END.into(), ..CustomGcode::default() };
    let gcode =
        make_gcode(&layers, &walls, &infill, &print, &params, &custom, is_cancelled).map_err(|error| words(&error))?;
    let header = format!("; generated by CrabSlicer {}\n", env!("CARGO_PKG_VERSION"));
    let gcode = [&header, &gcode.start[..], &gcode.layers.concat(), &gcode.end].concat();

    let mut lines = Lines::default();
    let height = layer_height as f32;

    for (layer, (walls, infill)) in walls.iter().zip(&infill).enumerate() {
        let top = ((layer + 1) as f64 * layer_height) as f32;

        for path in walls.islands.iter().flatten().flat_map(|wall| &wall.paths) {
            let kind = match path.kind {
                WallKind::Outer => LineKind::OuterWall,
                WallKind::Inner => LineKind::InnerWall,
                WallKind::Overhang => LineKind::Overhang,
            };
            lines.add_path(places(&path.points, print.scale), top, path.flow.width(), height, kind);
        }

        for infill in infill {
            let kind = match infill.kind {
                FillKind::Sparse => LineKind::Sparse,
                FillKind::Solid => LineKind::Solid,
                FillKind::Top => LineKind::Top,
                FillKind::Bottom => LineKind::Bottom,
                FillKind::Bridge | FillKind::InternalBridge => LineKind::Bridge,
            };

            for path in &infill.paths {
                lines.add_path(places(path, print.scale), top, infill.flow.width(), height, kind);
            }
        }

        lines.end_layer();
    }

    Ok(Sliced { lines, layer_height: height, gcode })
}

fn places(points: &[Point], scale: Scale) -> impl Iterator<Item = [f32; 2]> {
    points.iter().map(move |point| [point.x, point.y].map(|value| (value as f64 * scale.mm_per_unit()) as f32))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRINTER: Printer = Printer { bed: [220.0, 220.0], nozzle_temperature: 210, bed_temperature: 60 };

    fn cube() -> Model {
        Model::read("Cube.OBJ", include_bytes!("../../../tests/data/20mm_cube.obj")).unwrap()
    }

    #[test]
    fn a_model_stands_on_the_middle_of_the_bed() {
        let cube = cube().scaled(2.0);
        assert_eq!((cube.name.as_str(), cube.size), ("Cube", [40.0; 3]));

        for axis in 0..3 {
            let values = || cube.mesh.vertices.iter().map(|vertex| vertex[axis]);
            let expected = if axis == 2 { (0.0, 40.0) } else { (-20.0, 20.0) };
            assert_eq!((values().fold(f32::MAX, f32::min), values().fold(f32::MIN, f32::max)), expected);
        }
    }

    #[test]
    fn a_cube_becomes_lines_and_gcode() {
        let sliced = slice(&cube(), &Settings::default(), &PRINTER, &|| false).unwrap();

        assert_eq!(sliced.lines.layer_count(), 100);
        assert_eq!(sliced.gcode.lines().filter(|line| *line == ";LAYER_CHANGE").count(), 100);
        assert!(sliced.gcode.contains("M104 S0") && sliced.gcode.contains("M140 S0"));
    }

    #[test]
    fn settings_reach_the_print() {
        let usual = slice(&cube(), &Settings::default(), &PRINTER, &|| false).unwrap();
        let changed = |change: fn(&mut Settings)| {
            let mut settings = Settings::default();
            change(&mut settings);
            slice(&cube(), &settings, &PRINTER, &|| false).unwrap()
        };

        assert_eq!(changed(|settings| settings.layer_height = 0.1).lines.layer_count(), 200);
        assert!(changed(|settings| settings.density = 40.0).lines.len() > usual.lines.len());

        // Every other one shows in the G-code.
        let changes: [fn(&mut Settings); 13] = [
            |settings| settings.walls += 1.0,
            |settings| settings.top_layers += 1.0,
            |settings| settings.bottom_layers += 1.0,
            |settings| settings.direction = 30.0,
            |settings| settings.sparse_pattern = crabslicer_toolpaths::Pattern::Grid,
            |settings| settings.top_pattern = crabslicer_toolpaths::Pattern::Rectilinear,
            |settings| settings.first_layer_speed -= 10.0,
            |settings| settings.outer_wall_speed = 11.0,
            |settings| settings.inner_wall_speed = 11.0,
            |settings| settings.sparse_speed = 11.0,
            |settings| settings.solid_speed = 11.0,
            |settings| settings.top_speed = 11.0,
            |settings| settings.travel_speed -= 10.0,
        ];

        for (index, change) in changes.into_iter().enumerate() {
            assert!(changed(change).gcode != usual.gcode, "change {index}");
        }
    }

    #[test]
    fn says_what_is_wrong() {
        let slice = |settings: &Settings, bed: f32| {
            slice(&cube(), settings, &Printer { bed: [bed; 2], ..PRINTER }, &|| false).map(|_| ())
        };
        let usual = Settings::default();

        assert!(Model::read("a.stl", b"hello").is_err());
        assert!(slice(&usual, 25.0).is_err());
        assert!(slice(&usual, f32::NAN).is_err());
        assert!(slice(&Settings { layer_height: 0.0, ..usual.clone() }, 220.0).is_err());
        assert!(slice(&Settings { layer_height: 0.000001, ..usual.clone() }, 220.0).is_err());
        assert!(slice(&Settings { layer_height: 5.0, ..usual }, 220.0).is_err());
    }

    #[test]
    fn can_be_stopped() {
        assert!(super::slice(&cube(), &Settings::default(), &PRINTER, &|| true).is_err());
    }
}
