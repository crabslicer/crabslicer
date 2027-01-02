// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TreeSupport.cpp (detect_overhangs).

//! Finds the parts of a model that trees hold up.

use crabslicer_clipper::{
    ClipError, Corner, FillRule, Operation, clip_to_regions, cut_paths, offset_polygons, offset_polygons_to_regions,
    offset_to_regions, offset_twice, trim_to_bounds,
};
use crabslicer_geometry::{Bounds, Point, Polygon, Region, math};
use crabslicer_toolpaths::ToolpathError;

use crate::bridges::without_short_bridges;
use crate::overhangs::{
    LONGEST_REACH, WELL_HELD, extended_tail, farthest_from, intersect_regions, size_of, subtract_regions,
};
use crate::params::Degrees;
use crate::requests::of_layer;
use crate::{CLOSE, Model, SupportParams, Threshold, TreeParams, do_overlap, for_each, polygons, unite};

/// With more overhangs in a layer, OrcaSlicer no longer looks at how each of them is held.
const MOST_IN_A_LAYER: usize = 100;

/// What is looked at of a layer.
#[derive(Default)]
struct Found {
    overhangs: Vec<Region>,
    tails: Vec<Region>,

    /// From where each tail begins to the top of this layer, in millimetres. Zero where that is right here.
    tail_heights: Vec<f32>,

    /// Overhangs that reach far out.
    far: Vec<Region>,
}

/// What of a layer needs a support.
#[derive(Clone, Debug, Default)]
pub(crate) struct TreeOverhangs {
    pub regions: Vec<Region>,

    /// Parts of tails that get a support of their own.
    pub held: Vec<Region>,

    /// All tails, whether they get one or not.
    pub tails: Vec<Region>,
}

/// Of each layer, lowest first.
pub(crate) fn find_tree_overhangs(
    model: &Model,
    params: &SupportParams,
    tree: &TreeParams,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<TreeOverhangs>, ToolpathError> {
    let check = || if is_cancelled() { Err(ToolpathError::Cancelled) } else { Ok(()) };
    let count = model.layers.len();
    let width = params.scale.scaled(params.line_width);

    // Only what is wide enough to be printed.
    let printed = for_each(count, |layer| {
        check()?;

        let regions = &model.layers[layer];
        let wide = offset_twice(regions, (-width / 2.0) as f32, width as f32, Corner::default())?;

        Ok(intersect_regions(regions, &wide)?)
    })?;

    let is_looked_at = |layer: usize| params.finds_overhangs || layer <= params.enforced_layers;

    // What is held by the layer below, and what is not.
    let hanging = for_each(count, |layer| {
        check()?;

        if layer == 0 || !is_looked_at(layer) {
            return Ok(Default::default());
        }

        let reach = params.scale.scaled(reach_over(model, layer, params)) as f32;
        let held = offset_to_regions(&printed[layer - 1], reach, Corner::Square)?;
        let overhangs = subtract_regions(&printed[layer], &held)?;

        Ok((held, overhangs))
    })?;

    let crowded = hanging.iter().position(|(_, overhangs)| overhangs.len() > MOST_IN_A_LAYER).unwrap_or(count);

    let mut found = for_each(count, |layer| {
        check()?;

        let (held, overhangs) = &hanging[layer];

        if layer == 0 {
            let tails = tails_on_bed(&printed[0], params);
            let tail_heights = vec![model.height(0) as f32; tails.len()];

            return Ok(Found { tails, tail_heights, ..Found::default() });
        }

        if !is_looked_at(layer) || overhangs.len() > MOST_IN_A_LAYER {
            return Ok(Found { overhangs: overhangs.clone(), ..Found::default() });
        }

        let finds_tails = params.finds_overhangs && layer < crowded;
        let tails = if finds_tails { find_tails(&printed[layer], &printed[layer - 1], width)? } else { Vec::new() };

        let reach = params.scale.scaled((params.line_width - reach_over(model, layer, params)).max(0.0) + 0.1);
        let held = offset_to_regions(held, reach as f32, Corner::default())?;
        let mut far = Vec::new();

        for region in overhangs {
            let edge = intersect_regions(std::slice::from_ref(region), &held)?;

            if farthest_from(region, &edge).is_some_and(|distance| distance > params.scale.scaled(LONGEST_REACH)) {
                far.push(region.clone());
            }
        }

        Ok(Found { overhangs: overhangs.clone(), tail_heights: vec![0.0; tails.len()], tails, far })
    })?;

    if params.finds_overhangs && crowded == count {
        for layer in 1..count {
            check()?;

            let (lower, upper) = found.split_at_mut(layer);
            let (below, own) = (&lower[layer - 1], &mut upper[0]);

            for region in &printed[layer] {
                let (tails, heights) = (&below.tails, &below.tail_heights);

                if let Some(height) = extended_tail(region, tails, heights, model.height(layer), params)? {
                    own.tails.push(region.clone());
                    own.tail_heights.push(height);
                }
            }
        }
    }

    let leaves_out_small = params.finds_overhangs && params.leaves_out_small && crowded == count;
    let mut kept = vec![Vec::new(); count];

    for cluster in find_clusters(&found, width, is_cancelled)? {
        if leaves_out_small && cluster.is_small(&found, width)? {
            continue;
        }

        for (layer, index) in cluster.members {
            kept[layer].push(found[layer].overhangs[index].clone());
        }
    }

    for_each(count, |layer| {
        check()?;

        let is_only_far = tree.is_only_far && params.finds_overhangs;
        let mut regions = if is_only_far { found[layer].far.clone() } else { kept[layer].clone() };
        let blocked = blocked_in(model, layer, params)?;

        if let Some(blocked) = &blocked {
            regions = subtract_regions(&regions, blocked)?;
        }

        if tree.longest_bridge > 0.0 && !regions.is_empty() && layer > 0 {
            regions = without_short_bridges(&regions, model, layer, params, tree.longest_bridge)?;
        }

        let tails = found[layer].tails.clone();
        let mut held = held_tails(&found[layer], layer, &printed, params)?;

        if let Some(blocked) = &blocked {
            held = subtract_regions(&held, blocked)?;
        }

        regions.extend(wanted_in(model, layer, &printed, params)?);

        Ok(TreeOverhangs { regions, held, tails })
    })
}

/// Where nothing of a layer should be held, and a little around that. `None` if nobody asked for that anywhere.
fn blocked_in(model: &Model, layer: usize, params: &SupportParams) -> Result<Option<Vec<Region>>, ClipError> {
    /// In millimetres.
    const MARGIN: f64 = 0.2;

    let Some(blocked) = of_layer(&model.requests.blocked, layer) else {
        return Ok(None);
    };

    Ok(Some(offset_polygons_to_regions(&unite(blocked)?, params.scaled(MARGIN), Corner::default())?))
}

/// What of a layer was asked for, and has nothing below it. It is made a little wider, for walls that are steep.
fn wanted_in(
    model: &Model,
    layer: usize,
    printed: &[Vec<Region>],
    params: &SupportParams,
) -> Result<Vec<Region>, ClipError> {
    /// In millimetres.
    const MARGIN: f64 = 0.8;

    let Some(wanted) = of_layer(&model.requests.wanted, layer).filter(|_| layer > 0) else {
        return Ok(Vec::new());
    };

    let below = &printed[layer - 1];
    let hanging = subtract_regions(&printed[layer], below)?;
    let hanging = hanging.iter().flat_map(Region::polygons);
    let wanted = clip_to_regions(Operation::Intersection, hanging, wanted, FillRule::NonZero)?;

    if wanted.is_empty() {
        return Ok(Vec::new());
    }

    subtract_regions(&offset_to_regions(&wanted, params.scaled(MARGIN), Corner::default())?, below)
}

impl TreeOverhangs {
    /// All of it in one, with tails a little wider, so that they get more.
    pub fn with_wide_tails(&self, params: &SupportParams) -> Result<Vec<Polygon>, ToolpathError> {
        /// In millimetres.
        const MARGIN: f64 = 0.2;

        let mut all = polygons(&self.regions);

        for tail in &self.held {
            all.extend(offset_polygons(tail.polygons(), params.scaled(MARGIN), Corner::default())?);
        }

        Ok(all)
    }
}

/// How far a layer may reach beyond the one below, in millimetres.
fn reach_over(model: &Model, layer: usize, params: &SupportParams) -> f64 {
    /// Flatter than this has no meaning, in degrees.
    const STEEPEST: f64 = 89.0;

    /// Without a limit that is given as an angle, in degrees.
    const USUAL: f64 = 30.0;

    if layer < params.enforced_layers {
        return -0.15 * params.line_width;
    }

    let angle = match params.threshold {
        Threshold::Angle(angle) => (angle + 1.0).min(STEEPEST),
        Threshold::Overlap(_) => USUAL,
    };

    f64::from(model.height(layer - 1) as f32) / math::tan(angle.to_radians_as_orca())
}

/// What is small on the bed.
fn tails_on_bed(printed: &[Region], params: &SupportParams) -> Vec<Region> {
    let is_small = |region: &&Region| {
        size_of(std::slice::from_ref(*region)).iter().any(|&size| size as f64 <= params.scale.scaled(WELL_HELD))
    };

    printed.iter().filter(is_small).cloned().collect()
}

/// What of a layer has nothing below it.
fn find_tails(printed: &[Region], below: &[Region], width: f64) -> Result<Vec<Region>, ToolpathError> {
    let share = (0.1 * width) as f32;
    let mut tails = Vec::new();

    for region in printed {
        let own = std::slice::from_ref(region);
        let grown = offset_to_regions(own, share, Corner::default())?;

        if !touches(&grown, below)? && !offset_to_regions(own, (-0.1 * width) as f32, Corner::default())?.is_empty() {
            tails.push(region.clone());
        }
    }

    Ok(tails)
}

fn touches(regions: &[Region], below: &[Region]) -> Result<bool, ToolpathError> {
    let Some(around) = Bounds::of_polygons(regions.iter().map(|region| &region.outline)) else {
        return Ok(false);
    };

    let bounds = |region: &Region| Bounds::of_polygons([&region.outline]);
    let near: Vec<&Region> =
        below.iter().filter(|region| bounds(region).is_some_and(|own| own.overlaps(around))).collect();

    for region in regions {
        let Some(own) = bounds(region) else {
            continue;
        };

        for other in near.iter().filter(|other| bounds(other).is_some_and(|other| other.overlaps(own))) {
            let trimmed = trim_to_bounds(other.polygons(), own.grown(CLOSE as i64));
            let closed = |side: &Polygon| side.points.iter().chain(side.points.first()).copied().collect();
            let sides: Vec<Vec<Point>> = trimmed.iter().map(closed).collect();
            let inside = cut_paths(Operation::Intersection, sides.iter().map(Vec::as_slice), region.polygons())?;

            if !inside.is_empty() || other.contains(region.outline.points[0]) {
                return Ok(true);
            }
        }
    }

    Ok(false)
}

/// What of the tails of a layer gets a support. All of it on the bed, and above that some of it every now and then.
fn held_tails(
    found: &Found,
    layer: usize,
    printed: &[Vec<Region>],
    params: &SupportParams,
) -> Result<Vec<Region>, ToolpathError> {
    /// How much wider the layer below counts, in millimetres.
    const MARGIN: f64 = 0.0125;

    if layer == 0 {
        return Ok(found.tails.clone());
    }

    if found.tails.is_empty() {
        return Ok(Vec::new());
    }

    let below = polygons(&offset_to_regions(&printed[layer - 1], params.scaled(MARGIN), Corner::default())?);
    let mut held = Vec::new();

    for (tail, height) in found.tails.iter().zip(&found.tail_heights) {
        if (height * 10.0) as i32 % 5 != 0 {
            continue;
        }

        let Some(bounds) = Bounds::of_polygons([&tail.outline]) else {
            continue;
        };

        let near = trim_to_bounds(&below, bounds.grown(CLOSE as i64));
        let others = near.iter();

        held.extend(clip_to_regions(Operation::Difference, tail.polygons(), others, FillRule::NonZero)?);
    }

    Ok(held)
}

/// Overhangs of layers that follow each other and lie above each other.
struct Cluster {
    /// The layer and the number of each. There is one for each layer: as in OrcaSlicer, others are lost.
    members: Vec<(usize, usize)>,

    /// Seen from above.
    shadow: Vec<Region>,
    bounds: Bounds,

    /// The layers from the first one to the last one.
    layers: [usize; 2],
    is_far: bool,
}

fn outer_bounds(regions: &[Region]) -> Option<Bounds> {
    Bounds::of_polygons(regions.iter().map(|region| &region.outline))
}

fn find_clusters(
    found: &[Found],
    width: f64,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<Cluster>, ToolpathError> {
    let mut clusters: Vec<Cluster> = Vec::new();

    for (layer, Found { overhangs, far, .. }) in found.iter().enumerate() {
        if is_cancelled() {
            return Err(ToolpathError::Cancelled);
        }

        for (index, region) in overhangs.iter().enumerate() {
            let own = std::slice::from_ref(region);
            let grown = offset_to_regions(own, width as f32, Corner::default())?;
            let bounds = outer_bounds(&grown);
            let mut joined = None;

            for (number, cluster) in clusters.iter().enumerate() {
                if bounds.is_some_and(|bounds| cluster.bounds.overlaps(bounds))
                    && let Some(below) = cluster.member_below(layer)
                    && do_overlap(std::slice::from_ref(&found[below.0].overhangs[below.1]), &grown)?
                {
                    joined = Some(number);
                    break;
                }
            }

            let number = match joined {
                Some(number) => {
                    clusters[number].add((layer, index), &grown)?;

                    number
                }
                None => {
                    // As in OrcaSlicer, the first one is not grown.
                    clusters.push(Cluster::new((layer, index), &offset_to_regions(own, 0.0, Corner::default())?)?);

                    clusters.len() - 1
                }
            };

            clusters[number].is_far |= do_overlap(own, far)?;
        }
    }

    Ok(clusters)
}

impl Cluster {
    fn new(member: (usize, usize), area: &[Region]) -> Result<Self, ToolpathError> {
        Ok(Self {
            members: vec![member],
            shadow: united(&[], area)?,
            bounds: outer_bounds(area).unwrap_or_default(),
            layers: [member.0; 2],
            is_far: false,
        })
    }

    fn member_below(&self, layer: usize) -> Option<(usize, usize)> {
        self.members.iter().rev().copied().find(|member| member.0 + 1 == layer)
    }

    fn add(&mut self, member: (usize, usize), area: &[Region]) -> Result<(), ToolpathError> {
        let layer = member.0;

        if self.layers[1] != layer {
            self.members.push(member);
        }

        self.layers[1] = layer;
        self.shadow = united(&self.shadow, area)?;

        if let Some(bounds) = outer_bounds(area) {
            self.bounds = self.bounds.merged(bounds);
        }

        Ok(())
    }

    /// Whether the overhangs are small enough to hold themselves.
    fn is_small(&self, found: &[Found], width: f64) -> Result<bool, ToolpathError> {
        if self.is_far {
            return Ok(false);
        }

        for layer in &found[self.layers[0]..=self.layers[1]] {
            for tail in &layer.tails {
                if do_overlap(std::slice::from_ref(tail), &self.shadow)? {
                    return Ok(false);
                }
            }
        }

        let inside = offset_to_regions(&self.shadow, -width as f32, Corner::default())?;

        Ok(size_of(&inside).iter().any(|&size| (size as f64) < 2.0 * width))
    }
}

fn united(some: &[Region], others: &[Region]) -> Result<Vec<Region>, ToolpathError> {
    let both = some.iter().chain(others).flat_map(Region::polygons);

    Ok(crabslicer_clipper::unite(both, crabslicer_clipper::FillRule::NonZero)?)
}
