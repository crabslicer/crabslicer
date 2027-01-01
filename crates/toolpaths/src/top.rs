// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: PerimeterGenerator.cpp (split_top_surfaces).

//! Leaves the parts seen from the top to infill, so that they have only one wall.

use crabslicer_clipper::{ClipError, Corner, offset_polygons, offset_to_regions, trim_to_bounds};
use crabslicer_geometry::{Bounds, Region};

use crate::walls::{Neighbours, Sizes};
use crate::{Length, WallParams, intersect, polygons, subtract, subtract_safely, unite_both};

/// How far a bridge reaches beyond the hole under it, in millimetres.
const BRIDGE_MARGIN: f64 = 1.0;

pub(crate) struct Split {
    /// Where infill is to begin right inside the outer wall.
    pub top: Vec<Region>,
    /// Where the other walls go.
    pub rest: Vec<Region>,
    /// What infill may not leave.
    pub limit: Vec<Region>,
}

/// `inside` is what the middle of the outer wall runs around.
pub(crate) fn split_top(
    inside: &[Region],
    above: &[Region],
    near: &Neighbours,
    sizes: &Sizes,
    params: &WallParams,
    least_width: Length,
) -> Result<Split, ClipError> {
    let corner = Corner::default();
    let scale = params.scale;
    let grow = |regions: &[Region], delta: f64| offset_to_regions(regions, delta as f32, corner);

    let outer_spacing = sizes.outer_spacing as f64;
    let inner_walls = i64::from(params.walls).saturating_sub(1).max(0);
    let inner_walls_width = 0.9 * sizes.inner_spacing.saturating_mul(inner_walls) as f64;
    let all_walls_width = match params.walls {
        0 => 0.0,
        _ => {
            let width = sizes.outer_width.saturating_add(sizes.inner_spacing.saturating_mul(inner_walls));
            0.9 * (width as f64 * scale.mm_per_unit())
        }
    };

    // Not so far that it pushes the other walls into the infill.
    let mut margin = scale.scaled(all_walls_width) as i64;
    margin = if margin as f64 > inner_walls_width { margin - inner_walls_width as i64 } else { 0 };

    let bounds = Bounds::of_polygons(polygons(inside)).unwrap_or_default();
    let inner_width = sizes.inner_width as f64 * scale.mm_per_unit();
    let least_width = scale.scaled(least_width.of(inner_width)).max(outer_spacing / 2.0 + 10.0);
    let above = offset_polygons(&trim_to_bounds(polygons(above), bounds), least_width as f32, corner)?;

    // As if there were a second wall.
    let second = grow(inside, -outer_spacing)?;

    let mut over_air = Vec::new();

    if let Some(below) = near.below {
        let below = trim_to_bounds(polygons(below), bounds);
        let bridge_margin =
            (scale.scaled(BRIDGE_MARGIN) as f32).min(scale.scaled(params.nozzle_diameter * BRIDGE_MARGIN / 0.4) as f32);
        let margin = 1.5 * outer_spacing.max(sizes.inner_width as f64)
            + f64::from(bridge_margin)
            + sizes.inner_spacing as f64 / 2.0;
        over_air = grow(&subtract_safely(inside, &below)?, margin)?;
    }

    let supported = subtract_safely(inside, polygons(&over_air))?;
    let top = subtract_safely(&supported, &above)?;
    let between_walls = subtract(polygons(&top), polygons(&second))?;

    let covered = grow(&top, margin as f64 + least_width - outer_spacing / 2.0)?;
    let not_top = subtract_safely(inside, polygons(&covered))?;
    let top = subtract_safely(&second, polygons(&not_top))?;

    let limit = grow(inside, outer_spacing / 2.0 - scale.scaled(params.infill_width / 2.0))?;
    let mut rest = intersect(&not_top, inside)?;

    if params.finds_gaps {
        rest = unite_both(&rest, &between_walls)?;
    }

    // United once more, as OrcaSlicer does.
    let top = unite_both(&[], &top)?;

    Ok(Split { top, rest, limit })
}
