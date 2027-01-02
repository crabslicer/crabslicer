// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Fill/FillRectilinear.cpp (FillSupportBase) and Fill/FillConcentric.cpp.

//! Fills the areas of supports.

use crabslicer_clipper::{Corner, offset_to_regions, offset_twice};
use crabslicer_geometry::{Bounds, Point, Polygon, Region, Scale, math};

use super::connect::{Joining, join_support_lines};
use super::lines::{Outlines, Path, turned, turned_x};
use super::patterns::{Filling, sweep};
use super::{LEAST_DENSITY, LEAST_SPACING, MAX_LENGTH, Pattern};
use crate::solid::EPSILON;
use crate::{ToolpathError, order_outside_in};

/// How the lines of a support are laid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupportPattern {
    /// Lines that are joined along the outline, and parts of the outline where that reaches far from them.
    Sparse,

    /// Lines there and back.
    Rectilinear,

    /// Two sets of lines that cross.
    Grid,

    /// Rings from the outline inwards.
    Concentric,
}

/// How an area of a support is filled.
#[derive(Clone, Copy, Debug)]
pub struct SupportFilling {
    pub scale: Scale,
    pub pattern: SupportPattern,

    /// The distance between lines beside each other if they were as close as they can be, in millimetres.
    pub spacing: f64,

    /// From 0 to 1.
    pub density: f32,

    /// In radians. Layers with the same one have their lines above each other.
    pub angle: f32,

    /// Instead, lines go through the middle of each region, and straight ones across those of the layer before this one.
    pub layer: Option<usize>,

    /// Lines go through the middle of each region, as they do with a layer, but are not turned.
    pub is_centered: bool,

    /// The lines of a grid are joined in their own order, and not those with the closest ends first.
    pub keeps_order: bool,
}

impl SupportFilling {
    /// The lines from the edge of the region to the other, which are cut off half a line before it.
    pub fn fill(&self, region: &Region) -> Result<Vec<Vec<Point>>, ToolpathError> {
        let spacing = self.scale.scaled(self.spacing);

        let is_usable = (LEAST_SPACING as f64..=MAX_LENGTH).contains(&spacing)
            && (LEAST_DENSITY * 0.01..=1.0).contains(&f64::from(self.density))
            && self.angle.is_finite();

        if !is_usable {
            return Err(ToolpathError::OutOfRange);
        }

        let mut paths = match self.pattern {
            SupportPattern::Sparse => self.fill_sparsely(region)?,
            SupportPattern::Rectilinear if self.layer.is_some() => self.fill_as(Pattern::Rectilinear, region)?,
            SupportPattern::Rectilinear => self.fill_as(Pattern::AlignedRectilinear, region)?,
            SupportPattern::Grid => self.fill_as(Pattern::Grid, region)?,
            SupportPattern::Concentric => self.fill_with_rings(region)?,
        };

        paths.retain(|path| path.len() > 1);

        Ok(paths)
    }

    fn fill_as(&self, pattern: Pattern, region: &Region) -> Result<Vec<Path>, ToolpathError> {
        /// Long enough to join all lines, in millimetres.
        const ANCHOR: f32 = 1000.0;

        let filling = Filling {
            scale: self.scale,
            pattern,
            spacing: self.spacing,
            density: self.density,
            angle: self.angle,
            bridge_angle: None,
            anchor: ANCHOR,
            longest_anchor: ANCHOR,
            keeps_order: self.keeps_order,
            is_adjusted: false,

            // OrcaSlicer's own number for no layer is an odd one.
            layer: self.layer.unwrap_or(1),
            middle: self.middle(region),
            z: 0.0,
        };

        Ok(filling.fill(region)?.paths)
    }

    fn middle(&self, region: &Region) -> Point {
        let bounds = Bounds::of_polygons([&region.outline]).filter(|_| self.is_centered || self.layer.is_some());
        let Bounds { min, max } = bounds.unwrap_or_default();

        Point::new((min.x + max.x) / 2, (min.y + max.y) / 2)
    }

    fn fill_sparsely(&self, region: &Region) -> Result<Vec<Path>, ToolpathError> {
        let direction = self.angle + (std::f64::consts::PI / 2.0) as f32;
        let spacing = self.scale.scaled(self.spacing);
        let line_spacing = spacing / f64::from(self.density);
        let outer = self.scale.scaled(-0.5 * self.spacing) as f32 as i64;
        let outlines = Outlines::new(region, -direction, outer, None)?;
        let middle = turned_x(self.middle(region), -direction);
        let mut lines = Vec::new();

        let Some(bounds) = Bounds::of_polygons(outlines.outer()) else {
            return Ok(lines);
        };

        // As OrcaSlicer, this leaves out a region with an outline that cannot be right.
        if sweep(&outlines, 0.0, 0, line_spacing as i64, -middle, &mut lines).is_none() {
            return Ok(Vec::new());
        }

        let joining = Joining { spacing, anchor: 0.0, longest_anchor: 0.0, scale: self.scale, keeps_order: false };
        let mut paths = join_support_lines(lines, outlines.outer(), bounds, &joining, line_spacing);

        // OrcaSlicer has no more digits than this here.
        let [cos, sin] = [math::cos(direction.into()), math::sin(direction.into())].map(|part| f64::from(part as f32));
        paths.iter_mut().flatten().for_each(|point| *point = turned(*point, cos, sin));

        Ok(paths)
    }

    fn fill_with_rings(&self, region: &Region) -> Result<Vec<Path>, ToolpathError> {
        let spacing = self.scale.scaled(self.spacing) as i64;

        // OrcaSlicer has no more digits than this here.
        let distance = (spacing as f32 / self.density) as i64;
        let delta = self.scale.scaled(-0.5 * self.spacing) as f32;
        let mut paths = Vec::new();

        for inside in offset_to_regions(std::slice::from_ref(region), delta, Corner::default())? {
            let mut left = offset_to_regions(std::slice::from_ref(&inside), -0.0, Corner::default())?;
            let mut rings: Vec<Polygon> = Vec::new();

            // Further in than needed and then back, which leaves out what is too narrow for a line.
            while !left.is_empty() {
                rings.extend(left.iter().flat_map(Region::polygons).cloned());
                left = offset_twice(&left, -(distance + spacing / 2) as f32, (spacing / 2) as f32, Corner::default())?;
            }

            let mut place = Point::default();

            for mut ring in order_outside_in(&rings)? {
                ring.pop();
                let start = nearest(&ring, place);
                ring.rotate_left(start);
                ring.push(ring[0]);
                place = ring[0];
                paths.push(ring);
            }
        }

        Ok(paths)
    }
}

/// Of points that are as near, the last one.
fn nearest(points: &[Point], place: Point) -> usize {
    let (mut nearest, mut least) = (0, f64::MAX);

    for (index, point) in points.iter().enumerate() {
        let distance = place.distance_squared(*point);

        if distance <= least {
            (nearest, least) = (index, distance);
        }

        if least < EPSILON {
            break;
        }
    }

    nearest
}
