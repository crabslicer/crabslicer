// SPDX-License-Identifier: AGPL-3.0-only

//! OrcaSlicer's tests of its shells and bridges read G-code, and are switched off. These say what solid layers and
//! infill are for; that they are the same as OrcaSlicer's to the last digit is for the conformance tool.

use std::sync::atomic::{AtomicBool, Ordering};

use crabslicer_clipper::{Corner, FillRule, Operation, clip_to_regions, offset_twice};
use crabslicer_geometry::{Point, Polygon, Region, path_length};
use crabslicer_slicing::{LayerHeights, Surface, SurfaceParams, find_surfaces};
use crabslicer_toolpaths::{
    FillArea, FillKind, Infill, InfillParams, LayerWalls, Length, Pattern, ToolpathError, WallParams, find_fill_areas,
    make_infill, make_walls,
};

const MM: i64 = 1_000_000;

fn block(x: i64, y: i64, width: i64, height: i64) -> Region {
    let corners = [(x, y), (x + width, y), (x + width, y + height), (x, y + height)];

    Region::new(Polygon::new(corners.map(|(x, y)| Point::new(x * MM, y * MM)).to_vec()), Vec::new())
}

fn usual() -> InfillParams {
    InfillParams::usual(0.4, 0.2)
}

/// The surfaces and the walls, which infill is made from.
fn prepare(layers: &[Vec<Region>], params: &InfillParams) -> (Vec<Vec<Surface>>, Vec<LayerWalls>) {
    let vase_bottom_layers = params.is_vase.then_some(params.bottom_layers as usize);
    let surfaces = SurfaceParams { walls: params.walls, vase_bottom_layers, ..SurfaceParams::default() };

    let walls = WallParams {
        walls: params.walls,
        vase_bottom_layers,
        infill_density: params.sparse_density,
        ..WallParams::usual(params.nozzle_diameter, params.layer_height as f32).unwrap()
    };

    (find_surfaces(layers, &surfaces, &|| false).unwrap(), make_walls(layers, &walls, &|| false).unwrap())
}

fn areas_of(layers: &[Vec<Region>], params: &InfillParams) -> Vec<Vec<FillArea>> {
    let (surfaces, walls) = prepare(layers, params);

    find_fill_areas(layers, &heights(layers.len()), &surfaces, &walls, params, &|| false).unwrap()
}

fn heights(count: usize) -> LayerHeights {
    LayerHeights::even(0.2, 0.2, count)
}

fn infill_of(layers: &[Vec<Region>], params: &InfillParams) -> Vec<Vec<Infill>> {
    make_infill(&areas_of(layers, params), &heights(layers.len()), params, &|| false).unwrap()
}

fn kinds(layer: &[FillArea]) -> Vec<FillKind> {
    layer.iter().map(|area| area.kind).collect()
}

/// In mm².
fn area(layer: &[FillArea], kind: FillKind) -> f64 {
    layer.iter().filter(|area| area.kind == kind).map(|area| area.region.area() / 1e12).sum()
}

#[test]
fn a_block_is_solid_at_the_top_and_the_bottom() {
    let areas = areas_of(&vec![vec![block(0, 0, 20, 20)]; 20], &usual());
    let kinds: Vec<_> = areas.iter().map(|layer| kinds(layer)).collect();

    assert_eq!(kinds[0], [FillKind::Bottom]);
    assert_eq!(kinds[1..3], [[FillKind::Solid], [FillKind::Solid]]);
    assert!(kinds[3..15].iter().all(|kinds| kinds[..] == [FillKind::Sparse]));
    // The lowest of the four solid layers at the top lies on sparse lines, and on a solid rim along the walls.
    assert_eq!(kinds[15], [FillKind::Sparse, FillKind::Solid]);
    assert_eq!(kinds[16], [FillKind::InternalBridge]);
    assert_eq!(kinds[17..19], [[FillKind::Solid], [FillKind::Solid]]);
    assert_eq!(kinds[19], [FillKind::Top]);
}

#[test]
fn shells_are_as_thick_as_asked_for() {
    let solid_layers = |params: InfillParams| {
        let areas = areas_of(&vec![vec![block(0, 0, 20, 20)]; 30], &params);

        areas.iter().filter(|layer| area(layer, FillKind::Sparse) < 1.0).count()
    };

    let bare = InfillParams { top_layers: 0, bottom_layers: 0, top_thickness: 0.0, ..usual() };

    assert_eq!(solid_layers(bare), 0);
    assert_eq!(solid_layers(InfillParams { top_layers: 2, bottom_layers: 5, ..bare }), 7);
    // 1.5 mm takes eight layers.
    assert_eq!(solid_layers(InfillParams { top_layers: 1, top_thickness: 1.5, ..bare }), 8);
    assert_eq!(solid_layers(InfillParams { sparse_density: 100.0, ..bare }), 30);
}

#[test]
fn nothing_fills_what_is_to_stay_empty() {
    let params = InfillParams { sparse_density: 0.0, top_layers: 0, bottom_layers: 0, ..usual() };
    let infill = infill_of(&vec![vec![block(0, 0, 20, 20)]; 5], &params);

    assert_eq!(infill, vec![Vec::new(); 5]);
}

#[test]
fn a_table_top_is_a_bridge_between_its_legs() {
    let legs = vec![block(0, 0, 5, 20), block(25, 0, 5, 20)];
    let layers = [vec![legs; 10], vec![vec![block(0, 0, 30, 20)]; 10]].concat();
    let areas = areas_of(&layers, &usual());

    let bridges: Vec<_> = areas[10].iter().filter(|area| area.kind == FillKind::Bridge).collect();

    assert_eq!(bridges.len(), 1);
    // From one leg to the other, a little of each included.
    assert!((330.0..460.0).contains(&area(&areas[10], FillKind::Bridge)));

    let across = bridges[0].bridge_angle.unwrap() % std::f64::consts::PI;

    assert!(across.min(std::f64::consts::PI - across) < 0.01, "{across}");

    let infill = make_infill(&areas, &heights(areas.len()), &usual(), &|| false).unwrap();
    let bridge = infill[10].iter().find(|infill| infill.kind == FillKind::Bridge).unwrap();
    let longest = bridge.paths.iter().flat_map(|path| path.windows(2)).map(path_length).fold(0.0, f64::max);

    assert!(longest > 20.0 * MM as f64, "{longest}");
}

#[test]
fn a_bridge_over_sparse_infill_runs_across_its_lines() {
    let params = InfillParams { sparse_pattern: Pattern::AlignedRectilinear, sparse_direction: 30.0, ..usual() };
    let areas = areas_of(&vec![vec![block(0, 0, 40, 40)]; 30], &params);
    let bridges: Vec<_> = areas.iter().flatten().filter(|area| area.kind == FillKind::InternalBridge).collect();

    assert!(!bridges.is_empty());

    for bridge in bridges {
        let angle = bridge.bridge_angle.unwrap().to_degrees() % 180.0;

        assert!((angle - 120.0).abs() < 1.0, "{angle}");
    }
}

/// From OrcaSlicer's test_printobject.cpp: on every layer the solid area at the top ends over sparse infill, a step further
/// in than on the one below, and is a bridge there. Nothing may stay open between the two.
#[test]
fn nothing_stays_open_beside_the_bridges_in_a_stepped_pyramid() {
    const SIZE: i64 = 30 * MM;
    const STEP: i64 = 1_200_000;

    let square = |step: i64| {
        let (low, high) = (step * STEP, SIZE - step * STEP);
        let corners = [(low, low), (high, low), (high, high), (low, high)];

        vec![Region::new(Polygon::new(corners.map(|(x, y)| Point::new(x, y)).to_vec()), Vec::new())]
    };

    let layers: Vec<_> = (-9..=10).map(|step| square(step.max(0))).collect();

    let params = InfillParams {
        walls: 2,
        top_layers: 5,
        top_thickness: 1.0,
        bottom_layers: 3,
        bottom_thickness: 0.0,
        sparse_density: 15.0,
        sparse_pattern: Pattern::Grid,
        ..usual()
    };

    let (_, walls) = prepare(&layers, &params);
    let areas = areas_of(&layers, &params);

    assert!(areas.iter().flatten().any(|area| area.kind == FillKind::InternalBridge));

    for (number, (walls, areas)) in walls.iter().zip(&areas).enumerate() {
        let inside = walls.infill.iter().flat_map(Region::polygons);
        let filled: Vec<&Polygon> = areas.iter().flat_map(|area| area.region.polygons()).collect();
        let open = clip_to_regions(Operation::Difference, inside, filled, FillRule::NonZero).unwrap();

        // Short pieces at the corners do no harm.
        for hole in offset_twice(&open, -1e5, 1e5, Corner::Miter(3.0)).unwrap() {
            let points = &hole.outline.points;

            let length =
                |of: fn(&Point) -> i64| points.iter().map(of).max().unwrap() - points.iter().map(of).min().unwrap();

            assert!(length(|point| point.x).max(length(|point| point.y)) <= 2 * MM, "{number}: {points:?}");
        }
    }
}

#[test]
fn small_sparse_areas_are_filled_up() {
    let layers = vec![vec![block(0, 0, 5, 5)]; 20];

    let sparse = |least_sparse_area| {
        let params = InfillParams { least_sparse_area, ..usual() };

        areas_of(&layers, &params).iter().map(|layer| area(layer, FillKind::Sparse)).sum::<f64>()
    };

    assert!(sparse(0.0) > 100.0);
    assert_eq!(sparse(15.0), 0.0);
}

#[test]
fn lines_use_as_much_plastic_as_the_solid_they_make() {
    let layers = vec![vec![block(0, 0, 30, 30)]; 12];
    let params = usual();
    let areas = areas_of(&layers, &params);
    let infill = make_infill(&areas, &heights(areas.len()), &params, &|| false).unwrap();

    for (areas, infill) in areas.iter().zip(&infill) {
        for kind in [FillKind::Top, FillKind::Bottom, FillKind::Solid] {
            let room = area(areas, kind) * params.layer_height;

            let printed: f64 = infill
                .iter()
                .filter(|infill| infill.kind == kind)
                .map(|infill| {
                    infill.flow.area() * infill.paths.iter().map(|path| path_length(path) / MM as f64).sum::<f64>()
                })
                .sum();

            // The ends of the lines, at the walls, are left out.
            assert!(printed <= room * 1.01 && printed >= room * 0.95, "{kind:?}: {printed} of {room} mm³");
        }
    }
}

#[test]
fn a_grid_is_printed_one_way_only() {
    let params = InfillParams { sparse_pattern: Pattern::Grid, ..usual() };
    let infill = infill_of(&vec![vec![block(0, 0, 20, 20)]; 20], &params);

    for infill in infill.iter().flatten() {
        assert_eq!(infill.is_reversible, infill.kind != FillKind::Sparse);
    }
}

#[test]
fn a_vase_is_empty_above_its_bottom() {
    let params = InfillParams { is_vase: true, sparse_density: 0.0, walls: 1, ..usual() };
    let infill = infill_of(&vec![vec![block(0, 0, 20, 20)]; 10], &params);

    assert!(infill[..3].iter().all(|layer| !layer.is_empty()));
    assert!(infill[3..].iter().all(Vec::is_empty));
}

#[test]
fn layers_without_anything_are_fine() {
    assert!(areas_of(&[], &usual()).is_empty());
    assert_eq!(make_infill(&[], &heights(0), &usual(), &|| false).unwrap(), Vec::<Vec<Infill>>::new());

    let layers = [vec![block(0, 0, 20, 20)], Vec::new(), vec![block(0, 0, 20, 20)]];
    let areas = areas_of(&layers, &usual());

    assert_eq!(kinds(&areas[0]), [FillKind::Bottom]);
    assert!(areas[1].is_empty());
    assert_eq!(kinds(&areas[2]), [FillKind::Bridge]);
}

#[test]
fn can_be_cancelled() {
    let layers = vec![vec![block(0, 0, 20, 20)]; 10];
    let (surfaces, walls) = prepare(&layers, &usual());
    let areas = areas_of(&layers, &usual());

    let is_asked = AtomicBool::new(false);
    let cancel = || is_asked.swap(true, Ordering::Relaxed);

    assert_eq!(
        find_fill_areas(&layers, &heights(layers.len()), &surfaces, &walls, &usual(), &cancel),
        Err(ToolpathError::Cancelled)
    );

    assert_eq!(make_infill(&areas, &heights(areas.len()), &usual(), &|| true), Err(ToolpathError::Cancelled));
}

#[test]
fn settings_that_make_no_sense_are_errors() {
    let layers = [vec![block(0, 0, 20, 20)]];
    let (surfaces, walls) = prepare(&layers, &usual());

    let error = |params: InfillParams| {
        let error =
            find_fill_areas(&layers, &heights(layers.len()), &surfaces, &walls, &params, &|| false).unwrap_err();

        assert_eq!(make_infill(&[], &heights(0), &params, &|| false), Err(error));

        error
    };

    for wrong in [-1.0, 101.0, 0.01, f64::NAN] {
        assert_eq!(error(InfillParams { sparse_density: wrong, ..usual() }), ToolpathError::OutOfRange);
        assert_eq!(error(InfillParams { bridge_density: 1.25 * wrong, ..usual() }), ToolpathError::OutOfRange);
    }

    for wrong in [1000.0, f64::INFINITY, f64::NAN] {
        assert_eq!(error(InfillParams { sparse_direction: wrong, ..usual() }), ToolpathError::OutOfRange);
    }

    assert_eq!(error(InfillParams { layer_height: 0.0, ..usual() }), ToolpathError::OutOfRange);
    assert_eq!(error(InfillParams { anchor: Length::Millimetres(-1.0), ..usual() }), ToolpathError::OutOfRange);
    assert_eq!(error(InfillParams { layer_height: 3.0, ..usual() }), ToolpathError::LineTooNarrow);

    let missing = find_fill_areas(&layers, &heights(layers.len()), &surfaces, &[], &usual(), &|| false);

    assert_eq!(missing, Err(ToolpathError::LayersDiffer));

    // Two metres from the origin.
    let far = vec![vec![FillArea { kind: FillKind::Solid, region: block(2000, 0, 20, 20), bridge_angle: None }]];

    assert_eq!(make_infill(&far, &heights(1), &usual(), &|| false), Err(ToolpathError::OutOfRange));
}
