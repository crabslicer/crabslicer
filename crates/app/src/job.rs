// SPDX-License-Identifier: AGPL-3.0-only

//! From a file to G-code, with nothing of the interface.

use std::sync::Arc;

use crabslicer_gcode::make_gcode;
use crabslicer_geometry::{Point, Scale};
use crabslicer_mesh::{Transform, TriangleMesh, read_obj, read_stl};
use crabslicer_profiles::{LocalTime, Plan};
use crabslicer_simulation::simulate;
use crabslicer_slicing::{find_surfaces, slice_regions};
use crabslicer_toolpaths::{FillKind, WallKind, find_fill_areas, make_infill, make_walls};
use crabslicer_view::glam::Vec3;
use crabslicer_view::{LineKind, Lines};

use crate::choice::in_words;
use crate::place::Placement;
use crate::playback::Playback;

/// More than any printer makes of one model.
const MAX_LAYERS: f64 = 10_000.0;

/// On the bed, with the bed's middle at the origin.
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

        let size = stand(&mut mesh);
        let name = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
        Ok(Self { name: name.into(), mesh: mesh.into(), size })
    }

    /// Times its size in the file.
    pub fn scaled(&self, scale: f32) -> Self {
        self.placed(&Placement { scale: scale * 100.0, ..Placement::default() })
    }

    /// Scaled and turned, and still standing on the middle of the bed.
    pub fn placed(&self, placement: &Placement) -> Self {
        let change = placement.rotation() * (placement.scale / 100.0);
        let vertices = self.mesh.vertices.iter().map(|&vertex| (change * Vec3::from(vertex)).into()).collect();
        let mut mesh = TriangleMesh::new(vertices, self.mesh.triangles.clone());
        let size = stand(&mut mesh);

        Self { name: self.name.clone(), mesh: mesh.into(), size }
    }

    /// Moved over the bed, in millimetres.
    #[cfg(test)]
    pub fn moved(&self, [x, y]: [f32; 2]) -> Self {
        let vertices = self.mesh.vertices.iter().map(|vertex| [vertex[0] + x, vertex[1] + y, vertex[2]]).collect();
        let mesh = TriangleMesh::new(vertices, self.mesh.triangles.clone());

        Self { name: self.name.clone(), mesh: mesh.into(), size: self.size }
    }
}

/// Puts a mesh on the middle of the bed. Gives its size.
fn stand(mesh: &mut TriangleMesh) -> [f32; 3] {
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

    [0, 1, 2].map(|axis| high[axis] - low[axis])
}

pub struct Sliced {
    pub lines: Lines,
    /// How high the upper side of each layer is, in millimetres.
    pub layer_tops: Vec<f32>,
    pub gcode: String,
    pub playback: Playback,
}

/// Everything the printer needs to print the model where it is on the bed, and the lines to show. `time` is now.
pub fn slice(
    model: &Model,
    plan: &Plan,
    time: LocalTime,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Sliced, String> {
    let words = |error: &dyn std::fmt::Display| error.to_string();
    let height = f64::from(model.size[2]);

    if height / plan.infill.layer_height > MAX_LAYERS {
        return Err(format!("that would be more than {MAX_LAYERS} layers, which is the most that is sliced here"));
    }

    let heights: Vec<f32> = plan.layer_middles(height).collect();
    let layers = slice_regions(&model.mesh, &heights, &plan.regions_of(Transform::IDENTITY), is_cancelled);
    let layers = layers.map_err(|error| words(&error))?;
    let surfaces = find_surfaces(&layers, &plan.surfaces, is_cancelled).map_err(|error| words(&error))?;
    let walls = make_walls(&layers, &plan.walls, is_cancelled).map_err(|error| words(&error))?;

    if walls.iter().all(|layer| layer.islands.iter().all(Vec::is_empty)) {
        return Err("all of the model is thinner than a line".into());
    }

    let areas =
        find_fill_areas(&layers, &surfaces, &walls, &plan.infill, is_cancelled).map_err(|error| words(&error))?;
    let infill = make_infill(&areas, &plan.infill, is_cancelled).map_err(|error| words(&error))?;

    let facts = plan.facts(&model.name, time, &layers).map_err(in_words)?;
    plan.check_place(&facts, &layers).map_err(in_words)?;
    let custom = plan.custom_gcode(&facts).map_err(|error| words(&error))?;
    let gcode = make_gcode(&layers, &walls, &infill, &plan.infill, &plan.gcode, &custom, is_cancelled)
        .map_err(|error| words(&error))?;
    let header = format!("; generated by CrabSlicer {}\n", env!("CARGO_PKG_VERSION"));
    let names = ["printer_settings_id", "print_settings_id", "filament_settings_id"];
    let profiles = format!("; for {}\n", names.map(|key| plan.settings.text(key)).join(", "));
    let gcode = [&header, &profiles, &gcode.start[..], &gcode.layers.concat(), &gcode.end].concat();

    let layer_tops: Vec<f32> = (0..layers.len()).map(|layer| plan.infill.top_of(layer) as f32).collect();
    let mut lines = Lines::default();
    let mut bottom = 0.0;

    for ((walls, infill), &top) in walls.iter().zip(&infill).zip(&layer_tops) {
        let height = top - bottom;
        bottom = top;

        for path in walls.islands.iter().flatten().flat_map(|wall| &wall.paths) {
            let kind = match path.kind {
                WallKind::Outer => LineKind::OuterWall,
                WallKind::Inner => LineKind::InnerWall,
                WallKind::Overhang => LineKind::Overhang,
            };
            lines.add_path(places(&path.points, plan.infill.scale), top, path.flow.width(), height, kind);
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
                lines.add_path(places(path, plan.infill.scale), top, infill.flow.width(), height, kind);
            }
        }

        lines.end_layer();
    }

    let simulation = simulate(&gcode, &plan.printer(), is_cancelled).map_err(|error| words(&error))?;
    let playback = Playback::new(&simulation, layer_tops.len(), middle_of_bed(plan));

    Ok(Sliced { lines, layer_tops, gcode, playback })
}

/// As the printer counts, in millimetres.
pub fn middle_of_bed(plan: &Plan) -> [f32; 2] {
    let (low, high) = plan.settings.bed();
    [0, 1].map(|axis| (high[axis] + low[axis]) as f32 / 2.0)
}

fn places(points: &[Point], scale: Scale) -> impl Iterator<Item = [f32; 2]> {
    points.iter().map(move |point| [point.x, point.y].map(|value| (value as f64 * scale.mm_per_unit()) as f32))
}

#[cfg(test)]
mod tests {
    use crabslicer_simulation::MoveKind;

    use crate::choice::tests::example;
    use crate::choice::{Choice, Profiles};
    use crate::plate::Plate;
    use crate::settings::{Changes, change};

    use super::*;

    const TIME: LocalTime = LocalTime { year: 2026, month: 3, day: 14, hour: 15, minute: 9, second: 26 };

    fn cube() -> Model {
        Model::read("Cube.OBJ", include_bytes!("../../../tests/data/20mm_cube.obj")).unwrap()
    }

    fn generic() -> Plan {
        Profiles::generic().choose(&Choice::default()).unwrap().plan.unwrap()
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
        let sliced = slice(&cube(), &generic(), TIME, &|| false).unwrap();

        assert_eq!((sliced.lines.layer_count(), sliced.layer_tops.len()), (100, 100));
        assert_eq!(sliced.gcode.lines().filter(|line| *line == ";LAYER_CHANGE").count(), 100);
        // What is played back is what is drawn, where it is drawn.
        let (playback, print) =
            (&sliced.playback, sliced.playback.print(&sliced.playback.scale(crate::ColorBy::Speed)));
        assert_eq!(playback.layer_ends().len(), 100);
        // The G-code leaves out points that are almost on a straight line.
        let (drawn, played) = (sliced.lines.len(), print.lines.len());
        assert!(played <= drawn + 20 && played > drawn * 9 / 10, "{played} of {drawn}");

        for (layer, top) in sliced.layer_tops.iter().enumerate() {
            let steps = &playback.steps()[playback.layer(layer)];
            let walls: Vec<_> = steps.iter().filter(|step| step.name() == "Outer wall").collect();
            assert!(!walls.is_empty() && walls.iter().all(|step| (step.to[2] - top).abs() < 0.001));
            assert!(walls.iter().all(|step| step.to[0].abs() < 10.0 && step.to[1].abs() < 10.0));
        }

        assert!((300.0..3600.0).contains(&playback.time()), "{}", playback.time());
        // The filament that the G-code feeds, and the time of the whole print.
        let printer = generic().printer();
        let moves = simulate(&sliced.gcode, &printer, &|| false).unwrap().moves;
        let printing = moves.iter().filter(|step| step.kind == MoveKind::Extrude);
        let fed: f64 = printing.map(|step| f64::from(step.filament)).sum();
        let all = playback.totals.all();
        let length = all.volume / (std::f64::consts::PI * (printer.filament_diameter / 2.0).powi(2));
        assert!((length / fed - 1.0).abs() < 1e-4, "{length} of {fed}");
        assert!((all.time - playback.time()).abs() < 1e-6);
        assert!(sliced.gcode.contains("M104 S0") && sliced.gcode.contains("M140 S0"));
        assert!(sliced.gcode.contains("; for Marlin, 220 × 220 mm, 0.20 mm Standard, Generic PLA\n"));
    }

    #[test]
    fn a_cube_can_be_printed_with_a_profile() {
        // 0.25 mm for the first layer, and 0.2 mm for the others.
        let sliced = slice(&cube(), &example().plan.unwrap(), TIME, &|| false).unwrap();
        let lines: Vec<&str> = sliced.gcode.lines().collect();
        let position = |text: &str| lines.iter().position(|line| line.starts_with(text)).unwrap();
        let places = |axis: char| {
            let words = lines.iter().filter(|line| line.starts_with("G1 ")).flat_map(|line| line.split(' '));
            words.filter_map(move |word| word.strip_prefix(axis)?.parse::<f64>().ok())
        };

        // The profile's own commands, filled in.
        assert!(position("G28") < position("M190 S60") && position("M109 S220") < position("G1 X"));
        assert!(position("; layer 0 at 0.25") < position("; layer 99 at 20.05"));
        assert!(position("; 20.05 mm high") < position("TURN_OFF_HEATERS"));
        assert!(lines.iter().any(|line| line.starts_with("SET_VELOCITY_LIMIT")));
        assert_eq!(lines.iter().filter(|line| **line == ";LAYER_CHANGE").count(), 100);

        // In the middle of the bed, with a skirt around it.
        assert!(places('X').all(|x| (95.0..=125.0).contains(&x)));
        assert!(places('Y').all(|y| (85.0..=115.0).contains(&y)));

        assert_eq!((sliced.layer_tops[0], sliced.layer_tops[99]), (0.25, 20.05));
    }

    #[test]
    fn settings_reach_the_print() {
        let (cube, plan) = (cube(), generic());
        let changed = |key: &'static str, text: &str| {
            let plan = change(&plan, &Changes::from([(key, text.to_owned())])).unwrap();
            slice(&cube, &plan, TIME, &|| false).unwrap()
        };
        let usual = slice(&cube, &plan, TIME, &|| false).unwrap();

        assert_eq!(changed("layer_height", "0.1").lines.layer_count(), 199);
        assert!(changed("sparse_infill_density", "40%").lines.len() > usual.lines.len());

        // Every other one shows in the G-code.
        for (key, text) in [
            ("initial_layer_print_height", "0.3"),
            ("wall_loops", "3"),
            ("top_shell_layers", "6"),
            ("bottom_shell_layers", "6"),
            ("infill_direction", "30"),
            ("sparse_infill_pattern", "grid"),
            ("top_surface_pattern", "rectilinear"),
            ("initial_layer_speed", "11"),
            ("initial_layer_infill_speed", "11"),
            ("outer_wall_speed", "11"),
            ("inner_wall_speed", "11"),
            ("sparse_infill_speed", "11"),
            ("internal_solid_infill_speed", "11"),
            ("top_surface_speed", "11"),
            ("travel_speed", "77"),
            ("skirt_loops", "3"),
        ] {
            assert!(changed(key, text).gcode != usual.gcode, "{key}");
        }
    }

    #[test]
    fn makes_no_gcode_that_cannot_be_printed() {
        let plan = example().plan.unwrap();
        let of_size = |scale: f32| slice(&cube().scaled(scale), &plan, TIME, &|| false).map(|_| ());

        assert!(Model::read("a.stl", b"hello").is_err());
        assert!(Model::read("a.obj", b"v 0 0 0").is_err());
        assert!(of_size(1.0).is_ok());
        // The printer reaches 180 mm, and has a bed of 220 by 200.
        assert!(of_size(9.5).unwrap_err().contains("high"));
        let flat = Model::read("flat.obj", FLAT.as_bytes()).unwrap();
        assert!(slice(&flat, &plan, TIME, &|| false).map(|_| ()).unwrap_err().contains("fit"));
    }

    #[test]
    fn a_model_is_printed_where_it_was_moved_to() {
        let plan = example().plan.unwrap();
        let printed = |at| slice(&cube().moved(at), &plan, TIME, &|| false);
        let middle = |sliced: &Sliced| {
            let lines = sliced.gcode.lines().skip_while(|line| *line != ";LAYER_CHANGE");
            let words =
                lines.filter(|line| line.starts_with("G1 ") && line.contains(" E")).flat_map(|line| line.split(' '));
            let places: Vec<f64> = words.filter_map(|word| word.strip_prefix('X')?.parse().ok()).collect();
            let (low, high) =
                (places.iter().copied().fold(f64::MAX, f64::min), places.iter().copied().fold(0.0, f64::max));
            (low + high) / 2.0
        };

        let (usual, moved) = (printed([0.0; 2]).unwrap(), printed([-40.0, 25.0]).unwrap());
        assert!((middle(&usual) - middle(&moved) - 40.0).abs() < 0.01);
        assert!(printed([105.0, 0.0]).map(|_| ()).unwrap_err().contains("fit"));
    }

    /// Millimetres of filament for each cube of 20 mm, and how far apart the print reaches in x.
    fn printed(at: &[f32]) -> (f64, f64) {
        let mut plate = Plate::default();

        for &x in at {
            let id = plate.add(cube(), [220.0, 200.0]);
            plate.place(id, Placement { at: [x, 0.0], ..Placement::default() });
        }

        let sliced = slice(&plate.joined().unwrap(), &generic(), TIME, &|| false).unwrap();
        // After the first layer, which has the skirt.
        let layers = sliced.gcode.split(";LAYER_CHANGE").skip(2);
        let words = layers.flat_map(str::lines).filter(|line| line.starts_with("G1 X")).map(|line| {
            let word = |axis: char| line.split(' ').find_map(|word| word.strip_prefix(axis)?.parse::<f64>().ok());
            (word('X').unwrap(), word('E').unwrap_or(0.0))
        });
        let (places, filament): (Vec<f64>, Vec<f64>) = words.unzip();
        let (low, high) = (places.iter().copied().fold(f64::MAX, f64::min), places.iter().copied().fold(0.0, f64::max));

        (filament.iter().sum(), high - low)
    }

    #[test]
    fn several_models_are_printed_as_one_each() {
        let (one, width) = printed(&[0.0]);
        let (three, all) = printed(&[-50.0, 0.0, 50.0]);

        assert!((three / one - 3.0).abs() < 0.01, "{three} of {one}");
        assert!((all - width - 100.0).abs() < 0.01);
    }

    #[test]
    fn models_in_the_same_place_are_printed_once() {
        let (one, width) = printed(&[0.0]);
        let (same, _) = printed(&[0.0, 0.0]);
        assert!((same / one - 1.0).abs() < 0.01, "{same} of {one}");

        // Half over each other, they are one block.
        let (half, all) = printed(&[-5.0, 5.0]);
        assert!((1.3..1.5).contains(&(half / one)), "{half} of {one}");
        assert!((all - width - 10.0).abs() < 0.01);
    }

    /// As wide as the bed, with no room for the skirt.
    const FLAT: &str = "v 0 0 0\nv 220 0 0\nv 0 100 0\nv 0 0 5\nf 1 3 2\nf 1 2 4\nf 2 3 4\nf 3 1 4\n";

    #[test]
    fn can_be_stopped() {
        assert!(slice(&cube(), &generic(), TIME, &|| true).is_err());
    }
}
