// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TreeSupport.cpp (draw_circles and avoid_object_remove_extra_small_parts).

//! What branches cover: a circle around each node, or all of an overhang.

use std::f64::consts::PI;

use crabslicer_clipper::{
    ClipError, Corner, FillRule, Operation, clip_to_regions, offset, offset_polygon, offset_polygons,
    offset_to_regions, offset_twice, simplify, unite,
};
use crabslicer_geometry::{Bounds, Point, Polygon, Region, math};
use crabslicer_slicing::SurfaceKind;
use crabslicer_toolpaths::ToolpathError;

use super::heights::Level;
use super::obstacles::Obstacles;
use super::{BranchArea, BranchLayer, BranchPart, Crowd, Forest, Node, Settings, plus, without};
use crate::areas::{Gaps, Surroundings};
use crate::overhangs::{intersect_regions, subtract_regions};
use crate::trees::TreeOverhangs;
use crate::{CLOSE, EPSILON, InterfacePattern, SupportLayer, TreeKind, do_overlap, for_each, polygons, subtract};

/// With more nodes in a layer than this, squares take less time than circles.
const MOST_CIRCLES: usize = 200;

/// Of each layer, lowest first. `None` for those without branches, which are not printed.
pub(super) fn find_areas(
    forest: &Forest,
    levels: &[Level],
    overhangs: &[TreeOverhangs],
    crowd: Crowd,
    settings: &Settings,
    obstacles: &Obstacles,
) -> Result<Vec<Option<BranchLayer>>, ToolpathError> {
    let shapes = Shapes::new(crowd, settings);
    let floors = find_floors(settings)?;
    let bed = Region::new(Polygon::new(settings.model.bed.to_vec()), Vec::new());
    let bed = if settings.model.bed.is_empty() { &[][..] } else { std::slice::from_ref(&bed) };

    let mut layers = for_each(levels.len(), |index| {
        settings.check()?;

        let nodes = &forest.layers[index];

        if nodes.is_empty() || levels[index].height < EPSILON {
            return Ok(None);
        }

        let drawing = Drawing {
            settings,
            obstacles,
            shapes: &shapes,
            floors: &floors,
            bed,
            overhangs,
            level: levels[index],
            is_lowest: index == 0,
        };

        Ok(Some(drawing.draw(nodes.iter().map(|&node| &forest.nodes[node]))?))
    })?;

    // Dense layers take turns in their direction, those below the model and those on it each on their own.
    if settings.params.interface_pattern == InterfacePattern::Interlaced {
        let (mut roofs, mut floors) = (0, 0);

        for layer in layers.iter_mut().flatten() {
            let (mut has_roof, mut has_floor) = (false, false);

            for area in &mut layer.areas {
                match area.part {
                    BranchPart::Base => {}
                    BranchPart::Roof | BranchPart::LowestRoof => (area.interface, has_roof) = (roofs, true),
                    BranchPart::Floor => (area.interface, has_floor) = (floors, true),
                }
            }

            roofs += usize::from(has_roof);
            floors += usize::from(has_floor);
        }
    }

    Ok(layers)
}

/// The top and bottom surfaces of a layer of the model, where branches may stand.
struct Floor {
    bounds: Option<Bounds>,
    surfaces: Vec<Polygon>,
}

fn find_floors(settings: &Settings) -> Result<Vec<Floor>, ToolpathError> {
    for_each(settings.model.layers.len(), |layer| {
        let of = |kind| settings.model.surfaces[layer].iter().filter(move |surface| surface.kind == kind);
        let surfaces = of(SurfaceKind::Top).chain(of(SurfaceKind::Bottom));
        let surfaces: Vec<Polygon> = surfaces.flat_map(|surface| surface.region.polygons()).cloned().collect();

        Ok(Floor { bounds: Bounds::of_polygons(&surfaces), surfaces })
    })
}

/// The circles around nodes. Lengths are in units.
struct Shapes {
    /// Around the origin, with the radius of a branch below its tip.
    circle: Vec<Point>,
    radius: f64,
    is_square: bool,
}

impl Shapes {
    fn new(crowd: Crowd, settings: &Settings) -> Self {
        let radius = settings.scaled(settings.tree.branch_diameter / 2.0);
        let is_square = crowd.in_a_layer > MOST_CIRCLES;
        let count = if is_square { 4 } else { 100 };

        let corner = |index: usize| {
            let angle = index as f64 / f64::from(count) * (2.0 * PI);
            let angle = if is_square { angle + PI / 4.0 + f64::from(crowd.direction) } else { angle };

            Point::new((math::cos(angle) * radius).round() as i64, (math::sin(angle) * radius).round() as i64)
        };

        Self { circle: (0..count as usize).map(corner).collect(), radius, is_square }
    }

    /// A circle, longer in the direction in which the branch goes.
    fn around(&self, node: &Node, settings: &Settings) -> Polygon {
        /// What moves less than this part of its radius stays a circle.
        const LEAST: f64 = 0.001;

        let scale = node.radius / (settings.tree.branch_diameter / 2.0);
        let (x, y) = (node.way.x as f64 / (scale * self.radius), node.way.y as f64 / (scale * self.radius));
        let is_long = !self.is_square && x.abs() > LEAST && y.abs() > LEAST;

        let [[a, b], [c, d]] = if is_long {
            let by = 0.5 / (0.01 + (x * x + y * y).sqrt());
            let across = scale * (0.0 + x * y * by);

            [[scale * (1.0 + x * x * by), across], [across, scale * (1.0 + y * y * by)]]
        } else {
            [[scale, 0.0], [0.0, scale]]
        };

        let place = |&Point { x, y }: &Point| {
            let (x, y) = (x as f64, y as f64);

            plus(node.place, Point::new((a * x + b * y).round() as i64, (c * x + d * y).round() as i64))
        };

        Polygon::new(self.circle.iter().map(place).collect())
    }
}

/// What the nodes of a layer cover.
#[derive(Default)]
struct Found {
    base: Vec<Region>,
    roof: Vec<Region>,
    lowest_roof: Vec<Region>,

    /// Nothing is printed there.
    gap: Vec<Region>,

    /// What is below wide overhangs.
    wide: Vec<Region>,

    /// What moves so far that one wall is not enough.
    fast: Vec<Region>,
}

/// Draws one layer.
struct Drawing<'a> {
    settings: &'a Settings<'a>,
    obstacles: &'a Obstacles<'a>,
    shapes: &'a Shapes,
    floors: &'a [Floor],
    bed: &'a [Region],
    overhangs: &'a [TreeOverhangs],
    level: Level,
    is_lowest: bool,
}

impl Drawing<'_> {
    fn draw<'b>(&self, nodes: impl Iterator<Item = &'b Node>) -> Result<BranchLayer, ToolpathError> {
        let Self { settings, level, .. } = self;
        let params = settings.params;
        let found = self.find(nodes)?;
        let model = self.model(false)?;
        let on_bed = |regions: &[Region]| match self.bed {
            [] => Ok(regions.to_vec()),
            bed => intersect_regions(regions, bed),
        };

        // Joins what is close to each other.
        let closed = |regions: &[Region]| -> Result<Vec<Region>, ClipError> {
            let width = params.scaled(settings.tree.line_width);

            without(&offset_twice(regions, width, -width, Corner::default())?, &model, CLOSE as i64)
        };

        let roof = on_bed(&closed(&found.roof)?)?;
        let lowest_roof = on_bed(&without(&closed(&found.lowest_roof)?, &roof, 0)?)?;
        let roofs = [&lowest_roof[..], &roof, &found.gap].concat();
        let mut base = on_bed(&without(&found.base, &roofs, 0)?)?;

        if self.shapes.is_square {
            let tolerance = settings.scaled(settings.tree.line_width / 2.0);
            let simple: Result<Vec<_>, _> = base.iter().map(|region| simplify(region, tolerance)).collect();
            base = simple?.into_iter().flatten().collect();
        }

        let has_floors = settings.sizes.bottom_gap > EPSILON || params.bottom_interface_layers > 0;

        let floor = if !base.is_empty() && !params.is_on_bed_only && has_floors {
            self.take_floors(&mut base)?
        } else {
            Vec::new()
        };

        let is_on_bed = self.is_lowest && params.raft.is_none();

        if is_on_bed && settings.tree.kind == TreeKind::Hybrid && params.first_layer_expansion > 0.0 {
            base = on_bed(&self.widen(&base, &found.wide)?)?;
        }

        if !base.is_empty() {
            let around = self.around()?;

            if !around.is_empty() {
                base = subtract_from(&base, &around)?;
            }
        }

        let mut areas = Vec::new();

        for region in base {
            let is_wide = do_overlap(std::slice::from_ref(&region), &found.wide)?;
            let has_extra_wall = !is_wide && do_overlap(std::slice::from_ref(&region), &found.fast)?;

            areas.push(BranchArea { part: BranchPart::Base, region, interface: 0, is_wide, has_extra_wall });
        }

        for (part, regions) in
            [(BranchPart::Roof, roof), (BranchPart::Floor, floor), (BranchPart::LowestRoof, lowest_roof)]
        {
            areas.extend(regions.into_iter().map(|region| BranchArea {
                part,
                region,
                interface: 0,
                is_wide: false,
                has_extra_wall: false,
            }));
        }

        areas.iter_mut().for_each(|area| area.region.holes.retain(|hole| !self.is_small(hole)));

        let outline = if self.is_lowest {
            unite(areas.iter().flat_map(|area| area.region.polygons()), FillRule::NonZero)?
        } else {
            Vec::new()
        };

        Ok(BranchLayer { top: level.top, height: level.height, areas, outline })
    }

    fn is_small(&self, hole: &Polygon) -> bool {
        /// In millimetres.
        const SMALL: f64 = 2.0;

        let small = self.settings.scaled(SMALL);

        Bounds::of_polygons([hole])
            .is_none_or(|Bounds { min, max }| ((max.x - min.x) as f64) < small && ((max.y - min.y) as f64) < small)
    }

    /// The model at this height and the gap around it. Tails need less of one.
    fn model(&self, is_tail: bool) -> Result<Vec<Region>, ToolpathError> {
        let Settings { model, params, top_gap, .. } = *self.settings;
        let layer = self.level.layer;

        let gap = if is_tail {
            top_gap
        } else if layer == 0 {
            params.first_layer_gap
        } else {
            params.side_gap
        };

        let outlines = |layer: usize| &self.obstacles.outlines[layer].regions;
        let mut all = offset_to_regions(outlines(layer), params.scaled(gap), Corner::default())?;

        if top_gap <= EPSILON {
            return Ok(all);
        }

        // Layers above may be too close as well.
        let mut height = 0.0f32;

        for layer in layer + 1..model.layers.len() {
            height = (f64::from(height) + model.height(layer)) as f32;

            if f64::from(height) > top_gap {
                break;
            }

            let above = offset_to_regions(outlines(layer), params.scaled(top_gap), Corner::default())?;
            all = unite(all.iter().chain(&above).flat_map(Region::polygons), FillRule::NonZero)?;
        }

        Ok(all)
    }

    fn find<'b>(&self, nodes: impl Iterator<Item = &'b Node>) -> Result<Found, ToolpathError> {
        let Self { settings, level, .. } = self;
        let params = settings.params;
        let (mut model, mut model_at_tail) = (None, None);
        let fast = settings.scaled(settings.tree.extra_wall_step);
        let mut found = Found::default();

        for node in nodes {
            let is_tip = node.is_tail && node.below_tip <= 0;
            let known = if is_tip { &mut model_at_tail } else { &mut model };

            if known.is_none() {
                *known = Some(self.model(is_tip)?);
            }

            let model = known.as_deref().unwrap_or_default();

            let area = if node.is_area || (node.below_tip < 0 && !node.is_tail) {
                let area = without(&self.widened(&node.overhang)?, model, CLOSE as i64)?;

                if node.is_area {
                    found.wide.extend(area.iter().cloned());
                }

                area
            } else {
                let mut area: Vec<Region> = self.circle(node, model)?.into_iter().collect();

                // All of the overhang makes for a smoother roof than circles.
                if params.top_interface_layers > 0 && node.roofs > 0 && !params.is_on_bed_only && !node.is_tail {
                    area.extend(self.widened(&node.overhang)?);
                }

                area
            };

            if node.is_done && node.way.distance_squared(Point::default()) > fast * fast {
                found.fast.extend(area.iter().cloned());
            }

            let part = if level.layer > 0 && node.below_tip < 0 {
                &mut found.gap
            } else if level.layer > 0 && node.roofs == 1 && !node.is_tail {
                &mut found.lowest_roof
            } else if level.layer > 0 && node.roofs > 1 && !node.is_tail {
                &mut found.roof
            } else {
                &mut found.base
            };

            part.extend(area);
        }

        Ok(found)
    }

    /// An overhang and a bit more, unless that would take long.
    fn widened(&self, overhang: &Region) -> Result<Vec<Region>, ToolpathError> {
        const MOST_POINTS: usize = 100;

        if overhang.outline.points.len() > MOST_POINTS || overhang.holes.len() > 1 {
            return Ok(vec![overhang.clone()]);
        }

        let params = self.settings.params;

        Ok(offset_to_regions(std::slice::from_ref(overhang), params.scaled(params.side_gap), Corner::default())?)
    }

    /// The largest part of the circle around a node that is outside of the model.
    fn circle(&self, node: &Node, model: &[Region]) -> Result<Option<Region>, ToolpathError> {
        let settings = self.settings;
        let mut circle = self.shapes.around(node, settings);

        if self.level.layer == 0 && settings.params.raft.is_none() {
            let wider = offset_polygon(&circle, settings.params.scaled(brim_width(node, settings)), Corner::default())?;

            circle = wider.into_iter().next().unwrap_or(circle);
        }

        let mut largest = (0.0f32, None);

        for part in without(&[Region::new(circle, Vec::new())], model, 0)? {
            let area = part.area();

            if area > f64::from(largest.0) {
                largest = (area as f32, Some(part));
            }
        }

        Ok(largest.1)
    }

    /// Takes out of the base what is too close to the model that it stands on, and what is printed as a dense layer.
    /// Gives the latter.
    fn take_floors(&self, base: &mut Vec<Region>) -> Result<Vec<Region>, ToolpathError> {
        let Self { settings, level, .. } = self;
        let Settings { model, params, sizes, .. } = settings;
        let gap = sizes.bottom_gap;
        let dense = f64::from(params.bottom_interface_layers) * params.layer_height;
        let bottom = level.top - level.height;
        let margin = params.scaled(settings.longest_step);

        let mut left = Vec::new();
        let mut floors = Vec::new();

        for region in std::mem::take(base) {
            let own = Bounds::of_polygons([&region.outline]);
            let mut parts = vec![region];

            // OrcaSlicer looks for all of them before it takes anything out.
            let mut touched = Vec::new();

            for (layer, floor) in self.floors[..=level.layer].iter().enumerate() {
                let is_near = own.zip(floor.bounds).is_some_and(|(own, other)| own.overlaps(other));

                if is_near && !intersect_with(&parts, &floor.surfaces)?.is_empty() {
                    touched.push((model.top(layer), &floor.surfaces));
                }
            }

            for (top, surfaces) in touched {
                if level.top < top - EPSILON {
                    continue;
                }

                let from = top + gap;

                if gap > EPSILON && bottom < from - EPSILON {
                    parts = subtract_from(&parts, surfaces)?;
                }

                let is_dense =
                    params.bottom_interface_layers > 0 && bottom >= from - EPSILON && bottom < from + dense - EPSILON;

                if !is_dense {
                    continue;
                }

                let around = offset_to_regions(&parts, margin, Corner::default())?;
                let below = intersect_regions(&unite(surfaces, FillRule::NonZero)?, &around)?;
                let floor = intersect_regions(&parts, &below)?;

                if !floor.is_empty() {
                    let wider = offset_to_regions(&floor, 10.0, Corner::default())?;
                    parts = subtract_regions(&parts, &wider)?;
                    floors.extend(floor);
                }
            }

            left.append(&mut parts);
        }

        *base = left;

        Ok(floors)
    }

    /// Makes what is below wide overhangs wider on the bed.
    fn widen(&self, base: &[Region], wide: &[Region]) -> Result<Vec<Region>, ToolpathError> {
        let Settings { model, params, .. } = self.settings;
        let by = params.scaled(params.first_layer_expansion);
        let around = offset(&model.layers[0], params.scaled(params.first_layer_gap), Corner::Square)?;
        let steps = (by / params.first_layer_flow.scaled_width(params.scale) as f32).ceil().max(5.0);

        let mut wider = Vec::new();

        for region in base {
            if !do_overlap(std::slice::from_ref(region), wide)? {
                wider.push(region.clone());
                continue;
            }

            let mut parts = polygons(std::slice::from_ref(region));

            // In steps, so that it goes around the model, and not through it.
            for _ in 0..steps as usize {
                parts = subtract(&offset_polygons(&parts, by / steps, Corner::default())?, &around)?;
            }

            wider.extend(unite(&parts, FillRule::NonZero)?);
        }

        Ok(wider)
    }

    /// The model around the layer, with the usual gaps.
    fn around(&self) -> Result<Vec<Polygon>, ToolpathError> {
        let Settings { model, params, sizes, .. } = self.settings;
        let Level { top, height, .. } = self.level;
        let gaps = Gaps { above: 0.0, below: sizes.bottom_gap, side: 0.0 };
        let tails = |layer: usize| &self.overhangs[layer].tails[..];
        let around = Surroundings { model, params, sizes, gaps, tails: &tails, knows_walls: false };

        around.of(&SupportLayer { top, bottom: top - height, height, ..SupportLayer::default() })
    }
}

fn intersect_with(regions: &[Region], others: &[Polygon]) -> Result<Vec<Region>, ClipError> {
    clip_to_regions(Operation::Intersection, regions.iter().flat_map(Region::polygons), others, FillRule::NonZero)
}

fn subtract_from(regions: &[Region], others: &[Polygon]) -> Result<Vec<Region>, ClipError> {
    clip_to_regions(Operation::Difference, regions.iter().flat_map(Region::polygons), others, FillRule::NonZero)
}

/// How much wider a branch is on the bed, in millimetres.
fn brim_width(node: &Node, settings: &Settings) -> f64 {
    const LEAST: f64 = 2.0;
    const LARGEST_RADIUS: f64 = 12.0;

    let radius = settings.tree.branch_diameter / 2.0;
    let scale = node.radius / radius;

    settings.tree.brim_width.unwrap_or_else(|| {
        let wanted = node.radius + node.depth / (scale * radius) * 0.5;

        LEAST.max(wanted.min(LARGEST_RADIUS) - node.radius)
    })
}
