// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: the tests of top_surface_expansion in tests/fff_print/test_perimeters.cpp. They read
// what is printed; these look at the walls and the areas to fill, on fewer layers.

//! Tops that grow under what rises from them, and the walls that give way to them.

use crabslicer_clipper::{FillRule, Operation, clip_to_regions, cut_paths};
use crabslicer_geometry::{Point, Polygon, Region, path_length};
use crabslicer_slicing::{
    ExpansionDirection, ExpansionLines, LayerHeights, SurfaceParams, TopExpansion, find_surfaces,
};
use crabslicer_toolpaths::{
    FillKind, Flow, InfillParams, LayerWalls, Length, VariableWidth, WallKind, WallParams, find_fill_areas, make_walls,
};

const UNITS: f64 = 1e6;

/// The last layer of the lower part, which is seen from above beside the upper one.
const LEDGE: usize = 3;

fn rectangle(x: f64, y: f64, width: f64, height: f64) -> Polygon {
    let corners = [(x, y), (x + width, y), (x + width, y + height), (x, y + height)];

    Polygon::new(corners.map(|(x, y)| Point::new((x * UNITS) as i64, (y * UNITS) as i64)).to_vec())
}

fn block(x: f64, y: f64, width: f64, height: f64) -> Region {
    Region::new(rectangle(x, y, width, height), Vec::new())
}

/// A base, and what rises from it.
fn layers(base: Vec<Region>, upper: Vec<Region>) -> Vec<Vec<Region>> {
    [vec![base; LEDGE + 1], vec![upper; 4]].concat()
}

/// A column that leaves a ledge of 3 mm all round.
fn with_ledge() -> Vec<Vec<Region>> {
    layers(vec![block(0.0, 0.0, 60.0, 60.0)], vec![block(3.0, 3.0, 54.0, 54.0)])
}

/// A post in each corner. The corners of inner walls all lie under those, and only their sides under the open air.
fn with_posts() -> Vec<Vec<Region>> {
    let places = [(0.0, 0.0), (30.0, 0.0), (0.0, 30.0), (30.0, 30.0)];

    layers(vec![block(0.0, 0.0, 40.0, 40.0)], places.map(|(x, y)| block(x, y, 10.0, 10.0)).to_vec())
}

fn walls(variable_width: Option<VariableWidth>) -> WallParams {
    WallParams { walls: 3, infill_density: 15.0, variable_width, ..WallParams::usual(0.4, 0.2).unwrap() }
}

fn both_kinds() -> [WallParams; 2] {
    [None, Some(VariableWidth::default())].map(walls)
}

fn with_one_wall(params: WallParams) -> WallParams {
    WallParams { one_wall_on_top: Some(Length::Millimetres(0.0)), ..params }
}

struct Printed {
    walls: LayerWalls,

    /// What the infill of tops covers.
    top: Vec<Region>,
}

impl Printed {
    fn inner(&self) -> Vec<&[Point]> {
        let paths = self.walls.islands.iter().flatten().flat_map(|wall| &wall.paths);

        paths.filter(|path| path.kind == WallKind::Inner).map(|path| &path.points[..]).collect()
    }

    /// In millimetres.
    fn wall_length(&self) -> f64 {
        let paths = self.walls.islands.iter().flatten().flat_map(|wall| &wall.paths);

        paths.map(|path| path_length(&path.points)).sum::<f64>() / UNITS
    }

    fn inner_length_in(&self, regions: &[Region]) -> f64 {
        let polygons = regions.iter().flat_map(Region::polygons);
        let parts = cut_paths(Operation::Intersection, self.inner(), polygons).unwrap();

        parts.iter().map(|part| path_length(part)).sum::<f64>() / UNITS
    }

    fn top_area(&self) -> f64 {
        self.top.iter().map(Region::area).sum::<f64>() / (UNITS * UNITS)
    }
}

/// The ledge, when tops grow by `distance`.
fn ledge(layers: &[Vec<Region>], walls: WallParams, distance: f64, direction: ExpansionDirection) -> Printed {
    let usual = InfillParams::usual(0.4, 0.2);
    let infill = InfillParams { walls: walls.walls, sparse_density: 15.0, top_layers: 3, bottom_layers: 3, ..usual };

    let lines =
        ExpansionLines { wall_spacing: walls.flows.inner.spacing(), top_width: walls.flows.solid_infill.width() };

    let expansion = TopExpansion {
        distance,
        margin: 0.0,
        direction,
        has_one_wall: walls.one_wall_on_top.is_some(),
        lines,
        first_layer_lines: lines,
    };

    let surfaces = SurfaceParams { walls: walls.walls, top_expansion: Some(expansion), ..SurfaceParams::default() };
    let walls = WallParams { has_expanded_top: distance > 0.0, ..walls };

    let surfaces = find_surfaces(layers, &surfaces, &|| false).unwrap();
    let mut walls = make_walls(layers, &walls, &|| false).unwrap();
    let heights = LayerHeights::even(0.2, 0.2, layers.len());
    let mut areas = find_fill_areas(layers, &heights, &surfaces, &walls, &infill, &|| false).unwrap();
    let tops = areas.swap_remove(LEDGE).into_iter().filter(|area| area.kind == FillKind::Top);

    Printed { walls: walls.swap_remove(LEDGE), top: tops.map(|area| area.region).collect() }
}

#[test]
fn a_top_grows_under_what_rises_from_it() {
    for params in both_kinds() {
        let area = |distance, direction| ledge(&with_ledge(), params, distance, direction).top_area();
        let before = area(0.0, ExpansionDirection::Both);

        // Less than 2 mm on all sides: tops always reach a little under what rises. Outside of the ledge is wall.
        for direction in [ExpansionDirection::Both, ExpansionDirection::Inward] {
            assert!(area(2.0, direction) > before + 200.0);
        }

        assert!((area(2.0, ExpansionDirection::Outward) - before).abs() < 1.0);
    }
}

#[test]
fn inner_walls_give_way_only_to_infill_that_replaces_them() {
    for params in both_kinds() {
        let length = |params, distance| ledge(&with_ledge(), params, distance, ExpansionDirection::Both).wall_length();
        let usual = length(params, 2.0);
        let replaced = length(with_one_wall(params), 2.0);
        // Without growing, walls end where the top begins.
        let cut_back = length(with_one_wall(params), 0.0);

        assert!(replaced < cut_back && cut_back < usual, "{replaced} {cut_back} {usual}");
    }
}

#[test]
fn infill_stays_off_walls_whose_corners_lie_beside_it() {
    for params in both_kinds() {
        let ledge = ledge(&with_posts(), with_one_wall(params), 2.0, ExpansionDirection::Both);

        assert!(ledge.top_area() > 0.0);
        assert!(ledge.inner_length_in(&ledge.top) < 1.0);
    }
}

#[test]
fn walls_of_varying_width_stay_under_what_rises() {
    let layers = with_posts();
    let params = with_one_wall(walls(Some(VariableWidth::default())));
    let ledge = ledge(&layers, params, 2.0, ExpansionDirection::Both);

    // Two walls along two sides of four posts.
    assert!(ledge.inner_length_in(&layers[LEDGE + 1]) > 0.5 * (4 * 2 * 2 * 10) as f64);
}

#[test]
fn infill_stays_off_the_wall_beside_the_outer_one() {
    for params in both_kinds() {
        let params = WallParams { is_outer_wall_precise: false, ..with_one_wall(params) };
        let ledge = ledge(&with_ledge(), params, 2.0, ExpansionDirection::Both);

        assert!(ledge.top_area() > 0.0);
        assert!(ledge.inner_length_in(&ledge.top) < 1.0);
    }
}

#[test]
fn narrow_walls_away_from_a_top_keep_their_inner_wall() {
    // A tube whose walls have room for three lines, or for two wide ones, and a tab beside its lower half.
    let narrow = 1.186;
    let bore = rectangle(narrow, narrow, 20.0 - 2.0 * narrow, 30.0 - 2.0 * narrow);

    let cut =
        |outline: Polygon| clip_to_regions(Operation::Difference, [&outline], [&bore], FillRule::NonZero).unwrap();

    let layers = layers(cut(rectangle(0.0, -8.0, 20.0, 38.0)), cut(rectangle(0.0, 0.0, 20.0, 30.0)));

    let mut params = WallParams { walls: 2, ..walls(Some(VariableWidth { least_width: 85.0, ..Default::default() })) };
    params.flows.outer = Flow::new(0.42, 0.2).unwrap();
    params.flows.inner = Flow::new(0.45, 0.2).unwrap();
    let far = [block(-1.0, 27.0, 22.0, 4.0)];

    for distance in [0.0, 2.0] {
        let usual = ledge(&layers, params, distance, ExpansionDirection::Both);
        let one_wall = ledge(&layers, with_one_wall(params), distance, ExpansionDirection::Both);

        assert!(usual.inner_length_in(&far) > 10.0);
        assert!(one_wall.wall_length() < usual.wall_length());
        assert!((one_wall.inner_length_in(&far) - usual.inner_length_in(&far)).abs() < 1.0);
    }
}
