// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.4.2: ClipperUtils.cpp and ExPolygon.cpp's simplify().

//! Unites, intersects, subtracts and offsets polygons, with whole-number coordinates.
//!
//! Functions that give [`Region`]s know which hole belongs to which outline; those that give [`Polygon`]s do not, and
//! are faster. [`Clipper`] is underneath, for what these do not cover.

mod engine;
mod offset;

use crabslicer_geometry::{Bounds, Point, Polygon, Region};

use engine::{Sweep, Width};

pub use engine::{ClipError, Clipper, FillRule, Node, Operation, Role, Spot, Tree};
pub use offset::{Corner, End};

type Paths = Vec<Vec<Point>>;

fn slices<'a>(polygons: impl IntoIterator<Item = &'a Polygon>) -> impl Iterator<Item = &'a [Point]> {
    polygons.into_iter().map(|polygon| polygon.points.as_slice())
}

fn to_polygons(paths: Paths) -> Vec<Polygon> {
    paths.into_iter().map(Polygon::new).collect()
}

fn unite_to_tree(paths: &Paths, rule: FillRule) -> Result<Tree, ClipError> {
    let mut clipper = Clipper::new();
    clipper.add(paths.iter().map(Vec::as_slice), Role::Subject);
    clipper.execute_tree(Operation::Union, rule)
}

/// An outline, its holes, and then the islands in those as regions of their own.
fn to_regions(mut tree: Tree) -> Vec<Region> {
    let mut regions = Vec::new();
    let mut pending: Vec<usize> = tree.roots.iter().rev().copied().collect();

    while let Some(outline) = pending.pop() {
        let holes = std::mem::take(&mut tree.nodes[outline].children);
        let mut take = |node: usize| Polygon::new(std::mem::take(&mut tree.nodes[node].points));
        regions.push(Region::new(take(outline), holes.iter().map(|&hole| take(hole)).collect()));

        for &hole in holes.iter().rev() {
            pending.extend(tree.nodes[hole].children.iter().rev());
        }
    }

    regions
}

/// Combines `subject` with `clip`, giving outlines counter-clockwise and holes clockwise.
pub fn clip<'a>(
    operation: Operation,
    subject: impl IntoIterator<Item = &'a Polygon>,
    clip: impl IntoIterator<Item = &'a Polygon>,
    rule: FillRule,
) -> Result<Vec<Polygon>, ClipError> {
    let mut clipper = Clipper::new();
    clipper.add(slices(subject), Role::Subject);
    clipper.add(slices(clip), Role::Clip);

    Ok(to_polygons(clipper.execute(operation, rule)?))
}

/// As [`clip`], but tells which hole is in which outline.
pub fn clip_to_regions<'a>(
    operation: Operation,
    subject: impl IntoIterator<Item = &'a Polygon>,
    clip: impl IntoIterator<Item = &'a Polygon>,
    rule: FillRule,
) -> Result<Vec<Region>, ClipError> {
    let mut clipper = Clipper::new();
    clipper.add(slices(subject), Role::Subject);
    clipper.add(slices(clip), Role::Clip);

    // Finding what lies in what is very slow while edges still overlap, so that waits for a second pass.
    let paths = clipper.execute(operation, rule)?;

    Ok(to_regions(unite_to_tree(&paths, rule)?))
}

/// The solid areas that `polygons` make up.
pub fn unite<'a>(polygons: impl IntoIterator<Item = &'a Polygon>, rule: FillRule) -> Result<Vec<Region>, ClipError> {
    clip_to_regions(Operation::Union, polygons, [], rule)
}

/// Every node before those in it.
fn in_order<P>(mut tree: Tree<P>) -> Vec<Vec<P>> {
    let mut result = Vec::new();
    let mut pending: Vec<usize> = tree.roots.iter().rev().copied().collect();

    while let Some(node) = pending.pop() {
        result.push(std::mem::take(&mut tree.nodes[node].points));
        pending.extend(tree.nodes[node].children.iter().rev());
    }

    result
}

/// The parts of open paths inside `clip` (`Intersection`) or outside it (`Difference`). A part may run either way.
pub fn cut_paths<'a, 'b>(
    operation: Operation,
    paths: impl IntoIterator<Item = &'a [Point]>,
    clip: impl IntoIterator<Item = &'b Polygon>,
) -> Result<Vec<Vec<Point>>, ClipError> {
    let mut clipper = Clipper::new();
    clipper.add_open(paths);
    clipper.add(slices(clip), Role::Clip);

    Ok(in_order(clipper.execute_tree(operation, FillRule::NonZero)?))
}

/// Parts of paths whose points tell where they are from.
#[derive(Clone, Debug, Default)]
pub struct Traced {
    /// A point has the mark of its path or polygon. One where two of those cross has a mark below zero.
    pub paths: Vec<Vec<Spot<i64>>>,
    crossings: Vec<(i64, i64)>,
}

impl Traced {
    /// The marks of the two that cross at a point, the smaller one first.
    pub fn crossing(&self, point: Spot<i64>) -> Option<(i64, i64)> {
        self.crossings.get(usize::try_from(-1 - point.mark).ok()?).copied()
    }
}

/// The parts of open paths inside polygons, each with a mark of one or more.
pub fn trace_inside<'a, 'b>(
    paths: impl IntoIterator<Item = (&'a [Point], i64)>,
    clip: impl IntoIterator<Item = (&'b Polygon, i64)>,
) -> Result<Traced, ClipError> {
    let mut clipper = Sweep::new();
    clip.into_iter().for_each(|(polygon, mark)| clipper.add_path(&polygon.points, mark, Role::Clip, true));
    paths.into_iter().for_each(|(path, mark)| clipper.add_path(path, mark, Role::Subject, false));

    let (tree, crossings) = clipper.execute_marked(Operation::Intersection, FillRule::NonZero)?;

    Ok(Traced { paths: in_order(tree), crossings })
}

/// The parts of one open path inside `clip` or outside it, with how wide it is at each point.
pub fn cut_wide_path<'a>(
    operation: Operation,
    path: &[Point],
    widths: &[i64],
    clip: impl IntoIterator<Item = &'a Polygon>,
) -> Result<Vec<Vec<(Point, i64)>>, ClipError> {
    let mut clipper = Sweep::new();
    clipper.add_marked(path, |index| Width(widths[index]), Role::Subject, false);
    clip.into_iter().for_each(|polygon| clipper.add_path(&polygon.points, Width(0), Role::Clip, true));

    let (tree, _) = clipper.execute_marked(operation, FillRule::NonZero)?;
    let parts = in_order(tree).into_iter().map(|part| {
        let with_width = |spot: Spot<Width>| {
            let point = Point::from(spot);
            // A corner of what cuts it has no width.
            let width = if spot.mark.0 == 0 && path.len() > 2 { width_at(point, path, widths) } else { spot.mark.0 };
            (point, width)
        };
        part.into_iter().map(with_width).collect()
    });

    Ok(parts.collect())
}

/// How wide a path is where it is closest to `point`.
fn width_at(point: Point, path: &[Point], widths: &[i64]) -> i64 {
    let distance = |a: Point, b: Point| a.distance_squared(b);
    let mut closest = (f64::MAX, Point::default(), 0);

    for (index, side) in path.windows(2).enumerate() {
        let place = closest_on(point, side[0], side[1]);
        let away = distance(place, point);

        if away < closest.0 {
            closest = (away, place, index);
        }
    }

    let (_, place, index) = closest;
    let share = distance(place, path[index]).sqrt() / distance(path[index + 1], path[index]).sqrt();

    (widths[index] as f64 + share * (widths[index + 1] - widths[index]) as f64) as i64
}

fn closest_on(point: Point, a: Point, b: Point) -> Point {
    if a == b {
        return a;
    }

    let (ax, ay, bx, by) = (a.x as f64, a.y as f64, b.x as f64, b.y as f64);
    let (x, y) = (bx - ax, by - ay);
    let share = ((bx - point.x as f64) * x + (by - point.y as f64) * y) / (x * x + y * y);

    if (0.0..=1.0).contains(&share) {
        let between = |a: f64, b: f64| (share * a + (1.0 - share) * b) as i64;
        Point::new(between(ax, bx), between(ay, by))
    } else if a.distance_squared(point) < b.distance_squared(point) {
        a
    } else {
        b
    }
}

/// As [`cut_paths`], for closed contours: a part that runs through a contour's first point is one part, not two.
pub fn cut_contours<'a>(
    operation: Operation,
    contours: impl IntoIterator<Item = &'a Polygon>,
    clip: impl IntoIterator<Item = &'a Polygon>,
) -> Result<Vec<Vec<Point>>, ClipError> {
    let closed: Paths = slices(contours).map(|points| points.iter().chain(points.first()).copied().collect()).collect();
    let mut parts = cut_paths(operation, closed.iter().map(Vec::as_slice), clip)?;
    let mut index = 0;

    while index < parts.len() {
        let mut other = index + 1;

        while other < parts.len() {
            let ends = |part: &Vec<Point>| (part.first().copied(), part.last().copied());
            let ((first, last), (other_first, other_last)) = (ends(&parts[index]), ends(&parts[other]));

            // A part may run either way.
            let (is_after, is_reversed) = if last == other_first {
                (true, false)
            } else if first == other_last {
                (false, false)
            } else if first == other_first {
                (false, true)
            } else if last == other_last {
                (true, true)
            } else {
                other += 1;
                continue;
            };

            let mut part = parts.remove(other);

            if is_reversed {
                part.reverse();
            }

            if is_after {
                parts[index].extend(part.into_iter().skip(1));
            } else {
                part.pop();
                part.append(&mut parts[index]);
                parts[index] = part;
            }
        }

        index += 1;
    }

    Ok(parts)
}

/// Leaves out points that cannot matter for what lies inside `bounds`, so that cutting something small by something
/// large is quick. The contours change shape outside `bounds`.
pub fn trim_to_bounds<'a>(polygons: impl IntoIterator<Item = &'a Polygon>, bounds: Bounds) -> Vec<Polygon> {
    let Bounds { min, max } = bounds;
    let sides = |point: Point| {
        [point.x < min.x, point.x > max.x, point.y < min.y, point.y > max.y]
            .into_iter()
            .fold(0u8, |sides, is_outside| sides << 1 | u8::from(is_outside))
    };

    let trim = |polygon: &Polygon| {
        let points = &polygon.points;
        let &[_, _, .., last] = &points[..] else {
            return Polygon::default();
        };

        let mut kept = Vec::new();
        // The side of the last point that was kept.
        let mut before = sides(last);

        for pair in points.windows(2) {
            let here = sides(pair[0]);

            // Left out are points on the same side as both their neighbours.
            if before & here & sides(pair[1]) == 0 {
                kept.push(pair[0]);
                before = here;
            }
        }

        if let Some(&next) = kept.first()
            && before & sides(last) & sides(next) == 0
        {
            kept.push(last);
        }

        Polygon::new(kept)
    };

    polygons.into_iter().map(trim).filter(|polygon| !polygon.points.is_empty()).collect()
}

/// Adds the offset of one region to `result`, and gives whether anything was left of it.
fn offset_region(region: &Region, delta: f32, corner: Corner, result: &mut Paths) -> Result<bool, ClipError> {
    let delta = f64::from(delta);
    let mut outlines = offset::offset_contour(&region.outline.points, delta, corner)?;

    if outlines.is_empty() {
        return Ok(false);
    }

    let mut holes = Paths::new();

    for hole in &region.holes {
        holes.append(&mut offset::offset_contour(&hole.points, -delta, corner)?);
    }

    if delta < 0.0 && !holes.is_empty() {
        // A hole that grew may reach beyond the outline.
        let mut clipper = Clipper::new();
        clipper.add(outlines.iter().map(Vec::as_slice), Role::Subject);
        clipper.add(holes.iter().map(Vec::as_slice), Role::Clip);
        outlines = clipper.execute(Operation::Difference, FillRule::NonZero)?;

        if outlines.is_empty() {
            return Ok(false);
        }

        holes.clear();
    }

    holes.iter_mut().for_each(|hole| hole.reverse());
    result.append(&mut outlines);
    result.append(&mut holes);

    Ok(true)
}

/// Offsets each region by itself, and counts those with something left.
fn offset_each(regions: &[Region], delta: f32, corner: Corner) -> Result<(Paths, usize), ClipError> {
    let mut result = Paths::new();
    let mut count = 0;

    for region in regions {
        count += usize::from(offset_region(region, delta, corner, &mut result)?);
    }

    Ok((result, count))
}

fn offset_paths(regions: &[Region], delta: f32, corner: Corner) -> Result<Paths, ClipError> {
    let (paths, count) = offset_each(regions, delta, corner)?;

    // Only regions that grew can have met.
    if count < 2 || delta <= 0.0 {
        return Ok(paths);
    }

    let mut clipper = Clipper::new();
    clipper.add(paths.iter().map(Vec::as_slice), Role::Subject);
    clipper.execute(Operation::Union, FillRule::NonZero)
}

/// Grows (or shrinks, when `delta` is negative) regions that do not overlap.
pub fn offset(regions: &[Region], delta: f32, corner: Corner) -> Result<Vec<Polygon>, ClipError> {
    Ok(to_polygons(offset_paths(regions, delta, corner)?))
}

/// As [`offset`], but tells which hole is in which outline.
pub fn offset_to_regions(regions: &[Region], delta: f32, corner: Corner) -> Result<Vec<Region>, ClipError> {
    let (paths, _) = offset_each(regions, delta, corner)?;

    Ok(to_regions(unite_to_tree(&paths, FillRule::NonZero)?))
}

/// As [`offset_to_regions`], for one region. Where the result overlaps itself, it is left empty.
pub fn offset_one_to_regions(region: &Region, delta: f32, corner: Corner) -> Result<Vec<Region>, ClipError> {
    let mut paths = Paths::new();
    offset_region(region, delta, corner, &mut paths)?;

    Ok(to_regions(unite_to_tree(&paths, FillRule::EvenOdd)?))
}

/// Offsets every contour by itself, holes the other way, and leaves the results as they are, overlaps and all.
pub fn offset_contours<'a>(
    polygons: impl IntoIterator<Item = &'a Polygon>,
    delta: f32,
    corner: Corner,
) -> Result<Vec<Polygon>, ClipError> {
    let paths = slices(polygons).map(<[Point]>::to_vec).collect::<Paths>();

    Ok(to_polygons(offset::offset_each(&paths, delta, corner)?))
}

/// Offsets one contour, taken as solid whichever way it runs. The results run counter-clockwise.
pub fn offset_outline(polygon: &Polygon, delta: f32, corner: Corner) -> Result<Vec<Polygon>, ClipError> {
    Ok(to_polygons(offset::offset_contour(&polygon.points, delta.into(), corner)?))
}

/// Gives an open path a width of twice `delta`. With round ends, one that ends where it starts becomes a ring.
pub fn widen_path(path: &[Point], delta: f32, corner: Corner, end: End) -> Result<Vec<Polygon>, ClipError> {
    Ok(to_polygons(offset::offset_path(path, delta.into(), corner, end)?))
}

/// Offsets every contour by itself, holes the other way, and unites the results.
pub fn offset_polygons<'a>(
    polygons: impl IntoIterator<Item = &'a Polygon>,
    delta: f32,
    corner: Corner,
) -> Result<Vec<Polygon>, ClipError> {
    let paths = slices(polygons).map(<[Point]>::to_vec).collect::<Paths>();

    Ok(to_polygons(offset::offset_united(&paths, delta, corner)?))
}

/// As [`offset_polygons`], but tells which hole is in which outline.
pub fn offset_polygons_to_regions<'a>(
    polygons: impl IntoIterator<Item = &'a Polygon>,
    delta: f32,
    corner: Corner,
) -> Result<Vec<Region>, ClipError> {
    let paths = slices(polygons).map(<[Point]>::to_vec).collect::<Paths>();

    Ok(to_regions(offset::offset_tree(&paths, delta, corner)?))
}

/// Offsets twice. Out and then in closes narrow gaps; in and then out removes narrow parts.
pub fn offset_twice(regions: &[Region], first: f32, second: f32, corner: Corner) -> Result<Vec<Region>, ClipError> {
    let paths = offset_paths(regions, first, corner)?;

    Ok(to_regions(offset::offset_tree(&paths, second, corner)?))
}

/// Leaves out points within `tolerance` of the contours without them, and mends what then crosses itself.
pub fn simplify(region: &Region, tolerance: f64) -> Result<Vec<Region>, ClipError> {
    unite(&simplify_to_polygons(region, tolerance)?, FillRule::NonZero)
}

/// As [`simplify`], but does not tell which hole is in which outline.
pub fn simplify_to_polygons(region: &Region, tolerance: f64) -> Result<Vec<Polygon>, ClipError> {
    let simple: Vec<Polygon> = region.polygons().map(|polygon| polygon.simplified(tolerance)).collect();

    let mut clipper = Clipper::new().strictly_simple();
    clipper.add(slices(&simple), Role::Subject);

    Ok(to_polygons(clipper.execute(Operation::Union, FillRule::NonZero)?))
}
