// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TreeSupport3D.cpp (generate_initial_areas, finalize_raft_contact, sample_overhang_area, RichInterfacePlacer,
// ensure_maximum_distance_polyline, generate_support_infill_lines and the functions these need).

//! Puts the tips of branches below what hangs over.

use std::collections::HashSet;
use std::f32::consts::FRAC_PI_4;
use std::f64::consts::PI;

use crabslicer_clipper::{FillRule, clip_to_regions, offset, unite as unite_to_regions};
use crabslicer_geometry::{Point, Polygon, is_within, math, path_length};
use crabslicer_toolpaths::{SupportFilling, SupportPattern, ToolpathError, shorten};

use super::volumes::Pace;
use super::{
    Areas, Branch, Growth, MITER, Roof, Roofs, Settings, State, Volumes, area, circle, closed_path, grow_around,
    grow_united, moved, unite_both,
};
use crate::params::Densities;
use crate::{RaftParams, SupportParams, for_each, intersect, subtract, subtract_safely};

/// Smaller areas get no dense layers of their own, in square millimetres.
const LEAST_ROOF: f64 = 1.0;

/// Lines that hold up a branch each are at least this close, in millimetres.
const LEAST_DISTANCE: f64 = 0.1;

/// Where a branch that starts here can go.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// Onto the model, but not onto a flat part of it.
    Model,

    /// Onto a flat part of the model, if the branch may pass through narrow holes, and also if it may not.
    Flat,
    SafeFlat,

    /// The same for the bed.
    Bed,
    SafeBed,
}

type Spot = (Point, Way);

/// What is below one layer of overhangs.
#[derive(Default)]
struct Placed {
    roofs: Vec<Roof>,
    tips: Vec<State>,
}

struct Placer<'a> {
    params: &'a SupportParams,
    settings: &'a Settings,
    volumes: &'a Volumes<'a>,
    densities: Densities,

    /// How far tips along a line are from each other.
    distance: i64,

    /// Tips always end in dense layers, however small those are.
    has_dense_tips: bool,
}

/// The branches of each layer, of which there is nothing but the tips.
pub(super) fn find_tips(
    overhangs: &[Vec<Polygon>],
    params: &SupportParams,
    settings: &Settings,
    volumes: &Volumes,
    roofs: &mut Roofs,
    count: usize,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<Vec<Branch>>, ToolpathError> {
    let (width, radius) = (settings.line_width as f64, settings.tip_radius as f64);
    let apart = width * 100.0 / settings.tip_density + (2.0 * radius - width).max(0.0);
    let is_large = radius * radius * PI > least_roof(settings);

    let placer = Placer {
        params,
        settings,
        volumes,
        densities: Densities::new(params),
        distance: apart as i64,
        has_dense_tips: settings.top_interface_layers > 0 && (settings.touches_above || is_large),
    };

    // What hangs over a layer is above the gap.
    let above = settings.top_gap + 1;

    let placed = for_each(count, |layer| {
        if is_cancelled() {
            return Err(ToolpathError::Cancelled);
        }

        let mut placed = Placed::default();

        if let Some(overhangs) = overhangs.get(layer + above).filter(|areas| layer > 0 && !areas.is_empty()) {
            placer.place(overhangs, layer, &mut placed)?;
        }

        Ok(placed)
    })?;

    /// A tip begins with this radius, in millimetres, however wide it is.
    const START: f64 = 0.01;

    /// How far its outline may be off, in units.
    const TOLERANCE: f64 = 25.0;

    let start = settings.scaled(START);
    let corners = (2.0 * PI / (2.0 * math::acos(1.0 - TOLERANCE / start as f64))).ceil() as usize;
    let start = circle(start as f64, corners);
    let mut layers: Vec<Vec<Branch>> = vec![Vec::new(); count];
    let mut taken: Vec<HashSet<Point>> = vec![HashSet::new(); count];
    let same = ((settings.tip_radius + 1) / 10).max(1);

    for Placed { roofs: own, tips } in placed {
        own.into_iter().for_each(|roof| roofs.add(roof));

        for state in tips {
            let place = state.wanted;

            if taken[state.layer].insert(Point::new(place.x / same, place.y / same)) {
                layers[state.layer].push(Branch { state, above: Vec::new(), area: vec![moved(&start, place)] });
            }
        }
    }

    Ok(layers)
}

/// Leaves out what begins below the top of a raft, and what would only hold that.
pub(super) fn leave_out_on_raft(
    layers: &mut [Vec<Branch>],
    roofs: &mut Roofs,
    params: &SupportParams,
    raft: &RaftParams,
) {
    let contact = raft.layers as usize - 1;

    roofs.contacts[..contact].iter_mut().for_each(Vec::clear);
    layers[..contact].iter_mut().for_each(Vec::clear);

    if raft.expansion > 0.0 {
        let reach = 2.0 * params.scale.scaled(raft.expansion);
        let areas = &roofs.contacts[contact];

        layers[contact].retain(|branch| !is_inside_near_edge(areas, branch.state.wanted, reach));
    }
}

/// Whether the closest side within `reach` has the point on its inner side.
fn is_inside_near_edge(polygons: &[Polygon], point: Point, reach: f64) -> bool {
    let minus = |a: Point, b: Point| (i128::from(a.x - b.x), i128::from(a.y - b.y));
    let dot = |a: (i128, i128), b: (i128, i128)| a.0 * b.0 + a.1 * b.1;
    let cross = |a: (i128, i128), b: (i128, i128)| a.0 * b.1 - a.1 * b.0;

    let mut closest = (reach.trunc(), false);

    for points in polygons.iter().map(|polygon| &polygon.points).filter(|points| points.len() > 2) {
        for (index, &end) in points.iter().enumerate() {
            let start = points[(index + points.len() - 1) % points.len()];
            let before = points[(index + points.len() - 2) % points.len()];

            let (side, to) = (minus(end, start), minus(point, start));
            let (along, length) = (dot(side, to), dot(side, side));

            if along > length {
                continue;
            }

            if along >= 0 {
                let away = cross(side, to);
                let distance = (away as f64 / (length as f64).sqrt()).abs();

                if distance < closest.0 {
                    closest = (distance, away > 0);
                }

                continue;
            }

            let (side_before, distance) = (minus(start, before), (dot(to, to) as f64).sqrt());

            if distance < closest.0 && dot(side_before, to) > 0 {
                closest = (distance, cross(side_before, side) <= 0);
            }
        }
    }

    closest.1
}

fn least_roof(settings: &Settings) -> f64 {
    let side = settings.scale.scaled(1.0);

    LEAST_ROOF * side * side
}

impl Placer<'_> {
    fn place(&self, overhangs: &[Polygon], layer: usize, placed: &mut Placed) -> Result<(), ToolpathError> {
        let settings = self.settings;
        let forbidden = self.forbidden(layer)?;
        let whole = Growth { distance: 0, step: 1, unchecked: 0, least_steps: 1 };
        let free = grow_around(overhangs, whole, &forbidden, settings)?;
        let mut held = free.clone();
        let half = (settings.line_width as f64 * 0.5) as f32;
        let mut rest = intersect(&subtract(overhangs, &grow_united(&held, half, MITER)?)?, &forbidden)?;

        // What is not below the overhang itself is next to it.
        let (width, radius) = (settings.line_width, settings.tip_radius);

        let most = (radius - width / 2).max(0) + if settings.has_least_side_gap() { width / 2 } else { 0 };
        let first_step = self.first_step();
        let mut outwards = 0;

        while !rest.is_empty() && outwards + width / 8 < most {
            let step = if outwards + 2 * width > radius { width / 8 } else { first_step };
            outwards += step.min(most - outwards);

            let collision = self.volumes.collision(0, layer, true)?;
            let growth =
                |distance| Growth { distance, step: settings.least_side_gap + width, unchecked: 0, least_steps: 1 };
            let further = growth((1.5 * outwards as f64) as i64);
            rest = subtract(&rest, &grow_around(&held, further, &collision, settings)?)?;

            let beside = grow_around(&rest, growth(outwards), &collision, settings)?;
            held = unite_both(&held, &subtract(&beside, &forbidden)?)?;
        }

        if settings.top_interface_layers > 0 {
            held = subtract_safely(&held, &free)?;

            for region in unite_to_regions(&free, FillRule::NonZero)? {
                self.sample(region.polygons().cloned().collect(), true, layer, placed)?;
            }
        }

        for region in unite_to_regions(&held, FillRule::NonZero)? {
            self.sample(region.polygons().cloned().collect(), false, layer, placed)?;
        }

        Ok(())
    }

    /// How far a tip can be moved until half a line of it is beside where it was.
    fn first_step(&self) -> i64 {
        let Settings { tip_radius, line_width, scale, .. } = *self.settings;

        if tip_radius < line_width {
            return tip_radius / 2;
        }

        let in_mm = |length: i64| length as f64 * scale.mm_per_unit();
        let (radius, rest) = (in_mm(tip_radius), in_mm(tip_radius - line_width / 2));

        scale.scaled((radius * radius - rest * rest).sqrt()) as i64
    }

    /// Where no tip can be.
    fn forbidden(&self, layer: usize) -> Result<Vec<Polygon>, ToolpathError> {
        /// So that sides that all but coincide leave no slivers, in millimetres.
        const MARGIN: f64 = 0.005;

        let has_least_gap = self.settings.has_least_side_gap();
        let radius = self.settings.radius(0, 0.0);

        let forbidden = if self.settings.stands_on_model {
            self.volumes.collision(radius, layer, has_least_gap)?
        } else {
            self.volumes.avoidance(radius, layer, Pace::Fast, false, has_least_gap)?
        };

        Ok(grow_united(&forbidden, self.settings.scale.scaled(MARGIN) as f32, MITER)?)
    }

    /// Puts tips below one area, with dense layers above them if it is a roof.
    fn sample(
        &self,
        mut areas: Vec<Polygon>,
        is_roof: bool,
        layer: usize,
        placed: &mut Placed,
    ) -> Result<(), ToolpathError> {
        let settings = self.settings;
        let wanted_roofs = settings.top_interface_layers;
        let mut lines: Vec<Vec<Spot>> = Vec::new();
        let mut depth = 0;
        let mut lowest_roof = 0;

        if is_roof {
            let mut roofs: Vec<Vec<Polygon>> = Vec::new();
            let mut last = areas.clone();

            while depth < wanted_roofs && layer > depth {
                let next = subtract(&areas, &self.forbidden(layer - (depth + 1))?)?;

                if area(&next) < least_roof(settings) {
                    if depth > 0 {
                        let layer = layer - (depth - 1);
                        let paths = self.spread(&self.fill(&last, true, layer)?, self.distance as f64, 1);

                        [lines, _] = split(self.ways(&paths, layer)?, |spot| self.goes_on(spot, layer))?;
                    }

                    break;
                }

                roofs.push(areas.clone());
                last = std::mem::replace(&mut areas, next);
                depth += 1;
            }

            lowest_roof = depth.max(1) - 1;

            if lines.is_empty() && depth != 0 && self.fill(&areas, true, layer - lowest_roof)?.is_empty() {
                for (index, roof) in roofs.iter().enumerate() {
                    if self.fill(roof, true, layer - index)?.is_empty() {
                        depth = index;
                        lowest_roof = depth.max(1) - 1;
                        break;
                    }
                }
            }

            roofs.truncate(depth);

            for (depth, areas) in roofs.into_iter().enumerate().filter(|(_, areas)| !areas.is_empty()) {
                placed.roofs.push(Roof { layer: layer - depth, depth, areas });
            }
        }

        if lines.is_empty() {
            let paths = self.lines_in(&areas, depth > 0, is_roof, layer - lowest_roof)?;
            lines = self.ways(&paths, layer - depth)?;
        }

        if depth >= layer && is_roof {
            placed.roofs.push(Roof { layer: 0, depth: depth.min(wanted_roofs), areas });

            return Ok(());
        }

        let missing = if self.has_dense_tips { wanted_roofs - depth } else { 0 };

        self.add_tips(lines, layer - depth, missing, depth, wanted_roofs - depth, placed)
    }

    /// The lines that an area hangs on, with a point for each tip.
    fn lines_in(
        &self,
        areas: &[Polygon],
        has_roof: bool,
        is_roof: bool,
        layer: usize,
    ) -> Result<Vec<Vec<Point>>, ToolpathError> {
        let Settings { tip_radius, line_width, .. } = *self.settings;
        let apart = if is_roof && !has_roof { tip_radius / 2 } else { self.distance };
        let paths = self.spread(&self.fill(areas, has_roof, layer)?, apart as f64, 1);

        let length: f64 = areas.iter().map(|polygon| path_length(&closed_path(polygon))).sum();
        let least = ((length / self.distance as f64) as i64).clamp(1, 3) as usize;

        if paths.iter().map(Vec::len).sum::<usize>() > least {
            return Ok(paths);
        }

        // Too few: along the outline, or a little inside it if that loses nothing.
        let regions = unite_to_regions(areas, FillRule::NonZero)?;
        let inside = offset(&regions, (-line_width as f64 / 2.2) as f32, MITER)?;
        let lost = clip_to_regions(crabslicer_clipper::Operation::Difference, areas, &inside, FillRule::NonZero)?;
        let reached = offset(&lost, line_width.max(self.distance) as f32, MITER)?;
        let is_inside = !inside.is_empty() && area(&reached) < self.settings.tiny_area();
        let outlines = if is_inside { &inside[..] } else { areas };
        let outlines: Vec<Vec<Point>> = outlines.iter().map(closed_path).collect();

        Ok(self.spread(&outlines, self.distance as f64, least))
    }

    fn fill(&self, areas: &[Polygon], is_roof: bool, layer: usize) -> Result<Vec<Vec<Point>>, ToolpathError> {
        /// With more than this, there is no room for lines that go along the outline.
        const MOST_FOR_SPARSE: f64 = 0.95;

        let Self { params, settings, densities, .. } = self;
        let radians = |degrees: f64| std::f32::consts::PI * degrees as f32 / 180.0;
        let spacing = f64::from(params.flow.spacing());

        let (is_solid, density, angle) = if is_roof {
            let turned = if layer % 2 == 1 { -FRAC_PI_4 } else { FRAC_PI_4 };

            (densities.top > MOST_FOR_SPARSE, densities.top as f32, radians(params.angle + 90.0) + turned)
        } else {
            let scaled = params.scale.scaled(spacing) as f32;
            let is_solid = densities.base > MOST_FOR_SPARSE || params.has_wall_everywhere();

            (is_solid, scaled / (scaled + settings.branch_distance as f32), radians(params.angle))
        };

        let pattern = if is_solid { SupportPattern::Rectilinear } else { SupportPattern::Sparse };
        let filling = SupportFilling {
            scale: params.scale,
            pattern,
            spacing,
            density,
            angle,
            layer: Some(layer),
            is_centered: false,
            keeps_order: false,
        };

        let mut lines = Vec::new();

        for region in unite_to_regions(areas, FillRule::NonZero)? {
            lines.extend(filling.fill(&region)?);
        }

        Ok(lines)
    }

    /// Points along lines that are no further apart than this, and no closer than needed for there to be enough.
    fn spread(&self, lines: &[Vec<Point>], distance: f64, least: usize) -> Vec<Vec<Point>> {
        let smallest = self.settings.scale.scaled(LEAST_DISTANCE);

        lines
            .iter()
            .filter(|line| !line.is_empty())
            .map(|line| {
                let length = path_length(line);

                if line.len() < 2 || (length < 2.0 * distance && least <= 1) {
                    let mut half = line.clone();
                    shorten(&mut half, length / 2.0);

                    return half.last().copied().into_iter().collect();
                }

                spread_over(line, distance.max(smallest), least, smallest, self.settings)
            })
            .collect()
    }

    /// Where a branch of this radius can go from a point.
    fn way(&self, point: Point, areas: &[Areas]) -> Option<Way> {
        let ways = [Way::SafeBed, Way::Bed, Way::SafeFlat, Way::Flat, Way::Model];

        ways.into_iter().zip(areas).find(|(_, areas)| !is_within(areas, point)).map(|(way, _)| way)
    }

    /// The parts of lines from which a branch can go somewhere.
    fn ways(&self, lines: &[Vec<Point>], layer: usize) -> Result<Vec<Vec<Spot>>, ToolpathError> {
        let Settings { stands_on_model, .. } = *self.settings;
        let has_least_gap = self.settings.has_least_side_gap();
        let radius = self.settings.radius(0, 0.0);
        let mut areas = Vec::new();

        for to_model in [false, true].into_iter().take(1 + usize::from(stands_on_model)) {
            for pace in [Pace::FastSafe, Pace::Fast] {
                areas.push(self.volumes.avoidance(radius, layer, pace, to_model, has_least_gap)?);
            }
        }

        if stands_on_model {
            areas.push(self.volumes.collision(radius, layer, has_least_gap)?);
        }

        let mut parts = Vec::new();

        for line in lines {
            let mut part = Vec::new();

            for &point in line {
                match self.way(point, &areas) {
                    Some(way) => part.push((point, way)),
                    None if !part.is_empty() => parts.push(std::mem::take(&mut part)),
                    None => {}
                }
            }

            if !part.is_empty() {
                parts.push(part);
            }
        }

        Ok(parts)
    }

    /// Whether what is at a spot of a layer can be there in the layer below too.
    fn goes_on(&self, (point, way): Spot, layer: usize) -> Result<bool, ToolpathError> {
        let has_least_gap = self.settings.has_least_side_gap();
        let radius = self.settings.radius(0, 0.0);
        let pace = |is_safe| if is_safe { Pace::FastSafe } else { Pace::Fast };
        let to_bed = self.volumes.avoidance(radius, layer - 1, pace(way == Way::SafeBed), false, has_least_gap)?;

        if !is_within(&to_bed, point) {
            return Ok(true);
        }

        if !self.settings.stands_on_model || matches!(way, Way::Bed | Way::SafeBed) {
            return Ok(false);
        }

        let to_model = if way == Way::Model {
            self.volumes.collision(radius, layer - 1, has_least_gap)?
        } else {
            self.volumes.avoidance(radius, layer - 1, pace(way == Way::SafeFlat), true, has_least_gap)?
        };

        Ok(!is_within(&to_model, point))
    }

    /// Puts a tip at each point, below `missing` dense layers of its own and `depth` ones that are there.
    fn add_tips(
        &self,
        mut lines: Vec<Vec<Spot>>,
        layer: usize,
        missing: usize,
        depth: usize,
        still_layers: usize,
        placed: &mut Placed,
    ) -> Result<(), ToolpathError> {
        /// The radius of the circle that others are made from, in millimetres.
        const BASE: f64 = 0.01;

        /// How far its outline may be off, in units.
        const TOLERANCE: f64 = 25.0;

        let base = self.settings.scaled(BASE);
        let corners = (2.0 * PI / (2.0 * math::acos(1.0 - TOLERANCE / base as f64))).ceil() as usize;
        let factor = (self.settings.tip_radius / base) as f64;
        let mut round = circle(base as f64, corners);

        for point in &mut round.points {
            *point = Point::new((point.x as f64 * factor) as i64, (point.y as f64 * factor) as i64);
        }

        let mut own = 0;

        while own < missing && layer > own {
            let layer = layer - own;
            let [kept, ended] = split(lines, |spot| self.goes_on(spot, layer))?;
            lines = kept;

            for &spot in ended.iter().flatten() {
                self.add_tip(spot, layer, missing - own, own + depth, placed);
            }

            let areas: Vec<Polygon> = lines.iter().flatten().map(|&(point, _)| moved(&round, point)).collect();

            if !areas.is_empty() {
                placed.roofs.push(Roof { layer, depth: own + depth, areas });
            }

            own += 1;
        }

        for &spot in lines.iter().flatten() {
            self.add_tip(spot, layer - own, still_layers.saturating_sub(own), own + depth, placed);
        }

        Ok(())
    }

    fn add_tip(&self, (point, way): Spot, layer: usize, still_layers: usize, depth: usize, placed: &mut Placed) {
        let is_to_bed = matches!(way, Way::Bed | Way::SafeBed);

        if !self.settings.stands_on_model && !is_to_bed {
            return;
        }

        let missing_roofs = if self.has_dense_tips { still_layers } else { 0 };

        placed.tips.push(State {
            layer,
            tip: layer,
            wanted: point,
            place: Some(point),
            below_tip: 0,
            grown_layers: 0,
            foot: 0.0,
            growth_on_model: 0,
            still_layers,
            missing_roofs,
            roof_depth: if missing_roofs > 0 { depth } else { 0 },
            is_to_bed,
            stands_well: way != Way::Model,
            has_least_gap: self.settings.has_least_side_gap(),
            holds_roof: depth > 0,
            is_safe: matches!(way, Way::SafeBed | Way::SafeFlat),
            is_deleted: false,
            is_marked: false,
            is_lost: false,
        });
    }
}

/// The parts of lines for which something holds, and the others.
fn split(
    lines: Vec<Vec<Spot>>,
    holds: impl Fn(Spot) -> Result<bool, ToolpathError>,
) -> Result<[Vec<Vec<Spot>>; 2], ToolpathError> {
    let [mut kept, mut others] = [const { Vec::new() }; 2];

    for line in lines {
        let mut is_kept = true;
        let mut part = Vec::new();

        for spot in line {
            if holds(spot)? != is_kept {
                if !part.is_empty() {
                    if is_kept { &mut kept } else { &mut others }.push(std::mem::take(&mut part));
                }

                is_kept = !is_kept;
            }

            part.push(spot);
        }

        if !part.is_empty() {
            if is_kept { &mut kept } else { &mut others }.push(part);
        }
    }

    Ok([kept, others])
}

/// Points of a line, each `distance` from the one before, or closer until there are at least `least`.
fn spread_over(line: &[Point], distance: f64, least: usize, smallest: f64, settings: &Settings) -> Vec<Point> {
    let mut line = line.to_vec();
    let mut far_end = line.len() - 1;
    let apart = |a: Point, b: Point| a.distance_squared(b).sqrt();

    // A ring starts at one of the two corners that are the furthest from each other.
    if line[0] == line[far_end] {
        let corners = line.len() - 1;
        let (mut start, mut most) = (0, 0);

        for index in 0..corners {
            for other in 0..corners {
                let distance = line[index].distance_squared(line[other]);

                if distance > most as f64 {
                    (start, far_end, most) = (index, other, distance as i64);
                }
            }
        }

        line[..corners].rotate_left(start);
        line[corners] = line[0];
        far_end = (corners + far_end - start) % corners;
    }

    let mut distance = distance;
    let mut points: Vec<Point> = Vec::new();

    while points.len() < least && distance >= smallest {
        let mut latest = line[0];
        let mut index = 0;
        points.clear();
        points.push(latest);

        if least > 1 || apart(line[0], line[far_end]) > distance {
            points.push(line[far_end]);
        }

        let mut next_distance = distance;

        while let Some((next, next_index)) = next_at(&line, latest, index, next_distance, settings) {
            let closest = points.iter().map(|&point| apart(point, next)).fold(f64::MAX, f64::min);

            if closest >= distance {
                points.push(next);
                next_distance = distance;
            } else if latest == next {
                if next_distance > 2.0 * distance {
                    break;
                }

                next_distance += distance;
                continue;
            } else {
                next_distance = (distance - closest).max(smallest);
            }

            (latest, index) = (next, next_index);
        }

        distance *= 0.9;
    }

    points
}

/// The first point of a line, from the side at `index` on, that is this far from `start`.
fn next_at(line: &[Point], start: Point, index: usize, distance: f64, settings: &Settings) -> Option<(Point, usize)> {
    /// Sides shorter than this have no direction, in millimetres.
    const SHORTEST: f64 = 0.01;

    /// As in OrcaSlicer, which takes a length for the square of one.
    const MARGIN: f64 = 100.0;

    let shortest = settings.scale.scaled(SHORTEST);
    let whole = (distance * distance) as i64;

    for index in index..line.len() - 1 {
        let (from, to) = (line[index], line[index + 1]);
        let (x, y) = (to.x - start.x, to.y - start.y);

        if x * x + y * y < whole {
            continue;
        }

        let side = ((to.x - from.x) as f64, (to.y - from.y) as f64);
        let length = side.0 * side.0 + side.1 * side.1;

        if length < shortest * shortest {
            let middle = Point::new((from.x + to.x) / 2, (from.y + to.y) / 2);

            if (start.distance_squared(middle).sqrt() - distance).abs() < shortest {
                return Some((middle, index));
            }

            continue;
        }

        let to_start = ((start.x - from.x) as f64, (start.y - from.y) as f64);
        let share = (to_start.0 * side.0 + to_start.1 * side.1) / length;
        let foot = (side.0 * share, side.1 * share);
        let beside = (to_start.0 - foot.0, to_start.1 - foot.1);
        let along = distance * distance - (beside.0 * beside.0 + beside.1 * beside.1);

        if along > -MARGIN {
            let along = along.max(0.0);
            let rest = (side.0 - foot.0, side.1 - foot.1);

            if rest.0 * rest.0 + rest.1 * rest.1 >= along {
                let share = (along / length).sqrt();
                let point = |from: i64, foot: f64, side: f64| from + (foot + side * share) as i64;

                return Some((Point::new(point(from.x, foot.0, side.0), point(from.y, foot.1, side.1)), index));
            }
        }
    }

    None
}
