// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.4.2: TriangleMeshSlicer.cpp (make_expolygons, slice_mesh_ex) and ExPolygon.cpp
// (keep_largest_contour_only).

use crabslicer_clipper::{ClipError, Corner, FillRule, offset_to_regions, offset_twice, simplify, unite};
use crabslicer_geometry::{Polygon, Region};
use crabslicer_mesh::TriangleMesh;

use crate::{MAX_COORDINATE, SliceError, SliceParams, SlicingMode, map_layers, slice_mesh};

/// Lengths are in millimetres.
#[derive(Clone, Copy, Debug, Default)]
pub struct RegionParams {
    pub slice: SliceParams,
    /// Closes gaps narrower than twice this.
    pub closing_radius: f32,
    /// Grows every region by this, or shrinks it when negative.
    pub extra_offset: f32,
    /// Leaves out points that move the contours by no more than this; 0 for none.
    pub resolution: f64,
}

/// The solid regions of `mesh` at each of `heights` (millimetres, ascending).
///
/// As [`slice_mesh`], with the contours of each layer united: every hole belongs to the outline it is in, and nothing
/// overlaps.
pub fn slice_regions(
    mesh: &TriangleMesh,
    heights: &[f32],
    params: &RegionParams,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<Vec<Region>>, SliceError> {
    let RegionParams { closing_radius, extra_offset, resolution, .. } = *params;
    let is_usable = |length: f64| params.slice.scale.scaled(length).abs() <= MAX_COORDINATE.into();

    if ![closing_radius.into(), extra_offset.into(), resolution].into_iter().all(is_usable)
        || closing_radius < 0.0
        || resolution < 0.0
    {
        return Err(SliceError::OutOfRange);
    }

    // The largest contour is chosen once they are united.
    let with_holes_closed = |mode| match mode {
        SlicingMode::PositiveLargestContour => SlicingMode::Positive,
        mode => mode,
    };
    let contour_params = SliceParams {
        mode: with_holes_closed(params.slice.mode),
        mode_below: with_holes_closed(params.slice.mode_below),
        ..params.slice
    };
    let layers = slice_mesh(mesh, heights, &contour_params, is_cancelled)?;

    map_layers(layers, |layer, contours| {
        if is_cancelled() {
            return Err(SliceError::Cancelled);
        }

        make_regions(&contours, params, params.slice.mode_of(layer)).map_err(|error| match error {
            ClipError::Failed => SliceError::Unresolved,
            ClipError::OutOfRange => SliceError::OutOfRange,
        })
    })
}

fn make_regions(contours: &[Polygon], params: &RegionParams, mode: SlicingMode) -> Result<Vec<Region>, ClipError> {
    let rule = match mode {
        SlicingMode::EvenOdd => FillRule::EvenOdd,
        SlicingMode::PositiveLargestContour => FillRule::Positive,
        SlicingMode::Regular | SlicingMode::Positive => FillRule::NonZero,
    };
    let (outwards, inwards) = offsets(params);
    let corner = Corner::default();

    let mut regions = unite(contours, rule)?;

    if outwards > 0.0 && inwards < 0.0 {
        regions = offset_twice(&regions, outwards, inwards, corner)?;
    } else if outwards > 0.0 || inwards < 0.0 {
        regions = offset_to_regions(&regions, if outwards > 0.0 { outwards } else { inwards }, corner)?;
    }

    if mode == SlicingMode::PositiveLargestContour {
        keep_largest(&mut regions);
    }

    let resolution = params.slice.scale.scaled(params.resolution) as f32;

    if resolution == 0.0 {
        return Ok(regions);
    }

    let mut simplified = Vec::with_capacity(regions.len());

    for region in &regions {
        simplified.append(&mut simplify(region, resolution.into())?);
    }

    Ok(simplified)
}

/// How far to go out, and then in, so that gaps close and the extra offset is what is left.
fn offsets(params: &RegionParams) -> (f32, f32) {
    let RegionParams { closing_radius, extra_offset, .. } = *params;
    let scaled = |mm: f32| params.slice.scale.scaled(mm.into()) as f32;

    if closing_radius >= extra_offset {
        (scaled(closing_radius), -scaled(closing_radius - extra_offset))
    } else {
        (scaled(extra_offset), 0.0)
    }
}

fn keep_largest(regions: &mut Vec<Region>) {
    let mut largest = (0.0, 0);

    for (index, region) in regions.iter().enumerate() {
        let area = region.outline.area();

        if area > largest.0 {
            largest = (area, index);
        }
    }

    if regions.len() > 1 {
        *regions = vec![regions.swap_remove(largest.1)];
    }
}
