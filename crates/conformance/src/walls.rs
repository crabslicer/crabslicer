// SPDX-License-Identifier: AGPL-3.0-only

//! Walls in the form in which the reference prints them, and their settings in the form in which it reads them.

use crabslicer_geometry::{Polygon, Region};
use crabslicer_toolpaths::{Flows, LayerWalls, Length, LoopKind, WallDirection, WallKind, WallParams, WallSequence};

/// How many numbers the settings of walls may take, and those of any stage.
pub const WALL_NUMBERS: usize = 51;
pub const NUMBERS: usize = 1191;

/// What reference/walls.cpp reads.
pub fn wall_numbers(params: &WallParams) -> Vec<f64> {
    // For walls it only matters whether tops grow.
    wall_numbers_with(params, [f64::from(u8::from(params.has_expanded_top)), 0.0, 0.0])
}

/// With how far tops grow, how far from the walls they stay, and where to.
pub fn wall_numbers_with(params: &WallParams, expansion: [f64; 3]) -> Vec<f64> {
    let yes = |value: bool| f64::from(u8::from(value));

    let length = |length: Option<Length>| match length {
        None => [-1.0, 0.0],
        Some(Length::Millimetres(length)) => [0.0, length],
        Some(Length::Percent(percent)) => [1.0, percent],
    };

    let flows = |flows: Flows| {
        let width = |flow: crabslicer_toolpaths::Flow| f64::from(flow.width());

        [
            flows.outer.height().into(),
            width(flows.outer),
            width(flows.inner),
            width(flows.overhang),
            yes(flows.overhang.is_bridge()),
            width(flows.solid_infill),
        ]
    };

    let mut numbers = [flows(params.first_layer_flows), flows(params.flows)].concat();
    numbers.push(params.nozzle_diameter);
    numbers.push(params.walls.into());

    numbers.push(match params.sequence {
        WallSequence::InnerOuter => 0.0,
        WallSequence::OuterInner => 1.0,
        WallSequence::InnerOuterInner => 2.0,
    });

    numbers.push(yes(params.direction == WallDirection::Clockwise));
    numbers.push(yes(params.is_outer_wall_precise));
    numbers.push(yes(params.finds_overhangs));
    numbers.extend(length(params.overhang_reversal.map(|reversal| reversal.threshold)));
    numbers.push(yes(params.overhang_reversal.is_some_and(|reversal| reversal.is_only_inside)));
    numbers.push(yes(params.has_alternate_extra_wall));
    numbers.push(yes(params.has_one_wall_on_first_layer));
    numbers.extend(length(params.one_wall_on_top));
    numbers.push(yes(params.finds_gaps));
    numbers.push(params.infill_width);
    numbers.push(params.infill_density);
    numbers.push(params.infill_overlap);
    numbers.push(params.top_bottom_infill_overlap);
    numbers.push(params.resolution);
    numbers.push(yes(params.keeps_arcs));
    numbers.push(yes(params.starts_outside_on_first_layer));
    numbers.push(params.vase_bottom_layers.map_or(-1.0, |count| count as f64));

    let variable = params.variable_width.unwrap_or_default();

    numbers.extend([
        yes(params.variable_width.is_some()),
        variable.transition_length,
        variable.transition_margin,
        variable.least_width,
        variable.first_layer_least_width,
        variable.least_feature,
        variable.transition_angle,
        variable.least_length,
        variable.resolution,
        variable.deviation,
        variable.spread.into(),
    ]);

    numbers.extend(expansion);
    numbers.resize(WALL_NUMBERS, 0.0);

    numbers
}

/// Every path by its place, kind, size and points, and the areas that are left.
pub fn named_walls(layer: LayerWalls) -> Vec<(String, Region)> {
    let mut result = Vec::new();

    for island in layer.islands {
        result.push(("island".to_owned(), Region::default()));

        for (number, wall) in island.into_iter().enumerate() {
            let kind = match wall.kind {
                LoopKind::Outline => "outline",
                LoopKind::InnermostOutline => "innermost",
                LoopKind::Hole => "hole",
                LoopKind::Open => "line",
            };

            let depth = wall.depth;

            for path in wall.paths {
                let role = match path.kind {
                    WallKind::Outer => "outer",
                    WallKind::Inner => "inner",
                    WallKind::Overhang => "overhang",
                };

                let sizes = [path.flow.width(), path.flow.height(), path.flow.area() as f32];
                let [width, height, area] = sizes.map(f32::to_bits);
                let name = format!("loop/{number}/{kind}/{depth}/{role}/{width:x}/{height:x}/{area:x}");
                result.push((name, Region::new(Polygon::new(path.points), Vec::new())));
            }
        }
    }

    for (name, regions) in [("infill", layer.infill), ("inner", layer.infill_without_overlap), ("gap", layer.gaps)] {
        result.extend(regions.into_iter().map(|region| (name.to_owned(), region)));
    }

    result
}
