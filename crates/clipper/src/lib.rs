// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.4.2: ClipperUtils.cpp and ExPolygon.cpp's simplify().

//! Unites, intersects, subtracts and offsets polygons, with whole-number coordinates.
//!
//! Functions that give [`Region`]s know which hole belongs to which outline; those that give [`Polygon`]s do not, and
//! are faster. [`Clipper`] is underneath, for what these do not cover.

mod engine;
mod offset;

use crabslicer_geometry::{Point, Polygon, Region, simplify_path};

pub use engine::{Bounds, ClipError, Clipper, FillRule, Node, Operation, Role, Tree};
pub use offset::Corner;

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

/// The parts of open paths inside `clip` (`Intersection`) or outside it (`Difference`). A part may run either way.
pub fn cut_paths<'a>(
    operation: Operation,
    paths: impl IntoIterator<Item = &'a [Point]>,
    clip: impl IntoIterator<Item = &'a Polygon>,
) -> Result<Vec<Vec<Point>>, ClipError> {
    let mut clipper = Clipper::new();
    clipper.add_open(paths);
    clipper.add(slices(clip), Role::Clip);

    let mut tree = clipper.execute_tree(operation, FillRule::NonZero)?;
    let mut result = Vec::new();
    let mut pending: Vec<usize> = tree.roots.iter().rev().copied().collect();

    while let Some(node) = pending.pop() {
        result.push(std::mem::take(&mut tree.nodes[node].points));
        pending.extend(tree.nodes[node].children.iter().rev());
    }

    Ok(result)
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

/// Offsets twice. Out and then in closes narrow gaps; in and then out removes narrow parts.
pub fn offset_twice(regions: &[Region], first: f32, second: f32, corner: Corner) -> Result<Vec<Region>, ClipError> {
    let paths = offset_paths(regions, first, corner)?;

    Ok(to_regions(offset::offset_tree(&paths, second, corner)?))
}

/// Leaves out points within `tolerance` of the contours without them, and mends what then crosses itself.
pub fn simplify(region: &Region, tolerance: f64) -> Result<Vec<Region>, ClipError> {
    let mut paths = Paths::new();

    for polygon in region.polygons() {
        let mut closed = polygon.points.clone();
        closed.extend(polygon.points.first());

        let mut path = simplify_path(&closed, tolerance);
        path.pop();
        paths.push(path);
    }

    let mut clipper = Clipper::new().strictly_simple();
    clipper.add(paths.iter().map(Vec::as_slice), Role::Subject);
    let simple = to_polygons(clipper.execute(Operation::Union, FillRule::NonZero)?);

    unite(&simple, FillRule::NonZero)
}
