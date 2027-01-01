// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: ClipperUtils.cpp, ClipperZUtils.cpp and ExPolygon.cpp's simplify().

//! Unites, intersects, subtracts and offsets polygons, with whole-number coordinates.
//!
//! Functions that give [`Region`]s know which hole belongs to which outline; those that give [`Polygon`]s do not, and
//! are faster. [`Clipper`] is underneath, for what these do not cover.

mod engine;
mod offset;
mod ring;

use crabslicer_geometry::{Bounds, Point, Polygon, Region};

use engine::{Sweep, Width};
use ring::Rectangle;

pub use engine::{ClipError, Clipper, FillRule, Node, Operation, Role, Spot, Tree};
pub use offset::{Corner, End};

type Paths = Vec<Vec<Point>>;

/// Rounding may put a ring this far outside the one it is in.
const SLACK: i64 = 100;

fn slices<'a>(polygons: impl IntoIterator<Item = &'a Polygon>) -> impl Iterator<Item = &'a [Point]> {
    polygons.into_iter().map(|polygon| polygon.points.as_slice())
}

fn to_polygons(paths: Paths) -> Vec<Polygon> {
    paths.into_iter().map(Polygon::new).collect()
}

/// An outline, its holes, and then the islands in those as regions of their own.
///
/// A ring may be at the wrong level of the tree. So the way it runs decides what it is: clockwise ones are holes, and
/// those that are not in an outline are given to the one around them afterwards.
fn to_regions(mut tree: Tree) -> Vec<Region> {
    let mut regions: Vec<Region> = Vec::new();
    let mut stray_holes = Vec::new();
    // With each ring, the region whose outline it is in.
    let mut pending: Vec<(usize, Option<usize>)> = tree.roots.iter().rev().map(|&root| (root, None)).collect();

    while let Some((node, parent)) = pending.pop() {
        let Node { points, children } = std::mem::take(&mut tree.nodes[node]);
        let area = ring::area(&points);
        let polygon = Polygon::new(points);
        let mut inside = None;

        match parent {
            Some(parent) if area <= 0.0 => regions[parent].holes.push(polygon),
            None if area < 0.0 => stray_holes.push((polygon, -area)),
            _ => {
                inside = Some(regions.len());
                regions.push(Region::new(polygon, Vec::new()));
            }
        }

        pending.extend(children.iter().rev().map(|&child| (child, inside)));
    }

    if !stray_holes.is_empty() {
        attach_holes(&mut regions, stray_holes);
    }

    regions
}

/// Gives each hole to the smallest outline around it. One with nothing around it becomes a region as it is.
fn attach_holes(regions: &mut Vec<Region>, holes: Vec<(Polygon, f64)>) {
    let mut outlines: Vec<(usize, Rectangle, f64)> = regions
        .iter()
        .enumerate()
        .map(|(index, Region { outline, .. })| (index, Rectangle::of(&outline.points).grown(SLACK), outline.area()))
        .collect();

    outlines.sort_by(|a, b| a.2.total_cmp(&b.2));

    for (hole, area) in holes {
        let bounds = Rectangle::of(&hole.points);

        let around = outlines.iter().find(|&&(index, outline_bounds, outline_area)| {
            outline_area > area && outline_bounds.contains(bounds) && ring::encloses(&regions[index].outline, &hole)
        });

        match around {
            Some(&(index, ..)) => regions[index].holes.push(hole),
            None => regions.push(Region::new(hole, Vec::new())),
        }
    }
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

    Ok(to_regions(clipper.execute_tree(operation, rule)?))
}

/// The solid areas that `polygons` make up.
pub fn unite<'a>(polygons: impl IntoIterator<Item = &'a Polygon>, rule: FillRule) -> Result<Vec<Region>, ClipError> {
    clip_to_regions(Operation::Union, polygons, [], rule)
}

/// The rings that separate what is in an odd number of `polygons` from what is not, each under the one around it.
///
/// Unlike in [`Clipper::execute_tree`], no ring is beside the one it lies in.
pub fn nest<'a>(polygons: impl IntoIterator<Item = &'a Polygon>) -> Result<Tree, ClipError> {
    let mut clipper = Clipper::new();
    clipper.add(slices(polygons), Role::Subject);
    let mut tree = clipper.execute_tree(Operation::Union, FillRule::EvenOdd)?;

    let areas: Vec<f64> = tree.nodes.iter().map(|node| ring::area(&node.points)).collect();
    let roots = std::mem::take(&mut tree.roots);
    tree.roots = put_under(&mut tree, &areas, roots, false);

    // With whether the rings in it are holes.
    let mut pending: Vec<(usize, bool)> = tree.roots.iter().map(|&root| (root, areas[root] > 0.0)).collect();

    while let Some((node, are_holes)) = pending.pop() {
        let children = std::mem::take(&mut tree.nodes[node].children);
        let children = put_under(&mut tree, &areas, children, are_holes);
        pending.extend(children.iter().map(|&child| (child, areas[child] > 0.0)));
        tree.nodes[node].children = children;
    }

    Ok(tree)
}

/// Takes rings that are beside each other. Those that run the wrong way for that go under the smallest one around them.
/// Gives those that stay.
fn put_under(tree: &mut Tree, areas: &[f64], level: Vec<usize>, are_holes: bool) -> Vec<usize> {
    let (mut fitting, misplaced): (Vec<usize>, Vec<usize>) =
        level.iter().partition(|&&node| (areas[node] < 0.0) == are_holes);

    if misplaced.is_empty() {
        return level;
    }

    fitting.sort_by(|&a, &b| areas[a].abs().total_cmp(&areas[b].abs()));
    let mut moved = Vec::new();

    for node in misplaced {
        let inner = Polygon::new(tree.nodes[node].points.clone());
        let bounds = Rectangle::of(&inner.points);

        let around = fitting.iter().copied().find(|&outer| {
            let points = &tree.nodes[outer].points;

            areas[outer].abs() > areas[node].abs()
                && Rectangle::of(points).grown(SLACK).contains(bounds)
                && ring::encloses(&Polygon::new(points.clone()), &inner)
        });

        if let Some(outer) = around {
            tree.nodes[outer].children.push(node);
            moved.push(node);
        }
    }

    level.into_iter().filter(|node| !moved.contains(node)).collect()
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

    Ok(clipper.execute_all(operation, FillRule::NonZero)?.1)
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

    let ((_, paths), crossings) = clipper.execute_marked(Operation::Intersection, FillRule::NonZero)?;

    Ok(Traced { paths, crossings })
}

/// What is left of closed contours without others, as the marks of their points tell. A point where two of them cross has
/// a mark below zero.
pub fn subtract_traced(
    contours: &[(Polygon, i64)],
    others: &[(Polygon, i64)],
) -> Result<Vec<Vec<Spot<i64>>>, ClipError> {
    let mut clipper = Sweep::new();

    for (role, polygons) in [(Role::Subject, contours), (Role::Clip, others)] {
        polygons.iter().for_each(|(polygon, mark)| clipper.add_path(&polygon.points, *mark, role, true));
    }

    let ((paths, _), _) = clipper.execute_marked(Operation::Difference, FillRule::NonZero)?;

    Ok(paths)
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

    let ((_, parts), _) = clipper.execute_marked(operation, FillRule::NonZero)?;

    let parts = parts.into_iter().map(|part| {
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

/// As [`clip_to_regions`], but many regions are done a few at a time, each with the part of `clip` that is near. That
/// is much quicker, and the result is in another order. `clip` is moved outwards by `growth` first, and what is further
/// than `reach`, which must be more, does not count as near.
pub fn clip_by_piece(
    operation: Operation,
    subject: &[Region],
    clip: &[Polygon],
    growth: f32,
    reach: i64,
) -> Result<Vec<Region>, ClipError> {
    let clip_all = |subject: &[Region], clip: &[Polygon]| {
        let subject = subject.iter().flat_map(Region::polygons);

        if growth == 0.0 {
            return clip_to_regions(operation, subject, clip, FillRule::NonZero);
        }

        let clip = offset_polygons(clip, growth, Corner::default())?;

        clip_to_regions(operation, subject, &clip, FillRule::NonZero)
    };

    let pieces = pieces_of(subject);

    if pieces.len() <= 1 {
        return clip_all(subject, clip);
    }

    let mut result = Vec::new();

    for (bounds, members) in pieces {
        let bounds = bounds.grown(reach);
        let is_near = |polygon: &&Polygon| Bounds::of_polygons([*polygon]).is_some_and(|own| own.overlaps(bounds));
        let near = trim_to_bounds(clip.iter().filter(is_near), bounds);
        let members: Vec<Region> = members.into_iter().map(|index| subject[index].clone()).collect();

        result.append(&mut clip_all(&members, &near)?);
    }

    Ok(result)
}

/// Divides regions over a grid by where their middles are, with a few dozen in each cell.
fn pieces_of(regions: &[Region]) -> Vec<(Bounds, Vec<usize>)> {
    const IN_PIECE: f64 = 32.0;

    let side = (regions.len() as f64 / IN_PIECE).sqrt().clamp(1.0, 32.0) as i64;

    let bounds: Vec<Bounds> =
        regions.iter().map(|region| Bounds::of_polygons([&region.outline]).unwrap_or_default()).collect();

    let Some(all) = bounds.iter().copied().reduce(Bounds::merged).filter(|_| side > 1) else {
        return Vec::new();
    };

    let (width, height) = ((all.max.x - all.min.x) / side + 1, (all.max.y - all.min.y) / side + 1);
    let mut pieces: Vec<Option<(Bounds, Vec<usize>)>> = vec![None; (side * side) as usize];

    for (index, &own) in bounds.iter().enumerate() {
        let column = (((own.min.x + own.max.x) / 2 - all.min.x) / width).clamp(0, side - 1);
        let row = (((own.min.y + own.max.y) / 2 - all.min.y) / height).clamp(0, side - 1);
        let (bounds, members) = pieces[(row * side + column) as usize].get_or_insert((own, Vec::new()));

        *bounds = bounds.merged(own);
        members.push(index);
    }

    pieces.into_iter().flatten().collect()
}

/// Grows (or shrinks, when `delta` is negative) regions that do not overlap.
pub fn offset(regions: &[Region], delta: f32, corner: Corner) -> Result<Vec<Polygon>, ClipError> {
    Ok(to_polygons(offset::offset_regions(regions, delta, corner)?.paths()?))
}

/// As [`offset`], but tells which hole is in which outline.
pub fn offset_to_regions(regions: &[Region], delta: f32, corner: Corner) -> Result<Vec<Region>, ClipError> {
    Ok(to_regions(offset::offset_regions(regions, delta, corner)?.tree()?))
}

/// Offsets contours, holes the other way: a contour is a hole if it runs clockwise.
pub fn offset_polygons<'a>(
    polygons: impl IntoIterator<Item = &'a Polygon>,
    delta: f32,
    corner: Corner,
) -> Result<Vec<Polygon>, ClipError> {
    let paths: Vec<&[Point]> = slices(polygons).collect();

    Ok(to_polygons(offset::offset_contours(paths, delta, corner)?.paths()?))
}

/// As [`offset_polygons`], but tells which hole is in which outline.
pub fn offset_polygons_to_regions<'a>(
    polygons: impl IntoIterator<Item = &'a Polygon>,
    delta: f32,
    corner: Corner,
) -> Result<Vec<Region>, ClipError> {
    let paths: Vec<&[Point]> = slices(polygons).collect();

    Ok(to_regions(offset::offset_contours(paths, delta, corner)?.tree()?))
}

/// Offsets one contour. If it runs clockwise, it moves the other way, as a hole, and stays clockwise.
pub fn offset_polygon(polygon: &Polygon, delta: f32, corner: Corner) -> Result<Vec<Polygon>, ClipError> {
    Ok(to_polygons(offset::offset_contour(&polygon.points, delta, corner)?.paths()?))
}

/// Gives an open path a width of twice `delta`. With round ends, one that ends where it starts is a ring without any.
pub fn widen_path(path: &[Point], delta: f32, corner: Corner, end: End) -> Result<Vec<Polygon>, ClipError> {
    widen_paths([path], delta, corner, end)
}

/// As [`widen_path`], for several paths, whose areas become one where they overlap.
pub fn widen_paths<'a>(
    paths: impl IntoIterator<Item = &'a [Point]>,
    delta: f32,
    corner: Corner,
    end: End,
) -> Result<Vec<Polygon>, ClipError> {
    let paths: Vec<&[Point]> = paths.into_iter().collect();

    Ok(to_polygons(offset::offset_open(paths, delta, corner, end)?.paths()?))
}

/// Offsets twice. Out and then in closes narrow gaps; in and then out removes narrow parts.
pub fn offset_twice(regions: &[Region], first: f32, second: f32, corner: Corner) -> Result<Vec<Region>, ClipError> {
    let paths = offset::offset_regions(regions, first, corner)?.paths()?;

    Ok(to_regions(offset::offset_contours(paths.iter().map(Vec::as_slice), second, corner)?.tree()?))
}

/// As [`offset_twice`], for contours, where those that run clockwise are holes.
pub fn offset_polygons_twice<'a>(
    polygons: impl IntoIterator<Item = &'a Polygon>,
    first: f32,
    second: f32,
    corner: Corner,
) -> Result<Vec<Polygon>, ClipError> {
    offset_polygons(&offset_polygons(polygons, first, corner)?, second, corner)
}

/// Leaves out points within `tolerance` of the contours without them, and mends what then crosses itself.
pub fn simplify(region: &Region, tolerance: f64) -> Result<Vec<Region>, ClipError> {
    unite(&simplify_to_polygons(region, tolerance)?, FillRule::NonZero)
}

/// As [`simplify`], but does not tell which hole is in which outline.
pub fn simplify_to_polygons(region: &Region, tolerance: f64) -> Result<Vec<Polygon>, ClipError> {
    let simple: Vec<Polygon> = region.polygons().map(|polygon| polygon.simplified(tolerance)).collect();

    clip(Operation::Union, &simple, [], FillRule::NonZero)
}
