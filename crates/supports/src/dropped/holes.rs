// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TreeSupport.cpp (draw_circles).

//! Keeps the walls around holes of hollow branches from ending in the air.

use std::collections::HashMap;

use crabslicer_clipper::{Corner, FillRule, Operation, clip, cut_paths, offset_polygon};
use crabslicer_geometry::{Point, Polygon, Region};
use crabslicer_toolpaths::ToolpathError;

use super::heights::Level;
use super::obstacles::Obstacles;
use super::{BranchLayer, BranchPart, Settings, minus, plus};
use crate::overhangs::subtract_regions;

/// A hole by its layer, its area and its number there.
type Place = (usize, usize, usize);

/// A hole that was added, and how it goes on.
#[derive(Clone, Copy)]
struct Hole {
    /// In how many more layers.
    left: u32,
    step: Point,

    /// Where its far end is.
    far: Point,
}

/// Goes on with holes in the layers below, and moves them a bit each time until they are at the outside.
pub(super) fn bring_down_holes(
    layers: &mut [Option<BranchLayer>],
    levels: &[Level],
    settings: &Settings,
    obstacles: &Obstacles,
) -> Result<(), ToolpathError> {
    /// A hole goes on through this many layers.
    const MOST: u32 = 25;

    let width = settings.scaled(settings.tree.line_width);
    let mut known: HashMap<Place, Hole> = HashMap::new();
    let has_areas = |layer: &Option<BranchLayer>| layer.as_ref().is_some_and(|layer| !layer.areas.is_empty());

    for index in (1..layers.len()).rev() {
        settings.check()?;

        let (below, own) = layers.split_at_mut(index);

        let Some(layer) = own[0].as_mut().filter(|layer| !layer.areas.is_empty()) else {
            continue;
        };

        let Some(next) = below.iter().rposition(has_areas) else {
            continue;
        };

        let Some(below) = &mut below[next] else {
            continue;
        };

        for number in 0..layer.areas.len() {
            if layer.areas[number].part != BranchPart::Base {
                continue;
            }

            for (hole_number, hole) in layer.areas[number].region.holes.clone().iter().enumerate() {
                let own = known.get(&(index, number, hole_number)).copied();

                for (other, area) in below.areas.iter_mut().enumerate() {
                    let region = &mut area.region;

                    let nearest = if region.outline.contains(hole.points[0]) {
                        look_for_sides(hole, region, settings)?
                    } else {
                        Nearest::Touches
                    };

                    let (step, far, by, left) = if let Nearest::Apart { on_hole, on_region, far } = nearest {
                        let step = settings.with_scaled_length(minus(on_region, on_hole), width / 2.0);

                        (step, far, -width / 4.0, MOST)
                    } else if let Some(Hole { left, step, far }) = own
                        && left > 0
                        && region.outline.contains(far)
                    {
                        (step, plus(far, plus(step, step)), width / 2.0, left - 1)
                    } else {
                        continue;
                    };

                    let moved = Polygon::new(hole.points.iter().map(|&point| plus(point, step)).collect());

                    if let Some(hole) = offset_polygon(&moved, by as f32, Corner::Square)?.into_iter().next() {
                        known.insert((next, other, region.holes.len()), Hole { left, step, far });
                        region.holes.push(hole);
                    }

                    break;
                }

                fill_with_roof(layer, hole, &obstacles.collision(0.0, levels[index].layer)?.regions)?;
            }
        }
    }

    Ok(())
}

/// Where a hole is closest to the sides of a region.
enum Nearest {
    Touches,

    /// The closest points, and the one of the hole that is furthest away.
    Apart {
        on_hole: Point,
        on_region: Point,
        far: Point,
    },
}

/// As OrcaSlicer, this doesn't tell how far apart they are if none of the sides is in the hole.
fn look_for_sides(hole: &Polygon, region: &Region, settings: &Settings) -> Result<Nearest, ToolpathError> {
    /// In mm².
    const CLOSE: f32 = 0.01;

    let sides: Vec<Vec<Point>> = region
        .polygons()
        .map(|polygon| polygon.points.iter().chain(polygon.points.first()).copied().collect())
        .collect();

    let inside = cut_paths(Operation::Intersection, sides.iter().map(Vec::as_slice), [hole])?;
    let (mut on_hole, mut on_region, mut far) = (Point::default(), Point::default(), Point::default());

    if inside.is_empty() {
        return Ok(Nearest::Apart { on_hole, on_region, far });
    }

    let (mut least, mut most) = (f32::MAX, 0.0f32);

    for &point in &hole.points {
        for side in region.polygons() {
            let mut closest = (f64::MAX, Point::default());

            for &corner in &side.points {
                let distance = point.distance_squared(corner);

                if distance < closest.0 {
                    closest = (distance, corner);
                }
            }

            let distance = settings.length_squared(minus(closest.1, point));

            if distance < f64::from(least) {
                (least, on_hole, on_region) = (distance as f32, point, closest.1);
            }

            if distance > f64::from(most) {
                (most, far) = (distance as f32, point);
            }

            if distance < f64::from(CLOSE) {
                return Ok(Nearest::Touches);
            }
        }
    }

    Ok(Nearest::Apart { on_hole, on_region, far })
}

/// The lowest dense layer may be inside of a hole. Then it gets as wide as that.
fn fill_with_roof(layer: &mut BranchLayer, hole: &Polygon, model: &[Region]) -> Result<(), ToolpathError> {
    let is_inside = |region: &Region| region.outline.points.iter().all(|&point| hole.contains(point));
    let mut areas = layer.areas.iter();

    let Some(number) = areas.position(|area| area.part == BranchPart::LowestRoof && is_inside(&area.region)) else {
        return Ok(());
    };

    let roofs = layer.areas.iter().filter(|area| area.part == BranchPart::Roof);
    let roofs: Vec<Region> = roofs.map(|area| area.region.clone()).collect();
    let region = &mut layer.areas[number].region;
    let mut filled = hole.clone();

    if filled.is_counter_clockwise() != region.outline.is_counter_clockwise() {
        filled.points.reverse();
    }

    let whole = clip(Operation::Union, [&region.outline, &filled], [], FillRule::NonZero)?;

    if let Some(outline) = whole.into_iter().next() {
        region.outline = outline;
    }

    let left = subtract_regions(&subtract_regions(std::slice::from_ref(region), model)?, &roofs)?;

    if let Some(left) = left.into_iter().next() {
        *region = left;
    }

    Ok(())
}
