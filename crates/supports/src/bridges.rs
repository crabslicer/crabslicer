// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: SupportMaterial.cpp (SupportMaterialInternal), Polyline.cpp and Line.cpp.

//! What of a layer is printed in the air.

use std::f64::consts::PI;

use crabslicer_clipper::{Corner, End, Operation, cut_paths, offset_polygon, widen_path};
use crabslicer_geometry::{Point, Polygon, Region, math};
use crabslicer_toolpaths::{FillKind, LoopKind, ToolpathError, WallKind, WallLoop, WallPath};

use crate::{EPSILON, Model, SupportParams, grow, polygons, subtract, subtract_safely, unite};

/// What a bridge is widened by at least, in millimetres.
const MARGIN: f64 = 0.001;

/// Whether any line of a layer is.
pub(crate) fn has_any(model: &Model, layer: usize) -> bool {
    let is_bridge = |path: &&WallPath| path.kind == WallKind::Overhang && !path.points.is_empty();
    let is_closed = |path: &WallPath| path.points.first() == path.points.last();
    let is_long = |path: &WallPath| path.points.len() >= if is_closed(path) { 3 } else { 2 };

    let mut loops = model.walls[layer].islands.iter().flatten().filter(|wall| wall.kind != LoopKind::Open);

    loops.any(|wall| wall.paths.iter().find(is_bridge).is_some_and(is_long))
        || (model.areas[layer].iter().any(|area| area.kind == FillKind::Bridge)
            && model.fills[layer].iter().any(|fill| matches!(fill.kind, FillKind::Bridge | FillKind::InternalBridge)))
}

/// Where the walls of a layer are, and as far around them.
pub(crate) fn around_walls(
    model: &Model,
    layer: usize,
    margin: f32,
    params: &SupportParams,
) -> Result<Vec<Polygon>, ToolpathError> {
    let loops = model.walls[layer].islands.iter().flatten().filter(|wall| wall.kind != LoopKind::Open);
    let mut result = Vec::new();

    for path in loops.flat_map(|wall| &wall.paths).filter(|path| path.kind == WallKind::Overhang) {
        let delta = 0.5 * params.scaled(path.flow.width().into()) + margin;

        match &path.points[..] {
            [first, points @ .., last] if first == last => {
                if points.is_empty() {
                    continue;
                }

                let mut polygon = Polygon::new(path.points[..path.points.len() - 1].to_vec());

                if polygon.area() < 0.0 {
                    polygon.points.reverse();
                }

                result.extend(offset_polygon(&polygon, delta, Corner::Square)?);
                let mut holes = offset_polygon(&polygon, -delta, Corner::Square)?;
                holes.iter_mut().for_each(|hole| hole.points.reverse());
                result.extend(holes);
            }
            points @ [_, _, ..] => result.extend(widen_path(points, delta, Corner::Square, End::Flat)?),
            _ => {}
        }
    }

    Ok(result)
}

/// The rest of `overhangs`, without what bridges from one part of the layer below to another.
pub(crate) fn without_bridges(
    overhangs: &[Polygon],
    model: &Model,
    layer: usize,
    params: &SupportParams,
) -> Result<Vec<Polygon>, ToolpathError> {
    let below = &model.layers[layer - 1];
    let grown = grow(&polygons(below), 0.5 * params.scaled(params.nozzle_diameter))?;
    let walls: Vec<Vec<Point>> = model.walls[layer].islands.iter().flatten().map(whole_path).collect();
    let in_air = cut_paths(Operation::Difference, walls.iter().map(Vec::as_slice), &grown)?;

    let thread = params.bridges.flow(params.nozzle_diameter as f32, params.inner_wall, params.has_thick_bridges)?;
    let width = thread.scaled_width(params.scale).max(thread.scaled_spacing(params.scale));
    let half = (0.5 * width as f64) as f32 + params.scaled(MARGIN);
    let reach = f64::from(params.outer_wall.scaled_width(params.scale) as f32);
    let is_held = |point: &Point| below.iter().any(|region| region.contains(*point));

    let mut bridges = Vec::new();

    for path in in_air.into_iter().filter(|path| is_straight(path)) {
        let last = path.len() - 1;
        let (start, end) = (beyond(path[1], path[0], reach), beyond(path[last - 1], path[last], reach));

        if is_held(&start) && is_held(&end) {
            let longer: Vec<Point> = [start].into_iter().chain(path).chain([end]).collect();

            bridges.extend(widen_path(&longer, half, Corner::Square, End::Flat)?);
        }
    }

    let mut bridges = unite(&bridges)?;
    let areas = model.areas[layer].iter().filter(|area| area.kind == FillKind::Bridge);
    let areas = areas.filter(|area| area.bridge_angle.is_some_and(|angle| angle >= 0.0));
    bridges.extend(areas.flat_map(|area| area.region.polygons()).cloned());

    // OrcaSlicer leaves out the ends that nothing holds, but no longer finds any.
    let bridges = subtract(&bridges, &[])?;

    Ok(subtract_safely(overhangs, &bridges)?)
}

/// From end to end. That of a loop ends where it starts.
fn whole_path(wall: &WallLoop) -> Vec<Point> {
    let first = wall.paths.first().and_then(|path| path.points.first()).copied();
    let rest = wall.paths.iter().flat_map(|path| path.points.iter().skip(1)).copied();

    first.into_iter().chain(rest).collect()
}

/// Whether every part of a path goes the same way as all of it.
fn is_straight(path: &[Point]) -> bool {
    let [first, .., last] = path else {
        return false;
    };

    let whole = direction(*first, *last);

    path.windows(2).all(|pair| {
        let difference = (direction(pair[0], pair[1]) - whole).abs();

        difference < EPSILON || (difference - PI).abs() < EPSILON
    })
}

/// In radians, where a line and its reverse have the same.
fn direction(from: Point, to: Point) -> f64 {
    let angle = math::atan2((to.y - from.y) as f64, (to.x - from.x) as f64);

    if (angle - PI).abs() < EPSILON {
        0.0
    } else if angle < 0.0 {
        angle + PI
    } else {
        angle
    }
}

/// The point that far beyond `to`, seen from `from`.
fn beyond(from: Point, to: Point, distance: f64) -> Point {
    let (x, y) = ((to.x - from.x) as f64, (to.y - from.y) as f64);
    let length = (x * x + y * y).sqrt();

    if length == 0.0 {
        return to;
    }

    Point::new(to.x + (x / length * distance) as i64, to.y + (y / length * distance) as i64)
}

/// Where the areas printed in the air are, and as far around them.
pub(crate) fn around_areas(model: &Model, layer: usize, margin: f32) -> Result<Vec<Polygon>, ToolpathError> {
    let areas = model.areas[layer].iter().filter(|area| area.kind == FillKind::Bridge);
    let areas: Vec<Region> = areas.map(|area| area.region.clone()).collect();

    Ok(crabslicer_clipper::offset(&areas, margin, Corner::Square)?)
}
