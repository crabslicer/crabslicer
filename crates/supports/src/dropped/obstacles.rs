// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TreeSupport.cpp (TreeSupportData, is_inside_ex, move_out_expolys), ExPolygon.cpp and
// Point.cpp (projection_onto).

//! Where the middle of a branch cannot be.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use crabslicer_clipper::{Corner, FillRule, offset_to_regions, simplify, unite};
use crabslicer_geometry::{Bounds, Point, Polygon, Region};
use crabslicer_toolpaths::ToolpathError;

use super::{Settings, distance, minus, plus};
use crate::{EPSILON, for_each};

/// How far outlines may be off, and by how much radii that are told apart differ, in millimetres.
pub(super) const RESOLUTION: f64 = 0.2f32 as f64;

/// Regions, with what is around each.
#[derive(Clone, Debug, Default)]
pub(super) struct Areas {
    pub regions: Vec<Region>,
    bounds: Vec<Bounds>,
}

impl Areas {
    pub fn new(regions: Vec<Region>) -> Self {
        let bounds = regions.iter().map(|region| Bounds::of_polygons([&region.outline]).unwrap_or_default()).collect();

        Self { regions, bounds }
    }

    pub fn contain(&self, point: Point) -> bool {
        self.position(point).is_some()
    }

    /// The first region that the point is in.
    pub fn position(&self, point: Point) -> Option<usize> {
        let Point { x, y } = point;

        self.bounds.iter().zip(&self.regions).position(|(Bounds { min, max }, region)| {
            (min.x..=max.x).contains(&x) && (min.y..=max.y).contains(&y) && region.contains(point)
        })
    }

    /// The closest point on any side. As in OrcaSlicer, it is the origin if there are no sides.
    pub fn closest_on_side(&self, point: Point) -> Point {
        let mut best = (f64::MAX, Point::default());

        for polygon in self.regions.iter().flat_map(Region::polygons).filter(|sides| !sides.points.is_empty()) {
            let place = closest_on(polygon, point);
            let away = point.distance_squared(place);

            if away < best.0 {
                best = (away, place);
            }
        }

        best.1
    }
}

fn closest_on(polygon: &Polygon, point: Point) -> Point {
    let points = &polygon.points;
    let mut closest = points[0];
    let mut least = distance(closest, point);

    for (index, &from) in points.iter().enumerate() {
        let place = closest_between(point, from, points[(index + 1) % points.len()]);
        let away = distance(place, point);

        if away < least {
            (closest, least) = (place, away);
        }
    }

    closest
}

fn closest_between(point: Point, a: Point, b: Point) -> Point {
    if a == b {
        return a;
    }

    let (x, y) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
    let share = ((b.x - point.x) as f64 * x + (b.y - point.y) as f64 * y) / (x * x + y * y);

    if (0.0..=1.0).contains(&share) {
        let between = |a: i64, b: i64| (share * a as f64 + (1.0 - share) * b as f64) as i64;

        Point::new(between(a.x, b.x), between(a.y, b.y))
    } else if point.distance_squared(a) < point.distance_squared(b) {
        a
    } else {
        b
    }
}

/// By the digits of the radius and the layer.
type Cache = Mutex<HashMap<(u64, usize), Arc<Areas>>>;

/// What is in the way of branches, for each layer of the model and how wide the branch is.
pub(super) struct Obstacles<'a> {
    settings: &'a Settings<'a>,

    /// The model, with less detail.
    pub outlines: Vec<Areas>,

    /// What it covers from the bed to here.
    pub covered: Vec<Areas>,
    collisions: Cache,
    widened: Cache,
    avoided: Cache,
}

impl<'a> Obstacles<'a> {
    pub fn new(settings: &'a Settings<'a>) -> Result<Self, ToolpathError> {
        let tolerance = settings.scaled(RESOLUTION);

        let outlines = for_each(settings.model.layers.len(), |layer| {
            settings.check()?;

            let mut simple = Vec::new();

            for region in &settings.model.layers[layer] {
                simple.extend(simplify(region, tolerance)?);
            }

            Ok(Areas::new(simple))
        })?;

        let mut covered: Vec<Areas> = Vec::with_capacity(outlines.len());

        for outline in &outlines {
            settings.check()?;

            covered.push(match covered.last() {
                Some(below) => Areas::new(united(&below.regions, &outline.regions)?),
                None => outline.clone(),
            });
        }

        Ok(Self {
            settings,
            outlines,
            covered,
            collisions: Cache::default(),
            widened: Cache::default(),
            avoided: Cache::default(),
        })
    }

    /// Where a branch would touch the model.
    pub fn collision(&self, radius: f64, layer: usize) -> Result<Arc<Areas>, ToolpathError> {
        let radius = rounded_up(radius);

        known(&self.collisions, (radius, layer), || {
            let Settings { params, .. } = self.settings;
            let areas = &self.outlines[layer].regions;
            let wide = offset_to_regions(areas, params.scaled(radius + params.side_gap), Corner::default())?;
            let mut simple = Vec::new();

            for region in &wide {
                simple.extend(simplify(region, self.settings.scaled(RESOLUTION))?);
            }

            Ok(simple)
        })
    }

    /// The same with more room around it, always the same one for a radius and a layer.
    fn widened_collision(&self, radius: f64, layer: usize, by: f64) -> Result<Arc<Areas>, ToolpathError> {
        known(&self.widened, (rounded_up(radius), layer), || self.widen(&self.collision(radius, layer)?.regions, by))
    }

    fn widen(&self, regions: &[Region], by: f64) -> Result<Vec<Region>, ToolpathError> {
        united(&offset_to_regions(regions, self.settings.params.scaled(by), Corner::default())?, &[])
    }

    /// From where a branch cannot get to the bed without touching the model.
    pub fn avoidance(&self, radius: f64, layer: usize) -> Result<Arc<Areas>, ToolpathError> {
        let Settings { model, params, lean, .. } = self.settings;

        // As in OrcaSlicer, it is rounded anew for each layer.
        let mut radii = Vec::new();
        let mut radius = radius;
        let mut below = None;

        for layer in (0..=layer).rev() {
            radius = rounded_up(radius);
            below = find(&self.avoided, (radius, layer));

            if below.is_some() {
                break;
            }

            radii.push(radius);
        }

        for (radius, layer) in radii.iter().rev().zip(layer + 1 - radii.len()..) {
            self.settings.check()?;

            let mut areas = match &below {
                Some(below) => {
                    let step = model.height(layer - 1) * lean;

                    offset_to_regions(&below.regions, params.scaled(-step), Corner::default())?
                }
                None => Vec::new(),
            };

            areas.extend(self.collision(*radius, layer)?.regions.iter().cloned());
            below = Some(known(&self.avoided, (*radius, layer), || united(&areas, &[]))?);
        }

        Ok(below.unwrap_or_default())
    }

    /// Where a point gets when it moves away from where a branch of that radius would touch the model. `None` if it
    /// cannot get out.
    pub fn leave_collision(
        &self,
        radius: f64,
        layer: usize,
        point: Point,
        farthest: f64,
    ) -> Result<Option<Point>, ToolpathError> {
        let wide = self.widened_collision(radius, layer, farthest)?;

        Ok(self.leave(&*self.collision(radius, layer)?, &wide, point, farthest))
    }

    /// The same for what it has to avoid, which it leaves by `distance`.
    pub fn leave_avoidance(
        &self,
        radius: f64,
        layer: usize,
        point: Point,
        distance: f64,
        farthest: f64,
    ) -> Result<Option<Point>, ToolpathError> {
        let areas = self.avoidance(radius, layer)?;
        let wide = Areas::new(self.widen(&areas.regions, distance)?);

        Ok(self.leave(&areas, &wide, point, farthest))
    }

    fn leave(&self, areas: &Areas, wide: &Areas, point: Point, farthest: f64) -> Option<Point> {
        let out = wide.closest_on_side(point);
        let way = minus(out, point);
        let as_far = plus(point, self.settings.with_length(way, farthest));

        if !wide.contain(point) {
            Some(point)
        } else if !areas.contain(point) {
            Some(if self.settings.length_squared(way) > farthest * farthest { as_far } else { out })
        } else if !areas.contain(as_far) {
            Some(as_far)
        } else {
            None
        }
    }
}

/// To one of the radii that are told apart.
fn rounded_up(radius: f64) -> f64 {
    let rest = radius - RESOLUTION * (radius / RESOLUTION).floor();

    if rest > EPSILON { radius + RESOLUTION - rest } else { radius }
}

fn united(some: &[Region], others: &[Region]) -> Result<Vec<Region>, ToolpathError> {
    Ok(unite(some.iter().chain(others).flat_map(Region::polygons), FillRule::NonZero)?)
}

fn find(cache: &Cache, (radius, layer): (f64, usize)) -> Option<Arc<Areas>> {
    cache.lock().unwrap_or_else(PoisonError::into_inner).get(&(radius.to_bits(), layer)).cloned()
}

fn known(
    cache: &Cache,
    key: (f64, usize),
    make: impl FnOnce() -> Result<Vec<Region>, ToolpathError>,
) -> Result<Arc<Areas>, ToolpathError> {
    if let Some(areas) = find(cache, key) {
        return Ok(areas);
    }

    let areas = Arc::new(Areas::new(make()?));
    let mut cache = cache.lock().unwrap_or_else(PoisonError::into_inner);

    Ok(cache.entry((key.0.to_bits(), key.1)).or_insert(areas).clone())
}
