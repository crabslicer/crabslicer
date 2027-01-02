// SPDX-License-Identifier: AGPL-3.0-only

//! What supports are for. That they are the same as OrcaSlicer's to the last digit is for the conformance tool.

mod areas;
mod branches;
mod lines;
mod rafts;
mod requests;
mod trees;

use crabslicer_geometry::{Point, Polygon, Region};
use crabslicer_slicing::{LayerHeights, SurfaceParams, find_surfaces};
use crabslicer_supports::{Model, ModelLines, ModelRegion, Requests, SupportParams};
use crabslicer_toolpaths::{InfillParams, LayerWalls, WallParams, find_fill_areas, make_infill, make_walls};

const MM: f64 = 1e6;

/// A box: where it begins and ends in x, y and z, in millimetres.
type Block = [[f64; 2]; 3];

fn rectangle([[x1, x2], [y1, y2], _]: Block) -> Region {
    let corners = [(x1, y1), (x2, y1), (x2, y2), (x1, y2)];
    let points = corners.map(|(x, y)| Point::new((x * MM) as i64, (y * MM) as i64)).to_vec();

    Region::new(Polygon::new(points), Vec::new())
}

fn layers_of(blocks: &[Block], heights: &LayerHeights) -> Vec<Vec<Region>> {
    let layer = |index: usize| {
        let [bottom, top] = heights.range(index);
        let middle = (bottom + top) / 2.0;
        let cut = blocks.iter().filter(|[_, _, [low, high]]| (*low..*high).contains(&middle)).copied().map(rectangle);
        let polygons: Vec<Polygon> = cut.map(|region| region.outline).collect();

        crabslicer_clipper::unite(&polygons, crabslicer_clipper::FillRule::NonZero).unwrap()
    };

    (0..heights.count()).map(layer).collect()
}

/// Slices the blocks and gives `make` what supports are made for.
fn with_model<T>(
    blocks: &[Block],
    heights: &LayerHeights,
    params: &SupportParams,
    make: impl FnOnce(&Model) -> T,
) -> T {
    let layers = layers_of(blocks, heights);
    let infill =
        InfillParams { first_layer_height: heights.height(0), ..InfillParams::usual(0.4, params.layer_height) };
    let walls = WallParams::usual(0.4, params.layer_height as f32).unwrap();

    let surfaces = find_surfaces(&layers, &SurfaceParams::default(), &|| false).unwrap();
    let walls: Vec<LayerWalls> = make_walls(&layers, &walls, &|| false).unwrap();
    let areas = find_fill_areas(&layers, heights, &surfaces, &walls, &infill, &|| false).unwrap();
    let fills = make_infill(&areas, heights, &infill, &|| false).unwrap();

    let region = ModelRegion {
        layers: &layers,
        surfaces: &surfaces,
        walls: &walls,
        areas: &areas,
        fills: &fills,
        lines: ModelLines::usual(0.4, params.layer_height).unwrap(),
    };

    make(&Model {
        heights,
        layers: &layers,
        regions: &[region],
        bed: &[],
        size: [100_000_000; 2],
        requests: &Requests::default(),
    })
}

fn heights_of(blocks: &[Block], params: &SupportParams) -> LayerHeights {
    let highest = blocks.iter().map(|block| block[2][1]).fold(0.0, f64::max);
    let count = (highest / params.layer_height).round() as usize;

    LayerHeights::even(params.layer_height, params.layer_height, count)
}

fn usual() -> SupportParams {
    SupportParams::usual(0.4, 0.2).unwrap()
}

/// A foot, a column on it, and a roof on that.
fn table() -> [Block; 3] {
    [
        [[0.0, 40.0], [0.0, 40.0], [0.0, 2.0]],
        [[16.0, 24.0], [16.0, 24.0], [1.0, 13.0]],
        [[0.0, 40.0], [0.0, 40.0], [12.0, 14.0]],
    ]
}

/// A roof that reaches out from the top of a column.
fn overhang() -> [Block; 2] {
    [[[0.0, 10.0], [0.0, 10.0], [0.0, 11.0]], [[0.0, 30.0], [0.0, 10.0], [10.0, 11.0]]]
}
