// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: GCode.cpp.

//! Prints layer after layer: which line comes next, how the head gets there, and how fast.

use std::f64::consts::PI;
use std::fmt::Write;
use std::sync::Arc;

use crabslicer_clipper::{FillRule, Operation, clip};
use crabslicer_geometry::{Bounds, Point, Polygon, Region, Scale, path_length, simplify_path};
use crabslicer_slicing::LayerHeights;
use crabslicer_supports::PrintedSupport;
use crabslicer_toolpaths::{
    Flow, Infill, InfillParams, LayerWalls, order_by_distance, order_round_trip, order_with_least_travel, shorten,
};

use crate::brim::{self, Brims, make_brims};
use crate::cooling::{
    Cooler, INTERNAL_BRIDGE_END, INTERNAL_BRIDGE_START, LINE_END, OUTER_WALL, OVERHANG_END, OVERHANG_START, SET_SPEED,
    SUPPORT_INTERFACE_END, SUPPORT_INTERFACE_START, WIPE,
};
use crate::format::general;
use crate::layers::{PrintedLayer, count_support, plan_layers, skirt_heights};
use crate::lines::{Line, Loop, Role};
use crate::outline_tree::OutlineTree;
use crate::overhangs::{Step, cut_at_overhangs};
use crate::params::{Cooling, Ear, Flavor, GcodeParams, SpeedShare};
use crate::seams::{LayerInput, SeamRequests, Seams};
use crate::skirt::{SkirtLines, convex_hull, make_skirt, start_at};
use crate::supports::{SupportFills, Thread, covered, stays_inside};
use crate::surface::ModelSurface;
use crate::writer::{EPSILON, Writer, additional_fan_command, exhaust_fan_command, fan_command};
use crate::{GcodeError, for_each_layer};

/// A print, in the order it is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gcode {
    /// Heats up, gets the printer ready, and says which units are used.
    pub start: String,

    /// One for each of [`crate::plan_layers`]. Layers that are only of supports come with the next one that has a model:
    /// they are cooled together, as if they were one layer.
    pub layers: Vec<String>,

    /// Pulls the filament back, stops the fans, and leaves the printer as [`CustomGcode::end`] says.
    pub end: String,
}

/// What the printer and the filament need besides the print itself. It is written as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomGcode {
    /// Before the first layer, such as `G28` to find the corner of the bed. When it sets temperatures, nothing else
    /// does.
    pub start: String,
    pub filament_start: String,

    /// For each of [`crate::plan_layers`], before the head goes up to it. Layers that are not in a list have none.
    pub before_layer: Vec<String>,

    /// For each layer, once the head is there: to take a picture, and then all else.
    pub timelapse: Vec<String>,
    pub after_layer: Vec<String>,
    pub filament_end: String,

    /// After the last layer, such as `M104 S0` to turn off the heater.
    pub end: String,
}

/// What an object, or a region of one, is printed with, where that is not as the rest of the print.
///
/// Only what OrcaSlicer lets them differ in may be different. Everything else is taken from the print.
#[derive(Clone, Copy, Debug)]
pub struct OwnSettings<'a> {
    pub print: &'a InfillParams,
    pub gcode: &'a GcodeParams,
}

/// A model of its own, and where it is printed.
#[derive(Clone, Copy, Debug)]
pub struct Solid<'a> {
    /// The solid regions of each layer, from the lowest up.
    pub layers: &'a [Vec<Region>],
    pub heights: &'a LayerHeights,

    /// Of the model itself, in millimetres, which may end a little below or above its last layer.
    pub model_height: f64,

    /// Whether any line of it is on the bed, as [`starts_with_lines`] tells. Without, how well the filament holds on
    /// makes no difference to an automatic brim.
    pub has_lines_on_bed: bool,

    /// Where the origin of each copy is, counted from [`GcodeParams::position`].
    pub copies: &'a [Point],

    /// From the lowest up. Their layers need not be those of the model.
    pub supports: &'a [PrintedSupport],

    /// Only with [`BrimKind::Painted`](crate::BrimKind::Painted).
    pub ears: &'a [Ear],

    /// Where its seams should be, in its own coordinates.
    pub seams: Option<&'a SeamRequests>,

    /// Of the model. Only some [`SeamPosition`]s need it.
    pub surface: Option<&'a ModelSurface>,

    /// Those of its first region. Without, it is printed with the settings of the print.
    pub own: Option<OwnSettings<'a>>,
}

impl<'a> Solid<'a> {
    fn print(&self, usual: &'a InfillParams) -> &'a InfillParams {
        self.own.map_or(usual, |own| own.print)
    }

    pub(crate) fn params<'b>(&self, usual: &'b GcodeParams) -> &'b GcodeParams
    where
        'a: 'b,
    {
        self.own.map_or(usual, |own| own.gcode)
    }

    /// The corners of the outlines of the lowest layers, for all copies, on the bed.
    pub fn corners(&self, layers: usize, position: Point) -> impl Iterator<Item = Point> {
        let layers = &self.layers[..self.layers.len().min(layers)];

        self.copies.iter().flat_map(move |copy| {
            let (x, y) = (position.x + copy.x, position.y + copy.y);
            let points = layers.iter().flatten().flat_map(|region| &region.outline.points);

            points.map(move |point| Point::new(point.x + x, point.y + y))
        })
    }

    /// The corners of the lines of supports that end no higher than `top`, in the same way.
    pub fn support_corners(&self, top: f64, position: Point) -> impl Iterator<Item = Point> {
        self.copies.iter().flat_map(move |copy| {
            let (x, y) = (position.x + copy.x, position.y + copy.y);
            let supports = self.supports.iter().filter(move |support| support.top <= top);
            let parts = supports.flat_map(|support| &support.parts);
            let pieces = parts.flat_map(|part| &part.lines).flat_map(|line| &line.pieces);

            pieces.flat_map(|piece| &piece.path).map(move |point| Point::new(point.x + x, point.y + y))
        })
    }

    /// What is taken for the supports on the bed, for all copies.
    fn supports_on_bed(&self, more: f32, position: Point, scale: Scale) -> Result<Vec<Polygon>, GcodeError> {
        let covered = covered(self.supports, more, scale)?;

        let of_copy = |copy: &Point| {
            let (x, y) = (position.x + copy.x, position.y + copy.y);

            let moved = move |polygon: &Polygon| {
                Polygon::new(polygon.points.iter().map(|point| Point::new(point.x + x, point.y + y)).collect())
            };

            covered.iter().map(moved).collect::<Vec<_>>()
        };

        Ok(self.copies.iter().flat_map(of_copy).collect())
    }
}

/// A model with the lines that [`crabslicer_toolpaths`] made of it.
#[derive(Clone, Copy, Debug)]
pub struct Object<'a> {
    pub solid: Solid<'a>,

    /// What is printed of it with each set of settings.
    pub regions: &'a [PrintedRegion<'a>],
}

/// The lines of an object that have the same settings, for every layer from the lowest up.
#[derive(Clone, Copy, Debug)]
pub struct PrintedRegion<'a> {
    pub walls: &'a [LayerWalls],
    pub infill: &'a [Vec<Infill>],

    /// Without, they are those of the object.
    pub own: Option<OwnSettings<'a>>,

    /// Those with a smaller number come first in each island. In OrcaSlicer, settings are numbered as they come up in the
    /// whole print.
    pub number: usize,
}

impl<'a> PrintedRegion<'a> {
    /// All of an object that has nothing with settings of its own.
    pub fn whole(walls: &'a [LayerWalls], infill: &'a [Vec<Infill>]) -> Self {
        Self { walls, infill, own: None, number: 0 }
    }
}

/// Tells programs that show G-code that what follows is the printer's own.
const CUSTOM: &str = ";TYPE:Custom\n";

/// Lines that fill one area.
struct Fill {
    lines: Vec<Line>,
    is_reversible: bool,
    keeps_order: bool,
}

/// What is printed of a region in one layer.
struct Layer {
    islands: Vec<Vec<Loop>>,
    fills: Vec<Fill>,
}

/// An object that is ready to be printed.
struct Ready<'a> {
    solid: Solid<'a>,
    regions: Vec<ReadyRegion<'a>>,

    /// Of the regions, as they are printed.
    order: Vec<usize>,
    supports: Vec<SupportFills>,
    seams: Seams,
    params: &'a GcodeParams,
    raft_layers: usize,
}

struct ReadyRegion<'a> {
    layers: Vec<Layer>,
    params: &'a GcodeParams,
}

/// Turns the lines of each layer, from the lowest up, into G-code. In each layer, one copy of an object is finished
/// before the next.
///
/// `print` are the settings that the lines were made with, unless an object has its own, and `custom` is what the printer needs besides.
/// `is_cancelled` is asked now and then, possibly from several threads.
pub fn make_gcode<'a>(
    objects: &[Object<'a>],
    print: &'a InfillParams,
    params: &'a GcodeParams,
    custom: &CustomGcode,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Gcode, GcodeError> {
    print.check()?;
    params.check()?;

    let objects: Vec<Ready> =
        objects.iter().map(|object| Ready::new(object, print, params, is_cancelled)).collect::<Result<_, _>>()?;

    let solids: Vec<Solid> = objects.iter().map(|object| object.solid).collect();
    check_solids(&solids)?;

    let layers = plan_layers(&solids);
    let heights = solids.iter().map(|solid| solid.params(params).skirt.most_layer_height);
    let most_height = heights.fold(params.skirt.most_layer_height, f64::max);
    let skirt_heights = skirt_heights(&layers, params.skirt.height as usize, most_height);

    let brim_flow = brim_flow(&solids, print, params)?;
    let brims = make_brims(&solids, &brim_flow, params, print.scale)?;

    let skirt_width = skirt_width(&solids, print, params);
    let skirt_flow = Flow::new(skirt_width, print.first_layer_height as f32)?;
    let SkirtLines { loops: skirt, .. } = make_skirt(&solids, brims.corners(), &skirt_flow, params, print.scale)?;

    let mut printer = Printer::new(print, params, custom);
    let start = printer.start();
    let mut texts = Vec::with_capacity(layers.len());

    for (number, layer) in layers.iter().enumerate() {
        if is_cancelled() {
            return Err(GcodeError::Cancelled);
        }

        if layer.is_printed {
            let brims = (number == 0).then_some((&brims, &brim_flow));
            printer.print_layer((number, layer), &objects, (&skirt, skirt_width, skirt_heights[number]), brims)?;
        }

        // Supports are cooled together with the model above them, and those of a raft by themselves.
        let is_cooled = layer.has_model() || layer.is_of_raft(|index| objects[index].raft_layers);
        let is_finished = (layer.is_printed && is_cooled) || number + 1 == layers.len();

        texts.push(if is_finished { printer.finish_layer() } else { String::new() });
    }

    Ok(Gcode { start, layers: texts, end: printer.end() })
}

/// The settings of the first object, which OrcaSlicer takes for what there is once for all.
fn first_params<'a>(solids: &[Solid<'a>], params: &'a GcodeParams) -> &'a GcodeParams {
    solids.first().map_or(params, |solid| solid.params(params))
}

/// In millimetres. All skirts are as wide as the lines of the first layer.
fn skirt_width(solids: &[Solid], print: &InfillParams, params: &GcodeParams) -> f32 {
    let width = print.widths.first_layer.or(first_params(solids, params).skirt.width);

    width.map_or(Flow::usual_width(print.nozzle_diameter), |width| width as f32)
}

/// Of the lines of all brims.
fn brim_flow(solids: &[Solid], print: &InfillParams, params: &GcodeParams) -> Result<Flow, GcodeError> {
    let width = print.widths.first_layer.or(first_params(solids, params).brim.line_width);
    let width = width.map_or(Flow::usual_width(print.nozzle_diameter), |width| width as f32);

    Ok(Flow::new(width, print.first_layer_height as f32)?)
}

/// Whether the first layer has any line. Where it is thinner than one, it has none.
pub fn starts_with_lines(walls: &[LayerWalls], infill: &[Vec<Infill>]) -> bool {
    let has_walls = walls.first().is_some_and(|layer| layer.islands.iter().any(|island| !island.is_empty()));

    has_walls || infill.first().is_some_and(|fills| fills.iter().any(|fill| !fill.paths.is_empty()))
}

/// Where the first layer is on the bed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FirstLayer {
    /// The corners of all that is printed, brims and the skirt included, counter-clockwise and without dents. Some
    /// printers measure their bed only there.
    pub outline: Vec<Point>,

    /// Around the models and their brims, without the skirt. Supports count only where there is a brim.
    pub bounds: Option<Bounds>,
}

pub fn measure_first_layer(
    solids: &[Solid],
    print: &InfillParams,
    params: &GcodeParams,
) -> Result<FirstLayer, GcodeError> {
    print.check()?;
    params.check()?;
    check_solids(solids)?;

    let has_brim = brim::is_wanted(solids, params);
    let brims = make_brims(solids, &brim_flow(solids, print, params)?, params, print.scale)?;
    let flow = Flow::new(skirt_width(solids, print, params), print.first_layer_height as f32)?;
    let skirt = make_skirt(solids, brims.corners(), &flow, params, print.scale)?;
    let of_models = || solids.iter().flat_map(|solid| solid.corners(1, params.position));
    let mut of_supports = Vec::new();

    if has_brim {
        for solid in solids {
            of_supports.extend(solid.supports_on_bed(0.0, params.position, print.scale)?);
        }
    }

    let of_supports = of_supports.into_iter().flat_map(|outline| outline.points);
    let bounds = Bounds::of(of_models().chain(of_supports).chain(brims.corners()));
    let mut corners = skirt.outline;

    if has_brim {
        corners.extend(around_brims(solids, &brims, params, print.scale)?);
    }

    if corners.is_empty() {
        corners.extend(of_models());

        for solid in solids {
            let of_supports = solid.supports_on_bed(closes_gaps(print.scale), params.position, print.scale)?;
            corners.extend(of_supports.into_iter().flat_map(|outline| outline.points));
        }
    }

    Ok(FirstLayer { outline: convex_hull(corners).points, bounds })
}

fn check_solids(solids: &[Solid]) -> Result<(), GcodeError> {
    for own in solids.iter().filter_map(|solid| solid.own) {
        own.print.check()?;
        own.gcode.check()?;
    }

    solids.iter().flat_map(|solid| solid.ears).try_for_each(Ear::check)
}

/// In units, how much wider lines of supports are taken to be, so that they become one with what they touch.
fn closes_gaps(scale: Scale) -> f32 {
    scale.scaled(EPSILON) as f32
}

/// The corners of the first layer of the models, of their supports and of their brims.
fn around_brims(solids: &[Solid], brims: &Brims, params: &GcodeParams, scale: Scale) -> Result<Vec<Point>, GcodeError> {
    /// In millimetres.
    const TOLERANCE: f64 = 0.0125;

    let mut outlines: Vec<Polygon> =
        brims.areas.iter().flat_map(Region::polygons).map(|ring| ring.simplified(scale.scaled(TOLERANCE))).collect();

    for solid in solids {
        outlines.extend(solid.supports_on_bed(closes_gaps(scale), params.position, scale)?);

        for copy in solid.copies {
            let (x, y) = (params.position.x + copy.x, params.position.y + copy.y);

            outlines.extend(solid.layers.iter().take(1).flatten().map(|region| {
                let points = region.outline.points.iter().map(|point| Point::new(point.x + x, point.y + y));

                Polygon::new(points.collect())
            }));
        }
    }

    let all = clip(Operation::Union, &outlines, [], FillRule::NonZero)?;

    Ok(all.into_iter().flat_map(|outline| outline.points).collect())
}

impl<'a> Ready<'a> {
    fn new(
        object: &Object<'a>,
        print: &'a InfillParams,
        params: &'a GcodeParams,
        is_cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Self, GcodeError> {
        let &Object { solid, regions } = object;
        let (print, params) = (solid.print(print), solid.params(params));
        let count = solid.layers.len();

        let has_all = |region: &PrintedRegion| [region.walls.len(), region.infill.len()] == [count; 2];

        if solid.heights.count() != count || !regions.iter().all(has_all) {
            return Err(GcodeError::LayersDiffer);
        }

        if solid.supports.iter().any(|support| !support.top.is_finite() || !support.height.is_finite()) {
            return Err(GcodeError::OutOfRange);
        }

        let mut ready = Vec::with_capacity(regions.len());

        for region in regions {
            let layer = |layer: usize| {
                Ok(Layer::new(&region.walls[layer], &region.infill[layer], print.scale, params.resolution))
            };

            if let Some(own) = region.own {
                own.print.check()?;
                own.gcode.check()?;
            }

            ready.push(ReadyRegion {
                layers: for_each_layer(count, layer)?,
                params: region.own.map_or(params, |own| own.gcode),
            });
        }

        let width = |region: &PrintedRegion, layer| region.own.map_or(print, |own| own.print).outer_wall_width(layer);

        let input: Vec<LayerInput> = (0..count)
            .map(|layer| LayerInput {
                walls: {
                    let ready = ready.iter().map(|region| &region.layers[layer].islands[..]);

                    ready.zip(regions).map(|(islands, region)| (islands, width(region, layer) as f32)).collect()
                },
                regions: &solid.layers[layer],
                middle: solid.heights.middle(layer),
                height: {
                    let [bottom, top] = solid.heights.range(layer);

                    top - bottom
                },
                nozzle_diameter: print.nozzle_diameter,
                widest_nozzle: params.widest_nozzle,
            })
            .collect();

        if solid.seams.is_some_and(|seams| seams.shapes.iter().any(|shape| shape.layers.len() != count)) {
            return Err(GcodeError::LayersDiffer);
        }

        let seams = Seams::new(&input, solid.seams, params.seam_position, solid.surface, print.scale, is_cancelled)?;

        let tolerance = print.scale.scaled(params.resolution);
        let supports =
            for_each_layer(solid.supports.len(), |layer| Ok(SupportFills::new(&solid.supports[layer], tolerance)))?;

        let mut order: Vec<usize> = (0..regions.len()).collect();
        order.sort_by_key(|&region| regions[region].number);

        Ok(Self { solid, regions: ready, order, supports, seams, params, raft_layers: print.raft_layers })
    }

    /// What is printed in a layer, if anything.
    fn islands(&self, layer: usize) -> Option<Vec<Island<'_>>> {
        let islands = self.sort_into_islands(layer, self.solid.layers.get(layer)?);

        (!islands.iter().all(Vec::is_empty)).then_some(islands)
    }

    /// Which walls and infill are inside which of the outlines. What is in none comes last.
    fn sort_into_islands(&self, layer: usize, regions: &[Region]) -> Vec<Island<'_>> {
        let mut islands: Vec<Island> = vec![Vec::new(); regions.len() + 1];

        let bounds: Vec<Bounds> = regions
            .iter()
            .map(|region| Bounds::of(region.outline.points.iter().copied()).unwrap_or_default())
            .collect();

        // The smallest first, since a small one may be in a hole of a large one.
        let size = |index: usize| {
            let Bounds { min, max } = bounds[index];

            (max.x - min.x) as f64 * (max.y - min.y) as f64
        };

        let mut order: Vec<usize> = (0..regions.len()).collect();
        order.sort_by(|&a, &b| size(a).total_cmp(&size(b)));

        let island_of = |point: Point| {
            let is_inside = |&&index: &&usize| {
                let Bounds { min, max } = bounds[index];

                (min.x..max.x).contains(&point.x)
                    && (min.y..max.y).contains(&point.y)
                    && regions[index].outline.contains(point)
            };

            order.iter().find(is_inside).copied().unwrap_or(regions.len())
        };

        for &region in &self.order {
            let Layer { islands: walls, fills } = &self.regions[region].layers[layer];

            for walls in walls {
                if let Some(line) = walls.first().and_then(|ring| ring.lines.first()) {
                    lines_of(&mut islands[island_of(line.points[0])], region).walls.push(walls);
                }
            }

            for fill in fills {
                if let Some(line) = fill.lines.first() {
                    lines_of(&mut islands[island_of(line.points[0])], region).fills.push(fill);
                }
            }
        }

        islands
    }
}

/// A copy of an object, and which of its islands are printed before the head goes on to the next copy.
struct Visit {
    copy: usize,

    /// Without any, it is all of them.
    islands: Vec<usize>,
}

/// Which islands to print after which, over all copies of all objects, so that the head travels little. Each copy is the
/// islands of a layer with the object's regions there, and where its origin is on the bed.
fn plan_visits(copies: &[(&[Island], &[Region], Point)], scale: Scale) -> Vec<Visit> {
    /// OrcaSlicer ends at the corner of the bed, or next to it: it means the place of a wipe tower, in millimetres, but
    /// takes the numbers as they are.
    const WIPE_TOWER: Point = Point { x: 15, y: 220 };

    let mut nodes: Vec<(usize, Option<usize>)> = Vec::new();
    let mut places = Vec::new();

    for (copy, (islands, regions, origin)) in copies.iter().enumerate() {
        let before = nodes.len();

        for (index, region) in regions.iter().enumerate() {
            if !islands[index].is_empty() {
                let middle = center_of_mass(&region.outline.points);
                nodes.push((copy, Some(index)));
                places.push(on_grid(Point::new(middle.x + origin.x, middle.y + origin.y), scale));
            }
        }

        if nodes.len() == before {
            nodes.push((copy, None));
            places.push(on_grid(*origin, scale));
        }
    }

    let mut visits: Vec<Visit> = Vec::new();

    for node in order_round_trip(&places, WIPE_TOWER, scale) {
        let (copy, island) = nodes[node];

        match visits.last_mut() {
            Some(visit) if visit.copy == copy => visit.islands.extend(island),
            _ => visits.push(Visit { copy, islands: island.into_iter().collect() }),
        }
    }

    // What is inside none of them comes at the end of each copy.
    let mut is_done = vec![false; copies.len()];

    for visit in visits.iter_mut().rev() {
        let (islands, ..) = copies[visit.copy];

        if !std::mem::replace(&mut is_done[visit.copy], true)
            && !visit.islands.is_empty()
            && islands.last().is_some_and(|rest| !rest.is_empty())
        {
            visit.islands.push(islands.len() - 1);
        }
    }

    visits
}

/// To the closest millimetre, so that layers that hardly differ are printed in the same order.
fn on_grid(point: Point, scale: Scale) -> Point {
    let grid = scale.scaled(1.0) as i64;
    let round = |value: i64| (value + value.signum() * (grid / 2)) / grid * grid;

    Point::new(round(point.x), round(point.y))
}

pub(crate) fn center_of_mass(points: &[Point]) -> Point {
    let mut area = 0.0;
    let mut sum = [0.0; 2];

    // From the last point on, which decides what is lost to rounding.
    for (a, b) in points.iter().cycle().skip(points.len().saturating_sub(1)).zip(points) {
        let [ax, ay, bx, by] = [a.x, a.y, b.x, b.y].map(|value| value as f64);
        let part = ax * by - ay * bx;
        area += part;
        sum[0] += (ax + bx) * part;
        sum[1] += (ay + by) * part;
    }

    Point::new((sum[0] / (3.0 * area)).round() as i64, (sum[1] / (3.0 * area)).round() as i64)
}

impl Layer {
    fn new(walls: &LayerWalls, infill: &[Infill], scale: Scale, tolerance: f64) -> Self {
        let tolerance = scale.scaled(tolerance);

        let simplified = |mut line: Line| {
            line.points = simplify_path(&line.points, tolerance);

            line
        };

        let islands = walls.islands.iter().map(|island| {
            let simplified = |mut ring: Loop| {
                ring.lines = ring.lines.into_iter().map(simplified).collect();

                ring
            };

            island.iter().map(|wall| simplified(Loop::new(wall))).collect()
        });

        let fills = infill.iter().map(|fill| Fill {
            lines: fill
                .paths
                .iter()
                .map(|path| simplified(Line::new(fill.kind.into(), path.clone(), &fill.flow)))
                .collect(),
            is_reversible: fill.is_reversible,
            keeps_order: fill.keeps_order,
        });

        Self { islands: islands.collect(), fills: fills.collect() }
    }
}

struct Printer<'a> {
    /// Of the whole print, and of the object that is printed.
    usual: &'a GcodeParams,
    params: &'a GcodeParams,

    /// OrcaSlicer keeps the settings of walls and infill apart from those of their object. Before the first line of an
    /// object in each layer, and for its supports, they are those of the print. Between layers, they are what they were.
    of_lines: &'a GcodeParams,
    custom: &'a CustomGcode,
    scale: Scale,
    writer: Writer,
    cooler: Cooler,

    /// Where zero is on the bed.
    origin: Point,

    /// The end of the line printed or travelled last.
    last: Option<Point>,

    /// Which of the printed layers it is.
    number: usize,

    /// How many layers of its own are below what is printed, which are others for models than for their supports, and
    /// whether it lies on the bed.
    layer: usize,
    is_first: bool,

    /// Those of the model come after this many of its raft.
    raft_layers: usize,

    /// What is printed is the first layer of a model on a raft.
    is_on_raft: bool,

    /// Whether what differs after the first layer has been told.
    is_past_first: bool,

    /// What is printed, but not cooled yet, and how many layers are below that for the cooling.
    waiting: (String, usize),

    /// What the supports cover that are being printed.
    support_areas: Arc<[(Bounds, Region)]>,

    /// How high the nozzle is while it prints this layer, in millimetres.
    height: f64,
    is_height_new: bool,
    role: Option<Role>,
    width: f32,
    line_height: f32,
    last_top: f32,

    /// After the last layer, when no cooling takes the markers out.
    is_done: bool,

    /// The line that was printed last, from its end back.
    wipe: Vec<Point>,

    /// Of the filament's cross-section, in mm².
    filament_area: f64,

    /// The outlines of the layer below, for each object that needs them in this layer.
    below: Vec<Option<(usize, OutlineTree)>>,

    /// In which layer the fan was last told that something hangs over nothing, or over sparse lines, or that the model
    /// will lie on it, if it still does.
    overhang_fan: Option<usize>,
    internal_bridge_fan: Option<usize>,
    support_interface_fan: Option<usize>,
}

impl<'a> Printer<'a> {
    fn new(print: &InfillParams, params: &'a GcodeParams, custom: &'a CustomGcode) -> Self {
        let filament = &params.filament;
        let scale = print.scale;

        Self {
            usual: params,
            params,
            of_lines: params,
            custom,
            scale,
            writer: Writer::new(params, scale),
            cooler: Cooler::new(params),
            origin: Point::default(),
            last: None,
            number: 0,
            layer: 0,
            is_first: true,
            raft_layers: 0,
            is_on_raft: false,
            is_past_first: false,
            waiting: (String::new(), 0),
            support_areas: Arc::new([]),
            height: 0.0,
            is_height_new: false,
            role: None,
            width: 0.0,
            line_height: 0.0,
            last_top: 0.0,
            is_done: false,
            wipe: Vec::new(),
            filament_area: filament.diameter * filament.diameter * 0.25 * PI,
            below: Vec::new(),
            overhang_fan: None,
            internal_bridge_fan: None,
            support_interface_fan: None,
        }
    }

    fn start(&mut self) -> String {
        let GcodeParams { temperatures, cooling, flavor, .. } = self.params;
        let start = &self.custom.start;

        if let Some(limits) = &self.params.limits {
            self.writer.set_limits(limits);
        }

        if cooling.additional_fan.is_some() && cooling.layers_without_fan > 0 {
            self.writer.text.push_str(&(fan_command(0, 0) + &additional_fan_command(0)));
        }

        // With Klipper, the printer's own macros heat it.
        if *flavor != Flavor::Klipper {
            if sets_temperature(start, [140, 190], false) {
                self.writer.bed_is_heated(temperatures.first_layer_bed);
            } else {
                self.writer.bed_temperature(temperatures.first_layer_bed, true);
            }

            if temperatures.first_layer_nozzle > 0
                && !sets_temperature(start, [104, 109], *flavor == Flavor::RepRapFirmware)
            {
                self.writer.nozzle_temperature(temperatures.first_layer_nozzle, false);
            }
        }

        self.writer.text.push_str(CUSTOM);

        if temperatures.chamber > 0 && !sets_temperature(start, [141, 191], false) {
            self.writer.heat_chamber(temperatures.chamber);
        }

        self.writer.text.push_str(&whole_lines(start));

        if let Some(speed) = cooling.exhaust_fan {
            self.writer.text.push_str(&exhaust_fan_command(speed));
        }

        self.writer.units();
        self.writer.text.push_str(&whole_lines(&self.custom.filament_start));

        if let Some(seconds) = self.params.filament.pressure_advance {
            self.writer.set_pressure_advance(seconds);
        }

        self.writer.position[2] = self.params.height_offset;

        std::mem::take(&mut self.writer.text)
    }

    fn end(&mut self) -> String {
        let GcodeParams { temperatures, cooling, .. } = self.params;
        self.is_done = true;

        if self.is_past_first && self.params.survives_power_loss == Some(true) {
            self.writer.set_power_loss_recovery(false);
        }

        self.retract();

        let mut text = std::mem::take(&mut self.writer.text);
        text.push_str(&fan_command(0, 0));

        if cooling.additional_fan.is_some() {
            text.push_str(&additional_fan_command(0));
        }

        text.push_str(CUSTOM);
        text.push_str(&whole_lines(&self.custom.filament_end));
        text.push_str(&whole_lines(&self.custom.end));
        self.writer.text = text;

        if temperatures.chamber > 0 {
            self.writer.stop_heating_chamber();
        }

        if let Some(speed) = cooling.exhaust_fan_after {
            self.writer.text.push_str(&exhaust_fan_command(speed));
        }

        std::mem::take(&mut self.writer.text)
    }

    fn print_layer(
        &mut self,
        (number, layer): (usize, &PrintedLayer),
        objects: &[Ready<'a>],
        (skirt, skirt_width, skirt_height): (&[Vec<Point>], f32, f64),
        brims: Option<(&Brims, &Flow)>,
    ) -> Result<(), GcodeError> {
        let first = layer.first().unwrap_or_default();

        let count = |index: usize| {
            let Ready { solid, raft_layers, .. } = &objects[index];

            layer.of_solids[index].count(solid.supports, *raft_layers)
        };

        self.number = number;
        self.params = objects[first].params;
        self.raft_layers = objects[first].raft_layers;
        (self.layer, self.is_first) = count(first);
        self.is_on_raft = false;
        self.waiting.1 = self.layer;
        self.writer.is_first_layer = self.is_first;
        self.go_to_layer(layer.top);
        self.set_up_layer();

        if skirt_height > 0.0 {
            self.print_skirt(skirt, skirt_width, skirt_height)?;
        }

        let position = self.params.position;

        let here: Vec<(usize, Vec<Island>, Option<&SupportFills>)> = objects
            .iter()
            .enumerate()
            .filter_map(|(index, object)| {
                let own = layer.of_solids[index];
                let islands = own.layer.and_then(|layer| object.islands(layer));
                let support =
                    own.support.map(|support| &object.supports[support]).filter(|support| support.has_lines());

                (islands.is_some() || support.is_some()).then(|| (index, islands.unwrap_or_default(), support))
            })
            .collect();

        let mut owners = Vec::new();
        let mut copies = Vec::new();

        for (index, islands, support) in &here {
            let solid = &objects[*index].solid;
            let layer = layer.of_solids[*index].layer.filter(|_| !islands.is_empty());
            let regions = layer.map_or(&[][..], |layer| &solid.layers[layer]);

            for (number_of_copy, copy) in solid.copies.iter().enumerate() {
                let origin = Point::new(position.x + copy.x, position.y + copy.y);
                owners.push((*index, number_of_copy, *support));
                copies.push((&islands[..], regions, origin));
            }
        }

        let mut is_begun = vec![false; copies.len()];
        let mut is_brim_done = vec![false; brims.map_or(0, |(brims, _)| brims.loops.len())];

        for visit in plan_visits(&copies, self.scale) {
            let (islands, regions, origin) = copies[visit.copy];
            let (index, copy, support) = owners[visit.copy];
            let object = &objects[index];

            if let Some((brims, flow)) = brims
                && let Some(brim) = brims.of_copies.get(index).and_then(|copies| copies[copy])
                && !std::mem::replace(&mut is_brim_done[brim], true)
            {
                self.print_brim(&brims.loops[brim], flow);
            }

            self.params = object.params;
            self.of_lines = self.usual;
            self.raft_layers = object.raft_layers;
            self.set_origin(origin);

            if !std::mem::replace(&mut is_begun[visit.copy], true)
                && let (Some(fills), Some(support)) = (support, layer.of_solids[index].support)
            {
                (self.layer, self.is_first) = count_support(support, object.solid.supports);
                self.is_on_raft = false;
                self.print_supports(fills);
            }

            (self.layer, self.is_first) = count(index);
            self.is_on_raft = self.raft_layers > 0 && layer.of_solids[index].layer == Some(0);

            let order = if visit.islands.is_empty() { self.order_islands(islands, regions) } else { visit.islands };
            let below = if order.is_empty() { None } else { self.outlines_below(index, object) };

            for island in order {
                self.print_island(&islands[island], object, below.as_ref().map(|(_, below)| below));
            }

            if below.is_some() {
                self.below[index] = below;
            }
        }

        self.waiting.0.push_str(&std::mem::take(&mut self.writer.text));

        Ok(())
    }

    /// Cools what was printed since the last time.
    fn finish_layer(&mut self) -> String {
        let text = std::mem::take(&mut self.waiting.0);

        self.cooler.cool(&text, self.waiting.1)
    }

    /// In an order that needs little travel, as [`Printer::print_fills`] does.
    fn print_supports(&mut self, fills: &SupportFills) {
        // They come off anyway, so that more digits would only make the file larger.
        self.writer.is_rough = true;
        self.support_areas = fills.areas.clone();

        let mut items: Vec<(&[Thread], bool)> = Vec::new();

        for part in &fills.parts {
            if part.keeps_order {
                items.push((&part.lines, false));
            } else {
                items.extend(part.lines.iter().map(|line| (std::slice::from_ref(line), part.is_reversible)));
            }
        }

        let start = |lines: &[Thread]| lines.first()?.pieces.first()?.points.first().copied();
        let end = |lines: &[Thread]| lines.last()?.pieces.last()?.points.last().copied();
        items.retain(|(lines, _)| start(lines).is_some() && end(lines).is_some());

        let places: Vec<(Point, Point)> =
            items.iter().filter_map(|(lines, _)| Some((start(lines)?, end(lines)?))).collect();

        let order = order_with_least_travel(&places, self.place(), |index| items[index].1, self.scale);

        for (index, is_reversed) in order {
            for Thread { pieces, is_loop } in items[index].0 {
                let speed = self.small_support_speed(pieces);
                let mut pieces = pieces.clone();

                if *is_loop {
                    let mut ring = Loop { lines: pieces, is_closed: true, is_hole: false, is_outermost: false };
                    ring.open_near(self.place(), false, self.scale);
                    self.print_loop(&ring, speed, None);

                    continue;
                }

                if is_reversed {
                    pieces.reverse();
                    pieces.iter_mut().for_each(|piece| piece.points.reverse());
                }

                self.print_open_wall(&pieces, speed, None);
                self.wipe_along_branch(&pieces);
            }
        }

        self.support_areas = Arc::new([]);
        self.writer.is_rough = false;
    }

    /// That of a line of supports, if it is so short that it has its own.
    fn small_support_speed(&self, pieces: &[Line]) -> Option<f64> {
        let speeds = &self.params.speeds;
        let length: f64 = pieces.iter().map(|piece| path_length(&piece.points)).sum();

        if length > self.scale.scaled(speeds.small_support_radius) * 2.0 * PI {
            return None;
        }

        let is_dense = pieces.first().is_some_and(|piece| piece.role == Role::SupportInterface);
        let usual = if is_dense { speeds.support_interface } else { speeds.support };
        let own = speeds.small_supports.of(usual);
        let is_told = !matches!(speeds.small_supports, SpeedShare::Absolute(0.0) | SpeedShare::Percent(0.0));

        Some(if is_told { own } else { usual * 0.5 }).filter(|&speed| speed > 0.0)
    }

    /// Taken out of `below`, where it is put back for the next copy.
    fn outlines_below(&mut self, index: usize, object: &Ready) -> Option<(usize, OutlineTree)> {
        let layer = self.layer_of_model();

        if layer == 0 || !self.params.cooling.knows_overhangs || self.params.cooling.overhang_overlap.is_none() {
            return None;
        }

        if self.below.len() <= index {
            self.below.resize_with(index + 1, || None);
        }

        let known = self.below[index].take().filter(|(known, _)| *known == layer);

        known.or_else(|| Some((layer, OutlineTree::new(&object.solid.layers[layer - 1], self.scale))))
    }

    /// Counted from the lowest of the model, if that is what is printed.
    fn layer_of_model(&self) -> usize {
        self.layer.saturating_sub(self.raft_layers)
    }

    /// The closest first, and what is inside none of them last.
    fn order_islands(&self, islands: &[Island], regions: &[Region]) -> Vec<usize> {
        let mut inside: Vec<usize> = (0..regions.len()).filter(|&index| !islands[index].is_empty()).collect();

        if inside.len() > 1 {
            let middle = |&index: &usize| center_of_mass(&regions[index].outline.points);
            let places: Vec<_> = inside.iter().map(middle).map(|place| (place, place)).collect();
            inside = order_by_distance(&places, self.last).into_iter().map(|(place, _)| inside[place]).collect();
        }

        let rest = regions.len();
        inside.extend(islands.get(rest).is_some_and(|rest| !rest.is_empty()).then_some(rest));

        inside
    }

    /// The walls of all regions come before their infill.
    fn print_island(&mut self, island: &Island, object: &Ready<'a>, below: Option<&OutlineTree>) {
        let params = |lines: &&Lines| object.regions[lines.region].params;

        for lines in island.iter().filter(|lines| !lines.walls.is_empty()) {
            self.of_lines = params(&lines);

            for ring in lines.walls.iter().copied().flatten() {
                if ring.is_closed {
                    let mut ring = ring.clone();
                    object.seams.open(self.layer_of_model(), &mut ring, self.place());
                    self.print_loop(&ring, None, below);
                } else {
                    self.print_open_wall(&ring.lines, None, below);
                }
            }
        }

        for lines in island.iter().filter(|lines| !lines.fills.is_empty()) {
            self.of_lines = params(&lines);
            self.print_fills(&lines.fills, below);
        }

        // OrcaSlicer looks for walls that wait for the infill, which leaves it with their settings.
        if let Some(last) = island.iter().rfind(|lines| !lines.walls.is_empty()) {
            self.of_lines = params(&last);
        }
    }

    fn go_to_layer(&mut self, top: f64) {
        let height = if self.is_first { top as f32 } else { top as f32 - self.last_top };
        let _ = write!(self.writer.text, ";LAYER_CHANGE\n;Z:{}\n;HEIGHT:{}\n", general(top), general(height.into()));
        self.last_top = top as f32;
        self.line_height = height;
        self.add_custom(&self.custom.before_layer);

        let height = top + self.params.height_offset;

        if self.params.retraction.on_layer_change && self.writer.changes_height(height) {
            self.retract();
        }

        self.is_height_new = true;
        self.height = height;
        self.writer.position[2] = height;
        self.add_custom(&self.custom.timelapse);
        self.add_custom(&self.custom.after_layer);
    }

    fn add_custom(&mut self, layers: &[String]) {
        if let Some(text) = layers.get(self.number) {
            self.writer.text.push_str(text);
            self.writer.text.push('\n');
            self.writer.forget_motion(text);
        }
    }

    /// What differs between the first layer and the others.
    fn set_up_layer(&mut self) {
        let GcodeParams { accelerations, jerks, temperatures, .. } = self.params;
        let is_first = self.is_first;

        if !is_first {
            if std::mem::replace(&mut self.is_past_first, true) {
                return;
            }

            if let Some(is_on) = self.params.survives_power_loss {
                self.writer.set_power_loss_recovery(is_on);
            }
        }

        if accelerations.usual > 0.0 && accelerations.first_layer > 0.0 {
            let acceleration = if is_first { accelerations.first_layer } else { accelerations.usual };
            self.writer.set_print_acceleration(rounded(acceleration));
        }

        if jerks.usual > 0.0 && jerks.first_layer > 0.0 {
            self.writer.set_jerk(if is_first { jerks.first_layer } else { jerks.usual });
        }

        if is_first {
            self.writer.set_junction_deviation(jerks.junction_deviation);
        } else {
            if temperatures.nozzle > 0 && temperatures.nozzle != temperatures.first_layer_nozzle {
                self.writer.nozzle_temperature(temperatures.nozzle, false);
            }

            self.writer.bed_temperature(temperatures.bed, false);
        }
    }

    fn print_skirt(&mut self, loops: &[Vec<Point>], width: f32, height: f64) -> Result<(), GcodeError> {
        if loops.is_empty() {
            return Ok(());
        }

        // Without a skirt the origin stays at the last copy, which decides how a wipe from there is rounded.
        self.set_origin(Point::default());
        let flow = Flow::new(width, height as f32)?;

        for (number, points) in loops.iter().enumerate() {
            let is_first = self.is_first && number == 0;
            let start = if is_first { start_at(points, self.params.skirt.start_angle) } else { self.place() };
            let lines = vec![Line::new(Role::Skirt, points.clone(), &flow)];
            let mut ring = Loop { lines, is_closed: true, is_hole: false, is_outermost: false };

            ring.open_near(start, false, self.scale);
            self.print_loop(&ring, None, None);
        }

        Ok(())
    }

    fn print_brim(&mut self, loops: &[Vec<Point>], flow: &Flow) {
        self.set_origin(Point::default());

        for points in loops {
            let line = Line::new(Role::Brim, points.clone(), flow);
            // OrcaSlicer keeps it with less precision than that of other lines.
            let lines = vec![Line { volume: f64::from(line.volume as f32), ..line }];
            let mut ring = Loop { lines, is_closed: true, is_hole: false, is_outermost: false };

            ring.open_near(self.place(), false, self.scale);
            self.print_loop(&ring, None, None);
        }
    }

    /// The end of the last line. At first the head is taken to be at the corner of the bed.
    fn place(&self) -> Point {
        self.last.unwrap_or(Point::new(-self.origin.x, -self.origin.y))
    }

    /// Coordinates count from here from now on.
    fn set_origin(&mut self, origin: Point) {
        let (x, y) = (self.origin.x - origin.x, self.origin.y - origin.y);

        for point in self.last.iter_mut().chain(&mut self.wipe) {
            point.x += x;
            point.y += y;
        }

        self.origin = origin;
    }

    fn on_bed(&self, point: Point) -> [f64; 2] {
        let mm = self.scale.mm_per_unit();
        let on_bed = |value: i64, origin: i64| value as f64 * mm + origin as f64 * mm;

        [on_bed(point.x, self.origin.x), on_bed(point.y, self.origin.y)]
    }

    fn print_loop(&mut self, ring: &Loop, speed: Option<f64>, below: Option<&OutlineTree>) {
        let speeds = &self.of_lines.speeds;
        let lines = ring.shortened(self.scale.scaled(self.of_lines.seam_gap));
        let is_small = ring.length() <= self.scale.scaled(speeds.small_wall_radius) * 2.0 * PI;
        let small_speed = if speeds.small_walls == 0.0 { speeds.outer_wall * 0.5 } else { speeds.small_walls };

        for line in &lines {
            let is_slow = is_small && line.role.is_wall() && !line.role.is_bridge() && small_speed > 0.0;
            self.print_line(line, is_slow.then_some(small_speed).or(speed), below);
        }

        if !lines.is_empty() {
            self.remember_wipe(&lines);
        }
    }

    /// Prints a wall that does not end where it starts, or a line of supports. The head wipes back along it.
    fn print_open_wall(&mut self, lines: &[Line], speed: Option<f64>, below: Option<&OutlineTree>) {
        for line in lines {
            self.print_line(line, speed, below);
        }

        if self.params.retraction.wipes {
            self.remember_wipe(lines);
            self.wipe.reverse();
        }
    }

    /// Lines of trees go around branches, mostly, and start inside. The wipe goes on from where such a line ends.
    fn wipe_along_branch(&mut self, pieces: &[Line]) {
        /// In millimetres.
        const NEAR: f64 = 0.2;

        let ([line], true) = (pieces, self.params.has_tree_supports && self.params.retraction.wipes) else { return };
        let (Some(&first), Some(&last)) = (line.points.first(), line.points.last()) else { return };
        let from_end = |point: Point| point.distance_squared(last).sqrt();
        let near = self.scale.scaled(NEAR);
        let mut start = 0;

        if from_end(first) > near {
            let mut least = near;

            // The first point that is farther from the end again than one before it. The end itself is always near.
            let after = line.points.iter().position(|&point| {
                let distance = from_end(point);
                least = least.min(distance);

                least < near && distance > least
            });

            start = after.unwrap_or(line.points.len()) - 1;
        }

        self.wipe = line.points[start..].to_vec();
    }

    fn remember_wipe(&mut self, lines: &[Line]) {
        if self.params.retraction.wipes {
            self.wipe.clear();

            for &point in lines.iter().flat_map(|line| &line.points) {
                if self.wipe.last() != Some(&point) {
                    self.wipe.push(point);
                }
            }
        }
    }

    /// Prints single lines, and groups whose order is fixed, in an order that needs little travel.
    fn print_fills(&mut self, fills: &[&Fill], below: Option<&OutlineTree>) {
        let mut items: Vec<(&[Line], bool)> = Vec::new();

        for fill in fills {
            if fill.keeps_order {
                items.push((&fill.lines, false));
            } else {
                items.extend(fill.lines.iter().map(|line| (std::slice::from_ref(line), fill.is_reversible)));
            }
        }

        let ends = |lines: &[Line]| Some((*lines.first()?.points.first()?, *lines.last()?.points.last()?));
        items.retain(|(lines, _)| ends(lines).is_some());

        let places: Vec<(Point, Point)> = items.iter().filter_map(|(lines, _)| ends(lines)).collect();
        let order = order_with_least_travel(&places, self.place(), |index| items[index].1, self.scale);

        for (index, is_reversed) in order {
            for line in items[index].0 {
                let mut line = line.clone();

                if is_reversed {
                    line.points.reverse();
                }

                self.print_line(&line, None, below);

                if self.params.retraction.wipes {
                    line.points.reverse();
                    self.wipe = line.points;
                }
            }
        }
    }

    fn print_line(&mut self, line: &Line, speed: Option<f64>, below: Option<&OutlineTree>) {
        let Some(&first) = line.points.first() else {
            return;
        };

        if self.last != Some(first) || self.is_height_new {
            let was_nowhere = self.last.is_none();
            self.travel_to(first, line.role);

            // OrcaSlicer makes sure, though the head is there already.
            if was_nowhere {
                self.writer.go_to_layer(self.height);
            }
        }

        if !self.writer.is_at_height(self.height) {
            self.writer.go_to_layer(self.height);
        }

        self.writer.unretract();
        self.writer.set_motion(self.acceleration_of(line.role), self.jerk_of(line.role), false);

        let volume = self.volume_of(line);
        let filament = volume / self.filament_area;
        let speed = self.speed_of(line.role, speed, volume);

        self.describe(line);

        let marker = if line.role == Role::OuterWall { [SET_SPEED, OUTER_WALL].concat() } else { SET_SPEED.to_owned() };
        // Bridges and overhangs are cooled all along.
        let may_hang_over = matches!(line.role, Role::InnerWall | Role::OuterWall | Role::InternalBridge);
        let below = below.filter(|_| may_hang_over);

        let steps = below
            .map_or_else(Vec::new, |below| cut_at_overhangs(line, below, self.of_lines, speed, volume, self.scale));

        if steps.windows(2).any(|pair| pair[0].needs_fan != pair[1].needs_fan) {
            self.print_steps(&steps, line.role, speed, filament, &marker);
        } else {
            self.writer.set_speed(speed * 60.0, &marker);

            let is_over_nothing = matches!(line.role, Role::Bridge | Role::OverhangWall)
                || self.params.cooling.overhang_overlap.is_none() && line.role == Role::OuterWall
                || steps.first().is_some_and(|step| step.needs_fan);

            self.mark_fans(line.role, is_over_nothing);

            let mm = self.scale.mm_per_unit();

            for pair in line.points.windows(2) {
                let length = path_length(pair) * mm;

                if length >= EPSILON {
                    self.writer.extrude_to(self.on_bed(pair[1]), filament * length);
                }
            }
        }

        self.writer.text.push_str(LINE_END);
        self.writer.text.push('\n');
        self.last = line.points.last().copied();
    }

    /// Prints a line of which the fan cools some parts harder. `filament` is for each millimetre.
    fn print_steps(&mut self, steps: &[Step], role: Role, speed: f64, filament: f64, marker: &str) {
        // OrcaSlicer's speed of parts has single precision, until it is set again for the whole line.
        self.writer.set_speed(f64::from(speed as f32) * 60.0, marker);

        let as_written =
            |printer: &Self, point: Point| printer.on_bed(point).map(|value| printer.writer.as_written(value));

        let mut here = as_written(self, steps[0].point);

        for pair in steps.windows(2) {
            let there = as_written(self, pair[1].point);
            self.mark_fans(role, pair[0].needs_fan && pair[1].needs_fan);

            let [x, y] = [there[0] - here[0], there[1] - here[1]];
            let length = (x * x + y * y).sqrt();

            if length >= EPSILON {
                self.writer.set_speed(speed * 60.0, marker);
                self.writer.extrude_to(there, filament * length);
                here = there;
            }
        }
    }

    /// Comments that tell other programs what is printed.
    fn describe(&mut self, line: &Line) {
        let text = &mut self.writer.text;

        if self.role != Some(line.role) {
            self.role = Some(line.role);
            let _ = writeln!(text, ";TYPE:{}", line.role.name());
        }

        if self.width != line.width {
            self.width = line.width;
            let _ = writeln!(text, ";WIDTH:{}", general(line.width.into()));
        }

        if f64::from((self.line_height - line.height).abs()) > EPSILON {
            self.line_height = line.height;
            let _ = writeln!(text, ";HEIGHT:{}", general(line.height.into()));
        }
    }

    /// How many mm³ a millimetre takes, with everything that makes it more or less.
    fn volume_of(&self, line: &Line) -> f64 {
        let ratios = &self.of_lines.flow;
        let mut volume = line.volume * ratios.all;
        volume *= self.params.filament.flow_ratio;

        match line.role {
            Role::Top => volume *= ratios.top,
            Role::Bottom => volume *= ratios.bottom,
            Role::InternalBridge => volume *= ratios.internal_bridge,
            Role::Brim => volume *= self.params.brim.flow_ratio,
            _ => {}
        }

        if self.params.flow.uses_others {
            let others = &ratios.others;
            let of_supports = &self.params.flow.others;

            match line.role {
                Role::OuterWall => volume *= others.outer_wall,
                Role::InnerWall => volume *= others.inner_wall,
                Role::OverhangWall => volume *= others.overhang,
                Role::Sparse => volume *= others.sparse,
                Role::Solid => volume *= others.solid,
                Role::Support => volume *= of_supports.support,
                Role::SupportInterface => volume *= of_supports.support_interface,
                _ => {}
            }

            if self.is_first && !matches!(line.role, Role::Skirt | Role::Brim) {
                volume *= others.first_layer;
            }
        }

        volume
    }

    /// Tells the cooling where the fan should blow harder.
    fn mark_fans(&mut self, role: Role, is_over_nothing: bool) {
        let Cooling { knows_overhangs, support_interface_fan, .. } = self.params.cooling;
        let is_over_nothing = knows_overhangs && is_over_nothing;
        let is_over_sparse = knows_overhangs && role == Role::InternalBridge;
        let is_below_model = support_interface_fan.is_some() && role == Role::SupportInterface;

        for (is_needed, fan, start, end) in [
            (is_over_nothing, &mut self.overhang_fan, OVERHANG_START, OVERHANG_END),
            (is_over_sparse, &mut self.internal_bridge_fan, INTERNAL_BRIDGE_START, INTERNAL_BRIDGE_END),
            (is_below_model, &mut self.support_interface_fan, SUPPORT_INTERFACE_START, SUPPORT_INTERFACE_END),
        ] {
            let marker = if is_needed && *fan != Some(self.number) {
                *fan = Some(self.number);

                start
            } else if !is_needed && fan.take().is_some() {
                end
            } else {
                continue;
            };

            self.writer.text.push_str(marker);
            self.writer.text.push('\n');
        }
    }

    fn acceleration_of(&self, role: Role) -> u32 {
        let all = &self.params.accelerations;

        if all.usual <= 0.0 {
            return 0;
        }

        let special = match role {
            _ if self.is_first && all.first_layer > 0.0 => all.first_layer,
            _ if role.is_bridge() => all.bridge,
            Role::Sparse => all.sparse,
            Role::Solid => all.solid,
            Role::OuterWall => all.outer_wall,
            Role::InnerWall => all.inner_wall,
            Role::Top => all.top,
            _ => 0.0,
        };

        rounded(if special > 0.0 { special } else { all.usual })
    }

    fn jerk_of(&self, role: Role) -> f64 {
        let all = &self.params.jerks;

        if all.usual <= 0.0 {
            return 0.0;
        }

        let special = match role {
            _ if self.is_first && all.first_layer > 0.0 => all.first_layer,
            Role::OuterWall => all.outer_wall,
            Role::InnerWall => all.inner_wall,
            Role::Top if all.top > 0.0 => all.top,
            Role::OverhangWall | Role::Skirt | Role::Brim | Role::Support | Role::SupportInterface => 0.0,
            _ => all.infill,
        };

        if special > 0.0 { special } else { all.usual }
    }

    /// In millimetres a second. `volume` is how many mm³ a millimetre takes.
    fn speed_of(&self, role: Role, speed: Option<f64>, volume: f64) -> f64 {
        let (speeds, of_lines) = (&self.params.speeds, &self.of_lines.speeds);
        let max_volume = self.params.filament.max_volume;
        let is_as_walls = role.is_wall() || role == Role::Brim;
        let first = if is_as_walls { speeds.first_layer } else { speeds.first_layer_infill };

        let mut speed = speed.unwrap_or(match role {
            Role::InnerWall => of_lines.inner_wall,
            Role::OuterWall => of_lines.outer_wall,
            Role::OverhangWall | Role::Bridge => of_lines.bridge,
            Role::InternalBridge => of_lines.internal_bridge,
            Role::Sparse => of_lines.sparse,
            Role::Solid => of_lines.solid,
            Role::Top => of_lines.top,
            Role::Bottom => speeds.first_layer_infill,
            Role::Skirt => speeds.skirt,
            Role::Brim => speeds.first_layer,
            Role::Support => speeds.support,
            Role::SupportInterface => speeds.support_interface,
        });

        if speed == 0.0 {
            speed = max_volume / volume;
        }

        // Those on a raft count from its top.
        let layer = self.layer_of_model();

        if self.is_first || self.is_on_raft {
            if role != Role::Bottom {
                speed = first;
            }
        } else if speeds.slow_layers > 1 && layer > 0 && layer < speeds.slow_layers as usize && first < speed {
            let share = layer as f64 / f64::from(speeds.slow_layers);
            speed = speed.min((1.0 - share) * first + share * speed);
        }

        if role == Role::Skirt && speeds.skirt > 0.0 {
            speed = speeds.skirt;
        }

        if max_volume > 0.0 { speed.min(max_volume / volume) } else { speed }
    }

    fn travel_to(&mut self, target: Point, role: Role) {
        let way = [self.place(), target];
        let is_long = path_length(&way) >= self.scale.scaled(self.params.retraction.least_travel);

        // Threads inside supports do no harm. It pulls back anyway where that cannot be told.
        let is_long = is_long
            && (matches!(self.role, Some(Role::OuterWall | Role::OverhangWall))
                || role != Role::Support
                || !stays_inside(&self.support_areas, way).unwrap_or(false));

        let (acceleration, jerk) = self.travel_motion(role, is_long);
        self.writer.set_motion(acceleration, jerk, true);

        if is_long {
            self.retract();
        } else {
            self.wipe.clear();
        }

        let [x, y] = self.on_bed(target);
        self.writer.travel_to([x, y, self.height], self.is_height_new);
        self.is_height_new = false;
        self.last = Some(target);
    }

    /// The acceleration and the jerk of travel, of which zero leaves it as it is.
    fn travel_motion(&self, role: Role, is_long: bool) -> (u32, f64) {
        let GcodeParams { accelerations, jerks, .. } = self.params;

        // Short travel is as gentle as the line it leads to.
        let (acceleration, jerk) = match role {
            _ if self.is_first => (accelerations.first_layer_travel.floor(), jerks.first_layer_travel),
            Role::OverhangWall if !is_long => (accelerations.bridge, jerks.outer_wall),
            Role::OuterWall if !is_long => (accelerations.outer_wall, jerks.outer_wall),
            _ => (accelerations.travel, jerks.travel),
        };

        (if accelerations.usual > 0.0 { rounded(acceleration) } else { 0 }, if jerks.usual > 0.0 { jerk } else { 0.0 })
    }

    /// Pulls the filament back, wiping the nozzle if asked to, and lifts it on the next travel.
    fn retract(&mut self) {
        let retraction = self.params.retraction;

        if retraction.wipes
            && !self.wipe.is_empty()
            && self.scale.scaled(retraction.wipe_length) > self.scale.scaled(EPSILON)
        {
            self.retract_and_wipe();
        }

        self.wipe.clear();
        self.writer.retract(retraction.length);
        self.writer.count_filament_from_here();

        if retraction.length > 0.0 || retraction.is_by_firmware {
            self.writer.lift_next_travel();
        }
    }

    fn retract_and_wipe(&mut self) {
        /// In millimetres a second.
        const LEAST_SPEED: f64 = 10.0;

        let retraction = self.params.retraction;
        let mm = self.scale.mm_per_unit();
        let speed = self.of_lines.retraction.wipe_speed.unwrap_or(self.writer.speed / 60.0).max(LEAST_SPEED);

        let mut path = vec![self.place()];
        let rest = &self.wipe[1..];
        path.extend(rest.iter().skip((rest.first() == path.first()).into()));

        let whole = path_length(&path);
        let distance = self.scale.scaled(retraction.wipe_length);
        let (before, during) = split_retraction(&retraction, whole.min(distance) * mm, speed);

        // OrcaSlicer takes next to nothing for nothing said, and then pulls back what the profile says.
        let own = retraction.length * (retraction.before_wipe * 0.01).clamp(0.0, 1.0);
        self.writer.retract(if before > EPSILON { before } else { own });
        shorten(&mut path, whole - distance);

        if path.is_empty() {
            return;
        }

        let distance = path_length(&path).clamp(EPSILON, distance);

        self.writer.text.push_str(";WIPE_START\n");
        self.writer.set_speed(speed * 60.0, if self.is_done { "" } else { WIPE });

        for pair in path.windows(2) {
            let share = path_length(pair) / distance;
            self.writer.extrude_to(self.on_bed(pair[1]), -during * share);
        }

        self.writer.text.push_str(";WIPE_END\n");
        self.last = path.last().copied();
    }
}

/// How much is pulled back before and during a wipe of `distance` millimetres.
fn split_retraction(retraction: &crate::Retraction, distance: f64, speed: f64) -> (f64, f64) {
    let length = retraction.length;

    if length <= EPSILON {
        return (0.0, 0.0);
    }

    let before = length * (retraction.before_wipe * 0.01).clamp(0.0, 1.0);
    let after = length * (retraction.after_wipe * 0.01).clamp(0.0, 1.0).min(1.0 - before / length);
    let rest = length - (before + after);
    let possible = retraction.speed * distance / speed;

    if rest <= EPSILON || possible <= EPSILON {
        (before, 0.0)
    } else if possible - rest > EPSILON {
        (before, rest)
    } else {
        // In this order, as it decides how a sum just between two numbers is rounded.
        (before + (rest - possible), possible)
    }
}

/// What an outline of a layer has of each region that has anything there, as it is printed.
type Island<'a> = Vec<Lines<'a>>;

/// The walls and the infill of one region in one outline.
#[derive(Clone)]
struct Lines<'a> {
    region: usize,
    walls: Vec<&'a [Loop]>,
    fills: Vec<&'a Fill>,
}

/// Where the lines of a region go, which is the last one that an island has anything of.
fn lines_of<'a, 'b>(island: &'b mut Island<'a>, region: usize) -> &'b mut Lines<'a> {
    if island.last().is_none_or(|last| last.region != region) {
        island.push(Lines { region, walls: Vec::new(), fills: Vec::new() });
    }

    let last = island.len() - 1;

    &mut island[last]
}

fn rounded(value: f64) -> u32 {
    (value + 0.5).floor() as u32
}

/// Ends with a new line, unless there is nothing.
fn whole_lines(text: &str) -> String {
    if text.is_empty() || text.ends_with('\n') { text.to_owned() } else { format!("{text}\n") }
}

/// Whether a line starts with one of these `M` codes, or if it may be `G10`, with that and a temperature.
fn sets_temperature(text: &str, codes: [u32; 2], may_be_g10: bool) -> bool {
    text.split(['\n', '\r']).any(|line| {
        let line = line.trim_start_matches([' ', '\t']);

        let number = |text: &str| {
            let digits = text.bytes().take_while(u8::is_ascii_digit).count();

            text[..digits].parse::<u32>().ok()
        };

        if let Some(rest) = line.strip_prefix('M') {
            return number(rest).is_some_and(|code| codes.contains(&code));
        }

        let words = line.split(';').next().unwrap_or_default().split([' ', '\t']);

        may_be_g10
            && line.strip_prefix('G').and_then(number) == Some(10)
            && words.skip(1).any(|word| word.strip_prefix('S').and_then(number).is_some())
    })
}
