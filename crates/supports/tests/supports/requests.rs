// SPDX-License-Identifier: AGPL-3.0-only
// Partly ported from OrcaSlicer 2.5.5: test_support_material.cpp.

//! Supports where somebody asked for them, and none where they are not wanted.

use crabslicer_geometry::{Bounds, Point, Polygon};
use crabslicer_mesh::{Color, Paint, TriangleMesh};
use crabslicer_slicing::{LayerHeights, SliceError, SliceParams};
use crabslicer_supports::{
    Model, Request, Requests, ShapeStyle, SupportAreas, SupportParams, Threshold, TreeKind, TreeParams, WallPoint,
    Wish, find_support_areas,
};
use crabslicer_toolpaths::ToolpathError;

use crate::{Block, MM, heights_of, overhang, table, usual, with_model};

fn cuts(heights: &LayerHeights) -> Vec<f32> {
    (0..heights.count()).map(|layer| heights.range(layer)).map(|[low, high]| ((low + high) / 2.0) as f32).collect()
}

/// A block whose sides look outwards.
fn shape([x, y, z]: Block) -> TriangleMesh {
    let corner = |index: usize| [x[index & 1], y[index >> 1 & 1], z[index >> 2]].map(|length| length as f32);
    let sides = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];

    TriangleMesh {
        vertices: (0..8).map(corner).collect(),
        triangles: sides.iter().flat_map(|&[a, b, c, d]| [[a, b, c], [a, c, d]]).collect(),
    }
}

/// The lower side of a block alone.
fn bottom_of(block: Block) -> TriangleMesh {
    let mesh = shape(block);

    TriangleMesh { triangles: mesh.triangles[..2].to_vec(), ..mesh }
}

fn requests(all: &[Request], heights: &LayerHeights) -> Requests {
    Requests::new(all, &cuts(heights), &SliceParams::default(), &|| false).unwrap()
}

fn supports(blocks: &[Block], params: &SupportParams, all: &[Request]) -> SupportAreas {
    let heights = heights_of(blocks, params);
    let requests = requests(all, &heights);

    with_model(blocks, &heights, params, |model| {
        find_support_areas(&Model { requests: &requests, ..*model }, params, &|| false).unwrap()
    })
}

fn has_any(supports: &SupportAreas) -> bool {
    let layers = [&supports.top_contacts, &supports.bottom_contacts, &supports.between, &supports.dense];
    let is_filled =
        |layers: &&Vec<_>| layers.iter().any(|layer: &crabslicer_supports::SupportLayer| !layer.areas.is_empty());

    layers.iter().any(is_filled) || supports.branches.iter().any(|layer| !layer.areas.is_empty())
}

/// From where to where supports reach, in millimetres from left to right.
fn reach(supports: &SupportAreas) -> Option<[f64; 2]> {
    let layers = supports.top_contacts.iter().chain(&supports.between).chain(&supports.dense);
    let branches = supports.branches.iter().flat_map(|layer| &layer.areas).map(|area| &area.region.outline);
    let all: Vec<&Polygon> = layers.flat_map(|layer| &layer.areas).chain(branches).collect();

    Bounds::of_polygons(all).map(|Bounds { min, max }| [min.x as f64 / MM, max.x as f64 / MM])
}

/// Every way to support a model, looking for overhangs by itself or not.
fn all_kinds(finds_overhangs: bool) -> Vec<(String, SupportParams)> {
    let usual = SupportParams { finds_overhangs, threshold: Threshold::Angle(45.0), ..usual() };

    let trees = [TreeKind::Organic, TreeKind::Slim, TreeKind::Strong, TreeKind::Hybrid].map(|kind| {
        let tree = TreeParams { kind, ..TreeParams::default() };

        (format!("{kind:?}"), SupportParams { tree: Some(tree), ..usual })
    });

    let plain =
        [ShapeStyle::Grid, ShapeStyle::Snug].map(|style| (format!("{style:?}"), SupportParams { style, ..usual }));

    plain.into_iter().chain(trees).collect()
}

#[test]
fn supports_on_the_bed_only_leave_out_what_is_wanted_above_the_model() {
    let cube = shape([[4.0, 8.0], [4.0, 8.0], [10.0, 14.0]]);

    for is_on_bed_only in [false, true] {
        let params = SupportParams { finds_overhangs: false, is_on_bed_only, ..usual() };
        let supports = supports(&table(), &params, &[Request::Shape(Wish::Wanted, &cube)]);

        assert_eq!(has_any(&supports), !is_on_bed_only);
    }
}

#[test]
fn without_looking_for_overhangs_there_is_only_what_was_asked_for() {
    // The roof reaches from 10 to 30 mm.
    let cube = shape([[20.0, 24.0], [-5.0, 15.0], [5.0, 20.0]]);

    for (name, params) in all_kinds(false) {
        assert!(!has_any(&supports(&overhang(), &params, &[])), "{name}");

        let supports = supports(&overhang(), &params, &[Request::Shape(Wish::Wanted, &cube)]);
        let [low, high] = reach(&supports).unwrap_or_else(|| panic!("{name} holds nothing"));

        assert!(low > 14.0 && low < 22.0 && high > 22.0 && high < 30.0, "{name}: from {low} to {high}");
    }
}

#[test]
fn faces_are_wanted_as_shapes_are() {
    let painted = bottom_of([[20.0, 24.0], [0.0, 10.0], [10.0, 11.0]]);

    for (name, params) in all_kinds(false) {
        let supports = supports(&overhang(), &params, &[Request::Faces(Wish::Wanted, &painted)]);
        let [low, high] = reach(&supports).unwrap_or_else(|| panic!("{name} holds nothing"));

        assert!(low > 14.0 && low < 22.0 && high > 22.0 && high < 30.0, "{name}: from {low} to {high}");
    }
}

#[test]
fn nothing_is_held_where_supports_are_blocked() {
    let all = shape([[-5.0, 35.0], [-5.0, 15.0], [5.0, 20.0]]);
    let right = bottom_of([[18.0, 30.0], [0.0, 10.0], [10.0, 11.0]]);

    for (name, params) in all_kinds(true) {
        assert!(has_any(&supports(&overhang(), &params, &[])), "{name}");
        assert!(!has_any(&supports(&overhang(), &params, &[Request::Shape(Wish::Blocked, &all)])), "{name}");

        let supports = supports(&overhang(), &params, &[Request::Faces(Wish::Blocked, &right)]);
        let [_, high] = reach(&supports).unwrap_or_else(|| panic!("{name} holds nothing"));

        assert!(high < 24.0, "{name}: up to {high}");
    }
}

#[test]
fn what_is_wanted_is_held_also_where_it_is_blocked() {
    let all = shape([[-5.0, 35.0], [-5.0, 15.0], [5.0, 20.0]]);
    let painted = bottom_of([[20.0, 24.0], [0.0, 10.0], [10.0, 11.0]]);

    for (name, params) in all_kinds(true) {
        // Branches of organic trees stay out of a shape, also if what they would hold is wanted.
        if params.tree.is_some_and(|tree| tree.kind == TreeKind::Organic) {
            continue;
        }

        let asked = [Request::Shape(Wish::Blocked, &all), Request::Faces(Wish::Wanted, &painted)];

        assert!(has_any(&supports(&overhang(), &params, &asked)), "{name}");
    }
}

#[test]
fn trees_hold_places_on_walls() {
    let wall = TriangleMesh {
        vertices: vec![[10.0, 2.0, 5.0], [10.0, 8.0, 5.0], [10.0, 5.0, 8.0]],
        triangles: vec![[0, 1, 2]],
    };

    let heights = heights_of(&overhang(), &usual());
    let asked = [Request::Faces(Wish::Wanted, &wall)];
    let found = requests(&asked, &heights);

    // The middle of the triangle is at 6 mm.
    let points: Vec<(usize, WallPoint)> = found
        .on_walls
        .iter()
        .enumerate()
        .flat_map(|(layer, points)| points.iter().map(move |&point| (layer, point)))
        .collect();

    assert_eq!(
        points,
        [(30, WallPoint { place: Point::new(10_000_000, 5_000_000), outward: Point::new(1_000_000, 0) })]
    );

    for (name, params) in all_kinds(false) {
        assert_eq!(has_any(&supports(&overhang(), &params, &asked)), params.tree.is_some(), "{name}");
    }
}

#[test]
fn shapes_that_overlap_are_one() {
    let [one, other] = [[0.0, 10.0], [5.0, 15.0]].map(|x| shape([x, [0.0, 10.0], [0.0, 1.0]]));
    let heights = LayerHeights::even(0.2, 0.2, 10);
    let all = requests(&[Request::Shape(Wish::Blocked, &one), Request::Shape(Wish::Blocked, &other)], &heights);

    let area: f64 = all.blocked[0].iter().map(Polygon::area).sum();

    assert_eq!(all.blocked[0].len(), 1);
    assert_eq!(area, 150.0 * MM * MM);
    assert_eq!(all.kept_clear, all.blocked);
    assert!(all.blocked[9].is_empty());
    assert!(all.wanted.is_empty() && all.on_walls.is_empty());
}

#[test]
fn nonsense_is_an_error() {
    let mesh = TriangleMesh { vertices: vec![[0.0; 3]; 3], triangles: vec![[0, 1, 7]] };
    let new = |request| Requests::new(&[request], &[0.1, 0.3], &SliceParams::default(), &|| false);

    assert_eq!(new(Request::Faces(Wish::Wanted, &mesh)), Err(SliceError::NoSuchVertex));
    assert_eq!(new(Request::Shape(Wish::Blocked, &mesh)), Err(SliceError::NoSuchVertex));

    let too_few = Requests { wanted: vec![Vec::new(); 3], ..Requests::default() };

    let result = with_model(&overhang(), &heights_of(&overhang(), &usual()), &usual(), |model| {
        find_support_areas(&Model { requests: &too_few, ..*model }, &usual(), &|| false)
    });

    assert_eq!(result, Err(ToolpathError::LayersDiffer));
}

/// In OrcaSlicer they are held from inside.
#[test]
fn mirrored_walls_are_held_from_outside() {
    // Its right side was the left one before.
    let mirrored = shape([[0.0, 10.0], [0.0, 10.0], [0.0, 10.0]]);
    let mut paint = Paint::default();
    (10..12).for_each(|triangle| paint.set(triangle, Color::WANTED));
    paint.mirror(0..mirrored.triangles.len());
    let wall = paint.painted(&mirrored, Color::WANTED).unwrap();
    let found = requests(&[Request::Faces(Wish::Wanted, &wall)], &LayerHeights::even(0.2, 0.2, 50));
    let points: Vec<&WallPoint> = found.on_walls.iter().flatten().collect();

    assert_eq!(points.len(), 2);
    assert!(points.iter().all(|point| point.place.x == 10 * MM as i64 && point.outward.x > 0));
}
