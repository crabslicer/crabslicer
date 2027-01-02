// SPDX-License-Identifier: AGPL-3.0-only

//! Objects with parts that have settings of their own. That all is the same as OrcaSlicer's is for the conformance tool.

use crabslicer_geometry::{Point, Polygon, Region};
use crabslicer_toolpaths::{
    LayerWalls, ToolpathError, WallParams, WallRegion, anchor_bridges, make_region_walls, make_walls, unite_regions,
};

const MM: i64 = 1_000_000;

fn block([x1, x2]: [i64; 2], [y1, y2]: [i64; 2]) -> Region {
    let corners = [(x1, y1), (x2, y1), (x2, y2), (x1, y2)];

    Region::new(Polygon::new(corners.map(|(x, y)| Point::new(x * MM, y * MM)).to_vec()), Vec::new())
}

fn area(regions: &[Region]) -> f64 {
    regions.iter().map(Region::area).sum::<f64>() / (MM * MM) as f64
}

/// The left and the right half of a square of 20 mm, for so many layers.
fn halves(layers: usize) -> Vec<Vec<Vec<Region>>> {
    [[0, 10], [10, 20]].map(|x| vec![vec![block(x, [0, 20])]; layers]).to_vec()
}

fn usual(walls: u32) -> WallParams {
    WallParams { walls, ..WallParams::usual(0.4, 0.2).unwrap() }
}

fn walls_of(regions: &[Vec<Vec<Region>>], params: &[(WallParams, usize)]) -> Vec<Vec<LayerWalls>> {
    let whole = unite_regions(regions).unwrap();

    let regions: Vec<WallRegion> = regions
        .iter()
        .zip(params)
        .map(|(layers, (params, group))| WallRegion { layers, original: layers, params, group: *group })
        .collect();

    make_region_walls(&regions, &whole, &|| false).unwrap()
}

#[test]
fn regions_are_one_object() {
    let whole = unite_regions(&halves(2)).unwrap();

    assert_eq!(whole.iter().map(Vec::len).collect::<Vec<_>>(), [1, 1]);
    assert!((area(&whole[0]) - 400.0).abs() < 0.01);

    let different = [halves(2).remove(0), halves(1).remove(0)];

    assert_eq!(unite_regions(&different).unwrap_err(), ToolpathError::LayersDiffer);
}

#[test]
fn walls_that_are_alike_go_around_all_of_them() {
    let together = walls_of(&halves(1), &[(usual(2), 0), (usual(2), 0)]);
    let alone = make_walls(&[vec![block([0, 20], [0, 20])]], &usual(2), &|| false).unwrap();

    let count = |walls: &LayerWalls| walls.islands.iter().map(Vec::len).sum::<usize>();

    assert_eq!([count(&together[0][0]), count(&together[1][0])], [count(&alone[0]), 0]);

    // Each fills its own half.
    let inside = [&together[0][0], &together[1][0]].map(|walls| area(&walls.infill));

    assert!((inside[0] - inside[1]).abs() < 0.1, "{inside:?}");
    assert!((inside[0] + inside[1] - area(&alone[0].infill)).abs() < 0.1, "{inside:?}");
}

#[test]
fn walls_that_differ_go_around_each() {
    let walls = walls_of(&halves(1), &[(usual(1), 0), (usual(4), 1)]);
    let counts: Vec<_> = walls.iter().map(|layers| layers[0].islands.iter().map(Vec::len).sum::<usize>()).collect();

    assert_eq!(counts, [1, 4]);
    assert!(area(&walls[0][0].infill) > area(&walls[1][0].infill));
}

#[test]
fn a_bridge_gets_a_strip_of_its_neighbor() {
    // The right half hangs in the air in the second layer.
    let [left, mut right] = <[_; 2]>::try_from(halves(3)).unwrap();
    right[0].clear();

    let regions = [left, right];
    let whole = unite_regions(&regions).unwrap();
    let params = usual(2);
    let anchored = anchor_bridges(&regions, &whole, &[&params, &params]).unwrap();

    assert!(area(&anchored[1][1]) > area(&regions[1][1]) + 1.0);
    assert!((area(&anchored[0][1]) + area(&anchored[1][1]) - 400.0).abs() < 0.1);

    // Nothing hangs in the others.
    assert_eq!([&anchored[0][0], &anchored[1][2]], [&regions[0][0], &regions[1][2]]);
}
