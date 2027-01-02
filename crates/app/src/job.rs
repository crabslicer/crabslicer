// SPDX-License-Identifier: AGPL-3.0-only

//! From a file to G-code, with nothing of the interface.

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crabslicer_gcode::{
    Ear, ModelSurface, Own, OwnSettings, PrintedLayer, PrintedRegion, SeamPaint, SeamRequests, SeamShape, Solid,
    SurfacePart, make_gcode, plan_layers, starts_on_bed, starts_with_lines,
};
use crabslicer_geometry::{Point, Region, Scale};
use crabslicer_mesh::{Color, Paint, Transform, TriangleMesh, read_obj, read_stl};
use crabslicer_profiles::{LocalTime, Plan};
use crabslicer_simulation::simulate;
use crabslicer_slicing::{LayerHeights, Part, PartKind, SliceParams, find_surfaces_among};
use crabslicer_supports::{
    Model as Supported, ModelRegion, PrintedSupport, Request, Requests, Wish, draw_supports, find_support_areas,
};
use crabslicer_toolpaths::{
    FillArea, FillKind, FillRegion, FillStyle, Infill, LayerWalls, WallKind, WallRegion, anchor_bridges,
    find_region_fill_areas, make_region_infill, make_region_walls, unite_regions,
};
use crabslicer_view::glam::Vec3;
use crabslicer_view::{LineKind, Lines};

use crate::choice::in_words;
use crate::place::Placement;
use crate::playback::Playback;
use crate::settings::{Changes, own_plan};
use crate::zone::Purpose;

/// How often looking for what needs support asks whether to stop, for each layer.
const SUPPORT_STEPS: usize = 3;

/// More than any printer makes of one model.
const MAX_LAYERS: f64 = 10_000.0;

/// With the bed's middle at the origin.
#[derive(Clone)]
pub struct Model {
    /// The file's, without its ending.
    pub name: String,
    pub mesh: Arc<TriangleMesh>,

    /// Width, depth and height in millimetres.
    pub size: [f32; 3],

    /// How far its lowest place is above the bed. What is below the bed is not printed.
    pub lift: f32,
}

impl Model {
    /// Reads an OBJ file when the name says so, otherwise an STL file.
    pub fn read(name: &str, bytes: &[u8]) -> Result<Self, String> {
        let is_obj = name.to_ascii_lowercase().ends_with(".obj");

        let mesh = if is_obj { read_obj(&String::from_utf8_lossy(bytes)) } else { read_stl(bytes) }
            .map_err(|error| error.to_string())?;

        Self::from_mesh(name.rsplit_once('.').map_or(name, |(stem, _)| stem), mesh)
    }

    pub fn from_mesh(name: &str, mut mesh: TriangleMesh) -> Result<Self, String> {
        if mesh.triangles.is_empty() {
            return Err("the file has no triangles".into());
        }

        let size = stand(&mut mesh);

        Ok(Self { name: name.into(), mesh: mesh.into(), size, lift: 0.0 })
    }

    /// How high it reaches above the bed.
    pub fn top(&self) -> f32 {
        self.lift + self.size[2]
    }

    /// How high its middle is above the bed.
    pub fn middle(&self) -> f32 {
        self.lift + self.size[2] / 2.0
    }

    /// Times its size in the file.
    pub fn scaled(&self, scale: f32) -> Self {
        self.placed(&Placement { scale: scale * 100.0, ..Placement::default() })
    }

    /// Scaled and turned, in the middle of the bed.
    pub fn placed(&self, placement: &Placement) -> Self {
        let change = placement.rotation() * (placement.scale / 100.0);
        let vertices = self.mesh.vertices.iter().map(|&vertex| (change * Vec3::from(vertex)).into()).collect();
        let mut mesh = TriangleMesh::new(vertices, self.mesh.triangles.clone());
        let size = stand(&mut mesh);
        let lift = placement.middle.map_or(0.0, |middle| middle - size[2] / 2.0);

        mesh.vertices.iter_mut().for_each(|vertex| vertex[2] += lift);

        Self { name: self.name.clone(), mesh: mesh.into(), size, lift }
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

/// A solid part of a model.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    /// How many triangles of the model are its own, after those of the parts before it.
    pub triangles: usize,

    /// Go over those of the object.
    pub settings: Changes,
}

/// A shape around a model, where it is on the bed if the model is in the middle of that.
#[derive(Clone, Debug)]
pub struct Shape {
    pub purpose: Purpose,
    pub mesh: Arc<TriangleMesh>,

    /// Of [`Purpose::Modify`]: what is printed otherwise inside.
    pub settings: Arc<Changes>,
}

/// A model that is sliced once, and printed in one or more places.
#[derive(Clone)]
pub struct Object {
    pub model: Model,

    /// The parts of the model. None if it is just one.
    pub pieces: Arc<Vec<Piece>>,

    /// Where it should have supports, and where not.
    pub paint: Arc<Paint>,

    /// The same of seams.
    pub seams: Arc<Paint>,

    /// Later ones go over those before them, except that the first one for seams counts most.
    pub zones: Vec<Shape>,

    /// Discs of brim, from the middle of the model. Only used if the settings ask for a painted brim.
    pub ears: Vec<Ear>,

    /// What it is printed with that is not as in the settings of the print.
    pub settings: Arc<Changes>,

    /// The middle of each copy, in millimetres from the middle of the bed.
    pub places: Vec<[f32; 2]>,
}

impl Object {
    /// In the middle of the bed.
    pub fn alone(model: Model) -> Self {
        Self {
            model,
            pieces: Arc::default(),
            paint: Arc::default(),
            seams: Arc::default(),
            zones: Vec::new(),
            ears: Vec::new(),
            settings: Arc::default(),
            places: vec![[0.0; 2]],
        }
    }
}

/// Is told how much is done, from 0 to 1, from any thread and not always in order. Slicing stops when it gives true.
pub type Watch<'a> = &'a (dyn Fn(f32) -> bool + Sync);

/// A part of the work that is watched.
#[derive(Clone, Copy)]
struct Share<'a> {
    watch: Watch<'a>,

    /// What is done when it begins and when it ends.
    from: f32,
    to: f32,
}

impl<'a> Share<'a> {
    fn part(self, from: f32, to: f32) -> Self {
        let at = |part: f32| self.from + (self.to - self.from) * part;
        Self { watch: self.watch, from: at(from), to: at(to) }
    }

    /// Each step asks a number of times whether to stop, which shows how far it is. `times` is how many are usual.
    fn steps(self, times: usize) -> impl Fn() -> bool + Sync + 'a {
        let asked = AtomicUsize::new(0);

        move || {
            let done = asked.fetch_add(1, Ordering::Relaxed) as f32 / times.max(1) as f32;

            (self.watch)(self.part(0.0, done.min(1.0)).to)
        }
    }
}

/// An object with its lines.
struct Made {
    layers: Vec<Vec<Region>>,
    heights: LayerHeights,

    /// How each region of it is printed. At least one.
    plans: Vec<Plan>,

    /// The lines of each region, for every layer.
    walls: Vec<Vec<LayerWalls>>,
    infill: Vec<Vec<Vec<Infill>>>,
    supports: Vec<PrintedSupport>,
    ears: Vec<Ear>,

    /// None if nobody says where they should be.
    seams: Option<SeamRequests>,

    /// If seams should be where it is hard to see them.
    surface: Option<ModelSurface>,

    /// In millimetres.
    model_height: f64,

    /// As the engine counts.
    copies: Vec<Point>,
}

impl Made {
    fn new(object: &Object, plan: &Plan, share: Share) -> Result<Self, String> {
        let Object { model, places, .. } = object;

        let own = match object.settings.is_empty() {
            true => None,
            false => Some(own_plan(plan, &object.settings).map_err(|error| format!("{}: {error}", model.name))?),
        };

        let plan = own.as_ref().unwrap_or(plan);
        let height = f64::from(model.top());

        if height <= 0.0 {
            return Err(format!("all of {} is below the bed", model.name));
        }

        if height / plan.infill.layer_height > MAX_LAYERS {
            return Err(format!("that would be more than {MAX_LAYERS} layers, which is the most that is sliced here"));
        }

        let heights = plan.layer_heights(height);
        // How long a step takes, and how often it asks in each layer, as measured on models that take long.
        let step = |from, to, times: usize| share.part(from, to).steps(times * heights.count());
        let Parts { meshes, settings } = parts_of(object);
        let parts: Vec<Part> =
            meshes.iter().map(|(kind, mesh)| Part { kind: *kind, mesh, transform: Transform::IDENTITY }).collect();

        let own_of = |part: usize| -> Vec<(String, String)> {
            settings[part].iter().map(|(key, text)| ((*key).to_owned(), text.clone())).collect()
        };

        let arrangement =
            plan.arrange(&parts, own_of).map_err(|error| format!("{}: {}", model.name, in_words(error)))?;
        let of_parts = plan.regions_of(Transform::IDENTITY);
        let steps = step(0.0, 0.05, 3 * parts.len());
        let original = arrangement.slice(&parts, &heights.middles(), &of_parts, &steps).map_err(words)?;
        let plans = arrangement.settings;
        let count = plans.len();
        let layers = unite_regions(&original).map_err(words)?;
        let of_walls: Vec<_> = plans.iter().map(|plan| &plan.walls).collect();
        let anchored = anchor_bridges(&original, &layers, &of_walls).map_err(words)?;
        let steps = step(0.05, 0.1, count);

        let surfaces = plans
            .iter()
            .zip(&anchored)
            .map(|(plan, own)| find_surfaces_among(own, &layers, &plan.surfaces, &steps))
            .collect::<Result<Vec<_>, _>>()
            .map_err(words)?;

        // Fitting the widths of the walls takes longer, and is asked about less often.
        let is_fitted = plans.iter().any(|plan| plan.walls.variable_width.is_some());
        let (walled, times) = if is_fitted { (0.4, 2) } else { (0.2, 4) };
        let groups = Plan::wall_groups(&plans);

        let of_walls: Vec<WallRegion> = (0..count)
            .map(|region| WallRegion {
                layers: &anchored[region],
                original: &original[region],
                params: &plans[region].walls,
                group: groups[region],
            })
            .collect();

        let walls = make_region_walls(&of_walls, &layers, &step(0.1, walled, times * count)).map_err(words)?;
        let has_walls = |layer: &LayerWalls| layer.islands.iter().any(|island| !island.is_empty());

        if !walls.iter().flatten().any(has_walls) {
            return Err(format!("all of {} is thinner than a line", model.name));
        }

        let of_fills: Vec<FillRegion> = (0..count)
            .map(|region| FillRegion {
                layers: &anchored[region],
                surfaces: &surfaces[region],
                walls: &walls[region],
                params: &plans[region].infill,
                speeds: plans[region].line_speeds(),
            })
            .collect();

        let is_cancelled = step(walled, 0.8, 5 * count);
        let areas = find_region_fill_areas(&of_fills, &layers, &heights, &is_cancelled).map_err(words)?;
        let of_areas: Vec<&[Vec<FillArea>]> = areas.iter().map(Vec::as_slice).collect();

        let styles: Vec<FillStyle> =
            plans.iter().map(|plan| FillStyle { params: &plan.infill, speeds: plan.line_speeds() }).collect();

        let filled = if plan.supports.is_some() { 0.85 } else { 1.0 };
        let infill = make_region_infill(&of_areas, &heights, &styles, &step(0.8, filled, count)).map_err(words)?;

        let scaled = |value: f32| plan.infill.scale.scaled(value.into()).round() as i64;
        let copies: Vec<Point> = places.iter().map(|&[x, y]| Point::new(scaled(x), scaled(y))).collect();

        let supports = match &plan.supports_beside(&object.ears) {
            Some(params) => {
                let regions: Vec<ModelRegion> = (0..count)
                    .map(|region| ModelRegion {
                        layers: &original[region],
                        surfaces: &surfaces[region],
                        walls: &walls[region],
                        areas: &areas[region],
                        fills: &infill[region],
                        lines: plans[region].model_lines(),
                    })
                    .collect();

                let bed = &plan.bed_around(&copies)[..];
                let size = [model.size[0], model.size[1]].map(scaled);
                let requests = &requests_of(object, &heights, plan.infill.scale, &step(filled, 0.86, 1))?;

                let model = Supported { heights: &heights, layers: &layers, regions: &regions, bed, size, requests };

                let areas = find_support_areas(&model, params, &step(0.86, 0.95, SUPPORT_STEPS)).map_err(words)?;

                draw_supports(&model, areas, params, &step(0.95, 1.0, 1)).map_err(words)?
            }
            None => Vec::new(),
        };

        let ears = object.ears.clone();
        let seams = seams_of(object, &heights, &of_parts.slice, &step(1.0, 1.0, 1))?;

        let surface = match plan.gcode.seam_position.needs_surface() {
            true => Some(surface_of(&parts, &step(1.0, 1.0, 1))?),
            false => None,
        };

        Ok(Self { layers, heights, plans, walls, infill, supports, ears, seams, surface, model_height: height, copies })
    }

    fn solid(&self) -> Solid<'_> {
        Solid {
            layers: &self.layers,
            heights: &self.heights,
            model_height: self.model_height,
            has_lines_on_bed: self
                .walls
                .iter()
                .zip(&self.infill)
                .any(|(walls, infill)| starts_with_lines(walls, infill)),
            copies: &self.copies,
            supports: &self.supports,
            ears: &self.ears,
            seams: self.seams.as_ref(),
            surface: self.surface.as_ref(),
            own: self.plans.first().map(own_settings),
        }
    }

    /// `numbers` has those of all regions of the print that are still to come.
    fn regions(&self, numbers: &mut impl Iterator<Item = usize>) -> Vec<PrintedRegion<'_>> {
        let lines = self.walls.iter().zip(&self.infill).zip(&self.plans);

        lines
            .zip(numbers)
            .map(|(((walls, infill), plan), number)| PrintedRegion {
                walls,
                infill,
                own: Some(own_settings(plan)),
                number,
            })
            .collect()
    }

    /// What the object has in a layer of the print, for each copy.
    fn add_lines(&self, own: Own, lines: &mut Lines, top: f32, scale: Scale) {
        if let Some(support) = own.support.and_then(|support| self.supports.get(support)) {
            self.add_support(support, lines, top, scale);
        }

        let Some(layer) = own.layer else { return };
        let walls = || self.walls.iter().filter_map(|walls| walls.get(layer));
        let infill = || self.infill.iter().filter_map(|infill| infill.get(layer)).flatten();

        if layer >= self.heights.count() {
            return;
        }

        let height = self.heights.height(layer) as f32;

        for &copy in &self.copies {
            for path in walls().flat_map(|walls| walls.islands.iter().flatten()).flat_map(|wall| &wall.paths) {
                let kind = match path.kind {
                    WallKind::Outer => LineKind::OuterWall,
                    WallKind::Inner => LineKind::InnerWall,
                    WallKind::Overhang => LineKind::Overhang,
                };

                lines.add_path(places(&path.points, copy, scale), top, path.flow.width(), height, kind);
            }

            for infill in infill() {
                let kind = match infill.kind {
                    FillKind::Sparse => LineKind::Sparse,
                    FillKind::Solid => LineKind::Solid,
                    FillKind::Top => LineKind::Top,
                    FillKind::Bottom => LineKind::Bottom,
                    FillKind::Bridge | FillKind::InternalBridge => LineKind::Bridge,
                };

                for path in &infill.paths {
                    lines.add_path(places(path, copy, scale), top, infill.flow.width(), height, kind);
                }
            }
        }
    }
}

impl Made {
    fn add_support(&self, support: &PrintedSupport, lines: &mut Lines, top: f32, scale: Scale) {
        for &copy in &self.copies {
            for line in support.parts.iter().flat_map(|part| &part.lines) {
                let kind = if line.is_dense { LineKind::SupportInterface } else { LineKind::Support };

                for piece in &line.pieces {
                    let (width, height) = (piece.flow.width(), support.height as f32);

                    lines.add_path(places(&piece.path, copy, scale), top, width, height, kind);
                }
            }
        }
    }
}

fn own_settings(plan: &Plan) -> OwnSettings<'_> {
    OwnSettings { print: &plan.infill, gcode: &plan.gcode }
}

/// What an object is put together from, and what each of that is printed with.
struct Parts<'a> {
    meshes: Vec<(PartKind, Cow<'a, TriangleMesh>)>,
    settings: Vec<&'a Changes>,
}

fn parts_of(object: &Object) -> Parts<'_> {
    static NONE: Changes = Changes::new();

    let whole = &object.model.mesh;
    let mut parts = Parts { meshes: Vec::new(), settings: Vec::new() };
    let mut first = 0;

    if object.pieces.is_empty() {
        parts.meshes.push((PartKind::Solid, Cow::Borrowed(&**whole)));
        parts.settings.push(&NONE);
    }

    for piece in object.pieces.iter() {
        let own = whole.triangles.iter().skip(first).take(piece.triangles).copied().collect();
        first += piece.triangles;
        parts.meshes.push((PartKind::Solid, Cow::Owned(TriangleMesh::new(whole.vertices.clone(), own))));
        parts.settings.push(&piece.settings);
    }

    for shape in &object.zones {
        let kind = match shape.purpose {
            Purpose::Wanted | Purpose::Blocked | Purpose::Seam(_) => continue,
            Purpose::Cut => PartKind::Negative,
            Purpose::Modify => PartKind::Modifier,
        };

        parts.meshes.push((kind, Cow::Borrowed(&*shape.mesh)));
        parts.settings.push(&shape.settings);
    }

    parts
}

/// Where a model should have supports and where not, for each layer.
fn requests_of(
    object: &Object,
    heights: &LayerHeights,
    scale: Scale,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Requests, String> {
    let Object { model, paint, zones, .. } = object;

    if paint.is_empty() && zones.iter().all(|shape| shape.purpose.wish().is_none()) {
        return Ok(Requests::default());
    }

    let [wanted, blocked] = [Color::WANTED, Color::BLOCKED].map(|color| paint.painted(&model.mesh, color));
    let (wanted, blocked) = (wanted.map_err(words)?, blocked.map_err(words)?);
    let faces = [Request::Faces(Wish::Wanted, &wanted), Request::Faces(Wish::Blocked, &blocked)];
    let shapes = zones.iter().filter_map(|shape| Some(Request::Shape(shape.purpose.wish()?, &shape.mesh)));
    let all: Vec<Request> = shapes.chain(faces).collect();
    let params = SliceParams { scale, ..SliceParams::default() };

    Requests::new(&all, &heights.middles(), &params, is_cancelled).map_err(words)
}

/// What an object looks like, with what is cut out of it.
fn surface_of(parts: &[Part], is_cancelled: &(dyn Fn() -> bool + Sync)) -> Result<ModelSurface, String> {
    let seen = parts.iter().filter(|part| part.kind != PartKind::Modifier);

    let parts: Vec<SurfacePart> = seen
        .map(|part| SurfacePart {
            mesh: part.mesh,
            transform: part.transform,
            is_cut_out: part.kind == PartKind::Negative,
        })
        .collect();

    ModelSurface::new(&parts, &Transform::IDENTITY, is_cancelled).map_err(words)
}

/// Where its seams should be and where not. None if nobody says so.
fn seams_of(
    object: &Object,
    heights: &LayerHeights,
    params: &SliceParams,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Option<SeamRequests>, String> {
    let mut shapes = Vec::new();

    for shape in &object.zones {
        if let Purpose::Seam(kind) = shape.purpose {
            let shape = SeamShape::new(kind, &shape.mesh, &heights.middles(), params, is_cancelled);
            shapes.push(shape.map_err(words)?);
        }
    }

    if shapes.is_empty() && object.seams.is_empty() {
        return Ok(None);
    }

    let paint = SeamPaint::new(&[(&object.model.mesh, &object.seams)], &params.transform).map_err(words)?;

    Ok(Some(SeamRequests { paint, shapes }))
}

fn words(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// Everything the printer needs to print the objects where they are on the bed, and the lines to show. `time` is now.
pub fn slice(objects: &[Object], plan: &Plan, time: LocalTime, watch: Watch) -> Result<Sliced, String> {
    let name = objects.first().map_or("", |object| &object.model.name);
    let all = Share { watch, from: 0.0, to: 1.0 };
    let each = |index: usize| index as f32 / objects.len() as f32;
    let make = |(index, object)| Made::new(object, plan, all.part(0.0, 0.8).part(each(index), each(index + 1)));
    let made: Vec<Made> = objects.iter().enumerate().map(make).collect::<Result<_, _>>()?;
    let solids: Vec<Solid> = made.iter().map(Made::solid).collect();

    if let Some(index) = solids.iter().position(|solid| !starts_on_bed(solid)) {
        let name = &objects[index].model.name;

        return Err(format!("nothing of {name} is on the bed. Turn on supports, or place it lower"));
    }

    let facts = plan.facts(name, time, &solids).map_err(in_words)?;
    plan.check_place(&facts, &solids).map_err(in_words)?;
    let custom = plan.custom_gcode(&facts).map_err(words)?;

    let mut numbers = Plan::numbers(made.iter().flat_map(|made| &made.plans)).into_iter();
    let regions: Vec<Vec<PrintedRegion>> = made.iter().map(|made| made.regions(&mut numbers)).collect();

    let printed: Vec<_> =
        solids.iter().zip(&regions).map(|(&solid, regions)| crabslicer_gcode::Object { solid, regions }).collect();

    let is_cancelled = all.part(0.8, 0.9).steps(2 * facts.layer_count());
    let gcode = make_gcode(&printed, &plan.infill, &plan.gcode, &custom, &is_cancelled).map_err(words)?;
    let header = format!("; generated by CrabSlicer {}\n", env!("CARGO_PKG_VERSION"));
    let names = ["printer_settings_id", "print_settings_id", "filament_settings_id"];
    let profiles = format!("; for {}\n", names.map(|key| plan.settings.text(key)).join(", "));
    let gcode = [&header, &profiles, &gcode.start[..], &gcode.layers.concat(), &gcode.end].concat();

    // Those without a line are not in the G-code either.
    let layers: Vec<PrintedLayer> = plan_layers(&solids).into_iter().filter(|layer| layer.is_printed).collect();
    let layer_tops: Vec<f32> = layers.iter().map(|layer| layer.top as f32).collect();
    let mut lines = Lines::default();

    for (layer, &top) in layers.iter().zip(&layer_tops) {
        for (made, &own) in made.iter().zip(&layer.of_solids) {
            made.add_lines(own, &mut lines, top, plan.infill.scale);
        }

        lines.end_layer();
    }

    // It asks after so many lines, and not for each layer.
    let is_cancelled = all.part(0.9, 1.0).steps(gcode.lines().count() / 4096);
    let simulation = simulate(&gcode, &plan.printer(), &is_cancelled).map_err(words)?;
    let playback = Playback::new(&simulation, layer_tops.len(), middle_of_bed(plan));

    Ok(Sliced { lines, layer_tops, gcode, playback })
}

/// As the printer counts, in millimetres.
pub fn middle_of_bed(plan: &Plan) -> [f32; 2] {
    let (low, high) = plan.settings.bed();
    [0, 1].map(|axis| (high[axis] + low[axis]) as f32 / 2.0)
}

fn places(points: &[Point], copy: Point, scale: Scale) -> impl Iterator<Item = [f32; 2]> {
    let places = points.iter().map(move |point| [point.x + copy.x, point.y + copy.y]);
    places.map(move |place| place.map(|value| (value as f64 * scale.mm_per_unit()) as f32))
}

#[cfg(test)]
mod tests {
    use crabslicer_gcode::SeamKind;
    use crabslicer_simulation::MoveKind;

    use crate::choice::tests::example;
    use crate::choice::{Choice, Profiles};
    use crate::plate::Plate;
    use crate::settings::{Changes, change};

    use super::*;
    use crate::playback::{At, Extras};

    const TIME: LocalTime = LocalTime { year: 2026, month: 3, day: 14, hour: 15, minute: 9, second: 26 };

    fn cube() -> Model {
        Model::read("Cube.OBJ", include_bytes!("../../../tests/data/20mm_cube.obj")).unwrap()
    }

    fn generic() -> Plan {
        Profiles::generic().choose(&Choice::default()).unwrap().plan.unwrap()
    }

    #[test]
    fn ears_are_printed_when_the_brim_is_painted() {
        let plan = example().plan.unwrap();
        let object = Object { ears: vec![Ear { at: [10.0, 10.0], radius: 5.0 }], ..Object::alone(cube()) };

        let has_brim = |kind: &str| {
            let changes = Changes::from([("brim_type", kind.to_owned()), ("brim_width", "0".to_owned())]);
            let plan = change(&plan, &changes).unwrap();

            slice(std::slice::from_ref(&object), &plan, TIME, &|_| false).unwrap().gcode.contains(";TYPE:Brim")
        };

        assert!(has_brim("painted"));
        assert!(!has_brim("outer_only"));
    }

    #[test]
    fn an_object_is_printed_with_its_own_settings() {
        let plan = example().plan.unwrap();
        let plan = change(&plan, &Changes::from([("brim_type", "no_brim".to_owned())])).unwrap();
        let height = plan.infill.layer_height;

        let sliced = |own: Changes| {
            let beside = Object { settings: own.into(), places: vec![[40.0, 0.0]], ..Object::alone(cube()) };

            slice(&[Object::alone(cube()), beside], &plan, TIME, &|_| false)
        };

        let with_brim = [("brim_type", "outer_only"), ("brim_width", "4")].map(|(key, text)| (key, text.to_owned()));
        let (plain, finer) = (sliced(Changes::new()).unwrap(), format!("{}", height / 2.0));
        let finer = sliced(Changes::from([("layer_height", finer)])).unwrap();

        assert!(!plain.gcode.contains(";TYPE:Brim"));
        assert!(sliced(with_brim.into()).unwrap().gcode.contains(";TYPE:Brim"));

        // All but the first layer are two of the other.
        assert_eq!(finer.layer_tops.len(), 2 * plain.layer_tops.len() - 1);

        let error = sliced(Changes::from([("layer_height", "9".to_owned())])).err().unwrap();

        assert!(error.starts_with("Cube: "), "{error}");
    }

    fn slice_alone(model: &Model, plan: &Plan) -> Result<Sliced, String> {
        slice(&[Object::alone(model.clone())], plan, TIME, &|_| false)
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
        let sliced = slice_alone(&cube(), &generic()).unwrap();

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

        // Each layer has one outer wall.
        let end = At { done: playback.steps().len(), into: 0.0 };
        let extras = Extras { seams: true, ..Extras::default() };

        assert_eq!(playback.moment(end, extras, &playback.scale(crate::ColorBy::Speed)).marks[2], [0, 100]);

        for (done, step) in playback.steps().iter().enumerate() {
            for part in [0.0, 0.3, 0.999] {
                let at = At { done, into: f64::from(step.time) * part };
                let points = playback.graph(at, 0.5).into_iter().flat_map(|piece| piece.points);

                assert!(playback.nozzle(at).into_iter().chain(points.flatten()).all(f32::is_finite));
            }
        }

        // There is something to say about each line, and the printer needs no macros.
        for (index, line) in sliced.gcode.lines().enumerate() {
            let said = crate::explain::explain(line, playback.deed_of_line(index + 1).as_ref());

            assert!(said.is_empty() == line.trim().is_empty(), "{line}");

            assert!(
                !said.contains("special command") && !said.contains("in your printer") && !said.contains("NaN"),
                "{line}: {said}"
            );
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
    fn supports_can_be_turned_on_and_are_drawn() {
        let model = Model::read("Overhang.obj", include_bytes!("../../../tests/data/overhang.obj")).unwrap();

        let with = |changes: &[(&'static str, &str)]| {
            let changes: Changes = changes.iter().map(|&(key, text)| (key, text.to_owned())).collect();

            slice_alone(&model, &change(&generic(), &changes).unwrap()).unwrap()
        };

        let plain = with(&[("enable_support", "0")]);
        let supported = with(&[("enable_support", "1"), ("support_top_z_distance", "0.15")]);
        let trees = with(&[("enable_support", "1"), ("support_type", "tree(auto)")]);

        assert!(!plain.gcode.contains(";TYPE:Support"));
        assert!(supported.gcode.contains(";TYPE:Support\n") && supported.gcode.contains(";TYPE:Support interface\n"));

        assert!(trees.gcode.contains(";TYPE:Support\n") && trees.gcode.contains(";TYPE:Support interface\n"));

        // Trees have the layers of the model.
        assert_eq!(trees.layer_tops.len(), plain.layer_tops.len());

        // Each layer that is printed is drawn and played back, also those that are only of supports.
        let count = supported.gcode.lines().filter(|line| *line == ";LAYER_CHANGE").count();

        assert!(count > plain.layer_tops.len());
        assert_eq!((supported.lines.layer_count(), supported.layer_tops.len()), (count, count));
        assert_eq!(supported.playback.layer_ends().len(), count);
        assert!(supported.layer_tops.is_sorted());

        for name in ["Support", "Support interface"] {
            assert!(supported.playback.steps().iter().any(|step| step.name() == name), "{name}");
            assert!(!plain.playback.steps().iter().any(|step| step.name() == name), "{name}");
        }

        for (layer, top) in supported.layer_tops.iter().enumerate() {
            let steps = &supported.playback.steps()[supported.playback.layer(layer)];
            let mut printed = steps.iter().filter(|step| step.name().starts_with("Support"));

            assert!(printed.all(|step| (step.to[2] - top).abs() < 0.001));
        }
    }

    #[test]
    fn supports_are_where_they_are_painted() {
        let model = Model::read("Overhang.obj", include_bytes!("../../../tests/data/overhang.obj")).unwrap();

        let print = |color: Option<Color>, kind: &str| {
            let changes = Changes::from([("enable_support", "1".to_owned()), ("support_type", kind.to_owned())]);
            let mut paint = Paint::default();

            for triangle in 0..model.mesh.triangles.len() {
                paint.set(triangle, color.unwrap_or(Color::NONE));
            }

            let object = Object { paint: paint.into(), ..Object::alone(model.clone()) };

            slice(&[object], &change(&generic(), &changes).unwrap(), TIME, &|_| false).unwrap().gcode
        };

        for (auto, manual) in [("normal(auto)", "normal(manual)"), ("tree(auto)", "tree(manual)")] {
            assert!(print(None, auto).contains(";TYPE:Support"));
            assert!(!print(Some(Color::BLOCKED), auto).contains(";TYPE:Support"));
            assert!(!print(None, manual).contains(";TYPE:Support"));
            assert!(print(Some(Color::WANTED), manual).contains(";TYPE:Support"));
        }
    }

    #[test]
    fn supports_are_where_shapes_ask_for_them() {
        let model = Model::read("Overhang.obj", include_bytes!("../../../tests/data/overhang.obj")).unwrap();
        let cube = Model::read("Cube.obj", include_bytes!("../../../tests/data/20mm_cube.obj")).unwrap();

        // Around all of the model.
        let around: Arc<TriangleMesh> = cube.scaled(100.0).mesh;

        let print = |purpose: Option<Purpose>, kind: &str| {
            let changes = Changes::from([("enable_support", "1".to_owned()), ("support_type", kind.to_owned())]);
            let shape = |purpose| Shape { purpose, mesh: around.clone(), settings: Arc::default() };
            let zones = purpose.map(shape).into_iter().collect();
            let object = Object { zones, ..Object::alone(model.clone()) };

            slice(&[object], &change(&generic(), &changes).unwrap(), TIME, &|_| false).unwrap().gcode
        };

        for (auto, manual) in [("normal(auto)", "normal(manual)"), ("tree(auto)", "tree(manual)")] {
            assert!(!print(Some(Purpose::Blocked), auto).contains(";TYPE:Support"));
            assert!(!print(None, manual).contains(";TYPE:Support"));
            assert!(print(Some(Purpose::Wanted), manual).contains(";TYPE:Support"));
        }
    }

    /// How far to the right and to the back of the middle the seams of the outer walls are.
    fn seams_in(gcode: &str, plan: &Plan) -> Vec<[f32; 2]> {
        let middle = middle_of_bed(plan);
        let lines: Vec<&str> = gcode.lines().collect();
        let starts = lines.iter().enumerate().filter(|(_, line)| **line == ";TYPE:Outer wall");

        let places = starts.filter_map(|(index, _)| {
            // It travels there before.
            let travel = lines[..index].iter().rev().find(|line| line.starts_with("G1 X"))?;
            let mut words = travel.split(' ').skip(1).map(|word| word[1..].parse::<f32>().unwrap());

            Some([words.next()? - middle[0], words.next()? - middle[1]])
        });

        places.collect()
    }

    fn with_seams(position: &str) -> Plan {
        change(&generic(), &Changes::from([("seam_position", position.to_owned())])).unwrap()
    }

    #[test]
    fn seams_are_where_the_settings_say() {
        let seams = |position: &str| {
            let plan = with_seams(position);

            seams_in(&slice(&[Object::alone(cube())], &plan, TIME, &|_| false).unwrap().gcode, &plan)
        };

        let is_corner = |[x, y]: &[f32; 2]| x.abs() > 9.0 && y.abs() > 9.0;

        for position in ["nearest", "aligned", "aligned_back", "back"] {
            let seams = seams(position);

            assert!(seams.len() > 50 && seams.iter().all(is_corner), "{position}: {seams:?}");
        }

        for position in ["aligned_back", "back"] {
            assert!(seams(position).iter().all(|[_, y]| *y > 9.0), "{position}");
        }

        let by_chance = seams("random");

        assert!(by_chance.iter().filter(|seam| is_corner(seam)).count() < by_chance.len() / 2);
    }

    /// Seams are at the back, unless something says otherwise.
    #[test]
    fn seams_are_where_they_are_asked_for() {
        let front = |mesh: &TriangleMesh, triangle: &[u32; 3]| {
            triangle.iter().all(|&corner| (mesh.vertices[corner as usize][1] + 10.0).abs() < 1e-3)
        };

        let mut small = TriangleMesh::clone(&cube().mesh);

        // Around a part of the front.
        for [x, y, z] in &mut small.vertices {
            [*x, *y, *z] = [*x / 4.0, *y / 4.0 - 10.0, *z * 2.0 - 5.0];
        }

        let small = Arc::new(small);

        let seams = |is_painted: bool, kind: Option<SeamKind>| {
            let model = cube();
            let mut paint = Paint::default();

            for (index, triangle) in model.mesh.triangles.iter().enumerate() {
                if is_painted && front(&model.mesh, triangle) {
                    paint.set(index, Color::WANTED);
                }
            }

            let shape = |kind| Shape { purpose: Purpose::Seam(kind), mesh: small.clone(), settings: Arc::default() };
            let zones = kind.map(shape).into_iter().collect();
            let object = Object { seams: paint.into(), zones, ..Object::alone(model) };
            let plan = with_seams("back");

            seams_in(&slice(&[object], &plan, TIME, &|_| false).unwrap().gcode, &plan)
        };

        let plain = seams(false, None);

        assert!(plain.len() > 50 && plain.iter().all(|[_, y]| *y > 9.0));
        assert!(seams(true, None).iter().all(|[_, y]| *y < -9.0));
        assert!(seams(false, Some(SeamKind::Wanted)).iter().all(|[x, y]| *y < -9.0 && x.abs() < 2.6));
        assert!(seams(false, Some(SeamKind::Center)).iter().all(|[x, y]| *y < -9.0 && x.abs() < 0.1));
        assert!(seams(false, Some(SeamKind::Left)).iter().all(|[x, y]| *y < -9.0 && (x + 2.5).abs() < 0.1));
        assert!(seams(false, Some(SeamKind::Right)).iter().all(|[x, y]| *y < -9.0 && (x - 2.5).abs() < 0.1));
        assert_eq!(seams(false, Some(SeamKind::Neutral)), plain);
    }

    /// How much filament a print takes, in millimetres.
    fn filament(sliced: &Sliced) -> f64 {
        let moves = sliced.gcode.lines().filter(|line| line.starts_with("G1 X"));
        let pushed = moves.filter_map(|line| line.split_once(" E")?.1.split(' ').next()?.parse::<f64>().ok());

        pushed.filter(|&length| length > 0.0).sum()
    }

    #[test]
    fn shapes_cut_and_have_settings_of_their_own() {
        let plan = example().plan.unwrap();

        // The upper half of the cube.
        let mut half = TriangleMesh::clone(&cube().mesh);
        half.vertices.iter_mut().for_each(|[_, _, z]| *z = if *z > 1.0 { 21.0 } else { 10.0 });
        let half = Arc::new(half);

        let used = |shapes: &[(Purpose, &[(&'static str, &str)])]| {
            let shape = |(purpose, own): &(Purpose, &[(&'static str, &str)])| Shape {
                purpose: *purpose,
                mesh: half.clone(),
                settings: Arc::new(own.iter().map(|(key, text)| (*key, text.to_string())).collect()),
            };

            let object = Object { zones: shapes.iter().map(shape).collect(), ..Object::alone(cube()) };

            filament(&slice(&[object], &plan, TIME, &|_| false).unwrap())
        };

        let dense: (Purpose, &[_]) = (Purpose::Modify, &[("sparse_infill_density", "90%"), ("wall_loops", "4")]);
        let plain = used(&[]);

        assert_eq!(used(&[(Purpose::Modify, &[])]), plain);
        assert!(used(&[dense]) > 1.3 * plain);
        assert!(used(&[(Purpose::Cut, &[])]) < 0.7 * plain);

        // Nothing is left to modify.
        let both = used(&[(Purpose::Cut, &[]), dense]);

        assert!((both - used(&[(Purpose::Cut, &[])])).abs() < 0.01);
    }

    #[test]
    fn parts_have_settings_of_their_own() {
        let plan = example().plan.unwrap();
        let one = cube().mesh;
        let mut both = TriangleMesh::clone(&one);
        let first = both.vertices.len() as u32;
        both.vertices.extend(one.vertices.iter().map(|[x, y, z]| [x + 20.0, *y, *z]));
        both.triangles.extend(one.triangles.iter().map(|corners| corners.map(|corner| corner + first)));
        let both = Model::from_mesh("Two", both).unwrap();

        let used = |own: [Changes; 2]| {
            let pieces = own.map(|settings| Piece { triangles: one.triangles.len(), settings });
            let object = Object { pieces: Arc::new(pieces.into()), ..Object::alone(both.clone()) };

            filament(&slice(&[object], &plan, TIME, &|_| false).unwrap())
        };

        let dense = Changes::from([("sparse_infill_density", "90%".to_owned())]);
        let [none, one, all] =
            [[Changes::new(), Changes::new()], [Changes::new(), dense.clone()], [dense.clone(), dense]].map(used);

        assert!(none < one && one < all, "{none} {one} {all}");
    }

    #[test]
    fn a_cube_can_be_printed_with_a_profile() {
        // 0.25 mm for the first layer, and 0.2 mm for the others.
        let sliced = slice_alone(&cube(), &example().plan.unwrap()).unwrap();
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

            slice_alone(&cube, &plan).unwrap()
        };

        let usual = slice_alone(&cube, &plan).unwrap();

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
        let of_size = |scale: f32| slice_alone(&cube().scaled(scale), &plan).map(|_| ());

        assert!(Model::read("a.stl", b"hello").is_err());
        assert!(Model::read("a.obj", b"v 0 0 0").is_err());
        assert!(of_size(1.0).is_ok());
        // The printer reaches 180 mm, and has a bed of 220 by 200.
        assert!(of_size(9.5).unwrap_err().contains("high"));

        let flat = Model::read("flat.obj", FLAT.as_bytes()).unwrap();

        assert!(slice_alone(&flat, &plan).map(|_| ()).unwrap_err().contains("fit"));
    }

    #[test]
    fn a_model_is_printed_where_it_was_moved_to() {
        let plan = example().plan.unwrap();
        let printed = |at| slice(&[Object { places: vec![at], ..Object::alone(cube()) }], &plan, TIME, &|_| false);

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

    /// Cubes of 20 mm with these heights, and where they are.
    fn plate(cubes: &[(f32, f32)]) -> Vec<Object> {
        let mut plate = Plate::default();

        plate.add(cube(), [220.0, 200.0]);
        plate.copy_selected(cubes.len() - 1, [220.0, 200.0]);

        for (index, &(height, x)) in cubes.iter().enumerate() {
            let placement = Placement { at: [x, 0.0], scale: height * 5.0, ..Placement::default() };
            plate.place(plate.items()[index].id, placement);
        }

        plate.objects()
    }

    /// For each layer, where it prints: the middles of the cubes, one after the other. Without the skirt.
    fn visits(sliced: &Sliced, middles: &[f32]) -> Vec<Vec<f32>> {
        let steps = sliced.playback.steps();
        let nearest = |x: f32| *middles.iter().min_by(|a, b| (*a - x).abs().total_cmp(&(*b - x).abs())).unwrap();

        (0..sliced.layer_tops.len())
            .map(|layer| {
                let printed = steps[sliced.playback.layer(layer)].iter();
                let printed = printed.filter(|step| step.name().contains("wall") || step.name().contains("infill"));
                let mut visits: Vec<f32> = printed.map(|step| nearest(step.to[0])).collect();
                visits.dedup();

                visits
            })
            .collect()
    }

    #[test]
    fn slicing_tells_how_far_it_is() {
        let told = std::sync::Mutex::new(Vec::new());

        let watch = |done| {
            told.lock().unwrap().push(done);

            false
        };

        slice(&plate(&[(20.0, -50.0), (10.0, 50.0)]), &generic(), TIME, &watch).unwrap();

        let mut told = told.into_inner().unwrap();
        told.sort_by(f32::total_cmp);

        assert!(told[0] >= 0.0 && told[told.len() - 1] <= 1.0 && told[told.len() - 1] > 0.85);
        // Without large leaps.
        assert!(told.windows(2).all(|pair| pair[1] - pair[0] < 0.1), "{told:?}");
    }

    #[test]
    fn each_model_is_finished_before_the_next_in_a_layer() {
        let objects = plate(&[(20.0, -50.0), (20.0, 0.0), (10.0, 50.0)]);

        // The first two are one object, which is sliced once.
        assert_eq!(objects.iter().map(|object| object.places.len()).collect::<Vec<_>>(), [2, 1]);

        let sliced = slice(&objects, &generic(), TIME, &|_| false).unwrap();
        let visits = visits(&sliced, &[-50.0, 0.0, 50.0]);

        assert_eq!(visits.len(), 100);

        for (layer, mut visits) in visits.into_iter().enumerate() {
            visits.sort_by(f32::total_cmp);

            // The low one is done halfway.
            assert_eq!(visits, if layer < 50 { &[-50.0, 0.0, 50.0][..] } else { &[-50.0, 0.0] }, "{layer}");
        }
    }

    #[test]
    fn a_model_is_the_same_whatever_else_is_on_the_bed() {
        let filament = |cubes: &[(f32, f32)]| {
            let sliced = slice(&plate(cubes), &generic(), TIME, &|_| false).unwrap();
            // After the first layer, which has the skirt.
            let layers = sliced.gcode.split(";LAYER_CHANGE").skip(2).flat_map(str::lines);
            let moves = layers.filter(|line| line.starts_with("G1 X"));

            let fed =
                moves.filter_map(|line| line.split(' ').find_map(|word| word.strip_prefix('E')?.parse::<f64>().ok()));

            (fed.sum::<f64>(), sliced.lines.len())
        };

        let (one, lines) = filament(&[(20.0, 0.0)]);

        for cubes in [[(20.0, -50.0), (20.0, 50.0)], [(20.0, -5.0), (20.0, 5.0)]] {
            // Also when they overlap: then both are printed.
            let (both, all) = filament(&cubes);

            assert!((both / one - 2.0).abs() < 0.01, "{both} of {one}");
            assert_eq!(all, 2 * lines);
        }
    }

    /// As wide as the bed, with no room for the skirt.
    const FLAT: &str = "v 0 0 0\nv 220 0 0\nv 0 100 0\nv 0 0 5\nf 1 3 2\nf 1 2 4\nf 2 3 4\nf 3 1 4\n";

    #[test]
    fn can_be_stopped() {
        assert!(slice(&[Object::alone(cube())], &generic(), TIME, &|_| true).is_err());
    }
}
