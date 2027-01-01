// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Algorithm/RegionExpansion.cpp.

//! Grows regions into others beside them, step by step like a wave, so that it goes round corners and not through gaps.

use crabslicer_clipper::{
    ClipError, Corner, End, FillRule, Operation, Spot, clip, offset_polygon, offset_polygons_to_regions, trace_inside,
    trim_to_bounds, unite, widen_path,
};
use crabslicer_geometry::{Bounds, Point, Polygon, Region, Scale};

use crate::SAFETY_OFFSET;

/// In whole units, but not rounded to them.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Growth {
    /// How far a region is grown to find where it touches another.
    first: f32,
    step: f32,
    more_steps: usize,
    arc_tolerance: f64,
    furthest: f32,
}

impl Growth {
    /// Grows by `distance` in all, in steps of about `step` but no more than `most_steps`.
    pub fn new(distance: f32, step: f32, most_steps: usize, scale: Scale) -> Self {
        let mut first = (0.25 * distance).min(0.05 / scale.mm_per_unit() as f32);
        let rest = distance - first;
        let mut steps = ((rest / step).ceil() as usize).clamp(1, most_steps);
        let mut size = rest / steps as f32;

        if steps > 1 && 0.25 * f64::from(size) < f64::from(first) {
            steps = ((f64::from(rest) / (4.0 * f64::from(first))).floor() as usize).max(1);
            size = rest / steps as f32;
        }

        if 0.25 * f64::from(size) < f64::from(first) || steps == 1 {
            first = 0.2 * distance;
            size = 0.8 * distance;
        }

        Self {
            first,
            step: size,
            more_steps: steps - 1,
            arc_tolerance: scale.scaled(0.1),
            furthest: (f64::from(first + steps as f32 * size) * 1.1) as f32,
        }
    }
}

/// A part of a region's outline, moved out a little, that lies in another region.
pub(crate) struct Seed {
    pub source: usize,
    pub target: usize,
    path: Vec<Point>,
}

/// What a region grew into another.
pub(crate) struct Grown<T> {
    pub source: usize,
    pub target: usize,
    pub area: T,
}

/// Where the regions of `sources` touch those of `targets`, sorted by target and then source.
pub(crate) fn find_seeds(sources: &[Region], targets: &[Region], growth: &Growth) -> Result<Vec<Seed>, ClipError> {
    if sources.is_empty() || targets.is_empty() {
        return Ok(Vec::new());
    }

    // The marks of the targets begin at one; those of the sources come after them.
    let marked_targets =
        targets.iter().zip(1..).flat_map(|(region, mark)| region.polygons().map(move |polygon| (polygon, mark)));

    let first_source = targets.len() as i64 + 1;
    let mut outlines = Vec::new();

    for (region, mark) in sources.iter().zip(first_source..) {
        for (index, polygon) in region.polygons().enumerate() {
            // The same way round, a hole is an area to be made smaller.
            let distance = if index == 0 { growth.first } else { -growth.first };
            let mut outline = polygon.clone();
            outline.make_counter_clockwise();

            for moved in offset_polygon(&outline, distance, Corner::Square)? {
                let closed = moved.points.iter().chain(moved.points.first()).copied().collect::<Vec<Point>>();
                outlines.push((closed, mark));
            }
        }
    }

    let traced = trace_inside(outlines.iter().map(|(path, mark)| (&path[..], *mark)), marked_targets)?;

    let mut starts: Vec<_> = outlines
        .iter()
        .filter_map(|(path, mark)| path.first().map(|first| Spot { x: first.x, y: first.y, mark: *mark }))
        .collect();

    starts.sort_by_key(|start| (start.x, start.y, start.mark));

    let is_source = |mark: i64| mark >= first_source && mark < first_source + sources.len() as i64;
    let is_target = |mark: i64| mark >= 1 && mark < first_source;
    let target_at = |spot: Spot<i64>| targets.iter().position(|region| region.contains(Point::new(spot.x, spot.y)));
    let mut seeds = Vec::new();

    for path in join_at_starts(traced.paths.clone(), &starts) {
        let (Some(&(mut first)), Some(&(mut last))) = (path.first(), path.last()) else {
            continue;
        };

        let points = path.iter().map(|spot| Point::new(spot.x, spot.y)).collect();
        let index = |mark: i64, of_first: i64| (mark - of_first) as usize;

        if first != last && first.mark >= 0 && last.mark >= 0 {
            // It crosses nothing: it runs along the sides of a target.
            let Some(source) = path.iter().find(|spot| is_source(spot.mark)) else {
                continue;
            };

            let target = path.iter().find(|spot| is_target(spot.mark)).map(|spot| index(spot.mark, 1));

            if let Some(target) = target.or_else(|| target_at(first)) {
                seeds.push(Seed { source: index(source.mark, first_source), target, path: points });
            }

            continue;
        }

        if first == last
            && first.mark < first_source
            && let Some(&spot) = path.iter().rfind(|spot| spot.mark >= first_source)
        {
            (first, last) = (spot, spot);
        }

        let crossing = [first, last]
            .into_iter()
            .filter_map(|spot| traced.crossing(spot))
            .find(|&(target, source)| is_target(target) && is_source(source));

        if let Some((target, source)) = crossing {
            seeds.push(Seed { source: index(source, first_source), target: index(target, 1), path: points });
        } else if is_source(first.mark)
            && let Some(target) = target_at(first)
        {
            seeds.push(Seed { source: index(first.mark, first_source), target, path: points });
        }
    }

    seeds.sort_by_key(|seed| (seed.target, seed.source));

    Ok(seeds)
}

/// Joins the two parts of an outline that was cut only because it was opened at one of `starts`, which are sorted.
fn join_at_starts(mut paths: Vec<Vec<Spot<i64>>>, starts: &[Spot<i64>]) -> Vec<Vec<Spot<i64>>> {
    let mut seen: Vec<Option<usize>> = vec![None; starts.len()];
    let mut index = 0;

    while index < paths.len() {
        let (Some(&first), Some(&last)) = (paths[index].first(), paths[index].last()) else {
            index += 1;
            continue;
        };

        let find = |spot: Spot<i64>| {
            let key = (spot.x, spot.y, spot.mark);
            let at = starts.partition_point(|start| (start.x, start.y, start.mark) < key);

            starts.get(at).is_some_and(|&start| start == spot).then_some(at)
        };

        let is_closed = (first.x, first.y) == (last.x, last.y);
        let start = if is_closed { None } else { find(first).or_else(|| find(last)) };

        let Some(start) = start else {
            index += 1;
            continue;
        };

        let Some(other) = seen[start] else {
            seen[start] = Some(index);
            index += 1;
            continue;
        };

        let mut part = paths.swap_remove(index);
        let starts_there = |path: &[Spot<i64>]| path.first() == Some(&starts[start]);

        match (starts_there(&paths[other]), starts_there(&part)) {
            (true, true) => paths[other].reverse(),
            (true, false) => std::mem::swap(&mut paths[other], &mut part),
            (false, true) => {}
            (false, false) => part.reverse(),
        }

        paths[other].append(&mut part);
    }

    paths
}

/// Lets each seed grow within its target.
pub(crate) fn grow_seeds(
    seeds: &[Seed],
    targets: &[Region],
    growth: &Growth,
) -> Result<Vec<Grown<Polygon>>, ClipError> {
    let corner = Corner::Round(growth.arc_tolerance);
    let mut result = Vec::new();

    for group in seeds.chunk_by(|a, b| (a.target, a.source) == (b.target, b.source)) {
        let Seed { source, target, .. } = group[0];
        let points = group.iter().flat_map(|seed| seed.path.iter().copied());
        let bounds = Bounds::of(points).unwrap_or_default().grown(growth.furthest.round() as i64);
        let near = trim_to_bounds(targets[target].polygons(), bounds);
        let within = |wave: &[Polygon]| clip(Operation::Intersection, wave, &near, FillRule::Positive);

        let mut wave = Vec::new();

        for seed in group {
            wave.append(&mut widen_path(&seed.path, growth.step, corner, End::Round)?);
        }

        let mut wave = within(&wave)?;

        for _ in 0..growth.more_steps {
            let mut grown = Vec::new();

            for polygon in &wave {
                grown.append(&mut offset_polygon(polygon, growth.step, corner)?);
            }

            wave = within(&grown)?;
        }

        result.extend(wave.into_iter().map(|area| Grown { source, target, area }));
    }

    Ok(result)
}

/// As [`grow_seeds`], but tells which hole is in which outline.
pub(crate) fn grow_seeds_to_regions(
    seeds: &[Seed],
    targets: &[Region],
    growth: &Growth,
) -> Result<Vec<Grown<Region>>, ClipError> {
    let mut result = Vec::new();

    for group in grow_seeds(seeds, targets, growth)?.chunk_by(|a, b| (a.target, a.source) == (b.target, b.source)) {
        let Grown { source, target, .. } = group[0];

        let areas = match group {
            [only] => vec![Region::new(only.area.clone(), Vec::new())],
            _ => unite(group.iter().map(|grown| &grown.area), FillRule::NonZero)?,
        };

        result.extend(areas.into_iter().map(|area| Grown { source, target, area }));
    }

    Ok(result)
}

/// Unites every region with what it grew.
pub(crate) fn unite_with_grown(sources: Vec<Region>, mut grown: Vec<Grown<Polygon>>) -> Result<Vec<Region>, ClipError> {
    grown.sort_by_key(|grown| grown.source);

    let mut result = Vec::new();
    let mut grown = grown.iter().peekable();

    for (index, region) in sources.into_iter().enumerate() {
        let mut parts = Vec::new();

        while let Some(part) = grown.next_if(|part| part.source == index) {
            parts.push(&part.area);
        }

        if parts.is_empty() {
            result.push(region);
            continue;
        }

        parts.extend(region.polygons());
        let mut united = offset_polygons_to_regions(parts, SAFETY_OFFSET, Corner::default())?;

        // Slivers may stay apart; the one with the region's own outline counts.
        if united.len() > 1 {
            let start = region.outline.points.first().copied().unwrap_or_default();
            united.retain(|part| part.contains(start));
            united.truncate(1);
        }

        result.append(&mut united);
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MM: i64 = 1_000_000;

    fn square(from: i64, to: i64) -> Polygon {
        Polygon::new([(from, from), (to, from), (to, to), (from, to)].map(|(x, y)| Point::new(x * MM, y * MM)).to_vec())
    }

    /// How much one region grows into another by 1 mm, in mm².
    fn grown_area(source: Region, target: Region) -> f64 {
        let growth = Growth::new(MM as f32, 0.1 * MM as f32, 5, Scale::default());
        let seeds = find_seeds(&[source], std::slice::from_ref(&target), &growth).unwrap();

        grow_seeds(&seeds, &[target], &growth).unwrap().iter().map(|grown| grown.area.area() / 1e12).sum()
    }

    #[test]
    fn a_region_grows_outwards_and_into_its_holes() {
        let mut hole = square(0, 10);
        hole.points.reverse();

        let inner = Region::new(square(0, 10), Vec::new());
        let outer = Region::new(square(-20, 30), vec![hole]);

        // Into the hole: a ring as wide as the growth along all four sides.
        let area = grown_area(outer.clone(), inner.clone());

        assert!((area - 36.0).abs() < 0.5, "{area}");

        // Outwards: the same along the sides, and a quarter of a circle at each corner.
        let area = grown_area(inner, outer);

        assert!((area - 40.0 - std::f64::consts::PI).abs() < 0.5, "{area}");
    }
}
