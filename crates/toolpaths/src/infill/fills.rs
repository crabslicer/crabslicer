// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Fill/Fill.cpp and Fill/FillBase.cpp (fill_surface_extrusion).

//! Draws the lines in the areas of a layer.

use std::cmp::Ordering;

use crabslicer_clipper::{ClipError, Corner, offset_polygons_to_regions};
use crabslicer_geometry::{Point, Polygon, Region};
use crabslicer_slicing::LayerHeights;

use super::close_ends::join_close_ends;
use super::patterns::{Filled, Filling};
use super::{InfillParams, LineKind, Pattern};
use crate::regions::by_region;
use crate::solid::{FillArea, FillKind};
use crate::{Flow, Length, SAFETY_OFFSET, ToolpathError, for_each_layer, polygons, subtract_safely};

/// Lines that fill a region.
#[derive(Clone, Debug, PartialEq)]
pub struct Infill {
    pub kind: FillKind,

    /// Their cross-section, which is the same for all.
    pub flow: Flow,
    pub paths: Vec<Vec<Point>>,

    /// Whether the lines may be printed from their last point to their first.
    pub is_reversible: bool,

    /// Whether the lines must be printed in this order.
    pub keeps_order: bool,
}

/// How an object is filled where it has one set of settings.
#[derive(Clone, Copy, Debug)]
pub struct FillStyle<'a> {
    pub params: &'a InfillParams,
    pub speeds: LineSpeeds,
}

/// What lines are printed with. It makes no difference to where they are, but areas that are filled alike are only
/// filled together when this is the same too.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LineSpeeds {
    pub top: f32,
    pub bridge: f32,
    pub internal_bridge: f32,
    pub sparse: f32,
    pub solid: f32,

    /// How much is pressed out for sparse lines, of what they need.
    pub sparse_flow: f64,
}

/// All that decides how areas are filled. Those for which it is the same are filled together.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Style {
    kind: FillKind,

    /// The kind as it is printed: on the bed nothing is a bridge.
    is_bridge: bool,
    bridge_angle: Option<f32>,
    pattern: Pattern,
    spacing: f64,
    angle: f32,

    /// In percent.
    density: f32,
    anchor: f32,
    longest_anchor: f32,
    flow: Flow,

    /// Zero for bottoms: OrcaSlicer doesn't tell their speeds apart.
    speed: f32,
    flow_ratio: f64,
}

impl Style {
    /// `None` when the area is left empty.
    fn new(area: &FillArea, layer: usize, style: &FillStyle) -> Option<Self> {
        let FillStyle { params, speeds } = style;
        let is_sparse = area.kind == FillKind::Sparse;
        let is_bridge = !params.is_on_bed(layer) && matches!(area.kind, FillKind::Bridge | FillKind::InternalBridge);

        let kind = match area.kind {
            FillKind::Bridge if !is_bridge => FillKind::Bottom,
            FillKind::InternalBridge if !is_bridge => FillKind::Solid,
            kind => kind,
        };

        let (pattern, density) = match kind {
            FillKind::Sparse => (params.sparse_pattern, params.sparse_density),
            FillKind::Top => (params.top_pattern, params.top_density),
            FillKind::Bottom => (params.bottom_pattern, params.bottom_density),
            FillKind::Solid => (params.solid_pattern, 100.0),
            FillKind::Bridge | FillKind::InternalBridge => (params.bridge_pattern(), 100.0),
        };

        if density <= 0.0 {
            return None;
        }

        let line = match kind {
            FillKind::Sparse => LineKind::Sparse,
            FillKind::Top => LineKind::Top,
            _ => LineKind::Solid,
        };

        let flow = match kind {
            FillKind::Bridge => params.bridge_flow(params.has_thick_bridges, layer),
            FillKind::InternalBridge => params.bridge_flow(params.has_thick_internal_bridges, layer),
            _ => params.flow(line, layer),
        };

        // Sparse lines are in the same places in every layer, also when the first is higher.
        let spacing = if is_sparse { params.usual_sparse_flow() } else { flow }.spacing().into();

        let anchor = |length: Length| match length {
            Length::Millimetres(length) => length as f32,
            Length::Percent(percent) => (f64::from(percent as f32) * 0.01 * spacing) as f32,
        };

        let longest_anchor = if is_sparse { anchor(params.longest_anchor) } else { 1000.0 };
        let direction = if is_sparse { params.sparse_direction } else { params.solid_direction };

        Some(Self {
            kind,
            is_bridge,
            bridge_angle: area.bridge_angle.map(|angle| angle as f32),
            pattern,
            spacing,
            angle: direction.to_radians() as f32,
            density: density as f32,
            anchor: if is_sparse { anchor(params.anchor).min(longest_anchor) } else { 1000.0 },
            longest_anchor,
            flow,
            speed: match kind {
                FillKind::Top => speeds.top,
                FillKind::Bottom => 0.0,
                FillKind::Bridge => speeds.bridge,
                FillKind::InternalBridge => speeds.internal_bridge,
                FillKind::Sparse => speeds.sparse,
                FillKind::Solid => speeds.solid,
            },
            flow_ratio: if is_sparse { speeds.sparse_flow } else { 1.0 },
        })
    }

    /// What is filled first may take from what comes after it: bridges do.
    fn compare(&self, other: &Self) -> Ordering {
        // As OrcaSlicer numbers them.
        let pattern = |style: &Self| match style.pattern {
            Pattern::Monotonic => 0,
            Pattern::MonotonicLine => 1,
            Pattern::Rectilinear => 2,
            Pattern::AlignedRectilinear => 3,
            Pattern::Grid => 4,
            Pattern::Triangles => 5,
            Pattern::Stars => 6,
            Pattern::Cubic => 7,
            Pattern::CrossHatch => 8,
        };

        let kind = |style: &Self| match style.kind {
            FillKind::Sparse => 0,
            FillKind::Solid => 1,
            FillKind::Top => 2,
            FillKind::Bottom => 3,
            FillKind::Bridge => 4,
            FillKind::InternalBridge => 5,
        };

        let bridge_angle = |style: &Self| style.bridge_angle.unwrap_or(-1.0);

        let numbers = |style: &Self| {
            let flow = style.flow;

            [style.angle, style.density, style.anchor, style.longest_anchor, flow.width(), flow.height()]
        };

        let compare = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| a.total_cmp(b)).find(|order| order.is_ne());

        bridge_angle(other)
            .total_cmp(&bridge_angle(self))
            .then_with(|| pattern(self).cmp(&pattern(other)))
            .then_with(|| self.spacing.total_cmp(&other.spacing))
            .then_with(|| compare(&numbers(self), &numbers(other)).unwrap_or(Ordering::Equal))
            .then_with(|| self.is_bridge.cmp(&other.is_bridge))
            .then_with(|| kind(self).cmp(&kind(other)))
            .then_with(|| self.speed.total_cmp(&other.speed))
            .then_with(|| self.flow_ratio.total_cmp(&other.flow_ratio))
    }

    fn fill(
        &self,
        region: &Region,
        (layer, top): (usize, f64),
        params: &InfillParams,
    ) -> Result<Filled, ToolpathError> {
        let bridge_density = match self.kind {
            FillKind::Bridge => Some(params.bridge_density),
            FillKind::InternalBridge => Some(params.internal_bridge_density),
            _ => None,
        };

        let filling = Filling {
            scale: params.scale,
            pattern: self.pattern,
            spacing: self.spacing,
            density: bridge_density.map_or(0.01 * f64::from(self.density), |density| density / 100.0) as f32,
            angle: self.angle,
            bridge_angle: self.bridge_angle,
            anchor: self.anchor,
            longest_anchor: self.longest_anchor,
            keeps_order: false,
            is_adjusted: bridge_density.is_none(),
            layer,
            middle: Point::default(),
            z: top,
        };

        filling.fill(region)
    }
}

/// Areas that are filled the same way.
struct Group {
    style: Style,

    /// The first of an object's regions that has any of them. The lines belong to it.
    owner: usize,
    regions: Vec<Region>,
}

/// `areas` are those of each region.
fn group_areas(areas: &[&[FillArea]], layer: usize, styles: &[FillStyle]) -> Result<Vec<Group>, ClipError> {
    let mut groups: Vec<Group> = Vec::new();

    for (owner, (areas, style)) in areas.iter().zip(styles).enumerate() {
        for area in *areas {
            let Some(style) = Style::new(area, layer, style) else {
                continue;
            };

            match groups.binary_search_by(|group| group.style.compare(&style)) {
                Ok(index) => groups[index].regions.push(area.region.clone()),
                Err(index) => groups.insert(index, Group { style, owner, regions: vec![area.region.clone()] }),
            }
        }
    }

    // No two may cover the same place.
    let mut taken: Vec<Polygon> = Vec::new();

    for group in &mut groups {
        let before = std::mem::take(&mut group.regions);
        let contours: Vec<Polygon> = polygons(&before).cloned().collect();

        group.regions = if !taken.is_empty() {
            subtract_safely(&before, &taken)?
        } else if before.len() > 1 {
            offset_polygons_to_regions(&contours, SAFETY_OFFSET, Corner::default())?
        } else {
            before
        };

        taken.extend(contours);
    }

    Ok(groups)
}

fn fill_layer(
    areas: &[&[FillArea]],
    place: (usize, f64),
    styles: &[FillStyle],
) -> Result<Vec<Vec<Infill>>, ToolpathError> {
    let mut infill: Vec<Vec<Infill>> = styles.iter().map(|_| Vec::new()).collect();

    for Group { style, owner, regions } in group_areas(areas, place.0, styles)? {
        let params = styles[owner].params;
        let number = place.0 + params.raft_layers;

        for region in regions {
            let Filled { mut paths, spacing } = style.fill(&region, (number, place.1), params)?;

            if paths.is_empty() {
                continue;
            }

            let is_sparse = style.kind == FillKind::Sparse;
            let flow = if is_sparse { style.flow } else { style.flow.with_spacing(spacing as f32)? };
            let is_reversible = style.pattern != Pattern::Grid;
            let keeps_order = matches!(style.pattern, Pattern::Monotonic | Pattern::MonotonicLine);

            if is_sparse && !keeps_order {
                paths = join_close_ends(paths, params.scale.scaled(2.0 * spacing), is_reversible, params.scale);
            }

            paths.retain(|path| path.len() > 1);

            infill[owner].push(Infill { kind: style.kind, flow, paths, is_reversible, keeps_order });
        }
    }

    Ok(infill)
}

/// The sparse lines of a layer only, for bridges to rest on.
///
/// As in OrcaSlicer, layers of a raft do not count here. With an odd number of them, the lines that are printed go the
/// other way.
pub(super) fn sparse_lines(
    areas: &[&[FillArea]],
    place: (usize, f64),
    styles: &[FillStyle],
) -> Result<Vec<Vec<Point>>, ToolpathError> {
    let mut lines = Vec::new();

    for Group { style, owner, regions } in group_areas(areas, place.0, styles)? {
        if style.kind == FillKind::Sparse {
            for region in regions {
                lines.append(&mut style.fill(&region, place, styles[owner].params)?.paths);
            }
        }
    }

    Ok(lines)
}

/// Draws the lines that fill the areas from [`crate::find_fill_areas`], for every layer from the lowest up.
///
/// `is_cancelled` is asked now and then, possibly from several threads.
pub fn make_infill(
    areas: &[Vec<FillArea>],
    heights: &LayerHeights,
    params: &InfillParams,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<Vec<Infill>>, ToolpathError> {
    let style = FillStyle { params, speeds: LineSpeeds::default() };

    Ok(make_region_infill(&[areas], heights, &[style], is_cancelled)?.pop().unwrap_or_default())
}

/// As [`make_infill`], for the areas from [`crate::find_region_fill_areas`]. Lines through several regions belong to the
/// first of them.
pub fn make_region_infill(
    areas: &[&[Vec<FillArea>]],
    heights: &LayerHeights,
    styles: &[FillStyle],
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<Vec<Vec<Infill>>>, ToolpathError> {
    styles.iter().try_for_each(|style| style.params.check())?;
    check_places(areas.iter().copied().flatten().flatten())?;

    if areas.len() != styles.len() || areas.iter().any(|areas| areas.len() != heights.count()) {
        return Err(ToolpathError::LayersDiffer);
    }

    let layers = for_each_layer(heights.count(), |layer| {
        if is_cancelled() {
            return Err(ToolpathError::Cancelled);
        }

        let areas: Vec<&[FillArea]> = areas.iter().map(|areas| &areas[layer][..]).collect();

        fill_layer(&areas, (layer, heights.top(layer)), styles)
    })?;

    Ok(by_region(layers, styles.len()))
}

/// So far from the origin, products of coordinates still fit in 64 bits.
const MAX_COORDINATE: i64 = 1_500_000_000;

pub(super) fn check_places<'a>(areas: impl Iterator<Item = &'a FillArea>) -> Result<(), ToolpathError> {
    let mut points = areas.flat_map(|area| &area.region.outline.points);
    let is_near = |value: i64| (-MAX_COORDINATE..=MAX_COORDINATE).contains(&value);

    if points.all(|point| is_near(point.x) && is_near(point.y)) { Ok(()) } else { Err(ToolpathError::OutOfRange) }
}
