// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: PrintApply.cpp (generate_print_object_regions) and PrintObjectSlice.cpp
// (slices_to_regions).

//! An object of several parts, where each can have settings of its own, and some change those of others.

use std::borrow::Cow;

use crabslicer_clipper::{ClipError, Corner, FillRule, Operation, clip_to_regions, offset_twice};
use crabslicer_geometry::{Polygon, Region, Scale};
use crabslicer_mesh::{Transform, TriangleMesh};

use crate::{RegionParams, SliceError, SliceParams, map_layers, slice_regions};

/// In millimetres. Parts that are no further from each other may touch.
const EPSILON: f64 = 1e-4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartKind {
    /// Is printed. Where two overlap, the later one is.
    Solid,

    /// Is cut out of all parts before it.
    Negative,

    /// Has other settings for what it overlaps of the parts before it.
    Modifier,
}

#[derive(Clone, Copy, Debug)]
pub struct Part<'a> {
    pub kind: PartKind,
    pub mesh: &'a TriangleMesh,

    /// To where the part is in the object.
    pub transform: Transform,
}

/// From the lowest corner to the highest.
#[derive(Clone, Copy, Debug)]
struct Extent {
    low: [f32; 3],
    high: [f32; 3],
}

impl Extent {
    /// Of a part that has any triangles.
    fn of(part: &Part) -> Option<Self> {
        let rows = part.transform.0.map(|row| row.map(|value| value as f32));
        let corners =
            part.mesh.triangles.iter().flatten().filter_map(|&corner| part.mesh.vertices.get(corner as usize));
        let places = corners.map(|&[x, y, z]| rows.map(|row| row[0] * x + row[1] * y + row[2] * z + row[3]));

        let mut extent = places.map(|place| Self { low: place, high: place }).reduce(Self::with)?;
        extent.low[2] -= EPSILON as f32;
        extent.high[2] += EPSILON as f32;

        Some(extent)
    }

    fn with(self, other: Self) -> Self {
        Self {
            low: std::array::from_fn(|axis| self.low[axis].min(other.low[axis])),
            high: std::array::from_fn(|axis| self.high[axis].max(other.high[axis])),
        }
    }

    fn meets(&self, other: &Self) -> bool {
        self.is_beside(other) && self.low[2] <= other.high[2] && other.low[2] <= self.high[2]
    }

    /// Whether they overlap when seen from above.
    fn is_beside(&self, other: &Self) -> bool {
        (0..2).all(|axis| self.low[axis] <= other.high[axis] && other.low[axis] <= self.high[axis])
    }

    fn is_at(&self, height: f32) -> bool {
        self.low[2] <= height && height <= self.high[2]
    }
}

/// A part, or what a modifier changes of one part or of one modifier before it.
#[derive(Clone, Copy, Debug)]
struct Piece {
    part: usize,
    kind: PartKind,
    extent: Extent,

    /// Another piece, which this one takes its area from.
    parent: Option<usize>,

    /// What is cut out has none.
    region: Option<usize>,
}

/// Which parts of an object are printed with which settings.
#[derive(Clone, Debug)]
pub struct Arrangement<S> {
    /// All settings that differ. There are as many regions in each layer.
    pub settings: Vec<S>,
    pieces: Vec<Piece>,
}

impl<S> Arrangement<S> {
    /// `settings_of` gives those of a part by its index. For a modifier, it is told the settings that it changes.
    /// Parts for which `is_same` tells that they have the same settings are printed as one.
    pub fn new<E>(
        parts: &[Part],
        mut settings_of: impl FnMut(usize, Option<&S>) -> Result<S, E>,
        is_same: impl Fn(&S, &S) -> bool,
    ) -> Result<Self, E> {
        let mut settings: Vec<S> = Vec::new();
        let mut pieces: Vec<Piece> = Vec::new();

        let find_region = |own: S, settings: &mut Vec<S>| {
            settings.iter().position(|known| is_same(known, &own)).unwrap_or_else(|| {
                settings.push(own);

                settings.len() - 1
            })
        };

        for (index, part) in parts.iter().enumerate() {
            let Some(extent) = Extent::of(part) else { continue };
            let piece = Piece { part: index, kind: part.kind, extent, parent: None, region: None };

            match part.kind {
                PartKind::Solid => {
                    let region = Some(find_region(settings_of(index, None)?, &mut settings));
                    pieces.push(Piece { region, ..piece });
                }
                PartKind::Negative => pieces.push(piece),
                PartKind::Modifier => {
                    let count = pieces.len();
                    let mut unchanged = None;

                    // The last ones first, as they are on top of the others.
                    for parent in (0..pieces.len()).rev() {
                        let Some(below) = pieces[parent].region else { continue };

                        if !whole_extent(&pieces, parent).meets(&extent) {
                            continue;
                        }

                        let own = settings_of(index, Some(&settings[below]))?;

                        if !is_same(&own, &settings[below]) {
                            let region = Some(find_region(own, &mut settings));
                            pieces.push(Piece { parent: Some(parent), region, ..piece });
                        } else if pieces[parent].kind == PartKind::Solid && unchanged.is_none() {
                            unchanged = Some(Piece { parent: Some(parent), region: Some(below), ..piece });
                        }
                    }

                    // OrcaSlicer cuts out what has no other settings too, and puts it back. That moves some points.
                    if pieces.len() == count {
                        pieces.extend(unchanged);
                    }
                }
            }
        }

        Ok(Self { settings, pieces })
    }
}

/// Of a piece with all that it takes its area from.
fn whole_extent(pieces: &[Piece], index: usize) -> Extent {
    let mut piece = &pieces[index];
    let mut extent = piece.extent;

    while let Some(parent) = piece.parent {
        piece = &pieces[parent];
        extent = extent.with(piece.extent);
    }

    extent
}

impl<S: Sync> Arrangement<S> {
    /// The solid regions at each of `heights`, first by the settings they are printed with and then by layer.
    ///
    /// The `transform` of `params` is not used: each part has its own.
    pub fn slice(
        &self,
        parts: &[Part],
        heights: &[f32],
        params: &RegionParams,
        is_cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<Vec<Vec<Region>>>, SliceError> {
        let is_used = |index: usize| self.pieces.iter().any(|piece| piece.part == index);

        let slice = |(index, part): (usize, &Part)| {
            if !is_used(index) {
                return Ok(Vec::new());
            }

            let slice = SliceParams { transform: part.transform, ..params.slice };

            slice_regions(part.mesh, heights, &RegionParams { slice, ..*params }, is_cancelled)
        };

        let mut of_parts = parts.iter().enumerate().map(slice).collect::<Result<Vec<_>, _>>()?;

        let layers: Vec<Vec<Vec<Region>>> = (0..heights.len())
            .map(|layer| {
                of_parts.iter_mut().map(|part| part.get_mut(layer).map_or_else(Vec::new, std::mem::take)).collect()
            })
            .collect();

        let layers = map_layers(layers, |layer, of_parts| {
            if is_cancelled() {
                return Err(SliceError::Cancelled);
            }

            Ok(self.split(of_parts, heights[layer], params.slice.scale)?)
        })?;

        let mut regions: Vec<Vec<Vec<Region>>> =
            self.settings.iter().map(|_| Vec::with_capacity(heights.len())).collect();

        for layer in layers {
            for (region, own) in regions.iter_mut().zip(layer) {
                region.push(own);
            }
        }

        Ok(regions)
    }

    /// Gives what each region has of one layer.
    fn split(&self, mut of_parts: Vec<Vec<Region>>, height: f32, scale: Scale) -> Result<Vec<Vec<Region>>, ClipError> {
        let mut regions: Vec<Vec<Region>> = self.settings.iter().map(|_| Vec::new()).collect();

        if !self.has_overlaps(height) {
            let is_here = |piece: &&Piece| piece.extent.is_at(height) || self.pieces.len() == 1;

            for piece in self.pieces.iter().filter(|piece| piece.kind == PartKind::Solid).filter(is_here) {
                if let Some(region) = piece.region {
                    regions[region].append(&mut of_parts[piece.part]);
                }
            }

            return Ok(regions);
        }

        // 1. Cut each piece out of those before it.
        let mut areas: Vec<Vec<Region>> = Vec::with_capacity(self.pieces.len());

        for (index, piece) in self.pieces.iter().enumerate() {
            // A modifier can have several pieces.
            let is_last = self.pieces.get(index + 1).is_none_or(|next| next.part != piece.part);

            let own = match &mut of_parts[piece.part] {
                own if is_last => Cow::Owned(std::mem::take(own)),
                own => Cow::Borrowed(&*own),
            };

            if own.is_empty() {
                areas.push(Vec::new());
                continue;
            }

            if let Some(parent) = piece.parent {
                let whole = &areas[parent];

                if whole.is_empty() {
                    areas.push(Vec::new());
                    continue;
                }

                let inside = combine(Operation::Intersection, whole, &own)?;
                areas[parent] = combine(Operation::Difference, whole, &own)?;
                areas.push(inside);
                continue;
            }

            for (before, area) in self.pieces.iter().zip(&mut areas) {
                if !area.is_empty() && before.region.is_some() && piece.extent.is_beside(&before.extent) {
                    *area = combine(Operation::Difference, area, &own)?;
                }
            }

            areas.push(own.into_owned());
        }

        // 2. Put together what has the same settings, in the order of the parts.
        for (region, regions) in regions.iter_mut().enumerate() {
            let mut own: Vec<(usize, Vec<Region>)> = self
                .pieces
                .iter()
                .zip(&mut areas)
                .filter(|(piece, area)| piece.region == Some(region) && !area.is_empty())
                .map(|(piece, area)| (piece.part, std::mem::take(area)))
                .collect();

            own.sort_by_key(|&(part, _)| part);
            let is_one = own.len() < 2;
            let all: Vec<Region> = own.into_iter().flat_map(|(_, area)| area).collect();

            *regions = if is_one {
                all
            } else {
                let gap = scale.scaled(EPSILON) as f32;

                offset_twice(&all, gap, -gap, Corner::default())?
            };
        }

        Ok(regions)
    }

    /// Whether any part may overlap a solid one at this height.
    fn has_overlaps(&self, height: f32) -> bool {
        let mut here = self.pieces.iter().filter(|piece| piece.extent.is_at(height));
        let Some(first) = here.find(|piece| piece.kind == PartKind::Solid) else { return false };
        let mut before = vec![first];

        for piece in here {
            if before.iter().any(|other| piece.extent.is_beside(&other.extent)) {
                return true;
            }

            before.push(piece);
        }

        false
    }
}

fn combine(operation: Operation, subject: &[Region], other: &[Region]) -> Result<Vec<Region>, ClipError> {
    let polygons =
        |regions| -> Vec<Polygon> { <[Region]>::iter(regions).flat_map(Region::polygons).cloned().collect() };

    clip_to_regions(operation, &polygons(subject), &polygons(other), FillRule::NonZero)
}
