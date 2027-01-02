// SPDX-License-Identifier: AGPL-3.0-only

//! Infill in the form in which the reference prints it, and its settings in the form in which it reads them.

use crabslicer_geometry::{Polygon, Region};
use crabslicer_slicing::{ExpansionDirection, ExpansionLines, SurfaceParams, TopExpansion};
use crabslicer_supports::ModelLines;
use crabslicer_toolpaths::{
    FillArea, FillKind, Flow, Flows, Infill, InfillParams, Length, Pattern, ToolpathError, WallParams,
};

use crate::expansion_numbers;
use crate::walls::wall_numbers_with;

/// How many numbers the settings of walls and infill take together.
const INFILL_NUMBERS: usize = 91;

/// All the settings of one print.
#[derive(Clone, Copy)]
pub struct Print {
    pub surfaces: SurfaceParams,
    pub walls: WallParams,
    pub infill: InfillParams,
}

impl Print {
    /// What supports need to know of the lines.
    pub fn lines(&self) -> ModelLines {
        ModelLines {
            outer_wall: self.walls.flows.outer,
            inner_wall: self.walls.flows.inner,
            bridges: self.infill.bridges,
            has_overhang_walls: self.walls.finds_overhangs,
        }
    }

    /// OrcaSlicer has one set of settings, so those of surfaces and of walls follow from those of infill.
    pub fn new(infill: InfillParams, walls: WallParams) -> Result<Self, ToolpathError> {
        let widths = infill.widths;

        let flows = |height: f64, first: Option<f64>| -> Result<Flows, ToolpathError> {
            let line = |width: f64| Flow::new(first.unwrap_or(width) as f32, height as f32);

            Ok(Flows {
                outer: line(widths.outer_wall)?,
                inner: line(widths.inner_wall)?,
                overhang: if infill.has_thick_bridges {
                    Flow::bridge(infill.nozzle_diameter)?
                } else {
                    Flow::new(infill.nozzle_diameter, height as f32)?
                },
                solid_infill: line(widths.solid)?,
            })
        };

        let vase_bottom_layers = infill.is_vase.then_some(infill.bottom_layers as usize);

        Ok(Self {
            surfaces: SurfaceParams {
                outer_wall_width: widths.outer_wall as f32,
                inner_wall_width: widths.inner_wall as f32,
                first_layer_width: widths.first_layer.map(|width| width as f32),
                walls: infill.walls,
                vase_bottom_layers,
                ..SurfaceParams::default()
            },
            walls: WallParams {
                flows: flows(infill.layer_height, None)?,
                first_layer_flows: flows(infill.first_layer_height, widths.first_layer)?,
                nozzle_diameter: infill.nozzle_diameter.into(),
                walls: infill.walls,
                infill_width: widths.sparse,
                infill_density: infill.sparse_density,
                vase_bottom_layers,
                ..walls
            },
            infill,
        })
    }

    /// With tops that grow.
    pub fn expanded(mut self, distance: f64, margin: f64, direction: ExpansionDirection) -> Self {
        let widths = self.infill.widths;

        let lines = |flows: Flows, first: Option<f64>| ExpansionLines {
            wall_spacing: flows.inner.spacing(),
            top_width: first.unwrap_or(widths.top) as f32,
        };

        self.surfaces.top_expansion = Some(TopExpansion {
            distance,
            margin,
            direction,
            has_one_wall: self.walls.one_wall_on_top.is_some(),
            lines: lines(self.walls.flows, None),
            first_layer_lines: lines(self.walls.first_layer_flows, widths.first_layer),
        });

        self.walls.has_expanded_top = true;

        self
    }
}

/// What reference/infill.cpp reads.
pub fn infill_numbers(print: &Print) -> Vec<f64> {
    let params = &print.infill;
    let widths = params.widths;
    let yes = |value: bool| f64::from(u8::from(value));

    let length = |length: Length| match length {
        Length::Millimetres(length) => [0.0, length],
        Length::Percent(percent) => [1.0, percent],
    };

    let pattern = |pattern: Pattern| match pattern {
        Pattern::Rectilinear => 0.0,
        Pattern::AlignedRectilinear => 1.0,
        Pattern::Monotonic => 2.0,
        Pattern::MonotonicLine => 3.0,
        Pattern::Grid => 4.0,
        Pattern::Triangles => 5.0,
        Pattern::Stars => 6.0,
        Pattern::Cubic => 7.0,
        Pattern::CrossHatch => 8.0,
    };

    let [distance, margin, direction, ..] = expansion_numbers(&print.surfaces);
    let mut numbers = wall_numbers_with(&print.walls, [distance, margin, direction]);
    numbers.extend([params.first_layer_height, params.layer_height, widths.first_layer.unwrap_or(0.0)]);
    numbers.extend([widths.outer_wall, widths.inner_wall, widths.solid, widths.top, widths.sparse]);
    numbers.extend([params.top_layers, params.bottom_layers].map(f64::from));
    numbers.extend([params.top_thickness, params.bottom_thickness]);

    numbers
        .extend([params.sparse_pattern, params.top_pattern, params.bottom_pattern, params.solid_pattern].map(pattern));

    numbers.extend([params.top_density, params.bottom_density, params.sparse_direction, params.solid_direction]);
    numbers.extend(length(params.anchor));
    numbers.extend(length(params.longest_anchor));
    numbers.extend([params.has_thick_bridges, params.has_thick_internal_bridges].map(yes));
    numbers.extend([params.least_sparse_area, params.bridge_density, params.internal_bridge_density]);
    numbers.resize(INFILL_NUMBERS, 0.0);

    numbers
}

fn name(kind: FillKind) -> &'static str {
    match kind {
        FillKind::Top => "top",
        FillKind::Bottom => "bottom",
        FillKind::Bridge => "bridge",
        FillKind::Sparse => "sparse",
        FillKind::Solid => "solid",
        FillKind::InternalBridge => "internal-bridge",
    }
}

pub fn named_area(area: FillArea) -> (String, Region) {
    let angle = area.bridge_angle.unwrap_or(-1.0) as f32;

    (format!("area/{}/{:x}", name(area.kind), angle.to_bits()), area.region)
}

/// Lines, too, are regions here.
pub fn named_infill(fills: Vec<Infill>) -> impl Iterator<Item = (String, Region)> {
    fills.into_iter().enumerate().flat_map(|(index, fill)| {
        let [width, height, area] =
            [fill.flow.width(), fill.flow.height(), fill.flow.area() as f32].map(|number| number.to_bits());

        let name = format!("fill/{index}/{}/{width:x}/{height:x}/{area:x}", name(fill.kind));

        fill.paths.into_iter().map(move |points| (name.clone(), Region::new(Polygon { points }, Vec::new())))
    })
}
