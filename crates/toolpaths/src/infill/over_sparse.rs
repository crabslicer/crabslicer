// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: PrintObject.cpp (bridge_over_infill).

//! Turns solid areas that would lie on nothing but sparse infill into bridges.
//!
//! Lines pressed onto widely spaced ones would sag between them. A bridge is laid across them instead, with thick
//! threads that reach from one sparse line or wall to another.

use std::f64::consts::PI;
use std::ops::Range;

use crabslicer_clipper::{
    ClipError, Corner, FillRule, Operation, clip, clip_to_regions, cut_paths, offset_polygons,
    offset_polygons_to_regions, offset_to_regions, offset_twice, trim_to_bounds, unite,
};
use crabslicer_geometry::{Bounds, Point, Polygon, Region, Scale, math, signed_area};
use crabslicer_slicing::LayerHeights;

use super::fills::{FillStyle, check_places, sparse_lines};
use super::line_tree::{Line, LineTree};
use super::lines::{Path, turn};
use super::{InfillParams, LineKind};
use crate::solid::{
    EPSILON, FillArea, FillKind, FillRegion, closed, difference, intersection, open, polygons_of, united,
};
use crate::{Flow, SAFETY_OFFSET, ToolpathError, for_each_layer, polygons, subtract};

/// Threads sink a little, so a bridge needs less room below it than it is high.
const HEIGHT_NEEDED: f32 = 0.9;

/// How far bridges may grow towards each other, in millimetres.
const REACH: f64 = 7.0;

/// Smaller parts next to a bridge than one line of this length become part of it. In millimetres.
const SHORTEST_REST: f64 = 12.0;

/// How often the direction of the lines below is looked at along the outline, in millimetres.
const SAMPLE_DISTANCE: f64 = 2.0;

/// A solid area with sparse infill below, and later the bridge that is laid there.
#[derive(Clone)]
struct Candidate {
    /// The region of the object whose infill it is.
    owner: usize,
    area: Vec<Polygon>,
    angle: f64,
}

/// A layer with candidates.
struct Job {
    layer: usize,
    candidates: Vec<Candidate>,
}

/// All that is known about the layers, before any bridge is laid.
struct Layers<'a> {
    /// Of each region in each layer.
    areas: &'a [Vec<Vec<FillArea>>],
    heights: &'a LayerHeights,
    regions: &'a [FillRegion<'a>],
}

/// Replaces solid areas over sparse infill by bridges, and puts solid ones where a bridge above ends. `areas` are those
/// of each region in each layer.
pub(super) fn add_bridges(
    areas: Vec<Vec<Vec<FillArea>>>,
    heights: &LayerHeights,
    regions: &[FillRegion],
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<Vec<Vec<FillArea>>>, ToolpathError> {
    let go_on = || if is_cancelled() { Err(ToolpathError::Cancelled) } else { Ok(()) };
    let layers = Layers { areas: &areas, heights, regions };

    let candidates = for_each_layer(areas.len(), |layer| {
        go_on()?;

        Ok(layers.find_candidates(layer)?)
    })?;

    if candidates.iter().all(Vec::is_empty) {
        return Ok(areas);
    }

    check_places(areas.iter().flatten().flatten())?;

    let jobs = candidates.into_iter().enumerate().filter(|(_, candidates)| !candidates.is_empty());
    let groups = layers.group(jobs.map(|(layer, candidates)| Job { layer, candidates }).collect())?;

    let bridges = for_each_layer(groups.len(), |group| {
        let mut done: Vec<Job> = Vec::new();

        for job in &groups[group] {
            go_on()?;
            let candidates = layers.lay_bridges(job, &done)?;
            done.push(Job { layer: job.layer, candidates });
        }

        Ok(done)
    })?;

    let mut bridges_of: Vec<Option<Vec<Candidate>>> = vec![None; areas.len() + 1];

    for job in bridges.into_iter().flatten() {
        bridges_of[job.layer] = Some(job.candidates);
    }

    for_each_layer(areas.len(), |layer| {
        go_on()?;
        let (bridges, above) = (bridges_of[layer].as_deref(), bridges_of[layer + 1].as_deref());

        Ok((0..regions.len()).map(|owner| layers.put_in(layer, owner, bridges, above)).collect::<Result<_, _>>()?)
    })
}

impl Layers<'_> {
    /// What all regions have in common is taken from this one.
    fn params(&self) -> &InfillParams {
        self.regions[0].params
    }

    fn gap(&self) -> f32 {
        self.params().scale.scaled(EPSILON) as f32
    }

    fn solid_spacing(&self, layer: usize, owner: usize) -> f64 {
        self.regions[owner].params.spacing(LineKind::Solid, layer) as f64
    }

    /// What the bridges of a region are made of.
    fn thread(&self, owner: usize) -> Flow {
        self.regions[owner].params.bridge_flow(true, 1)
    }

    fn spacing(&self, owner: usize) -> i64 {
        self.thread(owner).scaled_spacing(self.params().scale)
    }

    /// The inside of a layer, in all regions.
    fn inside(&self, layer: usize) -> Result<Vec<Polygon>, ClipError> {
        let inside: Vec<Polygon> =
            self.regions.iter().flat_map(|region| polygons(&region.walls[layer].infill)).cloned().collect();

        closed(&inside, self.gap())
    }

    /// Each area of a layer, with the settings of its region.
    fn areas_of(&self, layer: usize) -> impl Iterator<Item = (&FillArea, &InfillParams)> {
        self.areas[layer]
            .iter()
            .zip(self.regions)
            .flat_map(|(areas, region)| areas.iter().map(move |area| (area, region.params)))
    }

    fn find_candidates(&self, layer: usize) -> Result<Vec<Candidate>, ClipError> {
        let Some(below) = layer.checked_sub(1) else {
            return Ok(Vec::new());
        };

        let solids: Vec<(usize, &Region)> = self.areas[layer]
            .iter()
            .enumerate()
            .flat_map(|(owner, areas)| {
                areas.iter().filter(|area| area.kind == FillKind::Solid).map(move |area| (owner, &area.region))
            })
            .collect();

        if solids.is_empty() {
            return Ok(Vec::new());
        }

        let spacing = self.solid_spacing(layer, 0);
        let scale = self.params().scale;

        // What is held by something solid nearby needs no bridge, and neither does a narrow strip along the walls.
        let is_held =
            |area: &FillArea, params: &InfillParams| area.kind != FillKind::Sparse || params.sparse_density == 100.0;

        let held: Vec<Polygon> = self
            .areas_of(below)
            .filter(|(area, params)| is_held(area, params))
            .flat_map(|(area, _)| area.region.polygons().cloned())
            .collect();

        let held = grown(&held, -spacing)?;
        let inside = grown(&self.inside(below)?, -3.0 * spacing)?;
        let reach = (4.0 * spacing) as f32;

        if self.areas_of(below).all(|(area, params)| is_dense(area.kind, params)) && is_covered(&inside, &held, reach)?
        {
            return Ok(Vec::new());
        }

        let floating = difference(&inside, &offset_polygons(&held, reach, Corner::default())?)?;

        let mut candidates = Vec::new();

        for (owner, region) in solids {
            let solid: Vec<Polygon> = region.polygons().cloned().collect();
            let unsupported = intersection(&solid, &floating)?;
            let is_held_partly = area(&unsupported) < area(&solid) - EPSILON;

            if unsupported.is_empty() || (is_held_partly && area(&unsupported) <= 9.0 * spacing * spacing) {
                continue;
            }

            let mut worth = intersection(&solid, &grown(&unsupported, 4.0 * spacing)?)?;
            let least = spacing * scale.scaled(SHORTEST_REST);

            for rest in difference(&solid, &grown(&worth, spacing)?)? {
                if rest.area() < least && rest.area() > spacing * spacing {
                    worth.push(rest);
                }
            }

            let worth = closed(&worth, self.gap())?;
            candidates.push(Candidate { owner, area: intersection(&worth, &solid)?, angle: 0.0 });
        }

        Ok(candidates)
    }

    /// Puts together layers so close that a bridge in one could be in the way of a bridge in the next.
    fn group(&self, jobs: Vec<Job>) -> Result<Vec<Vec<Job>>, ClipError> {
        let height = f64::from(self.thread(0).height() * HEIGHT_NEEDED);
        let reach = self.params().scale.scaled(REACH).round() as i64;
        let mut groups: Vec<Vec<Job>> = Vec::new();
        let mut covered_before: Vec<Polygon> = Vec::new();

        for job in jobs {
            let boxes: Vec<Polygon> =
                job.candidates.iter().map(|candidate| outline_of(bounds_of(&candidate.area).grown(reach))).collect();

            let covered = united(&boxes)?;
            let top = self.heights.top(job.layer);

            match groups.last_mut() {
                Some(group)
                    if group.last().is_some_and(|last| self.heights.top(last.layer) >= top - height - EPSILON)
                        && !intersection(&covered_before, &covered)?.is_empty() =>
                {
                    group.push(job);
                }
                _ => groups.push(vec![job]),
            }

            covered_before = covered;
        }

        Ok(groups)
    }

    /// Where there is sparse infill below a layer as deep as `height`.
    fn deep_infill(&self, layer: usize, height: f32) -> Result<Vec<Polygon>, ClipError> {
        let bottom = self.heights.top(layer) - f64::from(height * HEIGHT_NEEDED) - EPSILON;
        let (mut sparse, mut others) = (Vec::new(), Vec::new());

        for below in (0..layer).rev() {
            if self.heights.top(below) < bottom && below + 1 < layer {
                break;
            }

            for (area, params) in self.areas_of(below) {
                let is_sparse = area.kind == FillKind::Sparse && params.sparse_density < 100.0;
                let to = if is_sparse { &mut sparse } else { &mut others };
                to.push(area.region.clone());
            }
        }

        let gap = self.gap();

        let whole = |regions: &[Region]| {
            offset_twice(&unite(polygons(regions), FillRule::NonZero)?, gap, -gap, Corner::default())
        };

        let (sparse, others) = (whole(&sparse)?, whole(&others)?);

        clip(Operation::Difference, polygons(&sparse), polygons(&others), FillRule::NonZero)
    }

    /// `done` are the layers below in the same group.
    fn lay_bridges(&self, job: &Job, done: &[Job]) -> Result<Vec<Candidate>, ToolpathError> {
        let scale = self.params().scale;
        let gap = self.gap();
        let layer = job.layer;
        let candidates = in_neighbour_order(&job.candidates);

        let Some(first) = candidates.first() else {
            return Ok(Vec::new());
        };

        let spacing = self.spacing(first.owner) as f64;
        let height = self.thread(first.owner).height() * HEIGHT_NEEDED;
        let bottom = self.heights.top(layer) - f64::from(height) - EPSILON;

        let filled: Vec<Polygon> = done
            .iter()
            .rev()
            .take_while(|below| self.heights.top(below.layer) >= bottom)
            .flat_map(|below| below.candidates.iter().flat_map(|bridge| bridge.area.iter().cloned()))
            .collect();

        let deep = grown(&difference(&self.deep_infill(layer, height)?, &filled)?, spacing * 1.5)?;

        let all_of = |is_wanted: fn(FillKind) -> bool| -> Vec<Polygon> {
            self.areas[layer].iter().flat_map(|areas| polygons_of(areas, is_wanted)).collect()
        };

        let tops = all_of(|kind| kind == FillKind::Top);
        let inside = self.inside(layer)?;
        let room = all_of(|kind| matches!(kind, FillKind::Sparse | FillKind::Solid));
        let mut room = intersection(&closed(&room, gap)?, &deep)?;

        let below: Vec<&[FillArea]> = self.areas[layer - 1].iter().map(Vec::as_slice).collect();

        let styles: Vec<FillStyle> =
            self.regions.iter().map(|region| FillStyle { params: region.params, speeds: region.speeds }).collect();

        let below = sparse_lines(&below, (layer - 1, self.heights.top(layer - 1)), &styles)?;
        let anchors = cut_paths(Operation::Intersection, below.iter().map(Vec::as_slice), &grown(&room, -spacing)?)?;
        let deep_inside = grown(&deep, -spacing * 4.5)?;

        let mut bridges: Vec<Candidate> = Vec::new();

        for candidate in candidates {
            let owner = candidate.owner;
            let spacing = self.spacing(owner) as f64;
            let whole = grown(&candidate.area, spacing)?;
            let near = trim_to_bounds(&deep, bounds_of(&whole).grown(gap as i64));
            let mut parts = Vec::new();

            for part in clip_to_regions(Operation::Intersection, &whole, &near, FillRule::NonZero)? {
                let part: Vec<Polygon> = part.polygons().cloned().collect();
                let near = trim_to_bounds(&deep_inside, bounds_of(&part).grown(gap as i64));

                if !intersection(&part, &near)?.is_empty() {
                    parts.extend(part);
                }
            }

            if parts.is_empty() {
                continue;
            }

            let limits = united(&[&parts[..], &room].concat())?;

            let beside =
                |polygons: &[Polygon], share: f32| offset_polygons(polygons, share * spacing as f32, Corner::default());

            let edges = [beside(&inside, 1.3)?, beside(&limits, 0.3)?];
            let mut supports: Vec<Path> = edges.iter().flatten().map(open).collect();
            let mut angle = angle_across(&parts, if anchors.is_empty() { &supports } else { &anchors }, scale);
            supports.extend(anchors.iter().cloned());

            let supports = lines_of(&supports);
            let mut area = self.reach_supports(&parts, &supports, angle, owner)?;

            // Bridges beside each other run the same way.
            let around = grown(&area, 3.0 * spacing)?;

            for other in &bridges {
                if !intersection(&other.area, &around)?.is_empty() {
                    angle = other.angle;
                    area = self.reach_supports(&parts, &supports, angle, owner)?;
                    break;
                }
            }

            let area = grown(&grown(&area, -spacing * 0.75)?, spacing * 0.75)?;
            let mut area = closed(&area, spacing as f32)?;

            if !area.is_empty() {
                let bounds = bounds_of(&area).grown(gap as i64);
                area = intersection(&area, &trim_to_bounds(&limits, bounds))?;
                area = intersection(&area, &trim_to_bounds(&inside, bounds))?;
                area = difference(&area, &trim_to_bounds(&tops, bounds))?;
            }

            if !area.is_empty() {
                let bounds = bounds_of(&area).grown(gap as i64);

                let (near, mut rest): (Vec<Polygon>, Vec<Polygon>) =
                    room.into_iter().partition(|polygon| bounds_of(std::slice::from_ref(polygon)).overlaps(bounds));

                rest.append(&mut difference(&near, &area)?);
                room = rest;
            }

            bridges.push(Candidate { owner, area, angle });
        }

        Ok(bridges)
    }

    /// Lengthens an area along `angle`, until each thread of the bridge ends on one of `supports`.
    fn reach_supports(
        &self,
        area: &[Polygon],
        supports: &[Line],
        angle: f64,
        owner: usize,
    ) -> Result<Vec<Polygon>, ClipError> {
        let turned_by = -angle + PI * 0.5;
        let spacing = self.spacing(owner);
        let width = self.thread(owner).scaled_width(self.params().scale);

        let mut area = area.to_vec();
        area.iter_mut().for_each(|polygon| turn(&mut polygon.points, turned_by));

        let supports: Vec<Line> = supports
            .iter()
            .map(|&(a, b)| {
                let mut ends = [a, b];
                turn(&mut ends, turned_by);

                (ends[0], ends[1])
            })
            .collect();

        let across = bounds_of(&area);
        let along = Bounds::of(supports.iter().flat_map(|&(a, b)| [a, b])).unwrap_or_default();
        let outlines: Vec<Path> = area.iter().map(open).collect();
        let (outlines, supports) = (LineTree::new(lines_of(&outlines)), LineTree::new(supports));
        let count = (across.max.x - across.min.x + spacing - 1) / spacing;

        let threads = (0..count).map(|index| {
            let x = (across.min.x as f64 + (index as f64 + 0.5) * spacing as f64) as i64;
            let thread = (Point::new(x, along.min.y - spacing), Point::new(x, along.max.y + spacing));

            parts_of_thread(&outlines.crossings(thread), &supports.crossings(thread), &outlines, width)
        });

        let mut result = offset_polygons(&draw_around(threads, spacing), SAFETY_OFFSET, Corner::default())?;
        result.iter_mut().for_each(|polygon| turn(&mut polygon.points, -turned_by));

        Ok(result)
    }

    /// The areas of a region in a layer with its bridges in them, and with solid ones along the edges of the bridges above.
    fn put_in(
        &self,
        layer: usize,
        owner: usize,
        bridges: Option<&[Candidate]>,
        above: Option<&[Candidate]>,
    ) -> Result<Vec<FillArea>, ClipError> {
        let areas = &self.areas[layer][owner];

        if bridges.is_none() && above.is_none() {
            return Ok(areas.clone());
        }

        let bridges = bridges.unwrap_or_default();
        let bridged: Vec<Polygon> = bridges.iter().flat_map(|bridge| bridge.area.iter().cloned()).collect();
        let mut edges = Vec::new();

        for bridge in above.unwrap_or_default() {
            let spacing = self.solid_spacing(layer + 1, bridge.owner);
            edges.extend(difference(&bridge.area, &grown(&bridge.area, -spacing)?)?);
        }

        let all = polygons_of(areas, |_| true);
        let all = offset_polygons_to_regions(&all, SAFETY_OFFSET, Corner::default())?;
        let all: Vec<Polygon> = polygons(&all).cloned().collect();
        let near_walls = difference(&all, &grown(&all, -self.solid_spacing(layer, owner))?)?;
        let edges = clip_to_regions(Operation::Intersection, &edges, &near_walls, FillRule::NonZero)?;

        let sparse = subtract(&polygons_of(areas, |kind| kind == FillKind::Sparse), &bridged)?;
        let sparse = subtract(polygons(&sparse), polygons(&edges))?;

        let solid = polygons_of(areas, |kind| kind == FillKind::Solid);
        let solid = subtract(solid.iter().chain(polygons(&edges)), &bridged)?;
        let solid = offset_to_regions(&solid, SAFETY_OFFSET, Corner::default())?;

        let mut result: Vec<FillArea> =
            areas.iter().filter(|area| !matches!(area.kind, FillKind::Sparse | FillKind::Solid)).cloned().collect();

        result.extend(sparse.into_iter().map(|region| FillArea::new(FillKind::Sparse, region)));

        for bridge in bridges.iter().filter(|bridge| bridge.owner == owner) {
            let regions = unite(&bridge.area, FillRule::NonZero)?;

            result.extend(regions.into_iter().map(|region| FillArea {
                kind: FillKind::InternalBridge,
                region,
                bridge_angle: Some(bridge.angle),
            }));
        }

        result.extend(solid.into_iter().map(|region| FillArea::new(FillKind::Solid, region)));

        Ok(result)
    }
}

/// Whether nothing is left open where something of a kind is printed.
fn is_dense(kind: FillKind, params: &InfillParams) -> bool {
    match kind {
        FillKind::Top => params.top_density == 100.0,
        FillKind::Bottom => params.bottom_density == 100.0,
        FillKind::Bridge => params.bridge_density == 100.0,
        FillKind::Sparse => params.sparse_density == 100.0,
        // Over sparse infill, a solid area becomes a bridge. One that overlaps itself does not count.
        FillKind::Solid | FillKind::InternalBridge => {
            params.bridge_density == 100.0 && params.internal_bridge_density == 100.0
        }
    }
}

fn grown(polygons: &[Polygon], by: f64) -> Result<Vec<Polygon>, ClipError> {
    offset_polygons(polygons, by as f32, Corner::default())
}

/// Whether `cover`, grown by `reach`, certainly covers `polygons`. That is found out with fewer points and less growth,
/// which is quick, so that it may miss some that are only just covered.
fn is_covered(polygons: &[Polygon], cover: &[Polygon], reach: f32) -> Result<bool, ClipError> {
    let mut coarse = Vec::new();

    for polygon in cover {
        let simplified = polygon.simplified(f64::from(reach) / 8.0);
        let is_outline = signed_area(&simplified.points) > 0.0;
        let mut parts = united(&[simplified])?;

        if !is_outline {
            parts.iter_mut().for_each(|part| part.points.reverse());
        }

        if !parts.is_empty() && (area(&parts) > 0.0) != polygon.is_counter_clockwise() {
            coarse.push(polygon.clone());
        } else {
            coarse.append(&mut parts);
        }
    }

    let corner = Corner::Round(0.01 * f64::from(reach));

    Ok(difference(polygons, &offset_polygons(&coarse, 0.7 * reach, corner)?)?.is_empty())
}

fn area(polygons: &[Polygon]) -> f64 {
    polygons.iter().map(|polygon| signed_area(&polygon.points)).sum()
}

fn bounds_of(polygons: &[Polygon]) -> Bounds {
    Bounds::of_polygons(polygons).unwrap_or_default()
}

fn outline_of(Bounds { min, max }: Bounds) -> Polygon {
    Polygon::new(vec![min, Point::new(max.x, min.y), max, Point::new(min.x, max.y)])
}

fn lines_of(paths: &[Path]) -> Vec<Line> {
    paths.iter().flat_map(|path| path.windows(2).map(|pair| (pair[0], pair[1]))).collect()
}

/// The leftmost one first and then those closest to it, so that neighbours get the same direction.
fn in_neighbour_order(candidates: &[Candidate]) -> Vec<&Candidate> {
    let mut ordered: Vec<(Bounds, &Candidate)> =
        candidates.iter().map(|candidate| (bounds_of(&candidate.area), candidate)).collect();

    ordered.sort_by_key(|(bounds, _)| bounds.min);

    if ordered.len() > 2 {
        let start = ordered[0].0.max;
        let distance = |bounds: Bounds| start.distance_squared(bounds.min);
        ordered[1..].sort_by(|(a, _), (b, _)| distance(*a).total_cmp(&distance(*b)));
    }

    ordered.into_iter().map(|(_, candidate)| candidate).collect()
}

/// The direction square to most of the lines closest to the outline of an area.
fn angle_across(area: &[Polygon], lines: &[Path], scale: Scale) -> f64 {
    /// Directions this close to each other are taken together.
    const WINDOW: f64 = PI * 0.1;

    let lines = LineTree::new(lines_of(lines));
    let sample_distance = scale.scaled(SAMPLE_DISTANCE);
    // The directions in order, and how often each occurs.
    let mut directions: Vec<(f64, i32)> = Vec::new();

    for polygon in area {
        let mut passed = 0.0;

        for pair in polygon.points.windows(2) {
            let length = pair[0].distance_squared(pair[1]).sqrt();
            passed += length;

            if passed <= sample_distance {
                continue;
            }

            passed = 0.0;
            let count = (length / sample_distance).ceil() as i32;
            let step = (length / f64::from(count)) as f32;
            let along = |a: i64, b: i64| (b - a) as f64 / length;
            let (dx, dy) = (along(pair[0].x, pair[1].x), along(pair[0].y, pair[1].y));

            for index in 0..count {
                let distance = f64::from(index as f32 * step);

                let sample =
                    Point::new((pair[0].x as f64 + dx * distance) as i64, (pair[0].y as f64 + dy * distance) as i64);

                let Some((a, b)) = lines.closest(sample) else {
                    continue;
                };

                let direction = direction_across(a, b);

                match directions.binary_search_by(|(known, _)| known.total_cmp(&direction)) {
                    Ok(index) => directions[index].1 += 1,
                    Err(index) => directions.insert(index, (direction, 1)),
                }
            }
        }
    }

    let from = |angle: f64| directions.partition_point(|&(direction, _)| direction < angle);
    let after = |angle: f64| directions.partition_point(|&(direction, _)| direction <= angle);
    let mut best = (0.0, 0);

    for &(direction, _) in &directions {
        let (start, end) = (direction - WINDOW, direction + WINDOW);
        let (mut sum, mut score) = (0.0, 0);

        let mut add = |range: Range<usize>, turned: f64| {
            for &(direction, count) in &directions[range] {
                sum += (direction + turned) * f64::from(count);
                score += count;
            }
        };

        add(from(start)..after(end), 0.0);

        // Directions half a turn apart are the same.
        if start < 0.5 * PI {
            add(from(1.5 * PI - (0.5 * PI - start))..directions.len(), -PI);
        }

        if start > 1.5 * PI {
            add(0..after(start - 1.5 * PI), PI);
        }

        if score > best.1 {
            best = (sum / f64::from(score), score);
        }
    }

    if best.0 == 0.0 { 0.001 } else { best.0 }
}

/// From a quarter turn to one and a half.
fn direction_across(a: Point, b: Point) -> f64 {
    let mut angle = math::atan2((b.y - a.y) as f64, (b.x - a.x) as f64);

    if angle < 0.0 {
        angle += 2.0 * PI;
    }

    if angle > PI {
        angle -= PI;
    }

    angle + PI * 0.5
}

/// What a thread of a bridge covers: the parts of it in the area, each lengthened to the supports beside it.
fn parts_of_thread(edges: &[Point], supports: &[Point], outlines: &LineTree, width: i64) -> Vec<Line> {
    let mut parts: Vec<Line> = Vec::new();

    for pair in edges.windows(2) {
        let (mut low, mut high) = (pair[0], pair[1]);

        if !outlines.is_inside(Point::new((low.x + high.x) / 2, (low.y + high.y) / 2)) {
            continue;
        }

        if let Some(&support) = supports.iter().rev().find(|support| low.y > support.y) {
            low = Point::new(support.x, support.y - width);
        }

        if let Some(&support) = supports.iter().find(|support| high.y < support.y) {
            high = Point::new(support.x, support.y + width);
        }

        parts.push((low, high));
    }

    for index in 1..parts.len() {
        let (before, part) = (parts[index - 1], parts[index]);

        if before.0.y <= part.1.y && part.0.y <= before.1.y {
            parts[index] = (
                if before.0.y < part.0.y { before.0 } else { part.0 },
                if before.1.y < part.1.y { part.1 } else { before.1 },
            );

            parts[index - 1].0 = before.1;
        }
    }

    parts.retain(|(low, high)| low != high);

    // By hand: overlapping parts have no order that a sort would accept.
    for end in 1..parts.len() {
        for index in (1..=end).rev() {
            if parts[index] == parts[index - 1] || parts[index].0.y >= parts[index - 1].1.y {
                break;
            }

            parts.swap(index - 1, index);
        }
    }

    parts
}

/// The lower and the upper edge of an area, as far as it has been drawn.
struct Drawing {
    low: Path,
    high: Path,
}

impl Drawing {
    fn finish(self) -> Polygon {
        Polygon::new(self.low.into_iter().chain(self.high.into_iter().rev()).collect())
    }
}

/// Draws polygons around threads that lie beside each other, `spacing` apart.
fn draw_around(threads: impl Iterator<Item = Vec<Line>>, spacing: i64) -> Vec<Polygon> {
    let half = spacing / 2;
    let left_of = |point: Point| Point::new(point.x - half, point.y);
    let right_of = |point: Point| Point::new(point.x + half, point.y);
    let last = |path: &Path| *path.last().expect("a drawing starts with two points");

    let go_to = |path: &mut Path, to: Point| {
        let from = last(path);

        // Far apart, a step is drawn, not a slope.
        if from.distance_squared(to) >= 36.0 * spacing as f64 * spacing as f64 {
            path.extend([right_of(from), left_of(to)]);
        }

        path.push(to);
    };

    let mut finished = Vec::new();
    let mut drawings: Vec<Drawing> = Vec::new();

    for parts in threads {
        let mut is_used = vec![false; parts.len()];

        for mut drawing in std::mem::take(&mut drawings) {
            let (low, high) = (last(&drawing.low), last(&drawing.high));
            let start = first_after(&parts, |part| part.1.y > low.y);
            let end = first_after(&parts, |part| part.0.y > high.y);

            if let Some(index) = (start..end).find(|&index| !is_used[index]) {
                is_used[index] = true;
                go_to(&mut drawing.low, parts[index].0);
                go_to(&mut drawing.high, parts[index].1);
                drawings.push(drawing);
            } else {
                drawing.low.push(right_of(low));
                drawing.high.push(right_of(high));
                finished.push(drawing.finish());
            }
        }

        for (part, _) in parts.iter().zip(is_used).filter(|(_, is_used)| !is_used) {
            drawings.push(Drawing { low: vec![left_of(part.0), part.0], high: vec![left_of(part.1), part.1] });
        }
    }

    finished.extend(drawings.into_iter().map(Drawing::finish));

    finished
}

/// Where the parts start for which something holds, if it holds for all after the first for which it does.
fn first_after(parts: &[Line], holds: impl Fn(&Line) -> bool) -> usize {
    parts.partition_point(|part| !holds(part))
}
