// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: SupportMaterial.cpp (detect_overhangs, OverhangCluster and the first half of
// top_contact_layers).

//! Finds the parts of a model that need something below them.

use crabslicer_clipper::{
    ClipError, Corner, FillRule, Operation, clip_to_regions, offset, offset_polygons, offset_to_regions,
};
use crabslicer_geometry::{Bounds, Point, Polygon, Region, math};
use crabslicer_toolpaths::ToolpathError;

use crate::bridges::without_bridges;
use crate::params::Degrees;
use crate::requests::of_layer;
use crate::{
    Model, ModelRegion, SupportParams, Threshold, do_overlap, for_each, grow, intersect, overlaps, polygons, subtract,
    unite,
};

/// What is larger than this in both directions holds itself, in millimetres.
pub(crate) const WELL_HELD: f64 = 6.0;

/// A tail higher than this needs no support, in millimetres.
const HIGHEST_TAIL: f32 = 16.0;

/// A tail that grows by more than this from one layer to the next is none, in millimetres.
const TAIL_GROWTH: f64 = 5.0;

/// What reaches further than this from the layer below is never small, in millimetres.
pub(crate) const LONGEST_REACH: f64 = 3.0;

/// What of a layer needs support.
#[derive(Clone, Debug, Default)]
pub(crate) struct Overhangs {
    /// Those that turned out to be small are left as empty regions.
    pub regions: Vec<Region>,

    /// Small parts of the layer that stand on nothing, or only on another tail.
    pub tails: Vec<Region>,

    /// From where each tail begins to the top of this layer, in millimetres. As in OrcaSlicer, this is from before
    /// parts of the tails were blocked, so it may have more or fewer entries than there are tails.
    pub tail_heights: Vec<f32>,

    /// Regions that reach far out.
    far: Vec<Region>,
}

/// Of each layer, in the order of the layers. All of the first one needs a raft if there is one, and nothing otherwise.
///
/// `covered` is what has something of the model below it, when supports may not stand there.
pub(crate) fn find_overhangs(
    model: &Model,
    params: &SupportParams,
    covered: Option<&[Vec<Polygon>]>,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<Overhangs>, ToolpathError> {
    let mut found = for_each(model.layers.len(), |layer| {
        if is_cancelled() {
            return Err(ToolpathError::Cancelled);
        }

        match layer {
            0 if params.raft.is_some() => Ok(above_raft(model, params)),
            0 => Ok(Overhangs::default()),
            _ if !params.has_supports() => Ok(Overhangs::default()),
            _ => overhangs_of(model, layer, params, covered.map(|covered| &covered[layer][..])),
        }
    })?;

    if params.finds_overhangs && params.has_supports() {
        for layer in 1..found.len() {
            if is_cancelled() {
                return Err(ToolpathError::Cancelled);
            }

            extend_tails(model, layer, params, &mut found)?;
        }
    }

    if params.leaves_out_small {
        leave_out_small(&mut found, params, is_cancelled)?;
    }

    Ok(found)
}

fn above_raft(model: &Model, params: &SupportParams) -> Overhangs {
    let largest = params.scale.scaled(WELL_HELD);
    let is_small = |region: &Region| size_of(std::slice::from_ref(region)).iter().any(|&size| size as f64 <= largest);
    let tails: Vec<Region> = model.layers[0].iter().filter(|region| is_small(region)).cloned().collect();
    let tail_heights = vec![model.height(0) as f32; tails.len()];

    Overhangs { regions: model.layers[0].clone(), tails, tail_heights, far: Vec::new() }
}

fn overhangs_of(
    model: &Model,
    layer: usize,
    params: &SupportParams,
    covered: Option<&[Polygon]>,
) -> Result<Overhangs, ToolpathError> {
    let below = polygons(&model.layers[layer - 1]);
    let blocked = blocked_in(model, layer, params)?;
    let mut found = Overhangs::default();
    let mut all = Vec::new();

    for region in model.regions {
        let mut overhangs = overhangs_in(model, region, layer, params, &below, covered, &mut found)?;

        if let Some(blocked) = blocked.as_ref().filter(|_| !overhangs.is_empty()) {
            overhangs = subtract(&overhangs, blocked)?;
            found.tails = subtract_polygons(&found.tails, blocked)?;
        }

        if !overhangs.is_empty() && params.leaves_out_bridges {
            overhangs = without_bridges(&overhangs, model, region, layer, params)?;
        }

        // What is as narrow as this is nothing.
        let least = offset_polygons(&overhangs, share(region.width(params), -0.1), Corner::default())?;

        if least.is_empty() {
            continue;
        }

        if params.expansion != 0.0 {
            overhangs = grow(&overhangs, params.scaled(params.expansion))?;
        }

        all.extend(overhangs);
    }

    found.regions = crabslicer_clipper::unite(&all, FillRule::NonZero)?;

    // Nothing but what is small asks for these. OrcaSlicer takes the width of the first region here, and how far the last
    // one may reach.
    if let ([first, ..], [.., last], true) = (model.regions, model.regions, params.leaves_out_small) {
        let reach = allowed_reach(model, layer, params, last.width(params));
        found.far = far_ones(&found.regions, model, layer, first.width(params).max(reach), params)?;
    }

    Ok(found)
}

/// What of one region hangs over, before anything is left out. Adds its tails to those that are `found`.
fn overhangs_in(
    model: &Model,
    region: &ModelRegion,
    layer: usize,
    params: &SupportParams,
    below: &[Polygon],
    covered: Option<&[Polygon]>,
    found: &mut Overhangs,
) -> Result<Vec<Polygon>, ToolpathError> {
    let width = region.width(params);
    let own = region.outlines(layer);
    let reach = allowed_reach(model, layer, params, width);

    if reach == 0.0 {
        let overhangs = subtract(&own, below)?;

        return Ok(match covered {
            Some(covered) => subtract(&overhangs, covered)?,
            None => overhangs,
        });
    }

    if !params.finds_overhangs {
        return Ok(Vec::new());
    }

    let mut overhangs = subtract(&own, &grow(below, reach)?)?;

    if let Some(covered) = covered.filter(|covered| !covered.is_empty()) {
        overhangs = subtract(&overhangs, covered)?;
    }

    // All of what hangs over, where some of it hangs over too far.
    if !overhangs.is_empty() {
        overhangs = subtract(&intersect(&grow(&overhangs, reach)?, &own)?, below)?;
    }

    let (tails, printed) = find_tails(model, region, layer, params)?;

    for tail in &tails {
        let bare = subtract_regions(std::slice::from_ref(tail), &printed)?;

        overhangs.extend(polygons(&offset_to_regions(&bare, share(width, 0.05), Corner::default())?));
    }

    found.tail_heights.extend(tails.iter().map(|_| model.height(layer) as f32));
    found.tails.extend(tails);

    Ok(overhangs)
}

/// Where nothing of a layer should be held, and a little around that. `None` if that is nowhere.
///
/// What is painted gives no more than what lies between two layers, which would leave narrow strips.
fn blocked_in(model: &Model, layer: usize, params: &SupportParams) -> Result<Option<Vec<Polygon>>, ClipError> {
    /// In millimetres.
    const MARGIN: f64 = 0.1;

    match of_layer(&model.requests.blocked, layer) {
        Some(blocked) if !blocked.is_empty() => {
            Ok(Some(offset_polygons(&unite(blocked)?, params.scaled(MARGIN), Corner::default())?))
        }
        _ => Ok(None),
    }
}

fn subtract_polygons(regions: &[Region], others: &[Polygon]) -> Result<Vec<Region>, ClipError> {
    clip_to_regions(Operation::Difference, regions.iter().flat_map(Region::polygons), others, FillRule::NonZero)
}

/// How far a layer may reach beyond the one below, in units. Zero if not at all.
fn allowed_reach(model: &Model, layer: usize, params: &SupportParams, width: f32) -> f32 {
    /// Flatter than this has no meaning.
    const STEEPEST: f64 = 89.0;

    if layer < params.enforced_layers {
        return 0.0;
    }

    match params.threshold {
        Threshold::Angle(angle) => {
            let angle = (angle + 1.0).min(STEEPEST).to_radians_as_orca();

            params.scaled(model.height(layer - 1) / math::tan(angle))
        }
        Threshold::Overlap(overlap) => width - params.scaled(overlap.of(f64::from(width) * params.scale.mm_per_unit())),
    }
}

fn share(width: f32, share: f64) -> f32 {
    (share * f64::from(width)) as f32
}

/// Small islands of a region with nothing below them, and all that was printed below the layer.
fn find_tails(
    model: &Model,
    region: &ModelRegion,
    layer: usize,
    params: &SupportParams,
) -> Result<(Vec<Region>, Vec<Region>), ClipError> {
    let width = region.width(params);

    let survives = |region: &Region, delta: f32| -> Result<bool, ClipError> {
        Ok(!offset(std::slice::from_ref(region), delta, Corner::default())?.is_empty())
    };

    let largest = params.scale.scaled(WELL_HELD) * params.scale.scaled(WELL_HELD);
    let mut small = Vec::new();

    for region in region.layers[layer].iter().filter(|region| region.area() < largest) {
        if survives(region, share(width, -0.5))? && survives(region, share(width, -0.1))? {
            small.push(region);
        }
    }

    if small.is_empty() {
        return Ok(Default::default());
    }

    // Only what is wide enough to be printed holds anything, by the walls of the first region.
    let least = model.regions.first().map_or(width, |first| first.width(params)) / 2.0;
    let mut printed = Vec::new();

    for region in &model.layers[layer - 1] {
        if survives(region, -least)? {
            printed.push(region.clone());
        }
    }

    let mut tails = Vec::new();

    for region in small {
        let grown = offset_to_regions(std::slice::from_ref(region), share(width, 0.5), Corner::default())?;

        if !do_overlap(&grown, &printed)? {
            tails.push(region.clone());
        }
    }

    Ok((tails, printed))
}

/// Those of `regions` with a corner far from everything that the layer below holds.
fn far_ones(
    regions: &[Region],
    model: &Model,
    layer: usize,
    reach: f32,
    params: &SupportParams,
) -> Result<Vec<Region>, ClipError> {
    if regions.is_empty() {
        return Ok(Vec::new());
    }

    let reach = (f64::from(reach) + params.scale.scaled(0.1)) as f32;
    let held = offset_to_regions(&model.layers[layer - 1], reach, Corner::default())?;
    let mut far = Vec::new();

    for region in regions {
        let edge = intersect_regions(std::slice::from_ref(region), &held)?;

        if farthest_from(region, &edge).is_some_and(|distance| distance > params.scale.scaled(LONGEST_REACH)) {
            far.push(region.clone());
        }
    }

    Ok(far)
}

/// How far the outline of a region gets from the corners of others. `None` if they have none.
pub(crate) fn farthest_from(region: &Region, others: &[Region]) -> Option<f64> {
    let corners: Vec<Point> =
        others.iter().flat_map(Region::polygons).flat_map(|polygon| &polygon.points).copied().collect();

    if corners.is_empty() {
        return None;
    }

    let distance =
        |point: &Point| corners.iter().map(|corner| corner.distance_squared(*point)).fold(f64::MAX, f64::min);

    Some(region.outline.points.iter().map(distance).fold(0.0, f64::max).sqrt())
}

/// Finds the islands of a layer that stand on a tail, and are still part of it.
fn extend_tails(
    model: &Model,
    layer: usize,
    params: &SupportParams,
    found: &mut [Overhangs],
) -> Result<(), ToolpathError> {
    let (lower, upper) = found.split_at_mut(layer);
    let (below, own) = (&lower[layer - 1], &mut upper[0]);
    let blocked = blocked_in(model, layer, params)?;

    for region in &model.layers[layer] {
        if let Some(height) = extended_tail(region, &below.tails, &below.tail_heights, model.height(layer), params)? {
            let mut overhangs = subtract_regions(std::slice::from_ref(region), &model.layers[layer - 1])?;

            if let Some(blocked) = &blocked {
                overhangs = subtract_polygons(&overhangs, blocked)?;
            }

            own.regions.extend(overhangs);
            own.tails.push(region.clone());
            own.tail_heights.push(height);
        }
    }

    Ok(())
}

/// How high the tail is that an island of a layer, itself `height` high, is part of. `None` if it is part of none.
pub(crate) fn extended_tail(
    region: &Region,
    below: &[Region],
    heights: &[f32],
    height: f64,
    params: &SupportParams,
) -> Result<Option<f32>, ToolpathError> {
    if below.is_empty() {
        return Ok(None);
    }

    let scaled = |length: f64| params.scale.scaled(length);
    let island = std::slice::from_ref(region);
    let held = intersect_regions(island, below)?;

    if held.is_empty() || size_of(&held).iter().all(|&size| size as f64 > scaled(WELL_HELD)) {
        return Ok(None);
    }

    let mut height = height as f32;

    for (tail, tail_height) in below.iter().zip(heights) {
        if overlaps(tail, region)? {
            height += tail_height;
            break;
        }
    }

    if height > HIGHEST_TAIL {
        return Ok(None);
    }

    let beyond = subtract_regions(island, below)?;
    let [width, depth] = size_of(&beyond);
    let [tails_width, tails_depth] = size_of(below);
    let most = scaled(TAIL_GROWTH) as i64;
    let widest = (-5.0 * scaled(params.line_width)) as f32;

    let is_other = (width - tails_width > most && depth - tails_depth > most)
        || !offset(&beyond, widest, Corner::default())?.is_empty();

    Ok((!is_other).then_some(height))
}

pub(crate) fn size_of(regions: &[Region]) -> [i64; 2] {
    let Bounds { min, max } = Bounds::of_polygons(regions.iter().map(|region| &region.outline)).unwrap_or_default();

    [max.x - min.x, max.y - min.y]
}

pub(crate) fn subtract_regions(regions: &[Region], others: &[Region]) -> Result<Vec<Region>, ClipError> {
    combine(Operation::Difference, regions, others)
}

pub(crate) fn intersect_regions(regions: &[Region], others: &[Region]) -> Result<Vec<Region>, ClipError> {
    combine(Operation::Intersection, regions, others)
}

fn combine(operation: Operation, regions: &[Region], others: &[Region]) -> Result<Vec<Region>, ClipError> {
    let others = others.iter().flat_map(Region::polygons);

    clip_to_regions(operation, regions.iter().flat_map(Region::polygons), others, FillRule::NonZero)
}

/// Overhangs of layers that follow each other, and lie beside or above each other.
struct Cluster {
    /// The layer and the number of each.
    members: Vec<(usize, usize)>,

    /// Seen from above, and a line wider.
    shadow: Vec<Region>,
    first: usize,
    last: usize,
    is_far: bool,
}

fn leave_out_small(
    found: &mut [Overhangs],
    params: &SupportParams,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<(), ToolpathError> {
    let width = params.scale.scaled(params.line_width);
    let mut clusters: Vec<Cluster> = Vec::new();

    for (layer, overhangs) in found.iter().enumerate() {
        if is_cancelled() {
            return Err(ToolpathError::Cancelled);
        }

        for (index, region) in overhangs.regions.iter().enumerate() {
            let grown = offset_to_regions(std::slice::from_ref(region), width as f32, Corner::default())?;
            let mut own = None;

            for (index, cluster) in clusters.iter().enumerate() {
                let is_near = layer > 0 && layer + 1 >= cluster.first && layer <= cluster.last + 1;

                if is_near && do_overlap(&grown, &cluster.shadow)? {
                    own = Some(index);
                    break;
                }
            }

            let own = own.unwrap_or_else(|| {
                let (members, shadow) = (Vec::new(), Vec::new());
                clusters.push(Cluster { members, shadow, first: layer, last: layer, is_far: false });

                clusters.len() - 1
            });

            let cluster = &mut clusters[own];
            cluster.members.push((layer, index));
            cluster.last = layer;
            cluster.is_far |= do_overlap(std::slice::from_ref(region), &overhangs.far)?;

            if !grown.is_empty() {
                let both = cluster.shadow.iter().chain(&grown).flat_map(Region::polygons);

                cluster.shadow = crabslicer_clipper::unite(both, FillRule::NonZero)?;
            }
        }
    }

    for cluster in clusters {
        if cluster.is_far || has_tail(&cluster, found)? {
            continue;
        }

        let inside = offset_to_regions(&cluster.shadow, -width as f32, Corner::default())?;

        if size_of(&inside).iter().any(|&size| (size as f64) < 2.0 * width) {
            cluster.members.iter().for_each(|&(layer, index)| found[layer].regions[index] = Region::default());
        }
    }

    Ok(())
}

fn has_tail(cluster: &Cluster, found: &[Overhangs]) -> Result<bool, ClipError> {
    for tail in found[cluster.first..=cluster.last].iter().flat_map(|overhangs| &overhangs.tails) {
        if do_overlap(std::slice::from_ref(tail), &cluster.shadow)? {
            return Ok(true);
        }
    }

    Ok(false)
}
