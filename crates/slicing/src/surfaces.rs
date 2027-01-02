// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: PrintObject.cpp (detect_surfaces_type).

use crabslicer_clipper::{
    ClipError, Corner, FillRule, Operation, clip_by_piece, clip_to_regions, offset_polygons, offset_to_regions,
    offset_twice, trim_to_bounds, unite,
};
use crabslicer_geometry::{Bounds, Polygon, Region, Scale};

use crate::{MAX_COORDINATE, SliceError, map_layers};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceKind {
    /// Nothing lies above it, so it is seen from the top.
    Top,

    /// The first layer, or an overhang on a support that touches it.
    Bottom,

    /// Nothing lies below it, so it has to be printed in the air.
    Bridge,

    /// There is material both above and below.
    Internal,
}

/// A part of a layer, and which side of the model it is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Surface {
    pub kind: SurfaceKind,
    pub region: Region,
}

/// Where tops grow to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExpansionDirection {
    #[default]
    Both,

    /// Into the holes that something rising from the middle of a top leaves in it.
    Inward,

    /// Past the outer edge, which joins tops that something rising lies between.
    Outward,
}

/// The lines of a layer that tell how far tops may grow, in millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExpansionLines {
    /// From the middle of one inner wall to that of the next.
    pub wall_spacing: f32,

    /// How wide the infill of a top is. What is narrower than two of these does not grow.
    pub top_width: f32,
}

/// Grows tops under what rises from them, so that this rests on solid infill. Lengths are in millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TopExpansion {
    /// How far. With zero, tops stay as they are.
    pub distance: f64,

    /// How far from the walls they stay, so that no mark is seen on the outside.
    pub margin: f64,
    pub direction: ExpansionDirection,

    /// Tops have one wall only.
    pub has_one_wall: bool,
    pub lines: ExpansionLines,
    pub first_layer_lines: ExpansionLines,
}

/// Lengths are in millimetres.
#[derive(Clone, Copy, Debug)]
pub struct SurfaceParams {
    pub scale: Scale,

    /// Parts narrower than a fifth of this are not taken as a top or a bottom.
    pub outer_wall_width: f32,
    pub inner_wall_width: f32,

    /// For all walls of the first layer, instead of the others.
    pub first_layer_width: Option<f32>,

    /// How many walls a layer has, the outer one included.
    pub walls: u32,

    /// Overhangs rest on a support that touches them, so that they need no bridges.
    pub is_fully_supported: bool,

    /// Prints the layer above a bridge as a bridge too, where it is wide enough.
    pub has_second_bridge_layer: bool,

    /// Vase mode: only this many layers are filled, the last of them as a top.
    pub vase_bottom_layers: Option<usize>,

    /// Makes tops larger. Of no use where they get no solid infill.
    pub top_expansion: Option<TopExpansion>,
}

impl Default for SurfaceParams {
    /// Usual for a 0.4 mm nozzle.
    fn default() -> Self {
        Self {
            scale: Scale::default(),
            outer_wall_width: 0.42,
            inner_wall_width: 0.45,
            first_layer_width: None,
            walls: 2,
            is_fully_supported: false,
            has_second_bridge_layer: false,
            vase_bottom_layers: None,
            top_expansion: None,
        }
    }
}

/// Moves the clipping sides out a little, so that sides that all but coincide leave no slivers.
const SAFETY_OFFSET: f32 = 10.0;

/// In millimetres. What is further from something than this does not touch it.
const NEAR: f64 = 0.0001;

/// Splits the regions of every layer, lowest first, by whether there is material above and below them.
///
/// A part with nothing above nor below counts as [`SurfaceKind::Bridge`], unless it is a narrow crack, which counts as
/// [`SurfaceKind::Top`]. `is_cancelled` is asked now and then, possibly from several threads.
pub fn find_surfaces(
    layers: &[Vec<Region>],
    params: &SurfaceParams,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<Vec<Surface>>, SliceError> {
    find_surfaces_among(layers, layers, params, is_cancelled)
}

/// As [`find_surfaces`], for a part of each layer. `whole` is all there is in the layers.
pub fn find_surfaces_among(
    layers: &[Vec<Region>],
    whole: &[Vec<Region>],
    params: &SurfaceParams,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<Vec<Surface>>, SliceError> {
    let is_usable = |width: f32| width > 0.0 && params.scale.scaled(width.into()) <= MAX_COORDINATE.into();

    let widths = [Some(params.outer_wall_width), Some(params.inner_wall_width), params.first_layer_width];

    let is_length = |length: f64| length >= 0.0 && params.scale.scaled(length) <= MAX_COORDINATE.into();

    let can_expand = params.top_expansion.is_none_or(|expansion| {
        let TopExpansion { distance, margin, lines, first_layer_lines, .. } = expansion;
        let lines = [lines, first_layer_lines].map(|lines| [lines.wall_spacing, lines.top_width]);

        is_length(distance) && is_length(margin) && lines.into_iter().flatten().all(is_usable)
    });

    if !can_expand || !widths.into_iter().flatten().all(is_usable) {
        return Err(SliceError::OutOfRange);
    }

    if layers.len() != whole.len() {
        return Err(SliceError::OutOfRange);
    }

    let filled = params.vase_bottom_layers.map_or(layers.len(), |count| count.min(layers.len()));

    let surfaces = map_layers(layers.iter().collect(), |index, regions: &Vec<Region>| {
        if is_cancelled() {
            return Err(SliceError::Cancelled);
        }

        if index >= filled {
            return Ok(all_of(SurfaceKind::Internal, regions));
        }

        // The bottom of a vase is closed with a top, so that it gets a top's pattern.
        if params.vase_bottom_layers.is_some() && filled > 1 && index == filled - 1 {
            return Ok(all_of(SurfaceKind::Top, regions));
        }

        let below = index.checked_sub(1).map(|below| &whole[below][..]);
        let above = whole.get(index + 1).map(|above| &above[..]);

        Ok(split_layer(regions, below, above, params)?)
    })?;

    if !params.has_second_bridge_layer {
        return Ok(surfaces);
    }

    // Each layer looks at the bridges below as they were found, not at those added here.
    let bridges: Vec<Vec<Polygon>> = surfaces.iter().map(|layer| polygons_of(layer, SurfaceKind::Bridge)).collect();

    map_layers(surfaces, |index, surfaces| {
        if is_cancelled() {
            return Err(SliceError::Cancelled);
        }

        match index.checked_sub(1).map(|below| &bridges[below]) {
            Some(below) if !below.is_empty() => Ok(add_second_bridge(surfaces, below, params)?),
            _ => Ok(surfaces),
        }
    })
}

fn split_layer(
    regions: &[Region],
    below: Option<&[Region]>,
    above: Option<&[Region]>,
    params: &SurfaceParams,
) -> Result<Vec<Surface>, ClipError> {
    let corner = Corner::default();
    let first = params.first_layer_width.filter(|_| below.is_none());
    let width = whole_units(params.scale, first.unwrap_or(params.outer_wall_width));
    let narrow = width as f32 / 10.0;
    let overhang = if params.is_fully_supported { SurfaceKind::Bottom } else { SurfaceKind::Bridge };

    let near = params.scale.scaled(NEAR) as i64;

    let by_piece =
        |operation, subject: &[Region], clip: &[Polygon], growth| clip_by_piece(operation, subject, clip, growth, near);

    let not_covered = |kind, other: Option<&[Region]>, without_other| match other {
        Some(other) => {
            let other: Vec<Polygon> = other.iter().flat_map(Region::polygons).cloned().collect();
            let open = by_piece(Operation::Difference, regions, &other, SAFETY_OFFSET)?;

            Ok(with_kind(kind, offset_twice(&open, -narrow, narrow, corner)?))
        }
        None => Ok(all_of(without_other, regions)),
    };

    let mut top = not_covered(SurfaceKind::Top, above, SurfaceKind::Top)?;
    let mut bottom = not_covered(overhang, below, SurfaceKind::Bottom)?;

    // A thin membrane has nothing above nor below. It is a bottom, so that it gets bridges.
    if !top.is_empty() && !bottom.is_empty() {
        let thin = by_piece(Operation::Intersection, &regions_of(&top), &all_polygons(&bottom), 0.0)?;

        if !thin.is_empty() {
            if below.is_some() {
                for crack in &thin {
                    bottom = without_crack(bottom, crack, (width as f64 * 1.5) as f32, near)?;
                }
            }

            let rest = by_piece(Operation::Difference, &regions_of(&top), &all_polygons(&bottom), 0.0)?;
            top = with_kind(SurfaceKind::Top, rest);
        }
    }

    if let Some(expansion) = params.top_expansion.filter(|expansion| expansion.distance > 0.0 && !top.is_empty()) {
        let lines = if below.is_none() { expansion.first_layer_lines } else { expansion.lines };
        top = expand_top(&top, &bottom, regions, &expansion, lines, width, params)?;
    }

    let mut others = all_polygons(&top);
    others.append(&mut all_polygons(&bottom));
    let internal = by_piece(Operation::Difference, regions, &others, 0.0)?;

    let mut surfaces = with_kind(SurfaceKind::Internal, internal);
    surfaces.append(&mut top);
    surfaces.append(&mut bottom);

    Ok(surfaces)
}

/// Every region by itself: a top never grows over a gap into another region, which might have no top at all.
fn expand_top(
    top: &[Surface],
    bottom: &[Surface],
    regions: &[Region],
    expansion: &TopExpansion,
    lines: ExpansionLines,
    outer_width: i64,
    params: &SurfaceParams,
) -> Result<Vec<Surface>, ClipError> {
    let corner = Corner::default();
    let scale = params.scale;

    let clip = |operation, subject: &[Region], other: &[Region]| {
        let polygons = other.iter().flat_map(Region::polygons);

        clip_to_regions(operation, subject.iter().flat_map(Region::polygons), polygons, FillRule::NonZero)
    };

    let top = unite(&all_polygons(top), FillRule::NonZero)?;
    let walls = if expansion.has_one_wall { params.walls.min(1) } else { params.walls };

    let walls_width = match walls {
        0 => 0.0,
        _ => outer_width as f64 + whole_units(scale, lines.wall_spacing) as f64 * f64::from(walls - 1),
    };

    let margin = scale.scaled(expansion.margin);
    let least = whole_units(scale, lines.top_width) as f32;
    let mut all = top.clone();

    for region in unite(regions.iter().flat_map(Region::polygons), FillRule::NonZero)? {
        let bounds = Bounds::of_polygons([&region.outline]).unwrap_or_default().grown(scale.scaled(NEAR) as i64);
        let region = vec![region];
        let inside = if walls_width > 0.0 { offset_to_regions(&region, -walls_width as f32, corner)? } else { region };
        let near = trim_to_bounds(top.iter().flat_map(Region::polygons), bounds);
        let near = inside_of(&near, &inside)?;

        // Nothing but the walls is seen from above.
        if offset_twice(&near, -least, least, corner)?.is_empty() {
            continue;
        }

        let mut grown = offset_to_regions(&near, scale.scaled(expansion.distance) as f32, Corner::Miter(2.0))?;

        if expansion.direction != ExpansionDirection::Both {
            let filled = unite(near.iter().map(|region| &region.outline), FillRule::NonZero)?;

            grown = if expansion.direction == ExpansionDirection::Inward {
                clip(Operation::Intersection, &grown, &filled)?
            } else {
                clip(Operation::Difference, &grown, &clip(Operation::Difference, &filled, &near)?)?
            };
        }

        let allowed = if margin > 0.0 { offset_to_regions(&inside, -margin as f32, corner)? } else { inside };
        all.append(&mut clip(Operation::Intersection, &grown, &allowed)?);
    }

    let all = unite(all.iter().flat_map(Region::polygons), FillRule::NonZero)?;

    Ok(with_kind(SurfaceKind::Top, clip(Operation::Difference, &all, &regions_of(bottom))?))
}

fn inside_of(polygons: &[Polygon], regions: &[Region]) -> Result<Vec<Region>, ClipError> {
    clip_to_regions(Operation::Intersection, polygons, regions.iter().flat_map(Region::polygons), FillRule::NonZero)
}

/// Takes `crack` out of the bottom if it is too narrow for a bridge, unless it is a small part of a wide bottom.
fn without_crack(bottom: Vec<Surface>, crack: &Region, narrow: f32, near: i64) -> Result<Vec<Surface>, ClipError> {
    let corner = Corner::default();

    if !offset_to_regions(std::slice::from_ref(crack), -narrow, corner)?.is_empty() {
        return Ok(bottom);
    }

    let bounds_of = |region: &Region| Bounds::of_polygons([&region.outline]).unwrap_or_default();
    let bounds = bounds_of(crack);

    for Surface { region, .. } in &bottom {
        if bounds_of(region).grown(near).contains(bounds)
            // OrcaSlicer asks for a safety offset here, but that version of its function ignores it.
            && subtract(crack.polygons(), region.polygons())?.is_empty()
            && region.area() > crack.area() * 2.0
            && !offset_to_regions(&subtract(region.polygons(), crack.polygons())?, -narrow, corner)?.is_empty()
        {
            return Ok(bottom);
        }
    }

    let around = offset_to_regions(std::slice::from_ref(crack), narrow, corner)?;
    let bounds = around.iter().map(bounds_of).reduce(Bounds::merged).unwrap_or_default();
    let mut result = Vec::new();

    for surface in bottom {
        if bounds_of(&surface.region).overlaps(bounds) {
            let rest = subtract(surface.region.polygons(), around.iter().flat_map(Region::polygons))?;
            result.append(&mut with_kind(surface.kind, rest));
        } else {
            result.push(surface);
        }
    }

    Ok(result)
}

/// Makes bridges of the internal parts above the bridges `below`, but not near a top.
fn add_second_bridge(
    surfaces: Vec<Surface>,
    below: &[Polygon],
    params: &SurfaceParams,
) -> Result<Vec<Surface>, ClipError> {
    let corner = Corner::default();
    let inner_walls = i64::from(params.walls.saturating_sub(1));
    let inner_width = whole_units(params.scale, params.inner_wall_width);

    // The walls over a bridge are printed as walls, so only what is wider than those counts.
    let walls =
        whole_units(params.scale, params.outer_wall_width).saturating_add(inner_width.saturating_mul(inner_walls));

    let walls = walls as f32;

    let of_top = |surface: &&Surface| surface.kind == SurfaceKind::Top;
    let top: Vec<Region> = surfaces.iter().filter(of_top).map(|surface| surface.region.clone()).collect();
    let near_top = if top.is_empty() { top } else { offset_to_regions(&top, walls, corner)? };

    let mut result = Vec::with_capacity(surfaces.len());

    for surface in surfaces {
        if surface.kind != SurfaceKind::Internal {
            result.push(surface);
            continue;
        }

        let below = offset_polygons(below, SAFETY_OFFSET, corner)?;
        let over = clip_to_regions(Operation::Intersection, surface.region.polygons(), &below, FillRule::NonZero)?;
        let mut bridge = offset_to_regions(&offset_to_regions(&over, -walls, corner)?, walls, corner)?;

        if !near_top.is_empty() && !bridge.is_empty() {
            bridge = subtract_safely(&bridge, &near_top)?;
        }

        let rest = subtract_safely(std::slice::from_ref(&surface.region), &bridge)?;
        let rest = offset_to_regions(&rest, SAFETY_OFFSET, corner)?;
        let bridge = offset_to_regions(&bridge, SAFETY_OFFSET, corner)?;

        result.append(&mut with_kind(SurfaceKind::Internal, rest));
        result.append(&mut with_kind(SurfaceKind::Bridge, bridge));
    }

    Ok(result)
}

/// Widths are cut off to whole units, not rounded.
fn whole_units(scale: Scale, length: f32) -> i64 {
    scale.scaled(length.into()) as i64
}

fn subtract<'a>(
    subject: impl IntoIterator<Item = &'a Polygon>,
    clip: impl IntoIterator<Item = &'a Polygon>,
) -> Result<Vec<Region>, ClipError> {
    clip_to_regions(Operation::Difference, subject, clip, FillRule::NonZero)
}

fn subtract_safely(subject: &[Region], clip: &[Region]) -> Result<Vec<Region>, ClipError> {
    let clip = offset_polygons(clip.iter().flat_map(Region::polygons), SAFETY_OFFSET, Corner::default())?;

    subtract(subject.iter().flat_map(Region::polygons), &clip)
}

fn with_kind(kind: SurfaceKind, regions: Vec<Region>) -> Vec<Surface> {
    regions.into_iter().map(|region| Surface { kind, region }).collect()
}

fn all_of(kind: SurfaceKind, regions: &[Region]) -> Vec<Surface> {
    with_kind(kind, regions.to_vec())
}

fn regions_of(surfaces: &[Surface]) -> Vec<Region> {
    surfaces.iter().map(|surface| surface.region.clone()).collect()
}

fn all_polygons(surfaces: &[Surface]) -> Vec<Polygon> {
    surfaces.iter().flat_map(|surface| surface.region.polygons()).cloned().collect()
}

fn polygons_of(surfaces: &[Surface], kind: SurfaceKind) -> Vec<Polygon> {
    let of_kind = surfaces.iter().filter(|surface| surface.kind == kind);

    of_kind.flat_map(|surface| surface.region.polygons()).cloned().collect()
}
