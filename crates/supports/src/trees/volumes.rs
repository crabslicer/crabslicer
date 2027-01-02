// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TreeModelVolumes.cpp and TreeModelVolumes.hpp.

//! Where branches can go: what is in their way, and from where there is a way down.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, PoisonError, RwLock};

use crabslicer_clipper::{Corner, offset_polygons};
use crabslicer_geometry::Polygon;
use crabslicer_toolpaths::ToolpathError;

use super::settings::{Settings, divide_up};
use super::{MITER, grow_united, simplified, unite_both};
use crate::requests::of_layer;
use crate::{EPSILON, Model, for_each, intersect, polygons, subtract, unite};

pub(crate) type Areas = Arc<Vec<Polygon>>;

/// How a branch moves, from the slowest to the fastest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Pace {
    Slow,

    /// Fast, but not through holes in which it would be stuck.
    FastSafe,
    Fast,
}

impl Pace {
    const ALL: [Self; 3] = [Self::Slow, Self::FastSafe, Self::Fast];
}

/// Areas for each layer and radius.
#[derive(Default)]
struct Cache(RwLock<Vec<BTreeMap<i64, Areas>>>);

impl Cache {
    fn get(&self, radius: i64, layer: usize) -> Option<Areas> {
        let layers = self.0.read().unwrap_or_else(PoisonError::into_inner);

        layers.get(layer)?.get(&radius).cloned()
    }

    /// What is there already stays.
    fn insert(&self, radius: i64, first_layer: usize, areas: Vec<Vec<Polygon>>) {
        let mut layers = self.0.write().unwrap_or_else(PoisonError::into_inner);
        let count = layers.len().max(first_layer + areas.len());
        layers.resize_with(count, BTreeMap::new);

        for (layer, areas) in layers[first_layer..].iter_mut().zip(areas) {
            layer.entry(radius).or_insert_with(|| Arc::new(areas));
        }
    }

    /// The layer above the highest one with this radius. As in OrcaSlicer, the first layer by itself does not count.
    fn next_layer(&self, radius: i64) -> usize {
        let layers = self.0.read().unwrap_or_else(PoisonError::into_inner);

        layers
            .iter()
            .rposition(|layer| layer.contains_key(&radius))
            .filter(|&layer| layer > 0)
            .map_or(0, |layer| layer + 1)
    }
}

pub(crate) struct Volumes<'a> {
    settings: &'a Settings,
    is_cancelled: &'a (dyn Fn() -> bool + Sync),
    outlines: Vec<Vec<Polygon>>,

    /// What branches stay out of, as if it were part of the model. Empty if there is nothing of that kind.
    kept_clear: Vec<Vec<Polygon>>,

    /// Steps in which branches move, a little less than they may.
    fast: i64,
    slow: i64,

    /// What the usual gap beside the model has over the least one.
    more_gap: i64,

    /// Radii that no branch stops at.
    skipped: BTreeSet<i64>,

    collision: Cache,

    /// The same, without holes that only wide branches are stuck in.
    safe_collision: Cache,

    /// For each pace, for branches to the bed and for those that may stand on the model.
    avoidance: [[Cache; 2]; 3],
    placeable: Cache,

    /// What a branch may not pass through on its way, with the usual gap and with the least one.
    walls: [Cache; 2],
}

impl<'a> Volumes<'a> {
    /// `layers` is how many layers branches may be on, above the first.
    pub fn new(
        model: &Model,
        settings: &'a Settings,
        layers: usize,
        is_cancelled: &'a (dyn Fn() -> bool + Sync),
    ) -> Result<Self, ToolpathError> {
        let below = settings.layers_below_model();

        let outlines = for_each(below + model.layers.len(), |layer| match layer.checked_sub(below) {
            Some(layer) => Ok(simplified(&polygons(&model.layers[layer]), settings.resolution as f64)?),
            None => Ok(Vec::new()),
        })?;

        let clear = &model.requests.kept_clear;
        let on_raft = if clear.is_empty() { 0 } else { below };
        let clear = std::iter::repeat_n(Ok(Vec::new()), on_raft).chain(clear.iter().map(|areas| unite(areas)));

        let mut volumes = Self {
            settings,
            is_cancelled,
            outlines,
            kept_clear: clear.collect::<Result<_, _>>()?,
            fast: (settings.fast - 2).max(0),
            slow: (settings.slow - 2).max(0),
            more_gap: settings.side_gap - settings.least_side_gap,
            skipped: BTreeSet::new(),
            collision: Cache::default(),
            safe_collision: Cache::default(),
            avoidance: Default::default(),
            placeable: Cache::default(),
            walls: Default::default(),
        };

        volumes.find_skipped();
        volumes.prepare(layers)?;

        Ok(volumes)
    }

    fn check(&self) -> Result<(), ToolpathError> {
        if (self.is_cancelled)() { Err(ToolpathError::Cancelled) } else { Ok(()) }
    }

    fn find_skipped(&mut self) {
        let settings = self.settings;
        let mut wanted = BTreeSet::new();

        for below_tip in 0..=settings.tip_layers {
            let radius = settings.radius(below_tip, 0.0);
            wanted.extend([self.ceil(radius), self.ceil(radius + self.more_gap)]);
        }

        let mut radius = settings.radius(0, 0.0);

        while radius <= settings.branch_radius {
            if !wanted.contains(&radius) {
                self.skipped.insert(radius);
            }

            radius = self.ceil(radius + 1);
        }
    }

    /// Finds most areas at once, which is quicker than one by one when they are asked for.
    fn prepare(&self, layers: usize) -> Result<(), ToolpathError> {
        let settings = self.settings;
        let mut highest: BTreeMap<i64, usize> = BTreeMap::new();

        for below_top in 0..=layers {
            let layer = layers - below_top;
            let radius = settings.radius(below_top, 0.0);

            for radius in [radius + self.more_gap, radius, settings.least_radius(layer) + self.more_gap] {
                highest.entry(self.ceil(radius)).or_insert(layer);
            }
        }

        let radii: Vec<(i64, usize)> = highest.iter().map(|(&radius, &layer)| (radius, layer)).collect();
        highest.insert(self.ceil(settings.branch_radius + self.more_gap), layers);
        highest.insert(0, layers);

        if self.more_gap != 0 {
            highest.insert(self.more_gap, layers);
        }

        let all: Vec<(i64, usize)> = highest.into_iter().collect();
        for_each(all.len(), |index| self.find_collision(all[index].0, all[index].1))?;

        let safe: Vec<(i64, usize)> = radii.iter().copied().filter(|&(radius, _)| self.can_be_safe(radius)).collect();
        for_each(safe.len(), |index| self.find_safe_collision(safe[index].0, safe[index].1))?;

        if settings.stands_on_model {
            for_each(radii.len(), |index| self.find_placeable(radii[index].0, radii[index].1))?;
        }

        for_each(radii.len() * 7, |index| {
            let (radius, layer) = radii[index / 7];

            match index % 7 {
                6 => self.find_walls(radius, layer),
                index => {
                    let (pace, to_model) = (Pace::ALL[index % 3], index >= 3);

                    if to_model && !settings.stands_on_model {
                        return Ok(());
                    }

                    self.find_avoidance(radius, layer, pace, to_model)
                }
            }
        })?;

        Ok(())
    }

    /// Whether it is small enough to get stuck in holes where a wider one does not fit.
    fn can_be_safe(&self, radius: i64) -> bool {
        radius < self.settings.branch_radius + self.more_gap
    }

    /// Areas are worked out only for some radii. Gives the next one of these.
    fn ceil(&self, radius: i64) -> i64 {
        /// Up to here the radii are this far apart, in millimetres, and each one above is as many times larger.
        const THRESHOLD: f64 = 1.5;
        const STEP: f64 = 0.5;
        const FACTOR: f64 = 1.5;

        if radius == 0 {
            return 0;
        }

        let least = self.settings.radius(0, 0.0);

        if radius <= least {
            return least;
        }

        let is_skipped = |radius: i64| self.skipped.contains(&radius);
        let (threshold, step) = (self.settings.scaled(THRESHOLD), self.settings.scaled(STEP));
        let rest = threshold - least;
        let mut next = least;

        if rest > step {
            let steps = divide_up(rest, threshold);
            let step = rest / steps;
            next += step;

            for _ in 0..steps {
                if next >= radius && !is_skipped(next) {
                    return next;
                }

                next += step;
            }
        } else {
            next += step;
        }

        while next < radius || is_skipped(next) {
            next = (next as f64 * FACTOR) as i64;
        }

        next
    }

    /// As [`Self::ceil`], with what the usual gap has over the least one added unless that one will do.
    pub fn ceil_with_gap(&self, radius: i64, has_least_gap: bool) -> i64 {
        if has_least_gap {
            self.ceil(radius)
        } else if radius > 0 {
            self.ceil(radius + self.more_gap)
        } else {
            self.more_gap
        }
    }

    /// The largest radius that is still worked out as this one is.
    pub fn next_ceil(&self, radius: i64, has_least_gap: bool) -> i64 {
        if has_least_gap { self.ceil(radius) } else { self.ceil(radius + self.more_gap) - self.more_gap }
    }

    /// Where the middle of a branch would be too close to the model.
    pub fn collision(&self, radius: i64, layer: usize, has_least_gap: bool) -> Result<Areas, ToolpathError> {
        self.collision_of(self.ceil_with_gap(radius, has_least_gap), layer)
    }

    fn collision_of(&self, radius: i64, layer: usize) -> Result<Areas, ToolpathError> {
        found(&self.collision, radius, layer, || self.find_collision(radius, layer))
    }

    fn safe_collision(&self, radius: i64, layer: usize) -> Result<Areas, ToolpathError> {
        found(&self.safe_collision, radius, layer, || self.find_safe_collision(radius, layer))
    }

    /// From where a branch cannot go down to the bed, or to a place on the model.
    pub fn avoidance(
        &self,
        radius: i64,
        layer: usize,
        pace: Pace,
        to_model: bool,
        has_least_gap: bool,
    ) -> Result<Areas, ToolpathError> {
        if layer == 0 {
            return self.collision(radius, layer, has_least_gap);
        }

        let radius = self.ceil_with_gap(radius, has_least_gap);
        let pace = if pace == Pace::FastSafe && !self.can_be_safe(radius) { Pace::Fast } else { pace };
        let cache = &self.avoidance[pace as usize][usize::from(to_model)];

        found(cache, radius, layer, || self.find_avoidance(radius, layer, pace, to_model))
    }

    /// Where a branch can stand on the model.
    pub fn placeable(&self, radius: i64, layer: usize) -> Result<Areas, ToolpathError> {
        let ceiled = self.ceil(radius);

        if let Some(areas) = self.placeable.get(ceiled, layer) {
            return Ok(areas);
        }

        // As in OrcaSlicer, where nothing was worked out because nothing may stand there.
        if radius == 0 {
            return self.collision(0, layer, true);
        }

        found(&self.placeable, ceiled, layer, || self.find_placeable(ceiled, layer))
    }

    /// What a branch may not pass through on its way to the layer below.
    pub fn walls(&self, radius: i64, layer: usize, has_least_gap: bool) -> Result<Areas, ToolpathError> {
        if layer == 0 {
            return self.collision(radius, layer, has_least_gap);
        }

        let radius = self.ceil(radius);
        let cache = &self.walls[usize::from(has_least_gap && self.more_gap > 0)];

        found(cache, radius, layer, || self.find_walls(radius, layer))
    }

    fn find_collision(&self, radius: i64, layer: usize) -> Result<(), ToolpathError> {
        let Settings { top_gap, bottom_gap, least_side_gap, .. } = *self.settings;
        let first = self.collision.next_layer(radius);

        if first > layer {
            return Ok(());
        }

        let (begin, end) = (first.saturating_sub(bottom_gap), self.outlines.len().min(layer + 1 + top_gap));
        let delta = radius + least_side_gap;

        let grown = for_each(end.saturating_sub(begin), |index| {
            self.check()?;

            let outlines = &self.outlines[begin + index];

            Ok(if delta == 0 { unite(outlines)? } else { grow_united(outlines, delta as f32, MITER)? })
        })?;

        let areas = for_each(layer + 1 - first, |index| {
            self.check()?;

            let layer = first + index;
            let mut all: Vec<Polygon> = Vec::new();

            for lower in layer.saturating_sub(bottom_gap)..=layer {
                all.extend(grown.get(lower - begin).into_iter().flatten().cloned());
            }

            // Further up, the model may be closer.
            for above in 1..=top_gap {
                let Some(outlines) = self.outlines.get(layer + above) else {
                    break;
                };

                let layers = above as f64 - if top_gap == 1 { 0.5 } else { 0.0 };
                let gap = (least_side_gap as f64 - layers * least_side_gap as f64 / top_gap as f64) as i64;

                all.extend(grow_united(outlines, (radius + gap) as f32, MITER)?);
            }

            if let Some(clear) = self.kept_clear.get(layer) {
                all.extend(grow_united(clear, radius as f32, MITER)?);
            }

            Ok(simplified(&unite(&all)?, self.settings.resolution as f64)?)
        })?;

        self.collision.insert(radius, first, areas);

        if self.settings.stands_on_model && radius == 0 {
            self.find_flat_places(first, layer, |layer| &grown[layer - begin])?;
        }

        Ok(())
    }

    /// Where something can stand on the model, however thin it is.
    fn find_flat_places<'b>(
        &self,
        first: usize,
        last: usize,
        grown: impl Fn(usize) -> &'b Vec<Polygon> + Sync + Send,
    ) -> Result<(), ToolpathError> {
        let Settings { bottom_gap, least_side_gap, .. } = *self.settings;

        let places = for_each(last + 1 - first, |index| {
            self.check()?;

            let layer = first + index;

            if layer <= bottom_gap {
                return Ok(Vec::new());
            }

            let lower = layer - bottom_gap - 1;
            let below = offset_polygons(&self.outlines[lower], least_side_gap as f32, Corner::default())?;
            let taken = [grown(layer), of_layer(&self.kept_clear, lower).unwrap_or_default()].concat();

            Ok(simplified(&subtract(&below, &unite(&taken)?)?, self.settings.resolution as f64)?)
        })?;

        self.placeable.insert(0, first, places);

        Ok(())
    }

    fn find_safe_collision(&self, radius: i64, layer: usize) -> Result<(), ToolpathError> {
        let widest = self.settings.branch_radius;
        let resolution = self.settings.resolution as f64;
        let delta = (5 - (self.ceil_with_gap(widest, false) - radius)) as f32;

        let areas = for_each(layer + 1, |layer| {
            self.check()?;

            let collision = self.collision(widest, layer, false)?;

            Ok(simplified(&grow_united(&collision, delta, Corner::Round(resolution))?, resolution)?)
        })?;

        self.safe_collision.insert(radius, 0, areas);

        Ok(())
    }

    fn find_avoidance(&self, radius: i64, layer: usize, pace: Pace, to_model: bool) -> Result<(), ToolpathError> {
        let cache = &self.avoidance[pace as usize][usize::from(to_model)];
        let first = cache.next_layer(radius).max(1);

        if first > layer || (pace == Pace::FastSafe && !self.can_be_safe(radius)) {
            return Ok(());
        }

        let is_safe = pace != Pace::Fast && self.can_be_safe(radius);
        let whole = (if pace == Pace::Slow { self.slow } else { self.fast }) as f32;
        let mut step = (1.9 * radius.max(self.settings.least_side_gap) as f64) as f32;

        if f64::from(step) < EPSILON {
            return Ok(());
        }

        let mut steps = divide_up(whole as i64, step as i64);
        let mut last_step = whole - (steps - 1) as f32 * step;

        if last_step < self.settings.scale.scaled(0.05) as f32 && steps > 1 {
            steps -= 1;
            step = whole / steps as f32;
            last_step = step;
        }

        let resolution = self.settings.resolution as f64;
        let round = Corner::Round(resolution);
        let mut latest = self.avoidance(radius, first - 1, pace, to_model, true)?.to_vec();
        let mut areas = Vec::with_capacity(layer + 1 - first);

        for layer in first..=layer {
            self.check()?;

            let collision =
                if is_safe { self.safe_collision(radius, layer)? } else { self.collision(radius, layer, true)? };

            for index in 1..=steps {
                let delta = if index == steps { -last_step } else { -step };
                latest = unite_both(&collision, &offset_polygons(&latest, delta, round)?)?;
            }

            if to_model {
                latest = subtract(&latest, &self.placeable(radius, layer)?)?;
            }

            latest = simplified(&latest, resolution)?;
            areas.push(latest.clone());
        }

        cache.insert(radius, first, areas);

        Ok(())
    }

    fn find_placeable(&self, radius: i64, layer: usize) -> Result<(), ToolpathError> {
        let first = self.placeable.next_layer(radius);

        if first > layer {
            return Ok(());
        }

        let delta = -(radius + self.settings.side_gap) as f32;

        let areas = for_each(layer + 1 - first, |index| {
            self.check()?;

            match first + index {
                0 => Ok(Vec::new()),
                layer => Ok(grow_united(&self.placeable(0, layer)?, delta, MITER)?),
            }
        })?;

        self.placeable.insert(radius, first, areas);

        Ok(())
    }

    fn find_walls(&self, radius: i64, layer: usize) -> Result<(), ToolpathError> {
        let first = self.walls[0].next_layer(radius).saturating_sub(1).max(1);

        for (cache, has_least_gap) in self.walls.iter().zip([false, true]) {
            if (has_least_gap && self.more_gap == 0) || first > layer {
                continue;
            }

            let areas = for_each(layer + 1 - first, |index| {
                self.check()?;

                let layer = first + index;
                let own = self.collision(0, layer, has_least_gap)?;
                let both = intersect(&own, &self.collision(radius, layer - 1, true)?)?;

                Ok(simplified(&both, self.settings.resolution as f64)?)
            })?;

            cache.insert(radius, first, areas);
        }

        Ok(())
    }
}

/// Looks in a cache, and if it is not there, finds it first.
fn found(
    cache: &Cache,
    radius: i64,
    layer: usize,
    find: impl FnOnce() -> Result<(), ToolpathError>,
) -> Result<Areas, ToolpathError> {
    if let Some(areas) = cache.get(radius, layer) {
        return Ok(areas);
    }

    find()?;

    cache.get(radius, layer).ok_or(ToolpathError::OutOfRange)
}

#[cfg(test)]
mod tests {
    use crabslicer_geometry::{Point, Region};
    use crabslicer_slicing::LayerHeights;

    use super::*;
    use crate::{RaftParams, Requests, SupportParams, TreeParams};

    const MM: i64 = 1_000_000;

    fn square(middle: i64, side: i64) -> Polygon {
        let (low, high) = (middle - side / 2, middle + side / 2);

        Polygon::new([(low, low), (high, low), (high, high), (low, high)].map(|(x, y)| Point::new(x, y)).to_vec())
    }

    #[test]
    fn branches_stay_out_of_a_shape_at_its_own_height_above_a_raft() {
        // A model of 20 mm, and beside it a shape from 8 to 12 mm.
        let (count, blocked) = (100, 40..60);
        let heights = LayerHeights::even(0.2, 0.2, count);
        let layers = vec![vec![Region { outline: square(0, 20 * MM), holes: Vec::new() }]; count];
        let middle = 20 * MM;

        let mut kept_clear = vec![Vec::new(); count];
        kept_clear[blocked.clone()].fill(vec![square(middle, 6 * MM)]);
        let requests = Requests { blocked: kept_clear.clone(), kept_clear, ..Requests::default() };

        let raft = RaftParams { layers: 3, first_layer_height: 0.2, gap: 0.1, expansion: 1.5, is_alone: false };
        let tree = TreeParams::default();
        let params = SupportParams { raft: Some(raft), tree: Some(tree), ..SupportParams::usual(0.4, 0.2).unwrap() };

        let model = Model {
            heights: &heights,
            layers: &layers,
            surfaces: &[],
            walls: &[],
            areas: &[],
            fills: &[],
            bed: &[],
            size: [100 * MM; 2],
            requests: &requests,
        };

        let settings = Settings::new(&params, &tree, &model).unwrap();
        let below = settings.layers_below_model();
        let volumes = Volumes::new(&model, &settings, below + count - 1, &|| false).unwrap();

        let is_blocked = |layer: usize| {
            let areas = volumes.collision(0, layer, false).unwrap();

            areas.iter().any(|area| area.contains(Point::new(middle, middle)))
        };

        assert!(below >= 3);

        for layer in 0..below + count {
            assert_eq!(is_blocked(layer), layer >= below && blocked.contains(&(layer - below)), "layer {layer}");
        }
    }
}
