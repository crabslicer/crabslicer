// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: PrintObject.cpp (discover_vertical_shells) and LayerRegion.cpp (prepare_fill_surfaces,
// process_external_surfaces).

//! Tells which parts of a layer's inside are filled solid, which sparsely, and which are bridges.

use std::f64::consts::PI;

use crabslicer_clipper::{
    ClipError, Corner, FillRule, Operation, clip, clip_by_piece, clip_to_regions, cut_paths, offset, offset_polygons,
    offset_polygons_to_regions, offset_to_regions, offset_twice, trim_to_bounds, unite,
};
use crabslicer_geometry::{Bounds, Point, Polygon, Region, math};
use crabslicer_slicing::{LayerHeights, Surface, SurfaceKind};

use crate::bridges::bridge_direction;
use crate::expansion::{Grown, Growth, Seed, find_seeds, grow_seeds, grow_seeds_to_regions, unite_with_grown};
use crate::infill::{InfillParams, LineKind, LineSpeeds};
use crate::{LayerWalls, SAFETY_OFFSET, polygons, subtract};

/// Differences in height below this do not count. In millimetres.
pub(crate) const EPSILON: f64 = 1e-4;

/// How far the largest region is grown at once, in millimetres, and in how many steps at most.
const STEP: f64 = 0.1;
const MOST_STEPS: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillKind {
    /// Seen from above.
    Top,

    /// Seen from below, on the bed or on a support.
    Bottom,

    /// Printed in the air.
    Bridge,

    /// Inside, and not filled up.
    Sparse,

    /// Inside, but near enough to a top or a bottom to be filled up.
    Solid,

    /// Inside, and printed over the gaps of the sparse infill below.
    InternalBridge,
}

/// A part of a layer's inside, and how it is filled.
#[derive(Clone, Debug, PartialEq)]
pub struct FillArea {
    pub kind: FillKind,
    pub region: Region,

    /// Which way a bridge runs, in radians counter-clockwise from the x axis. Only bridges have one.
    pub bridge_angle: Option<f64>,
}

impl FillArea {
    pub(crate) fn new(kind: FillKind, region: Region) -> Self {
        Self { kind, region, bridge_angle: None }
    }
}

pub(crate) fn regions_of(areas: &[FillArea], is_wanted: impl Fn(FillKind) -> bool) -> Vec<Region> {
    areas.iter().filter(|area| is_wanted(area.kind)).map(|area| area.region.clone()).collect()
}

pub(crate) fn polygons_of(areas: &[FillArea], is_wanted: impl Fn(FillKind) -> bool) -> Vec<Polygon> {
    areas.iter().filter(|area| is_wanted(area.kind)).flat_map(|area| area.region.polygons().cloned()).collect()
}

pub(crate) fn add_all(areas: &mut Vec<FillArea>, kind: FillKind, regions: Vec<Region>) {
    areas.extend(regions.into_iter().map(|region| FillArea::new(kind, region)));
}

/// What of `surfaces` lies inside the walls, by kind.
pub(crate) fn inside_walls(
    surfaces: &[Surface],
    infill: &[Region],
    params: &InfillParams,
) -> Result<Vec<FillArea>, ClipError> {
    let is_full = (params.sparse_density - 100.0).abs() < EPSILON;
    let has_top = params.is_vase || params.top_layers > 0;
    let infill: Vec<Polygon> = polygons(infill).cloned().collect();
    let near = params.scale.scaled(EPSILON) as i64;
    let mut areas = Vec::new();

    for kind in [SurfaceKind::Top, SurfaceKind::Bottom, SurfaceKind::Bridge, SurfaceKind::Internal] {
        let parts: Vec<Region> =
            surfaces.iter().filter(|surface| surface.kind == kind).map(|surface| surface.region.clone()).collect();

        let inside = clip_by_piece(Operation::Intersection, &parts, &infill, 0.0, near)?;

        let kind = match kind {
            SurfaceKind::Top if has_top => FillKind::Top,
            SurfaceKind::Bottom if params.bottom_layers > 0 => FillKind::Bottom,
            SurfaceKind::Bridge if params.bottom_layers > 0 => FillKind::Bridge,
            _ if is_full && !params.is_vase => FillKind::Solid,
            _ => FillKind::Sparse,
        };

        add_all(&mut areas, kind, inside);
    }

    Ok(areas)
}

/// What an object has of one set of settings, for every layer from the lowest up.
#[derive(Clone, Copy, Debug)]
pub struct FillRegion<'a> {
    /// As [`crate::anchor_bridges`] leaves them.
    pub layers: &'a [Vec<Region>],

    /// From [`crabslicer_slicing::find_surfaces_among`].
    pub surfaces: &'a [Vec<Surface>],

    /// From [`crate::make_region_walls`].
    pub walls: &'a [LayerWalls],
    pub params: &'a InfillParams,
    pub speeds: LineSpeeds,
}

/// What a layer adds to the shells of those near it.
#[derive(Clone, Default)]
pub(crate) struct Exposed {
    tops: Vec<Polygon>,
    bottoms: Vec<Polygon>,
    inside: Vec<Polygon>,
}

impl Exposed {
    /// `whole` is all there is in the layer.
    pub fn new(layer: usize, regions: &[FillRegion], whole: &[Region]) -> Result<Self, ClipError> {
        let grown = |is_wanted: fn(SurfaceKind) -> bool| {
            let mut all = Vec::new();

            for FillRegion { surfaces, params, .. } in regions {
                let growth = params.spacing(LineKind::Solid, layer) as f32 * 0.05;
                let wanted = surfaces[layer].iter().filter(|surface| is_wanted(surface.kind));
                let wanted: Vec<Region> = wanted.map(|surface| surface.region.clone()).collect();
                all.append(&mut offset(&wanted, growth, Corner::default())?);
            }

            united(&all)
        };

        let mut inside: Vec<Polygon> =
            regions.iter().flat_map(|region| polygons(&region.walls[layer].infill)).cloned().collect();

        if regions.len() > 1 {
            inside.append(&mut inside_all_walls(layer, regions, whole)?);
            inside = united(&inside)?;
        }

        Ok(Self {
            tops: grown(|kind| kind == SurfaceKind::Top)?,
            bottoms: grown(|kind| matches!(kind, SurfaceKind::Bottom | SurfaceKind::Bridge))?,
            inside,
        })
    }
}

/// What would be inside if there were walls around all regions together, and none between them.
fn inside_all_walls(layer: usize, regions: &[FillRegion], whole: &[Region]) -> Result<Vec<Polygon>, ClipError> {
    let (mut thickness, mut least_spacing) = (0f32, f32::MAX);

    for params in regions.iter().map(|region| region.params).filter(|params| params.walls > 0) {
        let outer = params.flow(LineKind::OuterWall, layer);
        let (width, spacing) = (outer.scaled_width(params.scale), outer.scaled_spacing(params.scale));
        let inner_spacing = params.spacing(LineKind::InnerWall, layer);
        let own = 0.5 * (width + spacing) as f32 + (params.walls as f32 - 1.0) * inner_spacing as f32;
        thickness = thickness.max(own);
        least_spacing = least_spacing.min(spacing.min(inner_spacing) as f32);
    }

    if thickness <= 0.0 {
        return Ok(Vec::new());
    }

    let grown = offset(whole, 0.3 * least_spacing, Corner::default())?;

    offset_polygons(&grown, -thickness - 0.3 * least_spacing, Corner::default())
}

pub(crate) fn intersection(subject: &[Polygon], other: &[Polygon]) -> Result<Vec<Polygon>, ClipError> {
    clip(Operation::Intersection, subject, other, FillRule::NonZero)
}

pub(crate) fn difference(subject: &[Polygon], other: &[Polygon]) -> Result<Vec<Polygon>, ClipError> {
    clip(Operation::Difference, subject, other, FillRule::NonZero)
}

pub(crate) fn united(polygons: &[Polygon]) -> Result<Vec<Polygon>, ClipError> {
    clip(Operation::Union, polygons, [], FillRule::NonZero)
}

/// Out and then in, which closes narrow gaps.
pub(crate) fn closed(polygons: &[Polygon], by: f32) -> Result<Vec<Polygon>, ClipError> {
    offset_polygons(&offset_polygons(polygons, by, Corner::default())?, -by, Corner::default())
}

/// The shells as they are gathered from the layers above and below one.
struct Shells {
    solid: Vec<Polygon>,

    /// Where all the layers so far are inside. What is outside one of them is solid too.
    inside: Vec<Polygon>,
}

impl Shells {
    fn add(&mut self, solid: &[Polygon]) -> Result<(), ClipError> {
        if self.solid.is_empty() {
            self.solid = solid.to_vec();
        } else if !solid.is_empty() {
            self.solid.extend_from_slice(solid);
            self.solid = united(&self.solid)?;
        }

        Ok(())
    }

    fn keep_inside(&mut self, inside: &[Polygon]) -> Result<(), ClipError> {
        self.inside =
            if self.inside.is_empty() || inside.is_empty() { Vec::new() } else { intersection(&self.inside, inside)? };

        Ok(())
    }
}

/// Fills up what lies within the shells' thickness of a top or a bottom, or of the outside.
pub(crate) fn add_shells(
    layer: usize,
    areas: &mut Vec<FillArea>,
    exposed: &[Exposed],
    layers: &[Vec<Region>],
    heights: &LayerHeights,
    params: &InfillParams,
) -> Result<(), ClipError> {
    let corner = Corner::default();
    let is_inside = |kind| matches!(kind, FillKind::Sparse | FillKind::Solid);
    let mut shells = Shells { solid: Vec::new(), inside: exposed[layer].inside.clone() };
    let wall_spacing = params.spacing(LineKind::OuterWall, layer) as f32;

    // On the layer next to a top or a bottom that is just one layer thick, enough is filled to hold it.
    let hold = |shells: &mut Shells, own: &[Polygon], other: usize| {
        let near = offset_polygons(own, wall_spacing, corner)?;
        let other: Vec<Polygon> = polygons(&layers[other]).cloned().collect();

        shells.add(&intersection(&near, &other)?)
    };

    if params.top_layers > 0 {
        let is_near = |other: usize| {
            other < layer + params.top_layers as usize
                || heights.top(other) - heights.top(layer) < params.top_thickness - EPSILON
        };

        let near = (layer + 1..exposed.len()).take_while(|&other| is_near(other)).count();

        for other in &exposed[layer + 1..][..near] {
            shells.keep_inside(&other.inside)?;
            shells.add(&other.tops)?;
        }

        if near == 0 && layer + 1 < exposed.len() {
            hold(&mut shells, &exposed[layer].tops, layer + 1)?;
        }
    }

    if params.bottom_layers > 0 {
        let is_near = |other: usize| {
            other + params.bottom_layers as usize > layer
                || heights.bottom(layer) - heights.bottom(other) < params.bottom_thickness - EPSILON
        };

        let near = (0..layer).rev().take_while(|&other| is_near(other)).count();

        for other in exposed[layer - near..layer].iter().rev() {
            shells.keep_inside(&other.inside)?;
            shells.add(&other.bottoms)?;
        }

        if near == 0 && layer > 0 {
            hold(&mut shells, &exposed[layer].bottoms, layer - 1)?;
        }
    }

    let inside = polygons_of(areas, is_inside);
    let mut solid = intersection(&shells.solid, &offset_polygons(&inside, SAFETY_OFFSET, corner)?)?;
    solid.append(&mut difference(&inside, &shells.inside)?);

    if solid.is_empty() {
        return Ok(());
    }

    solid.append(&mut polygons_of(areas, |kind| kind == FillKind::Solid));

    let solid = without_narrow_parts(layer, &solid, &inside, layers, params)?;

    if solid.is_empty() {
        return Ok(());
    }

    let new_solid = clip_to_regions(Operation::Intersection, &inside, polygons(&solid), FillRule::NonZero)?;
    let solid: Vec<Polygon> = polygons(&solid).cloned().collect();
    let sparse = regions_of(areas, |kind| kind == FillKind::Sparse);
    let sparse = clip_by_piece(Operation::Difference, &sparse, &solid, 0.0, params.scale.scaled(EPSILON) as i64)?;

    areas.retain(|area| !is_inside(area.kind));
    add_all(areas, FillKind::Sparse, sparse);
    add_all(areas, FillKind::Solid, new_solid);

    Ok(())
}

/// Leaves out what is too narrow to be worth filling up, and adds what is too narrow to be filled sparsely.
fn without_narrow_parts(
    layer: usize,
    solid: &[Polygon],
    inside: &[Polygon],
    layers: &[Vec<Region>],
    params: &InfillParams,
) -> Result<Vec<Region>, ClipError> {
    let spacing = params.spacing(LineKind::Solid, layer) as f32 * 1.05;
    let narrow_solid = 0.5 * 0.65 * spacing;
    let narrow_sparse = 0.5 * 1.2 * spacing;
    let overlap = 0.2 * spacing;

    let grown =
        offset_twice(&unite(solid, FillRule::NonZero)?, -narrow_solid, narrow_solid + narrow_sparse, Corner::Square)?;

    let mut regions = offset_to_regions(&grown, -(narrow_sparse - overlap), Corner::Square)?;

    let beside = |other: Option<usize>| -> Vec<Polygon> {
        other.and_then(|other| layers.get(other)).map_or_else(Vec::new, |layer| polygons(layer).cloned().collect())
    };

    let covered = intersection(&beside(layer.checked_sub(1)), &beside(Some(layer + 1)))?;
    let gap = params.scale.scaled(EPSILON);
    let inside = closed(inside, gap as f32)?;
    let bounds_of = |polygons: &[Polygon]| Bounds::of_polygons(polygons).unwrap_or_default();

    let inside: Vec<(Bounds, Polygon)> =
        inside.into_iter().map(|part| (bounds_of(std::slice::from_ref(&part)), part)).collect();

    // A tiny part may go, unless it touches the walls: whatever is not solid there would be left empty.
    let least = |length: f64| f64::from(spacing * (params.scale.scaled(length) as i64) as f32);

    let is_tiny = |region: &Region| -> Result<bool, ClipError> {
        let own: Vec<Polygon> = region.polygons().cloned().collect();
        let area = region.area();

        let is_covered = || -> Result<bool, ClipError> {
            let near = trim_to_bounds(&covered, bounds_of(&own).grown(gap as i64));

            Ok(difference(&own, &near)?.is_empty())
        };

        if area >= least(1.5) && !(area < least(8.0) && is_covered()?) {
            return Ok(false);
        }

        let grown = offset_polygons(&own, spacing, Corner::default())?;
        let bounds = bounds_of(&grown);

        let near: Vec<Polygon> =
            inside.iter().filter(|(own, _)| own.overlaps(bounds)).map(|(_, part)| part.clone()).collect();

        Ok(difference(&near, &grown)?.len() >= near.len())
    };

    let mut kept = Vec::new();

    for region in regions.drain(..) {
        if !is_tiny(&region)? {
            kept.push(region);
        }
    }

    Ok(kept)
}

/// Areas into which others may grow.
struct Zone {
    regions: Vec<Region>,
    growth: Growth,
}

/// Grows bridges, bottoms and tops into the solid and sparse areas beside them, to hold on to those, and finds out
/// which way the bridges run. `held` is what else can hold a bridge: the parts of other regions that lie on something.
pub(crate) fn grow_exposed(
    layer: usize,
    areas: &[FillArea],
    held: &[Polygon],
    params: &InfillParams,
) -> Result<Vec<FillArea>, ClipError> {
    let scale = params.scale;

    let (all_walls, least) = if params.walls > 0 {
        let outer = params.flow(LineKind::OuterWall, layer);
        let inner_spacing = params.spacing(LineKind::InnerWall, layer);
        let outer = 0.5 * outer.scaled_width(scale) as f32 + outer.scaled_spacing(scale) as f32;

        (outer + (inner_spacing * i64::from(params.walls - 1)) as f32, inner_spacing as f32)
    } else {
        (scale.scaled(EPSILON) as f32, scale.scaled(EPSILON) as f32)
    };

    let step = scale.scaled(STEP) as f32;
    let far = Growth::new((f64::from(all_walls) * 2f64.sqrt()) as f32, step, MOST_STEPS, scale);
    let near = Growth::new(least, step, MOST_STEPS, scale);
    let closing = 0.55 * 0.65 * 1.05 * params.spacing(LineKind::Solid, layer) as f32;

    let zone = |kind, growth| -> Result<Zone, ClipError> {
        Ok(Zone { regions: unite(&polygons_of(areas, |other| other == kind), FillRule::NonZero)?, growth })
    };

    let mut zones = vec![zone(FillKind::Solid, far)?, zone(FillKind::Sparse, near)?, zone(FillKind::Top, far)?];

    let bridges = regions_of(areas, |kind| kind == FillKind::Bridge);
    let bridges = grow_bridges(bridges, &mut zones, held, closing, params)?;

    // What the bridges left of the tops.
    let tops = zones.pop().map_or_else(Vec::new, |zone| zone.regions);

    let bottoms = grow_into(regions_of(areas, |kind| kind == FillKind::Bottom), &mut zones, closing)?;
    let tops = grow_into(tops, &mut zones, closing)?;

    let mut zones = zones.into_iter().map(|zone| zone.regions);
    let (mut solid, mut sparse) = (zones.next().unwrap_or_default(), zones.next().unwrap_or_default());

    if !params.is_vase && params.sparse_density > 0.0 {
        let least = scale.scaled(scale.scaled(params.least_sparse_area));
        let small: Vec<Region> = sparse.extract_if(.., |region| region.area() <= least).collect();

        if !small.is_empty() {
            solid = unite(polygons(&solid).chain(polygons(&small)), FillRule::NonZero)?;
        }
    }

    let mut result = Vec::new();
    add_all(&mut result, FillKind::Solid, solid);
    add_all(&mut result, FillKind::Sparse, sparse);
    result.extend(bridges);
    add_all(&mut result, FillKind::Bottom, bottoms);
    add_all(&mut result, FillKind::Top, tops);

    Ok(result)
}

fn grow_into(sources: Vec<Region>, zones: &mut [Zone], closing: f32) -> Result<Vec<Region>, ClipError> {
    if sources.is_empty() {
        return Ok(Vec::new());
    }

    let mut grown = Vec::new();
    let mut is_reached = Vec::new();

    for zone in &*zones {
        let mut more = grow_seeds(&find_seeds(&sources, &zone.regions, &zone.growth)?, &zone.regions, &zone.growth)?;
        is_reached.push(!more.is_empty());
        grown.append(&mut more);
    }

    let result = offset_twice(&unite_with_grown(sources, grown)?, closing, -closing, Corner::default())?;

    for (zone, _) in zones.iter_mut().zip(is_reached).filter(|(_, is_reached)| *is_reached) {
        zone.regions = subtract(polygons(&zone.regions), polygons(&result))?;
    }

    Ok(result)
}

fn grow_bridges(
    bridges: Vec<Region>,
    zones: &mut [Zone],
    held: &[Polygon],
    closing: f32,
    params: &InfillParams,
) -> Result<Vec<FillArea>, ClipError> {
    if bridges.is_empty() {
        return Ok(Vec::new());
    }

    let mut seeds: Vec<Seed> = Vec::new();
    let mut grown: Vec<Grown<Region>> = Vec::new();
    let mut is_reached = Vec::new();
    let mut targets: Vec<Region> = Vec::new();

    for zone in &*zones {
        let before = targets.len();
        let mut more_seeds = find_seeds(&bridges, &zone.regions, &zone.growth)?;
        let mut more = grow_seeds_to_regions(&more_seeds, &zone.regions, &zone.growth)?;

        // Targets are counted through all zones.
        more_seeds.iter_mut().for_each(|seed| seed.target += before);
        more.iter_mut().for_each(|part| part.target += before);
        targets.extend_from_slice(&zone.regions);

        is_reached.push(!more.is_empty());
        seeds.append(&mut more_seeds);
        grown.append(&mut more);
    }

    let mut groups = group_bridges(bridges.len(), &grown)?;

    seeds.sort_by_key(|seed| (seed.source, seed.target));
    grown.sort_by_key(|part| (part.source, part.target));

    let mut result = Vec::new();

    for (index, bridge) in bridges.iter().enumerate() {
        if group_of(&mut groups, index) != index {
            continue;
        }

        let mut whole: Vec<Polygon> = Vec::new();

        for (other, bridge) in bridges.iter().enumerate().skip(index) {
            if group_of(&mut groups, other) == index {
                let own = grown.iter().filter(|part| part.source == other).map(|part| &part.area);
                whole.extend(std::iter::once(bridge).chain(own).flat_map(Region::polygons).cloned());
            }
        }

        let whole = offset_polygons(&whole, closing, Corner::default())?;
        let regions = offset_polygons_to_regions(&whole, -closing, Corner::default())?;

        let mut anchors: Vec<usize> =
            seeds.iter().filter(|seed| seed.source == index).map(|seed| seed.target).collect();

        anchors.dedup();
        let anchors: Vec<&Region> = anchors.into_iter().map(|target| &targets[target]).collect();
        let bounds = Bounds::of_polygons([&bridge.outline]).unwrap_or_default();
        let near = trim_to_bounds(held, bounds.grown((params.scale.scaled(EPSILON) * 2.0) as i64));
        let angle = bridge_angle(bridge, &near, &anchors, params)?;

        result.extend(regions.into_iter().map(|region| FillArea {
            kind: FillKind::Bridge,
            region,
            bridge_angle: Some(angle),
        }));
    }

    for (zone, _) in zones.iter_mut().zip(is_reached).filter(|(_, is_reached)| *is_reached) {
        zone.regions = subtract(polygons(&zone.regions), result.iter().flat_map(|area| area.region.polygons()))?;
    }

    Ok(result)
}

/// Bridges that would overlap once grown are printed as one. Gives each a bridge before it in the same group, or
/// itself if it is the first.
fn group_bridges(count: usize, grown: &[Grown<Region>]) -> Result<Vec<usize>, ClipError> {
    let mut groups: Vec<usize> = (0..count).collect();

    for parts in grown.chunk_by(|a, b| a.target == b.target) {
        let outlines: Vec<&[Polygon]> = parts.iter().map(|part| std::slice::from_ref(&part.area.outline)).collect();

        let bounds: Vec<Bounds> =
            outlines.iter().map(|outline| Bounds::of_polygons(*outline).unwrap_or_default()).collect();

        for a in 0..parts.len() {
            for b in a + 1..parts.len() {
                if parts[a].source != parts[b].source
                    && bounds[a].overlaps(bounds[b])
                    && !intersection(outlines[a], outlines[b])?.is_empty()
                {
                    let (a, b) = (group_of(&mut groups, parts[a].source), group_of(&mut groups, parts[b].source));
                    groups[a.max(b)] = a.min(b);
                }
            }
        }
    }

    Ok(groups)
}

fn group_of(groups: &mut [usize], index: usize) -> usize {
    let mut index = index;

    while groups[index] != index {
        index = groups[index];
    }

    index
}

fn bridge_angle(
    bridge: &Region,
    held: &[Polygon],
    anchors: &[&Region],
    params: &InfillParams,
) -> Result<f64, ClipError> {
    let held = offset_polygons(
        held.iter().chain(anchors.iter().flat_map(|anchor| anchor.polygons())),
        params.scale.scaled(EPSILON) as f32,
        Corner::default(),
    )?;

    let outlines: Vec<Vec<Point>> = bridge.polygons().map(open).collect();
    let floating = cut_paths(Operation::Difference, outlines.iter().map(Vec::as_slice), &held)?;

    let sides: Vec<(Point, Point)> =
        floating.iter().flat_map(|path| path.windows(2).map(|pair| (pair[0], pair[1]))).collect();

    let area: Vec<&Polygon> = bridge.polygons().collect();
    let (x, y) = bridge_direction(&sides, &area, params.scale);

    Ok(PI + math::atan2(y, x))
}

/// The contour as a path that ends where it starts.
pub(crate) fn open(polygon: &Polygon) -> Vec<Point> {
    polygon.points.iter().chain(polygon.points.first()).copied().collect()
}
