// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: ExtrusionEntity.cpp (polygons_covered_by_spacing), ExPolygon.cpp (contains) and
// Layer.cpp (simplify_support_entity_collection).

//! The lines of supports, and what they cover.

use std::sync::Arc;

use crabslicer_clipper::{ClipError, Corner, End, Operation, cut_paths, widen_path};
use crabslicer_geometry::{Bounds, Point, Polygon, Region, Scale, simplify_path};
use crabslicer_supports::PrintedSupport;

use crate::lines::{Line, Role};

/// What is printed of the supports of an object in one layer.
pub struct SupportFills {
    pub parts: Vec<Part>,

    /// What they cover. Filament that drips in there does no harm.
    pub areas: Arc<[(Bounds, Region)]>,
}

/// Lines that belong together.
pub struct Part {
    pub lines: Vec<Thread>,
    pub is_reversible: bool,
    pub keeps_order: bool,
}

/// A line, maybe in several pieces.
pub struct Thread {
    pub pieces: Vec<Line>,

    /// It ends where it starts, and may start anywhere.
    pub is_loop: bool,
}

impl SupportFills {
    pub fn has_lines(&self) -> bool {
        self.parts.iter().any(|part| !part.lines.is_empty())
    }

    /// Lines may be off by `tolerance` units to need fewer commands.
    pub fn new(support: &PrintedSupport, tolerance: f64) -> Self {
        let role = |is_dense: bool| if is_dense { Role::SupportInterface } else { Role::Support };

        let parts = support.parts.iter().map(|part| Part {
            lines: part
                .lines
                .iter()
                .map(|line| {
                    let pieces = line.pieces.iter().map(|piece| {
                        Line::new(role(line.is_dense), simplify_path(&piece.path, tolerance), &piece.flow)
                    });

                    Thread { pieces: pieces.collect(), is_loop: line.is_loop }
                })
                .collect(),
            is_reversible: part.is_reversible,
            keeps_order: part.keeps_order,
        });

        let bounds = |area: &Region| Bounds::of(area.outline.points.iter().copied()).unwrap_or_default();

        Self { parts: parts.collect(), areas: support.areas.iter().map(|area| (bounds(area), area.clone())).collect() }
    }
}

/// Whether the head stays inside one of the areas on its way.
pub fn stays_inside(areas: &[(Bounds, Region)], way: [Point; 2]) -> Result<bool, ClipError> {
    let Some(around) = Bounds::of(way) else {
        return Ok(false);
    };

    for (bounds, area) in areas {
        if bounds.overlaps(around) && cut_paths(Operation::Difference, [&way[..]], area.polygons())?.is_empty() {
            return Ok(true);
        }
    }

    Ok(false)
}

/// What the lines of the lowest layer of supports cover, each a little wider by `more` units. OrcaSlicer takes that for
/// what is on the bed, even if it is higher up. Trees that are not organic know what they cover.
pub fn covered(supports: &[PrintedSupport], more: f32, scale: Scale) -> Result<Vec<Polygon>, ClipError> {
    if let Some(outline) = supports.first().and_then(|support| support.outline.as_ref()) {
        return Ok(outline.iter().map(|region| region.outline.clone()).collect());
    }

    let mut covered = Vec::new();
    let lines = supports.first().into_iter().flat_map(|support| &support.parts).flat_map(|part| &part.lines);

    for piece in lines.flat_map(|line| &line.pieces) {
        let spacing = scale.scaled(piece.flow.spacing().into()) as i64;
        covered.extend(widen_path(&piece.path, 0.5 * spacing as f32 + more, Corner::Square, End::Flat)?);
    }

    Ok(covered)
}
