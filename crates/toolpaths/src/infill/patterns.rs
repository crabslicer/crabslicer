// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Fill/FillRectilinear.cpp, Fill/FillCrossHatch.cpp and Fill/FillBase.cpp.

//! The lines of each pattern.

use std::f64::consts::PI;

use crabslicer_clipper::{ClipError, Corner, Operation, cut_paths, offset_to_regions};
use crabslicer_geometry::{Bounds, Point, Region, Scale, math, path_length};

use super::Pattern;
use super::chain::order_paths;
use super::connect::{Joining, join_lines};
use super::lines::{
    Crossing, Kind, Outlines, Path, cut_lines, follow_lines, link_crossings, split_at_pinches, turn, turned, turned_x,
};
use super::monotonic::order_lines;
use crate::solid::EPSILON;
use crate::{ToolpathError, polygons};

/// How a region is filled. Lengths are in millimetres, and angles in radians.
#[derive(Clone, Copy, Debug)]
pub(super) struct Filling {
    pub scale: Scale,
    pub pattern: Pattern,

    /// The distance between lines beside each other, if they were as close as they can be.
    pub spacing: f64,

    /// From 0 to 1.
    pub density: f32,
    pub angle: f32,

    /// The direction of a bridge, instead of the usual one.
    pub bridge_angle: Option<f32>,
    pub anchor: f32,
    pub longest_anchor: f32,

    /// Lines are joined in their own order, and not those with the closest ends first.
    pub keeps_order: bool,

    /// Whether full lines may be put a little further apart, so that they just fill the region.
    pub is_adjusted: bool,
    pub layer: usize,

    /// Lines that are apart are as many spacings away from here.
    pub middle: Point,

    /// How high the top of the layer is.
    pub z: f64,
}

/// The lines, and how far apart they have become.
pub(super) struct Filled {
    pub paths: Vec<Path>,
    pub spacing: f64,
}

/// A set of lines: how much it is turned, and how far it is moved.
type Sweep = (f32, f32);

const THIRD: f32 = (PI / 3.0) as f32;
const TWO_THIRDS: f32 = (2.0 * PI / 3.0) as f32;
const QUARTER_TURN: f32 = (PI / 2.0) as f32;

/// More points than this take too much memory.
const MOST_POINTS: f64 = 5e7;

impl Filling {
    pub fn fill(&self, region: &Region) -> Result<Filled, ToolpathError> {
        let paths = match self.pattern {
            Pattern::Rectilinear | Pattern::AlignedRectilinear | Pattern::Monotonic | Pattern::MonotonicLine => {
                return Ok(self.fill_with_lines(region)?);
            }
            Pattern::Grid => {
                let mut paths = self.fill_with_sweeps(region, &[(0.0, 0.0), (QUARTER_TURN, 0.0)])?;

                if self.layer % 2 == 1 {
                    paths.iter_mut().for_each(|path| path.reverse());
                }

                paths
            }
            Pattern::Triangles => self.fill_with_sweeps(region, &[(0.0, 0.0), (THIRD, 0.0), (TWO_THIRDS, 0.0)])?,
            Pattern::Stars => {
                let shift = (1.5 * self.spacing / f64::from(self.density)) as f32;

                self.fill_with_sweeps(region, &[(0.0, 0.0), (THIRD, 0.0), (TWO_THIRDS, shift)])?
            }
            Pattern::Cubic => {
                let shift = (0.5f64.sqrt() * self.z) as f32;

                self.fill_with_sweeps(region, &[(0.0, shift), (THIRD, -shift), (TWO_THIRDS, shift)])?
            }
            Pattern::CrossHatch => self.cross_hatch(region)?,
        };

        Ok(Filled { paths, spacing: self.spacing })
    }

    fn scaled(&self, mm: f64) -> f64 {
        self.scale.scaled(mm)
    }

    /// Lines so far apart, in units, that as much is filled as `density` says.
    fn line_spacing(&self, density: f32) -> i64 {
        (self.scaled(self.spacing) / f64::from(density)) as i64
    }

    fn is_joined(&self) -> bool {
        self.longest_anchor >= 0.05 && self.pattern != Pattern::MonotonicLine
    }

    /// The lines are upright when the region is turned back by this.
    fn direction(&self) -> f32 {
        let is_alternating = matches!(self.pattern, Pattern::Rectilinear | Pattern::Monotonic | Pattern::MonotonicLine);

        let angle = match self.bridge_angle {
            Some(angle) => angle,
            None if is_alternating && self.layer % 2 == 1 => self.angle + QUARTER_TURN,
            None => self.angle + 0.0,
        };

        angle + QUARTER_TURN
    }

    /// Lines one way, joined along the outline.
    fn fill_with_lines(&self, region: &Region) -> Result<Filled, ClipError> {
        /// How far lines go into the outline, as a part of their spacing.
        const OVERLAP: f64 = 0.45f32 as f64;

        let nothing = Filled { paths: Vec::new(), spacing: self.spacing };
        let direction = self.direction();
        let mut spacing = self.line_spacing(self.density);
        let outer = self.scaled(-(0.5 - OVERLAP) * self.spacing) as f32 as i64;
        let inner = self.scaled(-0.5 * self.spacing) as f32 as i64;

        let outlines = Outlines::new(region, -direction, outer, Some(inner))?;

        let Some(bounds) = outlines.bounds().filter(|_| outlines.has_inner()) else {
            return Ok(nothing);
        };

        let width = bounds.max.x - bounds.min.x;
        let is_full = self.density > 0.9999;
        let mut adjusted = self.spacing;
        let mut x = bounds.min.x;

        if is_full && self.is_adjusted {
            let usual = spacing;
            spacing = spread(width, spacing);

            if self.density != 1.0 || spacing != usual {
                adjusted = spacing as f64 * self.scale.mm_per_unit();
            }
        } else {
            let middle = turned_x(self.middle, -direction);
            x = middle + align(x - middle, spacing);
        }

        let count = (bounds.max.x - x + spacing - 1) / spacing;

        if is_full {
            x += (spacing + self.scaled(EPSILON) as i64) / 2;
        }

        // OrcaSlicer has no more digits than this here.
        let x = x as f32 as i64;

        let draw = || {
            let mut lines = cut_lines(&outlines, count as usize, x, spacing)?;
            link_crossings(&outlines, &mut lines, self.is_joined());

            if matches!(self.pattern, Pattern::Monotonic | Pattern::MonotonicLine) {
                split_at_pinches(&mut lines)?;

                order_lines(&outlines, &mut lines, self.scale)
            } else {
                follow_lines(&outlines, &mut lines, self.scale)
            }
        };

        // As OrcaSlicer, this leaves out a region with an outline that cannot be right.
        let Some(mut paths) = draw() else {
            return Ok(nothing);
        };

        for path in &mut paths {
            turn(path, direction.into());
            path.dedup();
        }

        Ok(Filled { paths, spacing: adjusted })
    }

    /// Several sets of straight lines that cross each other.
    fn fill_with_sweeps(&self, region: &Region, sweeps: &[Sweep]) -> Result<Vec<Path>, ClipError> {
        let density = (f64::from(self.density) / sweeps.len() as f64) as f32;
        let outer = self.scaled(0.5 * self.spacing) as f32 as i64;
        let outlines = Outlines::new(region, 0.0, outer, None)?;

        if outlines.is_empty() {
            return Ok(Vec::new());
        }

        let margin = self.scaled(self.spacing) as i64 + self.scaled(EPSILON) as i64;
        let spacing = self.line_spacing(density);
        let mut lines = Vec::new();

        for &(angle, shift) in sweeps {
            let angle = self.direction() + angle;
            let shift = self.scaled(shift.into()) as i64;

            if sweep(&outlines.turned(-angle), angle.into(), margin, spacing, shift, &mut lines).is_none() {
                return Ok(Vec::new());
            }
        }

        let delta = -(self.scaled(0.5 * self.spacing) as f32);
        let mut inside = offset_to_regions(std::slice::from_ref(region), delta, Corner::default())?;

        if inside.is_empty() {
            inside.push(region.clone());
        }

        let lines = cut_paths(Operation::Intersection, lines.iter().map(|line| &line[..]), polygons(&inside))?;

        Ok(self.join_or_order(lines, &inside, region))
    }

    fn join_or_order(&self, lines: Vec<Path>, inside: &[Region], region: &Region) -> Vec<Path> {
        let Some(bounds) = Bounds::of_polygons([&region.outline]).filter(|_| !lines.is_empty()) else {
            return Vec::new();
        };

        if !self.is_joined() {
            return order_paths(lines, self.scale);
        }

        let joining = Joining {
            spacing: self.scaled(self.spacing),
            anchor: self.scaled(self.anchor.into()),
            longest_anchor: self.scaled(self.longest_anchor.into()),
            scale: self.scale,
            keeps_order: self.keeps_order,
        };

        let contours: Vec<_> = polygons(inside).cloned().collect();

        join_lines(lines, &contours, bounds, &joining)
    }

    fn cross_hatch(&self, region: &Region) -> Result<Vec<Path>, ToolpathError> {
        let mut paths = Vec::new();
        let delta = self.scaled(-0.5 * self.spacing) as f32;

        for mut inside in offset_to_regions(std::slice::from_ref(region), delta, Corner::default())? {
            let is_turned = f64::from(self.angle.abs()) >= EPSILON;

            if is_turned {
                turn_region(&mut inside, -self.angle);
            }

            let Some(bounds) = Bounds::of_polygons([&inside.outline]) else {
                continue;
            };

            let mut spacing = self.line_spacing(self.density);

            if f64::from(self.density) < 0.999 {
                spacing = (spacing as f64 * 1.08) as i64;
            }

            let corner = Point::new(align(bounds.min.x, 4 * spacing), align(bounds.min.y, 4 * spacing));
            let size = [bounds.max.x - corner.x, bounds.max.y - corner.y].map(|length| length as f64);
            let mut lines = self.hatch(spacing as f64, size)?;

            for point in lines.iter_mut().flatten() {
                *point = Point::new(point.x + corner.x, point.y + corner.y);
            }

            let mut lines = cut_paths(Operation::Intersection, lines.iter().map(|line| &line[..]), inside.polygons())?;
            let least_length = self.scaled(0.8 * self.spacing);
            lines.retain(|line| path_length(line) >= least_length);

            let mut lines = self.join_or_order(lines, std::slice::from_ref(&inside), &inside);

            if is_turned {
                lines.iter_mut().for_each(|line| turn(line, self.angle.into()));
            }

            paths.append(&mut lines);
        }

        Ok(paths)
    }

    /// Lines that go one way for some layers, and then turn into lines that go the other way, over an area of the
    /// given size. In units.
    fn hatch(&self, spacing: f64, size: [f64; 2]) -> Result<Vec<Path>, ToolpathError> {
        // With fewer lines, those that go one way are printed in fewer layers.
        let part = if f64::from(self.density) < 0.3 {
            (1.0 - f64::from(math::exp(f64::from(-5.0 * self.density)) as f32)).clamp(0.2, 1.0)
        } else {
            1.0
        };

        let (turning, straight) = (spacing * 0.4, spacing * part);
        let period = turning + straight;
        let z = self.scaled(self.z) + (straight / 2.0 + turning);
        let rest = z - (z / period).floor() * period;
        let is_first_half = (z % (period * 2.0) - (period - 1.0)) as i64 <= 0;

        if (size[0] / spacing + 2.0) * (size[1] / spacing + 2.0) * 2.0 > MOST_POINTS {
            return Err(ToolpathError::OutOfRange);
        }

        if rest - straight < 0.0 {
            return Ok(straight_lines(is_first_half, spacing, size));
        }

        let progress = (rest - straight) % turning / turning;

        Ok(if progress < 0.5 {
            waves((progress + 0.1) * 2.0, is_first_half, spacing, size)
        } else {
            waves((1.1 - progress) * 2.0, !is_first_half, spacing, size)
        })
    }
}

fn turn_region(region: &mut Region, angle: f32) {
    turn(&mut region.outline.points, angle.into());
    region.holes.iter_mut().for_each(|hole| turn(&mut hole.points, angle.into()));
}

/// The multiple of `spacing` at or below a coordinate, so that lines are in the same place in every region.
fn align(coordinate: i64, spacing: i64) -> i64 {
    coordinate.div_euclid(spacing) * spacing
}

/// Puts lines so far apart that a whole number of them fits, but no more than a fifth further.
fn spread(width: i64, spacing: i64) -> i64 {
    let width = width as f64 - EPSILON;
    let count = (width / spacing as f64) as i64;

    if count == 0 {
        return spacing;
    }

    let spread = (width / count as f64) as i64;

    if spread as f64 / spacing as f64 > 1.2 { (spacing as f64 * 1.2 + 0.5).floor() as i64 } else { spread }
}

/// Lines from side to side, turned by `angle`. `None` when the outlines are not proper ones.
pub(super) fn sweep(
    outlines: &Outlines,
    angle: f64,
    margin: i64,
    spacing: i64,
    shift: i64,
    lines: &mut Vec<Path>,
) -> Option<()> {
    let bounds = outlines.bounds()?;
    let shift = -shift.rem_euclid(spacing);
    let start = shift + align(bounds.min.x - shift, spacing);
    let count = (bounds.max.x - start + spacing - 1) / spacing;
    let (cos, sin) = (math::cos(angle), math::sin(angle));

    for line in cut_lines(outlines, count as usize, start, spacing)? {
        if line.x < bounds.min.x + margin || line.x > bounds.max.x - margin {
            continue;
        }

        for [low, high] in line.crossings.as_chunks().0 {
            if (low.kind, high.kind) != (Kind::OuterLow, Kind::OuterHigh) {
                return None;
            }

            let point = |crossing: &Crossing| {
                let point = Point::new(line.x, crossing.y());

                if angle == 0.0 { point } else { turned(point, cos, sin) }
            };

            lines.push(vec![point(low), point(high)]);
        }
    }

    Some(())
}

fn rounded(x: f64, y: f64) -> Point {
    Point::new(x.round() as i64, y.round() as i64)
}

fn swap_axes(lines: &mut [Path]) {
    lines.iter_mut().flatten().for_each(|point| *point = Point::new(point.y, point.x));
}

fn straight_lines(is_upright: bool, spacing: f64, [width, height]: [f64; 2]) -> Vec<Path> {
    let (length, across) = if is_upright { (height, width) } else { (width, height) };
    let count = (across / spacing + 1.0) as i64;

    let mut lines: Vec<Path> =
        (0..count).map(|line| spacing * line as f64).map(|y| vec![rounded(0.0, y), rounded(length, y)]).collect();

    if is_upright {
        swap_axes(&mut lines);
    }

    lines
}

/// Lines with steps in them. `progress` says how far they go to the sides: from 0 for straight ones, to 1 for ones
/// that touch each other.
fn waves(progress: f64, is_upright: bool, spacing: f64, [width, height]: [f64; 2]) -> Vec<Path> {
    let period = spacing * 2.0;
    let (length, across) = if is_upright { (height, width) } else { (width, height) };
    let (steps, count) = ((length / period + 2.0) as i64, (across / period + 2.0) as i64);
    let offset = progress * 1.0 / 8.0 * period;

    let step = [
        rounded(0.25 * period - offset, offset),
        rounded(0.25 * period + offset, offset),
        rounded(0.75 * period - offset, -offset),
        rounded(0.75 * period + offset, -offset),
    ];

    let moved = |points: &[Point], by: Point| -> Path {
        points.iter().map(|point| Point::new(point.x + by.x, point.y + by.y)).collect()
    };

    let line: Path = (0..steps).flat_map(|index| moved(&step, rounded(index as f64 * period, 0.0))).collect();

    let odd = (0..count).map(|index| rounded(0.0, period * index as f64));
    let even = (0..count).map(|index| rounded(-0.5 * period, (index as f64 + 0.5) * period));
    let mut lines: Vec<Path> = odd.chain(even).map(|by| moved(&line, by)).collect();

    if is_upright {
        swap_axes(&mut lines);
    }

    lines
}
