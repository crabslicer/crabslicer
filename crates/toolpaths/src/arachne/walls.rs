// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: PerimeterGenerator.cpp (process_arachne and what it calls) and VariableWidth.cpp.

//! The walls of an island from lines of varying width: in the order they are printed, and cut where they hang over.

use std::collections::HashMap;
use std::f64::consts::PI;

use crabslicer_clipper::{
    ClipError, Corner, FillRule, Operation, clip_to_regions, cut_wide_path, offset, offset_polygons_to_regions,
    offset_to_regions, offset_twice, simplify_to_polygons, trim_to_bounds, unite,
};
use crabslicer_geometry::{Bounds, Point, Polygon, Region, Scale};

use super::over_top::cut_over_top;
use super::plane::{minus, normalized, to_f64};
use super::touch::{by_depth, covered_by, do_touch, length_beside, widest};
use super::{Junction, Line, Lines, VariableWidth, Widths, lines_in, order_of_touching};
use crate::walls::{
    LEAST_LENGTH, LINE_OVERLAP, Layer, LayerWalls, Length, LoopKind, MARGIN, Steep, WallDirection, WallKind, WallLoop,
    WallPath, WallSequence, shrink,
};
use crate::{Flow, ToolpathError, intersect, order_by_distance, polygons, subtract, subtract_safely, unite_both};

/// A line's width may change by this many millimetres before it is split.
const STEP: f64 = 0.05;

impl Layer<'_> {
    /// As `add_island`, but with lines as wide as they need to be.
    pub(crate) fn add_variable_island(
        &self,
        region: &Region,
        settings: &VariableWidth,
        walls: &mut LayerWalls,
    ) -> Result<(), ToolpathError> {
        let corner = Corner::default();
        let (params, scale, sizes) = (self.params, self.params.scale, &self.sizes);

        let resolution = scale.scaled(params.resolution.max(LEAST_LENGTH));
        let wall_resolution = if params.keeps_arcs { 0.2 * resolution } else { resolution };

        let is_precise = params.is_outer_wall_precise && params.sequence == WallSequence::InnerOuter;

        let (moved_in, outer_offset) = if is_precise {
            ((sizes.outer_width - sizes.outer_spacing) as f32, -(sizes.outer_width / 2 - sizes.outer_spacing / 2))
        } else {
            ((sizes.outer_width as f64 / 2.0 - sizes.outer_spacing as f64 / 2.0) as f32, 0)
        };

        let simple = simplify_to_polygons(region, wall_resolution)?;
        let outline_regions = offset_polygons_to_regions(&simple, -moved_in, corner)?;
        let outline: Vec<Polygon> = polygons(&outline_regions).cloned().collect();

        let widths = Widths {
            scale,
            nozzle_diameter: params.nozzle_diameter,
            layer_height: self.flows.outer.height().into(),
            is_first_layer: self.number == 0,
            is_outside: self.index == 0 || self.near.above.is_none(),
        };

        let lines = |outline: &[Polygon], outer: i64, count: usize, offset: i64| {
            if (self.is_cancelled)() {
                return Err(ToolpathError::Cancelled);
            }

            Ok(lines_in(outline, (outer, sizes.inner_spacing), count, offset, settings, &widths)?)
        };

        let count = self.count();
        let has_one_on_top = params.one_wall_on_top.filter(|_| count > 1).zip(self.near.above);
        let first_count = if has_one_on_top.is_some() { 1 } else { count };
        let Lines { mut insets, inside } = lines(&outline, sizes.outer_spacing, first_count, outer_offset)?;
        let mut inside = unite(&inside, FillRule::NonZero)?;
        let mut top = Vec::new();

        if let Some((least_width, above)) = has_one_on_top {
            // All walls, as if there were no top.
            let mut all = None;

            // A single wall makes both sides of a thin part wide, where more walls put a third line between them. That
            // is right on a top only.
            let tolerance = sizes.outer_spacing / 10;

            if widest(insets.iter().flatten()) > sizes.outer_spacing + 2 * tolerance {
                let usual = -((sizes.outer_spacing + outer_offset) as f32);
                let usual = offset_to_regions(&outline_regions, usual, corner)?;

                if let Some(top) = self.top_inside(&usual, above, least_width)? {
                    let around_top = offset_to_regions(&top, sizes.outer_spacing as f32, corner)?;
                    let all = all.insert(lines(&outline, sizes.outer_spacing, count, outer_offset)?);

                    if let Some(outer) = all.insets.first().filter(|outer| !outer.is_empty()) {
                        let single: Vec<Line> = insets.iter().flatten().cloned().collect();

                        if length_beside(&single, outer, &around_top, tolerance as f32)? > sizes.inner_width as f64 {
                            insets = vec![outer.clone()];
                            inside = subtract_safely(&usual, &covered_by(outer)?)?;
                        }
                    }
                }
            }

            if let Some(found) = self.top_inside(&inside, above, least_width)? {
                top = found;
                // Where infill takes their place, walls are laid as if there were no top, and then cut.
                let is_cut = params.has_expanded_top;
                let rest = if is_cut { inside } else { subtract(polygons(&inside), polygons(&top))? };
                let rest = offset_to_regions(&rest, outer_offset as f32, corner)?;
                let rest: Vec<Polygon> = polygons(&rest).cloned().collect();
                let mut inner = lines(&rest, sizes.inner_spacing, count - 1, 0)?;

                if is_cut {
                    let kept = cut_over_top(&mut inner.insets, &top, sizes.inner_width)?;

                    if !kept.is_empty() {
                        top = subtract(polygons(&top), &kept)?;
                    }
                }

                if !insets.is_empty() {
                    inner.insets.iter_mut().flatten().for_each(|line| line.inset += 1);
                }

                if let ([outer], false) = (&insets[..], is_cut) {
                    let (outer_spacing, inner_spacing) = (sizes.outer_spacing, sizes.inner_spacing);

                    let outer_reach = if is_precise {
                        outer_spacing + inner_spacing / 2
                    } else {
                        (outer_spacing + inner_spacing) / 2
                    };

                    let rounding = (scale.scaled(0.001) as i64) as f64;
                    inner.insets = by_depth(outer, inner.insets, (outer_reach, inner_spacing), rounding);
                }

                insets.append(&mut inner.insets);
                inside = clip_to_regions(Operation::Union, polygons(&top).chain(&inner.inside), [], FillRule::NonZero)?;
            } else {
                let all = match all {
                    Some(all) => all,
                    None => lines(&outline, sizes.outer_spacing, count, outer_offset)?,
                };

                insets = all.insets;
                inside = unite(&all.inside, FillRule::NonZero)?;
            }
        }

        let made = insets.len();
        let island = self.walls_from(self.ordered(insets, is_precise))?;

        if !island.is_empty() {
            walls.islands.push(island);
        }

        self.add_variable_infill(inside, made, resolution, &top, walls)
    }

    /// What of `inside` is a top wide enough to count, and not a bridge. `None` if the layer above covers all of it.
    fn top_inside(
        &self,
        inside: &[Region],
        above: &[Region],
        least_width: Length,
    ) -> Result<Option<Vec<Region>>, ClipError> {
        let corner = Corner::default();
        let (scale, sizes) = (self.params.scale, &self.sizes);
        let bounds = Bounds::of_polygons(polygons(inside)).unwrap_or_default().grown(MARGIN);

        let mut top = subtract(polygons(inside), &trim_to_bounds(polygons(above), bounds))?;

        if top.is_empty() {
            return Ok(None);
        }

        if let Some(below) = self.near.below {
            let over_air = subtract(polygons(&top), &trim_to_bounds(polygons(below), bounds))?;
            let margin = sizes.outer_spacing.max(sizes.inner_width) as f32;
            let bridges = offset_to_regions(&over_air, margin, corner)?;
            top = subtract(polygons(&top), polygons(&bridges))?;
        }

        let inner_width = sizes.inner_width as f64 * scale.mm_per_unit();
        let least_width = scale.scaled(least_width.of(inner_width)) as f32 / 4.0;
        let least_width = (sizes.outer_spacing as f32 / 4.0 + scale.scaled(0.00001) as f32).max(least_width);
        let grown = least_width + (sizes.inner_width as f64 * 0.85) as f32;
        let top = offset_twice(&top, -least_width, grown, corner)?;

        Ok(Some(intersect(&top, inside)?))
    }

    /// The lines in the order they are printed: each one after those it has to come after, and close to the one before.
    fn ordered(&self, mut insets: Vec<Vec<Line>>, is_precise: bool) -> Vec<Line> {
        let sequence = self.params.sequence;
        let is_sandwich = sequence == WallSequence::InnerOuterInner && self.number > 0;
        let is_outer_first = sequence == WallSequence::OuterInner || is_sandwich || self.is_first_from_outside();

        if !is_outer_first {
            insets.reverse();
        }

        let lines: Vec<Line> = insets.into_iter().flatten().filter(|line| !line.junctions.is_empty()).collect();
        let mut waits_for = vec![0; lines.len()];
        let mut comes_before = vec![Vec::new(); lines.len()];

        for (first, second) in order_of_touching(&lines, is_outer_first) {
            waits_for[second] += 1;
            comes_before[first].push(second);
        }

        let mut position = lines.first().map(|line| line.junctions[0].point).unwrap_or_default();
        let mut left: Vec<Option<Line>> = lines.into_iter().map(Some).collect();
        let mut ordered = Vec::with_capacity(left.len());

        while ordered.len() < left.len() {
            let mut best: Option<(f64, usize)> = None;

            // Open lines go before closed ones that are as close.
            for is_closed in [false, true] {
                for (number, line) in left.iter().enumerate() {
                    let Some(line) = line.as_ref().filter(|line| line.is_closed == is_closed && waits_for[number] == 0)
                    else {
                        continue;
                    };

                    let distance = position.distance_squared(line.junctions[0].point).sqrt();

                    if best.is_none_or(|(least, _)| distance < least) {
                        best = Some((distance, number));
                    }
                }
            }

            let Some((number, line)) = best.and_then(|(_, number)| Some((number, left[number].take()?))) else {
                break;
            };

            for &next in &comes_before[number] {
                waits_for[next] -= 1;
            }

            let end = if line.is_closed { 0 } else { line.junctions.len() - 1 };
            position = line.junctions[end].point;
            ordered.push(line);
        }

        if is_sandwich && ordered.len() > 2 {
            return sandwiched(self.by_touch(ordered, is_precise));
        }

        ordered
    }

    /// Outer walls, each followed by the walls that touch it, those that touch them, and so on.
    fn by_touch(&self, lines: Vec<Line>, is_precise: bool) -> Vec<Line> {
        let (mut lines, others): (Vec<Line>, Vec<Line>) =
            lines.into_iter().partition(|line| line.inset == 0 && line.is_contour());

        lines.extend(others);

        let (outer, inner) = (self.sizes.outer_spacing, self.sizes.inner_spacing as f64);
        let most_outer = (if is_precise { outer as f64 } else { outer as f64 / 2.0 } + inner / 2.0) as i64;

        let most_outer = most_outer as f64;

        let touching = |from: &[usize], inset: usize| {
            let mut found = Vec::new();

            for &number in from {
                for (other_number, other) in lines.iter().enumerate() {
                    if other.inset == inset
                        && !from.contains(&other_number)
                        && !found.contains(&other_number)
                        && do_touch(&lines[number], other, if lines[number].inset == 0 { most_outer } else { inner })
                    {
                        found.push(other_number);
                    }
                }
            }

            found
        };

        let longest = |numbers: &[usize]| {
            let mut longest: Option<(i64, usize)> = None;

            for (place, &number) in numbers.iter().enumerate() {
                let length = lines[number].length();

                if longest.is_none_or(|(most, _)| length > most) {
                    longest = Some((length, place));
                }
            }

            longest.map_or(0, |(_, place)| place)
        };

        let mut is_used = vec![false; lines.len()];
        let mut order = Vec::new();

        let add = |numbers: &[usize], is_used: &mut Vec<bool>, order: &mut Vec<usize>| {
            for &number in numbers {
                if !std::mem::replace(&mut is_used[number], true) {
                    order.push(number);
                }
            }
        };

        for number in 0..lines.len() {
            if lines[number].inset != 0 || is_used[number] {
                continue;
            }

            // A second wall may lie between several outer ones. Those are printed first, the ones around holes before
            // the others.
            let mut outer = vec![number];
            let mut level: Vec<usize> = Vec::new();
            let mut next = 0;

            while let Some(&number) = outer.get(next) {
                next += 1;

                for second in touching(&[number], 1) {
                    if level.contains(&second) {
                        continue;
                    }

                    level.push(second);

                    for (other_number, other) in lines.iter().enumerate() {
                        if other.inset == 0
                            && !is_used[other_number]
                            && !outer.contains(&other_number)
                            && do_touch(other, &lines[second], most_outer)
                        {
                            outer.push(other_number);
                        }
                    }
                }
            }

            outer.sort_by_key(|&number| !lines[number].is_closed || lines[number].is_contour());

            if let Some(last) = level.len().checked_sub(1) {
                let longest = longest(&level);
                level.swap(longest, last);
            }

            add(&outer, &mut is_used, &mut order);
            add(&level, &mut is_used, &mut order);

            for inset in 2.. {
                level = touching(&level, inset);

                if level.is_empty() {
                    break;
                }

                level.retain(|&number| !is_used[number]);

                if !level.is_empty() {
                    let longest = longest(&level);
                    level.swap(0, longest);
                }

                add(&level, &mut is_used, &mut order);
            }
        }

        add(&(0..lines.len()).collect::<Vec<_>>(), &mut is_used, &mut order);

        rearranged(lines, &order)
    }

    fn walls_from(&self, lines: Vec<Line>) -> Result<Vec<WallLoop>, ToolpathError> {
        let mut walls = Vec::new();
        let mut steep = Steep::default();
        let is_pair = lines.len() == 2;

        for line in lines {
            let is_outline = line.is_contour();
            let paths = self.paths_of(&line, is_outline, &mut steep)?;

            if paths.is_empty() {
                continue;
            }

            if !line.is_closed {
                // Where paths do not meet, a new line starts.
                let does_meet = |a: &WallPath, b: &WallPath| a.points.last() == b.points.first();
                let connected = paths.chunk_by(does_meet).map(<[WallPath]>::to_vec);
                walls.extend(connected.map(|paths| WallLoop { kind: LoopKind::Open, depth: line.inset, paths }));
                continue;
            }

            let kind = if is_outline { LoopKind::Outline } else { LoopKind::Hole };
            let mut wall = WallLoop { kind, depth: line.inset, paths };
            let is_left = self.params.direction == WallDirection::CounterClockwise;

            if wall.polygon().is_counter_clockwise() != (is_left == (is_outline || is_pair)) {
                wall.reverse();
            }

            walls.push(wall);

            // Around a hole with a single wall.
            if !is_outline
                && is_pair
                && self.params.sequence != WallSequence::OuterInner
                && !self.is_first_from_outside()
            {
                walls.reverse();
            }
        }

        self.turn_steep(&mut walls, steep);

        Ok(walls)
    }

    /// The paths of one line, each of one width: whole, or cut where it leaves what is under it.
    fn paths_of(&self, line: &Line, is_outline: bool, steep: &mut Steep) -> Result<Vec<WallPath>, ClipError> {
        let (kind, flow) = match line.inset {
            0 => (WallKind::Outer, self.flows.outer),
            _ => (WallKind::Inner, self.flows.inner),
        };

        let reversal = self.params.overhang_reversal.filter(|_| self.index > 0 && self.number % 2 == 1);
        let points = line.points();
        let widths: Vec<i64> = line.junctions.iter().map(|junction| junction.width).collect();

        if !self.params.finds_overhangs || self.index == 0 {
            if reversal.is_some() {
                *steep = Steep { outlines: true, holes: true };
            }

            return Ok(Self::evened(
                line.junctions.iter().map(|&Junction { point, width, .. }| (point, width)),
                kind,
                flow,
                self.params.scale,
            ));
        }

        let bounds = Bounds::of(points.iter().copied()).unwrap_or_default().grown(MARGIN);
        let support = trim_to_bounds(&self.support, bounds);
        let mut paths = Vec::new();

        for part in cut_wide_path(Operation::Intersection, &points, &widths, &support)? {
            paths.append(&mut Self::evened(part.into_iter(), kind, flow, self.params.scale));
        }

        if let Some(reversal) = reversal
            && !*steep.of(is_outline)
        {
            *steep.of(is_outline) = self.are_steep(&paths, reversal.threshold)?;
        }

        for part in cut_wide_path(Operation::Difference, &points, &widths, &support)? {
            paths.append(&mut Self::evened(
                part.into_iter(),
                WallKind::Overhang,
                self.flows.overhang,
                self.params.scale,
            ));
        }

        if reversal.is_some() && paths.iter().any(|path| path.kind == WallKind::Overhang) {
            *steep.of(is_outline) = true;
        }

        let ends: Vec<_> = paths.iter().map(|path| (path.points[0], path.points[path.points.len() - 1])).collect();

        let Some(&(mut start, _)) = ends.first() else {
            return Ok(paths);
        };

        if !line.is_closed {
            start = open_end(&paths).unwrap_or(start);
        }

        let mut paths: Vec<_> = paths.into_iter().map(Some).collect();

        let in_order = order_by_distance(&ends, Some(start)).into_iter().filter_map(|(index, is_reversed)| {
            let mut path = paths[index].take()?;

            if is_reversed {
                path.points.reverse();
            }

            Some(path)
        });

        Ok(in_order.collect())
    }

    /// Whether any of the paths reaches further than `threshold` beyond the layer below.
    fn are_steep(&self, paths: &[WallPath], threshold: Length) -> Result<bool, ClipError> {
        let mut widths: Vec<f32> = paths.iter().map(|path| path.flow.width()).collect();
        widths.sort_by(f32::total_cmp);
        widths.dedup();

        for width in widths {
            let same: Vec<&[Point]> =
                paths.iter().filter(|path| path.flow.width() == width).map(|path| &path.points[..]).collect();

            if self.reaches_beyond(&same, bounds_of(&same), width.into(), threshold)? {
                return Ok(true);
            }
        }

        Ok(false)
    }

    /// Paths of one width each, for a line whose width varies.
    fn evened(line: impl Iterator<Item = (Point, i64)>, kind: WallKind, flow: Flow, scale: Scale) -> Vec<WallPath> {
        // Shorter pieces count as none, and those that differ less in width are one. Divided, a nanometre's scale gives
        // slightly more than 100 units, so a piece of exactly 100 is too short.
        let least = scale.scaled(LEAST_LENGTH);
        let step = scale.scaled(STEP) as f32;
        let line: Vec<(Point, i64)> = line.collect();

        let mut pieces: Vec<Piece> = line
            .windows(2)
            .rev()
            .map(|ends| Piece { from: ends[0].0, to: ends[1].0, widths: [ends[0].1 as f64, ends[1].1 as f64] })
            .collect();

        let mut paths: Vec<WallPath> = Vec::new();
        let unit = scale.mm_per_unit() as f32;

        // From the last, which is the next of them.
        while let Some(piece) = pieces.pop() {
            let length = piece.from.distance_squared(piece.to).sqrt();

            if length < least {
                if let Some(last) = paths.last_mut().and_then(|path| path.points.last_mut()) {
                    *last = piece.to;
                } else if let Some(next) = pieces.last_mut() {
                    next.from = piece.from;
                }

                continue;
            }

            let change = (piece.widths[0] - piece.widths[1]).abs();

            if change > step.into() {
                let count = (change / f64::from(step)).ceil() as u32;
                pieces.extend(piece.split(count, length).into_iter().rev());
                continue;
            }

            let width = piece.widths[0].max(piece.widths[1]) as f32 * unit;

            let flow = match kind {
                WallKind::Overhang if flow.is_bridge() => flow,
                // Only a line without any width has none.
                _ => Flow::new(width + flow.height() * (1.0 - 0.25 * PI) as f32, flow.height()).unwrap_or(flow),
            };

            match paths.last_mut() {
                Some(path) if (path.flow.width() - flow.width()).abs() / unit <= least as f32 => {
                    path.points.push(piece.to);
                }
                _ => paths.push(WallPath { kind, points: vec![piece.from, piece.to], flow }),
            }
        }

        paths
    }

    fn add_variable_infill(
        &self,
        mut inside: Vec<Region>,
        made: usize,
        resolution: f64,
        top: &[Region],
        walls: &mut LayerWalls,
    ) -> Result<(), ToolpathError> {
        let corner = Corner::default();
        let (params, scale, sizes) = (self.params, self.params.scale, &self.sizes);

        let spacing = if made == 1 {
            let sum = self.flows.outer.spacing() + self.flows.inner.spacing();

            (0.5 * sum / scale.mm_per_unit() as f32) as i64
        } else {
            sizes.inner_spacing
        };

        if offset(&inside, -((spacing as f64 / 2.0) as f32), corner)?.is_empty() {
            inside.clear();
        }

        let whole = match made {
            0 => 0,
            1 => sizes.outer_spacing,
            _ => sizes.inner_spacing,
        };

        let of_whole = |percent| scale.scaled(Length::Percent(percent).of(whole as f64 * scale.mm_per_unit())) as i64;
        let top_overlap = of_whole(params.top_bottom_infill_overlap);
        let is_outside = self.index == 0 || self.near.above.is_none();
        let overlap = if is_outside { top_overlap } else { of_whole(params.infill_overlap) };

        let mut simple = Vec::new();

        for region in &inside {
            simple.append(&mut simplify_to_polygons(region, resolution)?);
        }

        let not_filled = unite(&simple, FillRule::NonZero)?;
        let least_spacing = shrink(self.flows.solid_infill.scaled_spacing(scale), LINE_OVERLAP);
        let half_least = least_spacing as f64 / 2.0;

        let mut infill = offset_twice(&not_filled, -half_least as f32, (overlap as f64 + half_least) as f32, corner)?;
        let mut without_overlap = offset_twice(&not_filled, -half_least as f32, half_least as f32, corner)?;

        if !top.is_empty() {
            infill = unite_both(&infill, &offset_to_regions(top, top_overlap as f32, corner)?)?;
            without_overlap = unite_both(&without_overlap, top)?;
        }

        walls.infill.append(&mut infill);
        walls.infill_without_overlap.append(&mut without_overlap);

        Ok(())
    }
}

/// A straight part of a line, whose width goes from one to the other.
#[derive(Clone, Copy)]
struct Piece {
    from: Point,
    to: Point,
    widths: [f64; 2],
}

impl Piece {
    fn split(&self, count: u32, length: f64) -> Vec<Self> {
        let step = length / f64::from(count);
        let [x, y] = normalized(to_f64(minus(self.to, self.from)));
        let [start, end] = self.widths;

        let places: Vec<(Point, f64)> = (0..=count)
            .map(|index| {
                let away = f64::from(index) * step;

                match index {
                    0 => (self.from, start),
                    _ if index == count => (self.to, end),
                    _ => {
                        let place = |from: i64, along: f64| (from as f64 + along * away) as i64;
                        let point = Point::new(place(self.from.x, x), place(self.from.y, y));

                        (point, start + away * (end - start) / length)
                    }
                }
            })
            .collect();

        places.windows(2).map(|ends| Self { from: ends[0].0, to: ends[1].0, widths: [ends[0].1, ends[1].1] }).collect()
    }
}

/// An end of a line made of paths, if possible one that does not hang over.
fn open_end(paths: &[WallPath]) -> Option<Point> {
    let mut ends: Vec<Point> = Vec::new();
    let mut known: HashMap<Point, (usize, bool)> = HashMap::new();

    for path in paths {
        for point in [path.points[0], path.points[path.points.len() - 1]] {
            let (count, is_overhang) = known.entry(point).or_insert_with(|| {
                ends.push(point);

                (0, false)
            });

            *count += 1;
            *is_overhang |= path.kind == WallKind::Overhang;
        }
    }

    ends.retain(|point| known[point].0 == 1);

    ends.iter().find(|point| !known[point].1).or(ends.last()).copied()
}

fn rearranged(lines: Vec<Line>, order: &[usize]) -> Vec<Line> {
    let mut lines: Vec<_> = lines.into_iter().map(Some).collect();
    order.iter().filter_map(|&index| lines[index].take()).collect()
}

/// Of each outer wall and those after it, puts all from the first third wall on first, from the inside out.
fn sandwiched(lines: Vec<Line>) -> Vec<Line> {
    let mut order: Vec<usize> = (0..lines.len()).collect();
    let mut start = 0;

    while start < lines.len() {
        let (mut outer, mut second, mut third) = (None, None, None);
        let mut end = lines.len();

        for (index, line) in lines.iter().enumerate().skip(start) {
            match line.inset {
                0 if second.is_some() => {
                    end = index;
                    break;
                }
                0 => outer = outer.or(Some(index)),
                1 if outer.is_some() => second = second.or(Some(index)),
                2 if outer.is_some() => third = third.or(Some(index)),
                _ => {}
            }
        }

        if let (Some(_), Some(third)) = (second, third) {
            let new_order: Vec<usize> = (third..end).rev().chain(start..third).collect();
            order.splice(start..end, new_order);
        }

        start = end;
    }

    rearranged(lines, &order)
}

/// Around the paths, as OrcaSlicer has it: one that is exactly upright or level has no area, and does not count beside
/// others.
fn bounds_of(paths: &[&[Point]]) -> Bounds {
    let each = || paths.iter().filter_map(|path| Bounds::of(path.iter().copied()));
    let has_area = |bounds: &Bounds| bounds.min.x < bounds.max.x && bounds.min.y < bounds.max.y;

    each().filter(has_area).reduce(Bounds::merged).or_else(|| each().next()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upright_paths_do_not_count_for_the_bounds_of_several() {
        let slanted = [Point::new(0, 0), Point::new(10, 5)];
        let upright = [Point::new(10, 5), Point::new(10, 90)];

        assert_eq!(bounds_of(&[&slanted, &upright]), Bounds { min: slanted[0], max: slanted[1] });
        assert_eq!(bounds_of(&[&upright, &slanted]), Bounds { min: slanted[0], max: slanted[1] });
        assert_eq!(bounds_of(&[&upright]), Bounds { min: upright[0], max: upright[1] });
    }

    #[test]
    fn a_ten_thousandth_of_a_millimetre_is_no_wall() {
        let flow = Flow::new(0.4, 0.2).unwrap();

        let count = |length, scale| {
            let line = [(Point::new(0, 0), 400_000), (Point::new(0, length), 400_000)];

            Layer::evened(line.into_iter(), WallKind::Overhang, flow, scale).len()
        };

        assert_eq!([100, 101].map(|length| count(length, Scale::STANDARD)), [0, 1]);
        assert_eq!([9, 11].map(|length| count(length, Scale::LARGE_PRINTER)), [0, 1]);
    }
}
