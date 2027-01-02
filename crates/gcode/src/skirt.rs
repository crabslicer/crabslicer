// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Print.cpp (_make_skirt), GCode.cpp (find_start_point) and Geometry/ConvexHull.cpp.

//! Lines around the print that get the filament to flow.

use std::f64::consts::PI;

use crabslicer_clipper::{ClipError, Corner, offset_polygon, simplify_to_polygons};
use crabslicer_geometry::{Point, Polygon, Region, Scale, math, path_length};
use crabslicer_toolpaths::Flow;

use crate::export::Solid;
use crate::params::GcodeParams;

/// How far round corners may be off, and points left out, in millimetres.
const ROUNDNESS: f64 = 0.1;
const TOLERANCE: f64 = 0.05;

/// No skirt goes around more often than this, however much filament it should use.
const MOST_LOOPS: usize = 10_000;

#[derive(Debug, Default)]
pub struct SkirtLines {
    /// From the outermost in. Each starts and ends in the same point.
    pub loops: Vec<Vec<Point>>,

    /// Around all of them, or nothing without any.
    pub outline: Vec<Point>,
}

/// `brims` are the corners of those, which it goes around too.
pub fn make_skirt(
    solids: &[Solid],
    brims: impl IntoIterator<Item = Point>,
    flow: &Flow,
    params: &GcodeParams,
    scale: Scale,
) -> Result<SkirtLines, ClipError> {
    let skirt = &params.skirt;

    if skirt.loops == 0 || skirt.height == 0 {
        return Ok(SkirtLines::default());
    }

    let count = skirt.height as usize;
    let tops = solids.iter().filter_map(|solid| solid.heights.tops().iter().take(count).next_back());
    let top = tops.copied().fold(0.0, f64::max);

    let corners = solids.iter().flat_map(|solid| {
        // Of objects with thinner layers, these are more.
        let layers = solid.heights.tops().partition_point(|&own| own <= top);

        solid.corners(layers, params.position)
    });

    let of_supports = solids.iter().flat_map(|solid| solid.support_corners(top, params.position));
    let hull = convex_hull(corners.chain(of_supports).chain(brims).collect());

    if hull.points.len() < 3 {
        return Ok(SkirtLines::default());
    }

    let filament = &params.filament;
    let filament_area = filament.diameter * filament.diameter * PI / 4.0;
    let filament_for_length = f64::from(flow.area() as f32) * (filament.flow_ratio / filament_area);
    let spacing = flow.spacing();
    let mut distance = scale.scaled(skirt.distance - f64::from(spacing) / 2.0) as f32;
    let mut used = 0.0;
    let mut loops = Vec::new();

    while loops.len() < skirt.loops as usize || used < skirt.least_filament && loops.len() < MOST_LOOPS {
        distance += scale.scaled(spacing.into()) as f32;

        let corner = Corner::Round((scale.scaled(ROUNDNESS) as f32).into());
        let grown = offset_polygon(&hull, distance, corner)?;

        let Some(outline) = grown.into_iter().next() else {
            break;
        };

        let Some(outline) =
            simplify_to_polygons(&Region::new(outline, Vec::new()), scale.scaled(TOLERANCE))?.into_iter().next()
        else {
            break;
        };

        let points: Vec<Point> = outline.points.iter().chain(outline.points.first()).copied().collect();
        used += path_length(&points) * scale.mm_per_unit() * filament_for_length;
        loops.push(points);
    }

    loops.reverse();

    let half = 0.5 * scale.scaled(spacing.into()) as f32;
    let corner = Corner::Round((scale.scaled(ROUNDNESS) as f32).into());
    let outline = offset_polygon(&hull, distance + half, corner)?;

    Ok(SkirtLines { loops, outline: outline.into_iter().flat_map(|outline| outline.points).collect() })
}

/// The corner of the smallest polygon without dents around the points, counter-clockwise (Andrew's monotone chain).
pub fn convex_hull(mut points: Vec<Point>) -> Polygon {
    points.sort_unstable_by_key(|point| (point.x, point.y));
    points.dedup();

    if points.len() < 3 {
        return Polygon::new(Vec::new());
    }

    let mut hull: Vec<Point> = Vec::new();

    let add = |hull: &mut Vec<Point>, point: Point, fixed: usize| {
        while hull.len() > fixed && !turns_left(hull[hull.len() - 2], hull[hull.len() - 1], point) {
            hull.pop();
        }

        hull.push(point);
    };

    points.iter().for_each(|&point| add(&mut hull, point, 1));
    let lower = hull.len();
    points.iter().rev().skip(1).for_each(|&point| add(&mut hull, point, lower));
    hull.pop();

    Polygon::new(hull)
}

fn turns_left(a: Point, b: Point, c: Point) -> bool {
    let [dx1, dy1] = [b.x - a.x, b.y - a.y].map(i128::from);
    let [dx2, dy2] = [c.x - a.x, c.y - a.y].map(i128::from);

    dx1 * dy2 - dy1 * dx2 > 0
}

/// Where a circle around the loop is at `angle` degrees.
pub fn start_at(points: &[Point], angle: f64) -> Point {
    let (mut min, mut max) = (points[0], points[0]);

    for point in points {
        min = Point::new(min.x.min(point.x), min.y.min(point.y));
        max = Point::new(max.x.max(point.x), max.y.max(point.y));
    }

    let middle = |a: i64, b: i64| ((a + b) as f64 / 2.0).round() as i64;
    let center = Point::new(middle(min.x, max.x), middle(min.y, max.y));
    let radius = center.distance_squared(min).sqrt();
    let angle = f64::from(angle as f32) * PI / 180.0;
    let along = |center: i64, share: f64| (center as f64 + radius * share).round() as i64;

    Point::new(along(center.x, math::cos(angle)), along(center.y, math::sin(angle)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crabslicer_slicing::LayerHeights;

    fn points(places: &[(i64, i64)]) -> Vec<Point> {
        places.iter().map(|&(x, y)| Point::new(x, y)).collect()
    }

    #[test]
    fn hull_leaves_out_dents_and_points_on_its_sides() {
        let dented = points(&[(0, 0), (5, 0), (10, 0), (10, 10), (5, 5), (0, 10), (0, 0)]);

        assert_eq!(convex_hull(dented).points, points(&[(0, 0), (10, 0), (10, 10), (0, 10)]));
        assert!(convex_hull(points(&[(0, 0), (1, 1)])).points.is_empty());
    }

    #[test]
    fn goes_around_until_enough_filament_is_used() {
        let square = Polygon::new(points(&[(0, 0), (20, 0), (20, 20), (0, 20)]));
        let scale = Scale::STANDARD;
        let millimetres = |point: &Point| Point::new(point.x * 1_000_000, point.y * 1_000_000);
        let square = Region::new(Polygon::new(square.points.iter().map(millimetres).collect()), Vec::new());
        let layers = [vec![square]];
        let heights = LayerHeights::even(0.2, 0.2, 1);
        let flow = Flow::new(0.45, 0.2).unwrap();
        let mut params = GcodeParams::usual(0.4);

        let mut count = |loops, least_filament| {
            params.skirt.loops = loops;
            params.skirt.least_filament = least_filament;

            make_skirt(
                &[Solid {
                    layers: &layers,
                    heights: &heights,
                    model_height: 0.2,
                    has_lines_on_bed: true,
                    copies: &[Point::default()],
                    supports: &[],
                    ears: &[],
                    seams: None,
                    surface: None,
                    own: None,
                }],
                [],
                &flow,
                &params,
                scale,
            )
            .unwrap()
            .loops
            .len()
        };

        assert_eq!([count(0, 100.0), count(1, 0.0), count(3, 0.0)], [0, 1, 3]);
        // Each takes some 3 mm of filament.
        assert_eq!([count(1, 5.0), count(3, 5.0), count(1, 15.0)], [2, 3, 5]);
    }

    #[test]
    fn starts_at_an_angle() {
        let square = points(&[(-300, -400), (300, -400), (300, 400), (-300, 400)]);

        assert_eq!(start_at(&square, 0.0), Point::new(500, 0));
        assert_eq!(start_at(&square, 90.0), Point::new(0, 500));
    }
}
