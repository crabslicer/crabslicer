// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TreeSupport3D.cpp (generate_support_areas, precalculate, safe_union, safe_offset_inc and
// move_inside), TreeSupport3D.hpp (SupportElementState) and Polygon.cpp (polygons_simplify, make_circle).

//! Supports that grow as trees: their branches come together on the way down, and go around the model.
//!
//! [`tips`] puts a tip wherever something must be held up. From there, [`paths`] finds for each layer below the area in
//! which a branch can be, and joins branches that can meet. [`nodes`] then chooses a place for each of them from the bed
//! up, and [`branches`] makes them smooth and round.

mod branches;
mod nodes;
mod overhangs;
mod paths;
mod settings;
mod smoothing;
mod solid;
mod tips;
mod volumes;
mod walls;

pub(crate) use overhangs::{TreeOverhangs, find_tree_overhangs};
pub(crate) use walls::draw_walls;

use crabslicer_clipper::{ClipError, Corner, End, FillRule, offset, offset_polygons, trim_to_bounds, widen_paths};
use crabslicer_geometry::{Bounds, Point, Polygon, is_within, math};
use crabslicer_toolpaths::ToolpathError;

use crate::{
    CLOSE, Model, RaftParams, SupportAreas, SupportLayer, SupportParams, TreeParams, polygons, subtract, unite,
};
use settings::Settings;
use volumes::{Areas, Volumes};

const MITER: Corner = Corner::Miter(1.2);

/// A branch in a layer.
#[derive(Clone, Copy, Debug)]
struct State {
    layer: usize,

    /// The layer of the highest tip it holds.
    tip: usize,

    /// Where it should go if it can.
    wanted: Point,

    /// Where it goes.
    place: Option<Point>,

    /// How many layers it is below its tip.
    below_tip: usize,

    /// The same as far as its width goes, which is less where there was no room for it to get wider.
    grown_layers: usize,

    /// How much wider it got for the bed, counted in layers.
    foot: f64,

    /// How much wider it got by joining others while it may stand on the model.
    growth_on_model: i64,

    /// It stays where it is this many layers below its tip.
    still_layers: usize,

    /// Dense layers that are still to come, and how far below the model the next one is.
    missing_roofs: usize,
    roof_depth: usize,

    /// It can reach the bed.
    is_to_bed: bool,

    /// It can stand on a flat part of the model.
    stands_well: bool,
    has_least_gap: bool,
    holds_roof: bool,

    /// It is not in a hole that is too narrow for it.
    is_safe: bool,
    is_deleted: bool,
    is_marked: bool,

    /// There was no way further down.
    is_lost: bool,
}

impl State {
    fn is_still(&self) -> bool {
        self.below_tip < self.still_layers
    }

    fn one_lower(&self) -> Self {
        let has_missing = self.missing_roofs > 0;

        Self {
            layer: self.layer - 1,
            below_tip: self.below_tip + 1,
            missing_roofs: self.missing_roofs.saturating_sub(1),
            roof_depth: self.roof_depth + usize::from(has_missing),
            place: None,
            ..*self
        }
    }

    /// How wide it is, and how wide it was found to have room for.
    fn radius(&self, settings: &Settings) -> i64 {
        let layers = if self.grown_layers < settings.tip_layers {
            self.below_tip.min(settings.tip_layers)
        } else {
            self.grown_layers
        };

        settings.radius(layers, self.foot)
    }

    fn free_radius(&self, settings: &Settings) -> i64 {
        settings.radius(self.grown_layers, self.foot)
    }
}

#[derive(Clone, Debug)]
struct Branch {
    state: State,

    /// Those it holds, by their number in the layer above.
    above: Vec<usize>,

    /// Where its middle can be.
    area: Vec<Polygon>,
}

/// For each layer, areas right below the model and those of dense layers below them.
#[derive(Clone, Debug, Default)]
struct Roofs {
    contacts: Vec<Vec<Polygon>>,
    dense: Vec<Vec<Polygon>>,
}

/// A part of a dense layer.
#[derive(Debug)]
struct Roof {
    layer: usize,

    /// How many dense layers are between it and the model.
    depth: usize,
    areas: Vec<Polygon>,
}

impl Roofs {
    fn add(&mut self, roof: Roof) {
        let layers = if roof.depth == 0 { &mut self.contacts } else { &mut self.dense };

        layers[roof.layer].extend(roof.areas);
    }
}

/// What trees cover, and the top of a raft. Empty if nothing needs any.
pub(crate) fn find_tree_areas(
    model: &Model,
    params: &SupportParams,
    tree: &TreeParams,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<SupportAreas, ToolpathError> {
    /// The radius in millimetres of what stands for a place on a wall.
    const SPOT: f64 = 0.5;

    let settings = Settings::new(params, tree, model)?;
    let mut overhangs = vec![Vec::new(); settings.layers_below_model()];

    if params.has_supports() {
        for layer in find_tree_overhangs(model, params, tree, is_cancelled)? {
            overhangs.push(layer.with_wide_tails(params)?);
        }

        // What should be held on upright walls.
        let spot = round_circle(params.scale.scaled(SPOT));

        for (overhangs, points) in overhangs[settings.layers_below_model()..].iter_mut().zip(&model.requests.on_walls) {
            overhangs.extend(points.iter().map(|point| moved(&spot, point.place)));
        }
    }

    let highest = overhangs.iter().rposition(|areas| !areas.is_empty()).unwrap_or(0);

    // Branches are in all layers below this one.
    let highest = highest.saturating_sub(settings.top_gap);
    let count = highest.max(settings.layers_below_model());

    if count == 0 {
        return Ok(SupportAreas::default());
    }

    let mut roofs = Roofs { contacts: vec![Vec::new(); count], dense: vec![Vec::new(); count] };

    if let Some(raft) = &params.raft {
        roofs.contacts[raft.layers as usize - 1] = top_of_raft(model, params, raft)?;
    }

    if highest == 0 {
        let contacts = roofs.contacts.into_iter().enumerate().filter(|(_, areas)| !areas.is_empty());
        let top_contacts = contacts.map(|(layer, areas)| layer_of(&settings, layer, areas)).collect();

        return Ok(SupportAreas { top_contacts, ..SupportAreas::default() });
    }

    let volumes = Volumes::new(model, &settings, highest, is_cancelled)?;
    let mut layers = tips::find_tips(&overhangs, params, &settings, &volumes, &mut roofs, count, is_cancelled)?;

    if let Some(raft) = &params.raft {
        tips::leave_out_on_raft(&mut layers, &mut roofs, params, raft);
    }

    paths::go_down(&mut layers, &settings, &volumes, is_cancelled)?;
    nodes::choose_places(&mut layers, &settings, &volumes)?;

    branches::draw(model, layers, &settings, &volumes, roofs, is_cancelled)
}

/// What holds the first layer of the model.
fn top_of_raft(model: &Model, params: &SupportParams, raft: &RaftParams) -> Result<Vec<Polygon>, ClipError> {
    let first = polygons(&model.layers[0]);

    if raft.expansion > 0.0 {
        offset_polygons(&first, params.scaled(raft.expansion), Corner::default())
    } else {
        Ok(first)
    }
}

fn layer_of(settings: &Settings, layer: usize, areas: Vec<Polygon>) -> SupportLayer {
    let (top, bottom) = (settings.top(layer), settings.bottom(layer));

    SupportLayer { top, bottom, height: top - bottom, is_bridge: false, areas, overhangs: Vec::new() }
}

/// Together, in square units. Holes count as less.
fn area(polygons: &[Polygon]) -> f64 {
    polygons.iter().map(Polygon::area).sum()
}

fn unite_both(some: &[Polygon], others: &[Polygon]) -> Result<Vec<Polygon>, ClipError> {
    unite(&[some, others].concat())
}

/// Unites them, and then moves the sides.
fn grow_united(polygons: &[Polygon], delta: f32, corner: Corner) -> Result<Vec<Polygon>, ClipError> {
    offset(&crabslicer_clipper::unite(polygons, FillRule::NonZero)?, delta, corner)
}

/// Leaves out points of each polygon that are closer than this to its outline without them.
fn simplified(polygons: &[Polygon], tolerance: f64) -> Result<Vec<Polygon>, ClipError> {
    let mut all = Vec::with_capacity(polygons.len());

    for polygon in polygons {
        let simple = polygon.simplified(tolerance);
        let is_hole = simple.area() <= 0.0;

        all.extend(unite(&[simple])?.into_iter().map(|mut polygon| {
            if is_hole {
                polygon.points.reverse();
            }

            polygon
        }));
    }

    Ok(all)
}

/// What of `others` may matter for what is done to `polygons`.
fn near(others: &[Polygon], polygons: &[Polygon], distance: i64) -> Vec<Polygon> {
    match Bounds::of_polygons(polygons) {
        Some(bounds) => trim_to_bounds(others, bounds.grown(distance + CLOSE as i64)),
        None => Vec::new(),
    }
}

fn subtract_near(polygons: &[Polygon], others: &[Polygon]) -> Result<Vec<Polygon>, ClipError> {
    subtract(polygons, &near(others, polygons, 0))
}

/// Also one without an area does not vanish: it gets one.
fn unite_lines(some: &[Polygon], others: &[Polygon], settings: &Settings) -> Result<Vec<Polygon>, ClipError> {
    if some.is_empty() && others.is_empty() {
        return Ok(Vec::new());
    }

    let united = unite_both(some, others)?;

    if !united.is_empty() {
        return Ok(united);
    }

    unite_both(&widened(some, settings, 0.002)?, &widened(others, settings, 0.002)?)
}

/// The outlines themselves, with a width of twice as many millimetres.
fn widened(polygons: &[Polygon], settings: &Settings, by: f64) -> Result<Vec<Polygon>, ClipError> {
    let closed = polygons.iter().map(closed_path).collect::<Vec<_>>();

    widen_paths(closed.iter().map(Vec::as_slice), settings.scale.scaled(by) as f32, MITER, End::Flat)
}

fn closed_path(polygon: &Polygon) -> Vec<Point> {
    polygon.points.iter().chain(polygon.points.first()).copied().collect()
}

/// How an area gets larger without passing through what is in its way.
#[derive(Clone, Copy)]
struct Growth {
    distance: i64,

    /// As far as it may go at once.
    step: i64,

    /// The last part of the way may end in what is in its way.
    unchecked: i64,
    least_steps: i64,
}

fn grow_around(
    polygons: &[Polygon],
    growth: Growth,
    obstacles: &[Polygon],
    settings: &Settings,
) -> Result<Vec<Polygon>, ClipError> {
    /// How far the result may be off, and what round corners are made of, in millimetres.
    const TOLERANCE: f64 = 0.015;
    const ARC: f64 = 0.01;

    let Growth { distance, unchecked, least_steps, .. } = growth;
    let mut is_cut = unchecked == 0;
    let mut grown = unite_lines(polygons, &[], settings)?;
    let mut trimmed: Vec<Polygon> = Vec::new();

    // Only what was near at first, unless there was nothing.
    let mut cut = |grown: &[Polygon], growing: &[Polygon]| {
        if trimmed.is_empty() {
            trimmed = near(obstacles, grown, distance.max(0));
        }

        subtract(growing, &trimmed)
    };

    if distance == 0 || growth.step <= 0 || unchecked < 0 {
        return if is_cut { cut(&grown, &grown) } else { unite(&grown) };
    }

    let mut step = growth.step;
    let mut steps = if distance > unchecked { (distance - unchecked) / step } else { 0 };

    if distance - steps * step > unchecked {
        if (steps + 1) * step <= distance {
            steps += 1;
        } else {
            is_cut = true;
        }
    }

    if least_steps > 1 && steps + i64::from(distance < unchecked || distance % step != 0) < least_steps {
        step = (distance / least_steps).max(1);

        if step >= growth.step {
            step = growth.step;
            steps = least_steps;
        } else {
            steps = distance / step;
        }
    }

    let arc = Corner::Round(settings.scale.scaled(ARC) as f32 as f64);
    let tolerance = settings.scale.scaled(TOLERANCE);

    for index in 0..steps {
        let larger = crabslicer_clipper::offset_polygons(&grown, step as f32, arc)?;
        grown = cut(&grown, &larger)?;

        if index % 10 == 7 {
            grown = simplified(&grown, tolerance)?;
        }
    }

    let rest = (distance - steps * step) as f32;

    if rest > CLOSE {
        grown = crabslicer_clipper::offset_polygons(&grown, rest, arc)?;
    }

    grown = simplified(&grown, tolerance)?;

    if is_cut {
        grown = cut(&grown, &grown)?;
    }

    unite(&grown)
}

/// The point itself if it is in the polygons, and otherwise the closest one on their sides.
fn closest_within(polygons: &[Polygon], point: Point) -> Point {
    if is_within(polygons, point) {
        return point;
    }

    let minus = |a: Point, b: Point| Point::new(a.x - b.x, a.y - b.y);
    let dot = |a: Point, b: Point| a.x.wrapping_mul(b.x).wrapping_add(a.y.wrapping_mul(b.y));
    let mut best = (f64::MAX, point);

    let mut see = |place: Point| {
        let apart = minus(point, place);
        let distance = dot(apart, apart) as f64;

        if distance < best.0 {
            best = (distance, place);
        }
    };

    for points in polygons.iter().map(|polygon| &polygon.points).filter(|points| points.len() >= 2) {
        let (before, mut start) = (points[points.len() - 2], points[points.len() - 1]);
        let side = minus(start, before);

        // Whether the point lies beyond the end of the side before.
        let mut is_beyond = dot(side, minus(point, before)) >= dot(side, side);

        for &end in points {
            let (side, to) = (minus(end, start), minus(point, start));
            let (length, along) = (dot(side, side), dot(side, to));

            if length <= 0 {
                start = end;
                continue;
            }

            if along <= 0 {
                if is_beyond {
                    see(start);
                }

                is_beyond = false;
            } else if along >= length {
                is_beyond = true;
            } else {
                let share = along as f64 / length as f64;
                is_beyond = false;
                see(Point::new(start.x + (side.x as f64 * share) as i64, start.y + (side.y as f64 * share) as i64));
            }

            start = end;
        }
    }

    best.1
}

/// Around the origin.
fn circle(radius: f64, corners: usize) -> Polygon {
    let step = 2.0 * std::f64::consts::PI / corners as f64;

    let corner = |index: usize| {
        let angle = step * index as f64;

        Point::new((math::cos(angle) * radius) as i64, (math::sin(angle) * radius) as i64)
    };

    Polygon::new((0..corners).map(corner).collect())
}

/// With as many corners as it takes to stay within 25 nm of a true circle.
fn round_circle(radius: f64) -> Polygon {
    const TOLERANCE: f64 = 25.0;

    let corners = (2.0 * std::f64::consts::PI / (2.0 * math::acos(1.0 - TOLERANCE / radius))).ceil() as usize;

    circle(radius, corners)
}

fn moved(polygon: &Polygon, to: Point) -> Polygon {
    Polygon::new(polygon.points.iter().map(|point| Point::new(point.x + to.x, point.y + to.y)).collect())
}
