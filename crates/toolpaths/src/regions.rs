// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Layer.cpp (make_slices, anchor_bridges_in_neighbours, neighbours_along_overhangs,
// remove_extrusions_over and make_perimeters).

//! Walls of an object whose regions have settings of their own.
//!
//! Where regions meet there are walls on both sides, unless all that their walls depend on is the same: then the walls
//! go around them together.

use crabslicer_clipper::{
    ClipError, Corner, FillRule, Operation, clip, cut_paths, offset, offset_polygons_to_regions, offset_to_regions,
    offset_twice, unite,
};
use crabslicer_geometry::{Point, Polygon, Region, path_length};

use crate::walls::{Layer, Neighbours};
use crate::{
    LayerWalls, LoopKind, SAFETY_OFFSET, ToolpathError, WallLoop, WallParams, WallPath, for_each_layer, intersect,
    order_by_distance, polygons, subtract, unite_both,
};

/// How far bridges reach over what holds them, in millimetres.
const BRIDGE_REACH: f64 = 3.0;

/// In millimetres. Lengths that differ less are the same.
const EPSILON: f64 = 1e-4;

/// What an object has of one set of settings, for every layer from the lowest up.
#[derive(Clone, Copy, Debug)]
pub struct WallRegion<'a> {
    /// As [`anchor_bridges`] leaves them.
    pub layers: &'a [Vec<Region>],

    /// As they were before that.
    pub original: &'a [Vec<Region>],
    pub params: &'a WallParams,

    /// Regions with the same number have the same settings for walls, and the walls go around them together.
    pub group: usize,
}

/// The outlines of an object whose regions are given, for every layer from the lowest up. Each is close to the one before.
pub fn unite_regions(regions: &[Vec<Vec<Region>>]) -> Result<Vec<Vec<Region>>, ToolpathError> {
    for_each_layer(layer_count(regions.iter().map(Vec::as_slice))?, |layer| {
        let mut whole = if let [only] = regions {
            only[layer].clone()
        } else {
            let all = regions.iter().flat_map(|region| polygons(&region[layer]));

            offset_polygons_to_regions(all, SAFETY_OFFSET, Corner::default())?
        };

        let places: Vec<(Point, Point)> = whole
            .iter()
            .map(|region| region.outline.points.first().copied().unwrap_or_default())
            .map(|place| (place, place))
            .collect();

        Ok(order_by_distance(&places, None).into_iter().map(|(index, _)| std::mem::take(&mut whole[index])).collect())
    })
}

fn layer_count<'a>(regions: impl IntoIterator<Item = &'a [Vec<Region>]>) -> Result<usize, ToolpathError> {
    let mut counts = regions.into_iter().map(<[_]>::len);
    let count = counts.next().unwrap_or(0);

    if counts.all(|other| other == count) { Ok(count) } else { Err(ToolpathError::LayersDiffer) }
}

fn outer_width(params: &WallParams, layer: usize) -> i64 {
    params.flows_of(layer).outer.scaled_width(params.scale)
}

fn opened(regions: &[Region], by: f32) -> Result<Vec<Region>, ClipError> {
    offset_twice(regions, -by, by, Corner::default())
}

/// Gives a region that hangs in the air a strip of those beside it, to hold on to. `whole` is from [`unite_regions`].
///
/// A region ends where the next one starts, so its bridges would otherwise end in the air.
pub fn anchor_bridges(
    regions: &[Vec<Vec<Region>>],
    whole: &[Vec<Region>],
    params: &[&WallParams],
) -> Result<Vec<Vec<Vec<Region>>>, ToolpathError> {
    if regions.len() != params.len() || layer_count(regions.iter().map(Vec::as_slice).chain([whole]))? != whole.len() {
        return Err(ToolpathError::LayersDiffer);
    }

    let layers = for_each_layer(whole.len(), |layer| {
        let mut own: Vec<Vec<Region>> = regions.iter().map(|region| region[layer].clone()).collect();

        // All of the last layer is seen from above.
        if let (true, Some(below), Some(above)) = (own.len() > 1, layer.checked_sub(1), whole.get(layer + 1)) {
            for bridge in 0..own.len() {
                anchor_bridge(&mut own, bridge, [&whole[below], &whole[layer], above], params, layer)?;
            }
        }

        Ok(own)
    })?;

    Ok(by_region(layers, regions.len()))
}

/// From what each layer has of each region to what each region has of each layer.
pub(crate) fn by_region<T>(layers: Vec<Vec<T>>, count: usize) -> Vec<Vec<T>> {
    let mut regions: Vec<Vec<T>> = (0..count).map(|_| Vec::with_capacity(layers.len())).collect();

    for layer in layers {
        for (region, own) in regions.iter_mut().zip(layer) {
            region.push(own);
        }
    }

    regions
}

fn anchor_bridge(
    own: &mut [Vec<Region>],
    bridge: usize,
    [below, whole, above]: [&[Region]; 3],
    params: &[&WallParams],
    layer: usize,
) -> Result<(), ClipError> {
    let corner = Corner::default();
    let width = outer_width(params[bridge], layer) as f32;
    let overhangs = opened(&subtract(polygons(&own[bridge]), polygons(below))?, width)?;

    if overhangs.is_empty() {
        return Ok(());
    }

    let cut = |subject: &[Polygon], other: &[Polygon], operation| clip(operation, subject, other, FillRule::NonZero);

    // A strip that is seen from above would look different from what is around it.
    let top = opened(&subtract(polygons(whole), polygons(above))?, width / 2.0)?;
    let top: Vec<Polygon> = polygons(&top).cloned().collect();
    let mut anchors: Vec<Region> = Vec::new();

    for (other, regions) in own.iter().enumerate() {
        if other == bridge || regions.is_empty() {
            continue;
        }

        // It takes the place of the other region's outer wall, which stays where it is seen.
        let other_width = outer_width(params[other], layer) as f32;
        let near = offset(&overhangs, other_width, corner)?;
        let mut reach = cut(&near, &offset(whole, -other_width, corner)?, Operation::Intersection)?;

        if !top.is_empty() {
            reach = cut(&reach, &top, Operation::Difference)?;
        }

        let held = intersect(regions, below)?;
        anchors.append(&mut clip_regions(&held, &reach)?);
    }

    if anchors.is_empty() {
        return Ok(());
    }

    // What is left between them and is narrower than a wall goes to the bridge too.
    let inside = offset(whole, -width, corner)?;
    let anchored = unite_both(&own[bridge], &anchors)?;
    let closed = offset_twice(&anchored, width / 2.0, -(width / 2.0), corner)?;
    let near = cut(&offset(&anchors, width, corner)?, &inside, Operation::Intersection)?;
    let mut gaps = clip_regions(&subtract(polygons(&closed), polygons(&anchored))?, &near)?;

    if !top.is_empty() {
        let mut kept = Vec::new();

        for gap in gaps {
            if clip_regions(std::slice::from_ref(&gap), &top)?.is_empty() {
                kept.push(gap);
            }
        }

        gaps = kept;
    }

    anchors.append(&mut gaps);

    for (other, regions) in own.iter_mut().enumerate() {
        *regions = if other == bridge {
            unite_both(regions, &anchors)?
        } else if regions.is_empty() {
            continue;
        } else {
            subtract(polygons(regions), polygons(&anchors))?
        };
    }

    Ok(())
}

fn clip_regions(subject: &[Region], other: &[Polygon]) -> Result<Vec<Region>, ClipError> {
    crabslicer_clipper::clip_to_regions(Operation::Intersection, polygons(subject), other, FillRule::NonZero)
}

/// The walls of every layer, lowest first, for each of the regions. `whole` is from [`unite_regions`].
///
/// As [`crate::make_walls`], which is for an object with one region. Walls around several regions belong to the one of
/// them that is filled the most.
pub fn make_region_walls(
    regions: &[WallRegion],
    whole: &[Vec<Region>],
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<Vec<LayerWalls>>, ToolpathError> {
    let all = regions.iter().flat_map(|region| [region.layers, region.original]);

    if layer_count(all.chain([whole]))? != whole.len() {
        return Err(ToolpathError::LayersDiffer);
    }

    for region in regions {
        region.params.check()?;
    }

    let layers = for_each_layer(whole.len(), |layer| RegionLayer { regions, whole, layer, is_cancelled }.make())?;

    Ok(by_region(layers, regions.len()))
}

struct RegionLayer<'a> {
    regions: &'a [WallRegion<'a>],
    whole: &'a [Vec<Region>],
    layer: usize,
    is_cancelled: &'a (dyn Fn() -> bool + Sync),
}

impl RegionLayer<'_> {
    fn own(&self, region: usize) -> &[Region] {
        &self.regions[region].layers[self.layer]
    }

    fn make(&self) -> Result<Vec<LayerWalls>, ToolpathError> {
        let mut walls: Vec<LayerWalls> = vec![LayerWalls::default(); self.regions.len()];
        let mut is_done = vec![false; self.regions.len()];

        for first in 0..self.regions.len() {
            if is_done[first] || self.own(first).is_empty() {
                continue;
            }

            let group: Vec<usize> = (first..self.regions.len())
                .filter(|&other| self.regions[other].group == self.regions[first].group && !self.own(other).is_empty())
                .collect();

            group.iter().for_each(|&region| is_done[region] = true);
            self.make_together(&group, &mut walls)?;
        }

        Ok(walls)
    }

    /// `group` are regions that have something of the layer.
    fn make_together(&self, group: &[usize], walls: &mut [LayerWalls]) -> Result<(), ToolpathError> {
        let extra = self.not_theirs(group)?;

        if let ([only], true) = (group, extra.is_empty()) {
            walls[*only] = self.walls_around(self.own(*only), self.regions[*only].params)?;

            return Ok(());
        }

        // The one that is filled the most.
        let density = |region: usize| self.regions[region].params.infill_density;

        let owner =
            group.iter().copied().reduce(|best, other| if density(other) > density(best) { other } else { best });

        let Some(owner) = owner else { return Ok(()) };
        let all = group.iter().flat_map(|&region| self.own(region)).chain(&extra);
        let together = offset_to_regions(&all.cloned().collect::<Vec<_>>(), SAFETY_OFFSET, Corner::default())?;
        let mut made = self.walls_around(&together, self.regions[owner].params)?;

        if !extra.is_empty() {
            let extra: Vec<Polygon> = polygons(&extra).cloned().collect();
            remove_over(&mut made, &extra, self.regions[owner].params.scale.scaled(EPSILON))?;
        }

        if !made.infill.is_empty() {
            for &region in group {
                walls[region].infill = intersect(&made.infill, self.own(region))?;
                walls[region].infill_without_overlap = intersect(self.own(region), &made.infill_without_overlap)?;
            }
        }

        walls[owner].islands = made.islands;
        walls[owner].gaps = made.gaps;

        Ok(())
    }

    fn walls_around(&self, regions: &[Region], params: &WallParams) -> Result<LayerWalls, ToolpathError> {
        let below = self.layer.checked_sub(1).map(|below| params.printable(&self.whole[below])).transpose()?;
        let above = self.whole.get(self.layer + 1).map(Vec::as_slice);
        let near = Neighbours { below: below.as_deref(), above };

        Layer::new(self.layer, near, params, self.is_cancelled)?.make(regions)
    }

    /// Where walls are made together with those of the group, and then left out. So bridges have no walls in the air
    /// along other regions, and walls keep their places where a strip went to the bridge of another.
    fn not_theirs(&self, group: &[usize]) -> Result<Vec<Region>, ClipError> {
        let mut extra = self.beside_overhangs(group)?;
        let own: Vec<Polygon> = group.iter().flat_map(|&region| polygons(self.own(region))).cloned().collect();

        for &region in group {
            let original = &self.regions[region].original[self.layer];

            if original != self.own(region) {
                extra.append(&mut subtract(polygons(original), &own)?);
            }
        }

        if extra.is_empty() { Ok(extra) } else { unite(polygons(&extra), FillRule::NonZero) }
    }

    /// The parts of other regions that overhangs of the group hang on to.
    fn beside_overhangs(&self, group: &[usize]) -> Result<Vec<Region>, ClipError> {
        let corner = Corner::default();
        let params = self.regions[group[0]].params;

        let Some(below) = self.layer.checked_sub(1).filter(|_| params.walls > 0) else {
            return Ok(Vec::new());
        };

        let (mut own, mut others) = (Vec::new(), Vec::new());

        for region in 0..self.regions.len() {
            let to = if group.contains(&region) { &mut own } else { &mut others };
            to.extend_from_slice(self.own(region));
        }

        if others.is_empty() {
            return Ok(Vec::new());
        }

        let width = outer_width(params, self.layer);
        let overhangs = opened(&subtract(polygons(&own), polygons(&self.whole[below]))?, width as f32)?;

        if overhangs.is_empty() {
            return Ok(Vec::new());
        }

        // So far that the walls around it are not where the bridge lies on something.
        let inner_spacing = params.flows_of(self.layer).inner.scaled_spacing(params.scale);
        let walls = (width + i64::from(params.walls) * inner_spacing) as f32;
        let reach = walls + (width as f64 + params.scale.scaled(BRIDGE_REACH)) as f32;
        let along = offset(&overhangs, (2 * width) as f32, corner)?;
        let mut result = Vec::new();

        for part in clip_regions(&others, &offset(&overhangs, reach, corner)?)? {
            if !clip(Operation::Intersection, &along, part.polygons(), FillRule::NonZero)?.is_empty() {
                result.push(part);
            }
        }

        // Other regions may be narrower than the walls, which then reach out of them.
        if !result.is_empty() {
            let own = offset(&own, (width / 2) as f32, corner)?;
            let covered = clip(Operation::Union, polygons(&self.whole[self.layer]), &own, FillRule::NonZero)?;
            let around = offset_to_regions(&result, walls, corner)?;
            result.append(&mut subtract(polygons(&around), &covered)?);
        }

        Ok(result)
    }
}

/// Takes the parts over `area` out of walls. `gap` is a length too small to matter.
fn remove_over(walls: &mut LayerWalls, area: &[Polygon], gap: f64) -> Result<(), ClipError> {
    for island in &mut walls.islands {
        let mut kept = Vec::with_capacity(island.len());

        for wall in std::mem::take(island) {
            cut_wall(wall, area, gap, &mut kept)?;
        }

        *island = kept;
    }

    walls.islands.retain(|island| !island.is_empty());
    walls.gaps = subtract(polygons(&walls.gaps), area)?;

    Ok(())
}

fn cut_wall(wall: WallLoop, area: &[Polygon], gap: f64, kept: &mut Vec<WallLoop>) -> Result<(), ClipError> {
    let mut runs: Vec<Vec<WallPath>> = Vec::new();
    let mut length = 0.0;

    for path in &wall.paths {
        for points in runs_outside(&path.points, area, gap)? {
            length += path_length(&points);

            let is_next = runs
                .last()
                .and_then(|run| run.last())
                .is_some_and(|last: &WallPath| last.points.last() == points.first());

            if !is_next {
                runs.push(Vec::new());
            }

            if let Some(run) = runs.last_mut() {
                run.push(WallPath { points, ..path.clone() });
            }
        }
    }

    let whole: f64 = wall.paths.iter().map(|path| path_length(&path.points)).sum();

    if (length - whole).abs() < gap {
        kept.push(wall);

        return Ok(());
    }

    // What is left of a loop may run over the place where it started.
    if wall.kind != LoopKind::Open && runs.len() > 1 {
        let start = runs[0].first().and_then(|path| path.points.first());
        let end = runs[runs.len() - 1].last().and_then(|path| path.points.last());

        if start == end {
            let mut last = runs.pop().unwrap_or_default();
            last.append(&mut runs[0]);
            runs[0] = last;
        }
    }

    for paths in runs {
        let length: f64 = paths.iter().map(|path| path_length(&path.points)).sum();
        let width = paths.first().map_or(0.0, |path| f64::from(path.flow.width()));

        // One that is no longer than it is wide would only be a blob.
        if length > width * gap / EPSILON {
            kept.push(WallLoop { kind: LoopKind::Open, depth: wall.depth, paths });
        }
    }

    Ok(())
}

/// The parts of a path outside `area`, in the order and the direction in which it runs.
fn runs_outside(points: &[Point], area: &[Polygon], gap: f64) -> Result<Vec<Vec<Point>>, ClipError> {
    let whole = cut_paths(Operation::Difference, [points], area)?;

    if whole.is_empty() {
        return Ok(Vec::new());
    }

    if (whole.iter().map(|part| path_length(part)).sum::<f64>() - path_length(points)).abs() < gap {
        return Ok(vec![points.to_vec()]);
    }

    let mut runs: Vec<Vec<Point>> = Vec::new();

    for side in points.windows(2) {
        let (dx, dy) = ((side[1].x - side[0].x) as f64, (side[1].y - side[0].y) as f64);
        let along = |from: Point, to: Point| dx * (to.x - from.x) as f64 + dy * (to.y - from.y) as f64;
        let mut parts = cut_paths(Operation::Difference, [side], area)?;
        parts.retain(|part| !part.is_empty());

        for part in &mut parts {
            if along(part[0], part[part.len() - 1]) < 0.0 {
                part.reverse();
            }
        }

        parts.sort_by(|a, b| along(side[0], a[0]).total_cmp(&along(side[0], b[0])));

        for part in parts {
            match runs.last_mut() {
                Some(run) if run.last() == part.first() => run.extend(part.last()),
                _ => runs.push(part),
            }
        }
    }

    Ok(runs)
}
