// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Brim.cpp, Print.cpp (_make_skirt), Polygon.cpp (convex_points and concave_points).

//! Flat lines around the first layer of a model that hold it to the bed.

use std::f64::consts::PI;

use crabslicer_clipper::{
    ClipError, Corner, FillRule, Operation, clip_to_regions, offset_polygon, offset_polygons,
    offset_polygons_to_regions, offset_to_regions, offset_twice, unite,
};
use crabslicer_geometry::{Bounds, Point, Polygon, Region, Scale, math, simplify_path};
use crabslicer_supports::PrintedSupport;
use crabslicer_toolpaths::{Flow, order_outside_in};

use crate::export::{Solid, center_of_mass};
use crate::params::{AutoBrim, Brim, BrimEars, BrimKind, Ear, GcodeParams};
use crate::supports::covered;

/// How far sides and round corners may be off, in millimetres.
const TOLERANCE: f64 = 0.0125;

/// Brims that are at least this close are one, in millimetres, as in OrcaSlicer's `SCALED_EPSILON`.
const LEAST_GAP: f64 = 1e-4;

/// An automatic brim is at least this wide, and at most, in millimetres. A narrower one would not help.
const LEAST_WIDTH: f64 = 5.0;
const MOST_WIDTH: f64 = 18.0;

#[derive(Debug, Default)]
pub struct Brims {
    /// For each brim its lines, in the order they are printed. Each starts and ends in the same point.
    pub loops: Vec<Vec<Vec<Point>>>,

    /// For each solid and each copy of it, which of the brims it has.
    pub of_copies: Vec<Vec<Option<usize>>>,

    /// What the brims cover, on the bed.
    pub areas: Vec<Region>,
}

impl Brims {
    pub fn corners(&self) -> impl Iterator<Item = Point> {
        self.areas.iter().flat_map(|area| &area.outline.points).copied()
    }
}

/// What is around one solid, counted from its origin.
#[derive(Default)]
struct Around {
    brim: Vec<Region>,

    /// Where no brim may be, its own or that of another.
    free: Vec<Region>,

    /// The solid with the gap around it.
    island: Vec<Region>,
}

/// Whether any solid asks for a brim, as far as the settings and the painted ears tell. If one does, those on a raft may get
/// one too.
pub fn is_wanted(solids: &[Solid], params: &GcodeParams) -> bool {
    solids.iter().any(|solid| solid.params(params).brim.is_wanted(solid.ears))
}

pub fn make_brims(solids: &[Solid], flow: &Flow, params: &GcodeParams, scale: Scale) -> Result<Brims, ClipError> {
    let brim = &params.brim;

    if !is_wanted(solids, params) {
        return Ok(Brims::default());
    }

    let maker = Maker::new(brim, flow, scale);

    // For each copy, the number of its solid, and its brim on the bed.
    let mut copies: Vec<(usize, Vec<Region>)> = Vec::new();
    let mut free = Vec::new();
    let mut islands = Vec::new();

    for (number, solid) in solids.iter().enumerate() {
        let own = Maker::new(&solid.params(params).brim, flow, scale);
        let mut around = own.around(solid)?;
        around.free.extend(own.beside_branches(solid.supports)?);
        let below = covered(solid.supports, 0.0, scale)?;
        around.free.extend(below.into_iter().map(|outline| Region::new(outline, Vec::new())));

        for copy in solid.copies {
            let origin = Point::new(params.position.x + copy.x, params.position.y + copy.y);
            copies.push((number, moved(&around.brim, origin)));
            free.extend(moved(&around.free, origin));
            islands.extend(moved(&around.island, origin));
        }
    }

    free.extend(maker.beside_bed()?);

    for (_, areas) in &mut copies {
        *areas = without(areas, &free)?;
    }

    maker.drop_loose_parts(&mut copies, &islands)?;

    if !brim.is_combined {
        // Where two would overlap, the first one has it all.
        let mut taken: Vec<Region> = Vec::new();

        for (_, areas) in &mut copies {
            *areas = without(areas, &taken)?;
            taken.extend(areas.iter().cloned());
        }
    }

    let mut loops = Vec::new();
    let mut of_copies = vec![None; copies.len()];

    for group in maker.groups(&copies)? {
        loops.push(match &group[..] {
            &[copy] => maker.lines(&copies[copy].1)?,
            _ => maker.lines(&maker.joined(group.iter().flat_map(|&copy| &copies[copy].1))?)?,
        });

        for copy in group {
            of_copies[copy] = Some(loops.len() - 1);
        }
    }

    let mut of_copies = of_copies.into_iter();

    Ok(Brims {
        loops,
        of_copies: solids.iter().map(|solid| of_copies.by_ref().take(solid.copies.len()).collect()).collect(),
        areas: copies.into_iter().flat_map(|(_, areas)| areas).collect(),
    })
}

struct Maker<'a> {
    brim: &'a Brim,
    scale: Scale,
    round: Corner,

    /// How far apart the lines are: in units, as the same with less precision, and in millimetres.
    spacing: i64,
    line: f32,
    line_in_mm: f64,

    /// In units.
    gap: f32,
}

impl<'a> Maker<'a> {
    fn new(brim: &'a Brim, flow: &Flow, scale: Scale) -> Self {
        let spacing = scale.scaled(flow.spacing().into()) as i64;

        Self {
            brim,
            scale,
            round: Corner::Round(scale.scaled(TOLERANCE)),
            spacing,
            line: spacing as f32,
            line_in_mm: spacing as f64 * scale.mm_per_unit(),
            gap: scale.scaled(brim.gap) as f32,
        }
    }

    fn around(&self, solid: &Solid) -> Result<Around, ClipError> {
        let layer = solid.layers.first().map_or(&[][..], Vec::as_slice);
        let is_inside = self.brim.kind.is_inside();
        let is_outside = self.brim.kind.is_outside();

        let width = self.whole_lines(match self.brim.kind {
            BrimKind::Auto(auto) => {
                let adhesion = if solid.has_lines_on_bed { auto.adhesion } else { 1.0 };

                automatic_width(layer, solid.model_height, AutoBrim { adhesion, ..auto }, self.scale)
            }
            _ => self.brim.width,
        });

        let mut around = Around::default();

        for region in layer {
            let outline = &region.outline;
            let holes: Vec<Polygon> = region.holes.iter().map(reversed).collect();

            if is_outside {
                let width = self.width_around(region, width, solid.model_height);
                let inner = offset_polygons_to_regions([outline], self.gap, self.round)?;

                let outer = match self.brim.kind {
                    BrimKind::Ears(ears) => self.ears(&inner, width, ears, true),
                    BrimKind::Painted { .. } => self.painted_ears(solid.ears),
                    _ => offset_to_regions(&inner, width, self.round)?,
                };

                around.brim.extend(without(&outer, &inner)?);
            } else {
                let close = offset_polygon(outline, self.line, Corner::default())?;
                around.free.extend(clip_to_regions(Operation::Difference, &close, &holes, FillRule::NonZero)?);
            }

            if is_inside {
                let inner = offset_polygons_to_regions(&holes, -width - self.gap, Corner::default())?;
                let outer = offset_polygons_to_regions(&holes, -self.gap, Corner::default())?;

                let outer = match self.brim.kind {
                    BrimKind::Ears(ears) => self.ears(&outer, width, ears, false),
                    BrimKind::Painted { .. } => self.painted_ears(solid.ears),
                    _ => outer,
                };

                let brim = without(&outer, &inner)?;
                let brim = brim.iter().flat_map(Region::polygons);
                around.brim.extend(clip_to_regions(Operation::Intersection, brim, &holes, FillRule::NonZero)?);
            } else {
                let far = offset_polygons(&holes, -self.line, Corner::default())?;
                around.free.extend(clip_to_regions(Operation::Difference, &holes, &far, FillRule::NonZero)?);
            }
        }

        around.island = offset_to_regions(layer, self.gap, self.round)?;
        around.free.extend(around.island.iter().cloned());

        Ok(around)
    }

    /// Near slim, strong and hybrid trees. Where there is a brim, this only has their outline once more, as in OrcaSlicer.
    /// Clipper may take something else away if it is there twice.
    fn beside_branches(&self, supports: &[PrintedSupport]) -> Result<Vec<Region>, ClipError> {
        let outline = supports.first().and_then(|support| support.outline.as_deref()).unwrap_or_default();
        let is_outside = self.brim.kind.is_outside();
        let mut free = Vec::new();

        for Region { outline, holes } in outline {
            if is_outside || self.brim.kind.is_inside() {
                if !is_outside {
                    let close = offset_polygon(outline, self.line, Corner::default())?;
                    free.extend(clip_to_regions(Operation::Difference, &close, holes, FillRule::NonZero)?);
                }

                free.extend(offset_polygons_to_regions([outline], 0.0, Corner::default())?);
            }
        }

        Ok(free)
    }

    /// In units, rounded down to an even number of lines.
    fn whole_lines(&self, width: f64) -> f32 {
        self.scale.scaled((width / self.line_in_mm / 2.0).floor() * self.line_in_mm * 2.0) as f32
    }

    /// The width around one island of the first layer, where an automatic one depends on its shape.
    fn width_around(&self, island: &Region, width: f32, model_height: f64) -> f32 {
        /// In millimetres. Islands with less area for each millimetre around them hold on badly, and anything this high
        /// needs more than that.
        const THIN: f64 = 1.1;
        const HIGH: f64 = 10.0;

        let mut own = width;

        if let BrimKind::Auto(_) = self.brim.kind {
            let is_narrow = f64::from(width) < self.scale.scaled(LEAST_WIDTH) && width < self.line;
            let is_thin = || island.area() / length_around(&island.outline) < (self.scale.scaled(THIN) as f32).into();

            if is_narrow && model_height > HIGH && is_thin() {
                own += self.whole_lines(LEAST_WIDTH);
            }

            let [x, y] = size(&island.outline);
            own = own.min(x.max(y) as f32);
        }

        (own / self.line / 2.0).floor() * self.line * 2.0
    }

    /// Discs on the corners of outlines, or on those of holes, whose outlines are then given as they would be without.
    fn ears(&self, outlines: &[Region], width: f32, ears: BrimEars, is_outside: bool) -> Vec<Region> {
        let radius = (width - self.gap - self.line) as i64;

        if radius <= 0 {
            return Vec::new();
        }

        let detail = self.scale.scaled(ears.detail) as i64;
        let least_turn = (180.0 - ears.widest_corner) * PI / 180.0;

        let disc = disc(radius);

        let corners = outlines.iter().flat_map(|region| {
            let points = &region.outline.points;

            // What has four corners or less is simple enough.
            let simplified = (detail > 0)
                .then(|| {
                    let closed: Vec<Point> = points.iter().chain(points.first()).copied().collect();

                    simplify_path(&closed, detail as f64)
                })
                .filter(|closed| closed.len() > 4)
                .map(|mut closed| {
                    closed.pop();

                    closed
                });

            turning_points(simplified.as_ref().unwrap_or(points), least_turn, is_outside)
        });

        corners.flat_map(|corner| moved(std::slice::from_ref(&disc), corner)).collect()
    }

    /// Each island of a solid has all of its ears, as in OrcaSlicer. What is twice there is joined later.
    fn painted_ears(&self, ears: &[Ear]) -> Vec<Region> {
        let units = |value: f32| self.scale.scaled(value.into()) as i64;
        let wide_enough = ears.iter().filter(|ear| units(ear.radius) > 0);

        wide_enough
            .flat_map(|ear| moved(&[disc(units(ear.radius))], Point::new(units(ear.at[0]), units(ear.at[1]))))
            .collect()
    }

    /// Where the printer cannot print, as far as a brim could get.
    fn beside_bed(&self) -> Result<Vec<Region>, ClipError> {
        /// In millimetres.
        const REACH: f64 = 30.0;

        let Brim { bed, left_out, .. } = self.brim;

        let bed = if left_out.is_empty() {
            vec![bed.clone()]
        } else {
            let left = crabslicer_clipper::clip(Operation::Difference, [bed], left_out, FillRule::NonZero)?;
            left.into_iter().take(1).collect()
        };

        let outside = offset_polygons(&bed, self.scale.scaled(REACH) as f32, self.round)?;

        clip_to_regions(Operation::Difference, &outside, &bed, FillRule::NonZero)
    }

    /// Leaves out what touches neither a model nor another piece of a brim.
    fn drop_loose_parts(&self, copies: &mut [(usize, Vec<Region>)], islands: &[Region]) -> Result<(), ClipError> {
        for copy in 0..copies.len() {
            let pieces = std::mem::take(&mut copies[copy].1);
            let mut kept = Vec::new();

            for (index, piece) in pieces.iter().enumerate() {
                let grown = self.grown(std::slice::from_ref(piece))?;
                let others = pieces.iter().enumerate().filter(|(other, _)| *other != index).map(|(_, other)| other);
                let of_others = copies.iter().flat_map(|(_, areas)| areas);

                if do_overlap(&grown, islands)? || do_overlap(&grown, others)? || do_overlap(&grown, of_others)? {
                    kept.push(piece.clone());
                }
            }

            copies[copy].1 = kept;
        }

        Ok(())
    }

    /// As far as two lines, which still count as touching.
    fn grown(&self, areas: &[Region]) -> Result<Vec<Region>, ClipError> {
        offset_to_regions(areas, (self.spacing * 2) as f32, self.round)
    }

    /// The copies with a brim, where those whose brims touch are together if they are to be one.
    fn groups(&self, copies: &[(usize, Vec<Region>)]) -> Result<Vec<Vec<usize>>, ClipError> {
        let with_brim = (0..copies.len()).filter(|&copy| !copies[copy].1.is_empty());
        let mut groups: Vec<Vec<usize>> = with_brim.map(|copy| vec![copy]).collect();

        if !self.brim.is_combined {
            return Ok(groups);
        }

        let mut first = 0;

        while first < groups.len() {
            let mut member = 0;

            while member < groups[first].len() {
                let grown = self.grown(&copies[groups[first][member]].1)?;
                let mut other = first + 1;

                while other < groups.len() {
                    if do_overlap(&grown, &copies[groups[other][0]].1)? {
                        let joined = groups.remove(other);
                        groups[first].extend(joined);
                    } else {
                        other += 1;
                    }
                }

                member += 1;
            }

            groups[first].sort_unstable();
            first += 1;
        }

        Ok(groups)
    }

    /// One area of several, without the narrow gaps between them.
    fn joined<'b>(&self, areas: impl IntoIterator<Item = &'b Region>) -> Result<Vec<Region>, ClipError> {
        let all = unite(areas.into_iter().flat_map(Region::polygons), FillRule::NonZero)?;
        let resolution = self.scale.scaled(self.brim.resolution) as f32;
        let gap = resolution.max(self.scale.scaled(LEAST_GAP) as f32);

        offset_twice(&all, gap, -gap, Corner::Round(resolution.into()))
    }

    /// Lines all along the areas, from their edges inwards, ordered from the outside in.
    fn lines(&self, areas: &[Region]) -> Result<Vec<Vec<Point>>, ClipError> {
        let tolerance = self.scale.scaled(TOLERANCE);
        let mut rings = Vec::new();
        let mut left = offset_to_regions(&simplified(areas, tolerance), -0.5 * self.line, self.round)?;

        while !left.is_empty() {
            left = simplified(&left, tolerance);
            rings.extend(left.iter().flat_map(Region::polygons).cloned());

            // Further in than needed and then back, which leaves out what is too narrow for a line.
            left = offset_to_regions(&left, -1.3 * self.line, self.round)?;
            left = offset_to_regions(&simplified(&left, tolerance), 0.3 * self.line, self.round)?;
        }

        order_outside_in(&rings)
    }
}

/// One ear around the origin, in units.
fn disc(radius: i64) -> Region {
    const SIDES: u32 = 24;

    let corners = (0..SIDES).map(|side| {
        let angle = 2.0 * PI * f64::from(side) / f64::from(SIDES);

        Point::new((radius as f64 * math::cos(angle)).round() as i64, (radius as f64 * math::sin(angle)).round() as i64)
    });

    Region::new(Polygon::new(corners.collect()), Vec::new())
}

/// How wide a brim a model needs so that it neither tips over nor comes off as it cools, in millimetres.
fn automatic_width(layer: &[Region], height: f64, auto: AutoBrim, scale: Scale) -> f64 {
    let mm = scale.mm_per_unit();

    let Some(Bounds { min, max }) = Bounds::of_polygons(layer.iter().map(|region| &region.outline)) else {
        return 0.0;
    };

    let [across_x, across_y] = second_moments(layer).map(|moment| moment * mm * mm * mm * mm);
    let (x, y) = ((max.x - min.x) as f64, (max.y - min.y) as f64);
    let length = (x * x + y * y).sqrt() * mm;
    let slender = (height / across_x * (y * mm)).max(height / across_y * (x * mm)) * height / 1920.0;
    let shrinking = length * 8.0 / auto.thermal_length * height.min(30.0) / 30.0;
    let needed = (slender * auto.speed).max(shrinking).min(MOST_WIDTH).min(1.5 * length);
    let width = auto.adhesion * needed;

    if width < LEAST_WIDTH && width < 1.5 * length { 0.0 } else { width.min(MOST_WIDTH) }
}

/// How much the regions together resist bending, around a line along x and around one along y, through their middle.
fn second_moments(regions: &[Region]) -> [f64; 2] {
    struct Part {
        area: f64,
        middle: [f64; 2],
        moments: [f64; 2],
    }

    let parts: Vec<Part> = regions
        .iter()
        .filter(|region| region.outline.points.len() >= 3)
        .map(|region| {
            let mut area = 0.0;
            let mut middle = [0.0; 2];
            let mut moments = [0.0; 2];

            for (index, polygon) in region.polygons().enumerate() {
                let own = polygon.area();
                let place = center_of_mass(&polygon.points);
                let sign = if index == 0 { 1.0 } else { -1.0 };
                let around = moments_of(polygon);

                area += own;
                middle = [middle[0] + place.x as f64 * own, middle[1] + place.y as f64 * own];
                moments = [moments[0] + sign * around[0], moments[1] + sign * around[1]];
            }

            let middle = middle.map(|sum| sum / area);

            let moments = [moments[0] - middle[1] * middle[1] * area, moments[1] - middle[0] * middle[0] * area];

            Part { area, middle, moments }
        })
        .collect();

    let area: f64 = parts.iter().map(|part| part.area).sum();
    let middle = [0, 1].map(|axis| parts.iter().map(|part| part.middle[axis] * part.area).sum::<f64>() / area);

    parts.iter().fold([0.0; 2], |sum, part| {
        let [x, y] = [part.middle[0] - middle[0], part.middle[1] - middle[1]];

        [sum[0] + (part.moments[0] + part.area * y * y), sum[1] + (part.moments[1] + part.area * x * x)]
    })
}

/// Around the axes of the coordinates.
fn moments_of(polygon: &Polygon) -> [f64; 2] {
    let mut polygon = polygon.clone();
    polygon.make_counter_clockwise();

    let points = &polygon.points;
    let mut sum = [0.0; 2];

    if points.len() < 3 {
        return sum;
    }

    for (a, b) in points.iter().cycle().skip(points.len() - 1).zip(points) {
        let [ax, ay, bx, by] = [a.x, a.y, b.x, b.y].map(|value| value as f64);
        let part = ax * by - ay * bx;
        sum[0] += (ay * ay + ay * by + by * by) * part / 12.0;
        sum[1] += (ax * ax + ax * bx + bx * bx) * part / 12.0;
    }

    sum
}

/// The points where a contour turns more than that, in radians: to the left, or else to the right.
fn turning_points(points: &[Point], least_turn: f64, is_left: bool) -> Vec<Point> {
    /// So that the corners of a square do not turn more than a right angle.
    const EPSILON: f64 = 1e-4;

    let &[.., before, last] = points else {
        return Vec::new();
    };

    let most_cosine = if least_turn > EPSILON { math::cos(least_turn.next_up()) } else { f64::INFINITY };
    let side = |from: Point, to: Point| [(to.x - from.x) as f64, (to.y - from.y) as f64];

    let along = |[x, y]: [f64; 2]| {
        let squared = x * x + y * y;

        if squared > 0.0 { [x / squared.sqrt(), y / squared.sqrt()] } else { [x, y] }
    };

    let mut found = Vec::new();
    let mut here = last;
    let mut first = side(before, last);

    for &next in points {
        let second = side(here, next);
        let turn = first[0] * second[1] - first[1] * second[0];
        let (a, b) = (along(first), along(second));

        if (if is_left { turn > 0.0 } else { turn < 0.0 }) && a[0] * b[0] + a[1] * b[1] < most_cosine {
            found.push(here);
        }

        first = second;
        here = next;
    }

    found
}

fn without(areas: &[Region], others: &[Region]) -> Result<Vec<Region>, ClipError> {
    let [areas, others] = [areas, others].map(|regions| regions.iter().flat_map(Region::polygons));

    clip_to_regions(Operation::Difference, areas, others, FillRule::NonZero)
}

fn do_overlap<'a>(areas: &[Region], others: impl IntoIterator<Item = &'a Region>) -> Result<bool, ClipError> {
    let bounds = |region: &Region| Bounds::of_polygons([&region.outline]);

    let Some(all) = areas.iter().filter_map(bounds).reduce(Bounds::merged) else {
        return Ok(false);
    };

    let near: Vec<&Region> =
        others.into_iter().filter(|other| bounds(other).is_some_and(|other| other.overlaps(all))).collect();

    if near.is_empty() {
        return Ok(false);
    }

    let areas = areas.iter().flat_map(Region::polygons);
    let near = near.into_iter().flat_map(Region::polygons);

    Ok(!clip_to_regions(Operation::Intersection, areas, near, FillRule::NonZero)?.is_empty())
}

fn simplified(regions: &[Region], tolerance: f64) -> Vec<Region> {
    let simplified = |region: &Region| {
        let holes = region.holes.iter().map(|hole| hole.simplified(tolerance));

        Region::new(region.outline.simplified(tolerance), holes.collect())
    };

    regions.iter().map(simplified).collect()
}

fn moved(regions: &[Region], by: Point) -> Vec<Region> {
    let moved = |polygon: &Polygon| {
        let points = polygon.points.iter().map(|point| Point::new(point.x + by.x, point.y + by.y));

        Polygon::new(points.collect())
    };

    regions.iter().map(|region| Region::new(moved(&region.outline), region.holes.iter().map(moved).collect())).collect()
}

fn reversed(polygon: &Polygon) -> Polygon {
    Polygon::new(polygon.points.iter().rev().copied().collect())
}

fn size(polygon: &Polygon) -> [i64; 2] {
    let Bounds { min, max } = Bounds::of_polygons([polygon]).unwrap_or_default();

    [max.x - min.x, max.y - min.y]
}

/// From the last point on, which decides what is lost to rounding.
fn length_around(polygon: &Polygon) -> f64 {
    let points = &polygon.points;
    let sides = points.iter().cycle().skip(points.len().saturating_sub(1)).zip(points);

    sides.map(|(a, b)| b.distance_squared(*a).sqrt()).sum()
}

#[cfg(test)]
mod tests {
    use crabslicer_slicing::LayerHeights;

    use super::*;

    const MM: i64 = 1_000_000;

    fn square(from: i64, to: i64) -> Polygon {
        let corners = [(from, from), (to, from), (to, to), (from, to)];

        Polygon::new(corners.map(|(x, y)| Point::new(x * MM, y * MM)).to_vec())
    }

    fn cube() -> Region {
        Region::new(square(0, 20), Vec::new())
    }

    fn with_hole() -> Region {
        Region::new(square(0, 20), vec![reversed(&square(5, 15))])
    }

    fn usual(kind: BrimKind, width: f64) -> Brim {
        Brim { kind, width, ..GcodeParams::usual(0.4).brim }
    }

    /// Of a model this high with a copy at each of these places along x, with lines that are this far apart.
    fn brims_of(region: &Region, height: f64, copies: &[i64], brim: Brim, spacing: f32) -> Brims {
        brims_with_ears(region, height, copies, brim, spacing, &[])
    }

    fn brims_with_ears(region: &Region, height: f64, copies: &[i64], brim: Brim, spacing: f32, ears: &[Ear]) -> Brims {
        let layers = [vec![region.clone()]];
        let heights = LayerHeights::even(0.2, 0.2, 1);
        let copies: Vec<Point> = copies.iter().map(|&x| Point::new(x * MM, 0)).collect();
        let params = GcodeParams { brim, ..GcodeParams::usual(0.4) };
        let flow = Flow::new(spacing + 0.2 * (1.0 - PI as f32 / 4.0), 0.2).unwrap();

        let solid = Solid {
            layers: &layers,
            heights: &heights,
            model_height: height,
            has_lines_on_bed: true,
            copies: &copies,
            supports: &[],
            ears,
            seams: None,
            surface: None,
            own: None,
        };

        make_brims(&[solid], &flow, &params, Scale::default()).unwrap()
    }

    fn count(brims: &Brims) -> usize {
        brims.loops.iter().map(Vec::len).sum()
    }

    fn ears(widest_corner: f64, detail: f64, is_only_outside: bool) -> BrimKind {
        BrimKind::Ears(BrimEars { widest_corner, detail, is_only_outside })
    }

    #[test]
    fn has_as_many_lines_as_fit() {
        for (width, spacing, expected) in [(6.0, 1.0, 6), (6.0, 0.5, 12), (1.0, 0.5, 2)] {
            // So that rounding does not leave out the last ones.
            let brim = usual(BrimKind::Outside, width + 0.01);
            let brims = brims_of(&cube(), 20.0, &[0], brim, spacing);

            assert_eq!(count(&brims), expected, "{width} {spacing}");
        }
    }

    #[test]
    fn a_painted_ear_is_as_wide_as_it_was_painted() {
        let brim = Brim { gap: 0.1, ..usual(BrimKind::Painted { is_only_outside: true }, 15.0) };
        let ear = Ear { at: [20.0, 20.0], radius: 10.0 };
        let brims = brims_with_ears(&cube(), 20.0, &[0], brim, 0.5, &[ear]);

        let distances = brims.loops.iter().flatten().flatten().map(|point| {
            let (x, y) = ((point.x - 20 * MM) as f64, (point.y - 20 * MM) as f64);

            x.hypot(y) / MM as f64
        });

        let furthest = distances.fold(0.0, f64::max);

        assert!((9.5..10.0).contains(&furthest), "{furthest}");
    }

    #[test]
    fn painted_ears_are_in_holes_only_if_wanted() {
        let at_both = [Ear { at: [0.0, 0.0], radius: 3.0 }, Ear { at: [5.0, 5.0], radius: 3.0 }];

        let inside = |is_only_outside, width| {
            let brim = usual(BrimKind::Painted { is_only_outside }, width);
            let brims = brims_with_ears(&with_hole(), 20.0, &[0], brim, 0.5, &at_both);
            let is_inside = |ring: &&Vec<Point>| ring.iter().all(|point| point.x > 5 * MM && point.y > 5 * MM);
            let inside = brims.loops.iter().flatten().filter(is_inside).count();

            (inside > 0, count(&brims) > inside)
        };

        assert_eq!(inside(true, 5.0), (false, true));
        assert_eq!(inside(false, 5.0), (true, true));

        // In a hole, an ear is no wider than the brim would be, as in OrcaSlicer.
        assert_eq!(inside(false, 0.0), (false, true));
    }

    #[test]
    fn goes_from_the_outside_in() {
        let brims = brims_of(&cube(), 20.0, &[0], usual(BrimKind::Outside, 5.0), 0.5);
        let areas: Vec<f64> = brims.loops[0].iter().map(|ring| crabslicer_geometry::signed_area(ring)).collect();

        assert!(areas.is_sorted_by(|a, b| a > b));
        assert!(areas.iter().all(|&area| area > (20.0 * MM as f64).powi(2)));
        assert!(brims.loops[0].iter().all(|ring| ring.first() == ring.last()));
    }

    #[test]
    fn those_that_touch_become_one() {
        for (gap, is_combined, expected) in [(5, true, 1), (5, false, 2), (60, true, 2), (60, false, 2)] {
            let brim = Brim { is_combined, ..usual(BrimKind::Outside, 5.0) };
            let brims = brims_of(&cube(), 20.0, &[0, 20 + gap], brim, 0.5);

            assert_eq!(brims.loops.len(), expected, "{gap} {is_combined}");
            assert_eq!(brims.of_copies, [vec![Some(0), Some(expected - 1)]], "{gap} {is_combined}");
        }
    }

    #[test]
    fn those_in_a_row_become_one_in_any_order() {
        let brim = Brim { is_combined: true, ..usual(BrimKind::Outside, 5.0) };
        let brims = brims_of(&cube(), 20.0, &[0, 50, 150, 25], brim, 0.5);

        assert_eq!(brims.of_copies, [vec![Some(0), Some(0), Some(1), Some(0)]]);
    }

    #[test]
    fn two_never_cover_the_same_place() {
        let brims = brims_of(&cube(), 20.0, &[0, 25], usual(BrimKind::Outside, 5.0), 0.5);
        let covered: f64 = brims.areas.iter().map(Region::area).sum();
        let rings = brims.areas.iter().flat_map(Region::polygons);
        let together: f64 = unite(rings, FillRule::NonZero).unwrap().iter().map(Region::area).sum();

        assert!((covered - together).abs() < 1e-6 * covered);
    }

    #[test]
    fn ears_are_at_corners_that_are_sharp_enough() {
        for (widest, has_ears) in [(91.0, true), (90.0, false), (89.0, false)] {
            let brims = brims_of(&cube(), 20.0, &[0], usual(ears(widest, 1.0, false), 1.01), 0.3);

            assert_eq!(count(&brims) > 0, has_ears, "{widest}");
        }
    }

    #[test]
    fn ears_may_stay_out_of_holes() {
        for is_only_outside in [false, true] {
            let brim = usual(ears(125.0, 0.0, is_only_outside), 2.0);
            // Its only corner that an ear can hold on to is the one that reaches into the hole.
            let corners = [(5, 5), (15, 5), (15, 15), (10, 15), (10, 10), (5, 10)];
            let hole = Polygon::new(corners.map(|(x, y)| Point::new(x * MM, y * MM)).to_vec());
            let region = Region::new(square(0, 20), vec![reversed(&hole)]);
            let brims = brims_of(&region, 20.0, &[0], brim, 0.45);
            let is_in_hole = brims.loops.iter().flatten().flatten().any(|&point| hole.contains(point));

            assert!(count(&brims) > 0);
            assert_eq!(is_in_hole, !is_only_outside);
        }
    }

    #[test]
    fn is_on_the_sides_that_are_asked_for() {
        let outline = square(0, 20);

        for (kind, expected) in
            [(BrimKind::Outside, [true, false]), (BrimKind::Inside, [false, true]), (BrimKind::Both, [true, true])]
        {
            let brims = brims_of(&with_hole(), 20.0, &[0], usual(kind, 3.0), 0.5);
            let has = |is_inside: bool| brims.corners().any(|point| outline.surrounds(point) == is_inside);

            assert_eq!([has(false), has(true)], expected, "{kind:?}");
        }
    }

    #[test]
    fn keeps_away_from_the_model() {
        let brims = brims_of(&cube(), 20.0, &[0], Brim { gap: 1.0, ..usual(BrimKind::Outside, 3.0) }, 0.5);

        for point in brims.loops.iter().flatten().flatten() {
            let away = |value: i64| (-value).max(value - 20 * MM).max(0) as f64;

            assert!(away(point.x).hypot(away(point.y)) > 1.2 * MM as f64, "{point:?}");
        }
    }

    #[test]
    fn stays_on_the_bed() {
        let brim = Brim { bed: square(-2, 60), left_out: vec![square(-3, -1)], ..usual(BrimKind::Outside, 5.0) };
        let brims = brims_of(&cube(), 20.0, &[0], brim, 0.5);

        assert!(count(&brims) > 0);

        for point in brims.loops.iter().flatten().flatten() {
            assert!(point.x >= -2 * MM && point.y >= -2 * MM, "{point:?}");
            assert!(!square(-3, -1).surrounds(*point), "{point:?}");
        }
    }

    #[test]
    fn an_automatic_one_is_for_what_could_come_off() {
        let width = |region: &Region, height, adhesion, thermal_length| {
            let auto = AutoBrim { adhesion, thermal_length, speed: 200.0 };

            automatic_width(std::slice::from_ref(region), height, auto, Scale::default())
        };

        let post = Region::new(square(0, 5), Vec::new());
        let plate = Region::new(square(0, 200), Vec::new());

        assert_eq!(width(&cube(), 20.0, 1.0, 200.0), 0.0);
        assert!(width(&post, 60.0, 1.0, 200.0) > 5.0);
        assert!(width(&plate, 30.0, 1.0, 200.0) > 5.0);

        // It is never wider than this.
        assert_eq!(width(&plate, 30.0, 2.0, 40.0), 18.0);
    }

    #[test]
    fn nothing_has_no_brim() {
        let brims = brims_of(&Region::default(), 0.0, &[0], usual(BrimKind::Both, 5.0), 0.5);

        assert_eq!(count(&brims), 0);
        assert_eq!(brims.of_copies, [vec![None]]);
    }
}
