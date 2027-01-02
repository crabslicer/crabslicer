// SPDX-License-Identifier: AGPL-3.0-only
// Partly ported from OrcaSlicer 2.5.5: test_tree_support.cpp, test_support_material.cpp.

//! Slim, strong and hybrid trees.

use crabslicer_geometry::{Point, Region, path_length};
use crabslicer_supports::{
    BranchLayer, BranchPart, Model, PrintedSupport, RaftParams, SupportAreas, SupportLine, SupportParams, TreeKind,
    TreeParams, draw_supports, find_support_areas,
};
use crabslicer_toolpaths::ToolpathError;

use crate::{Block, MM, heights_of, overhang, usual, with_model};

const KINDS: [TreeKind; 3] = [TreeKind::Slim, TreeKind::Strong, TreeKind::Hybrid];

fn with_tree(tree: TreeParams) -> SupportParams {
    SupportParams { tree: Some(tree), ..usual() }
}

/// As [`table`](crate::table), but half as wide, which takes far fewer branches.
fn table() -> [Block; 3] {
    crate::table().map(|[x, y, z]| [x.map(|at| at / 2.0), y.map(|at| at / 2.0), z])
}

/// With the settings that OrcaSlicer has for these.
fn tree(kind: TreeKind) -> TreeParams {
    TreeParams { kind, branch_distance: 5.0, branch_diameter: 5.0, ..TreeParams::default() }
}

fn areas(blocks: &[Block], params: &SupportParams) -> Vec<BranchLayer> {
    let find = |model: &Model| find_support_areas(model, params, &|| false);

    with_model(blocks, &heights_of(blocks, params), params, find).unwrap().branches
}

fn lines(blocks: &[Block], params: &SupportParams) -> Vec<PrintedSupport> {
    on_bed(blocks, params, &[])
}

/// An empty bed has room everywhere.
fn on_bed(blocks: &[Block], params: &SupportParams, bed: &[Point]) -> Vec<PrintedSupport> {
    with_model(blocks, &heights_of(blocks, params), params, |model| {
        let model = Model { bed, ..*model };
        let areas = find_support_areas(&model, params, &|| false)?;

        draw_supports(&model, areas, params, &|| false)
    })
    .unwrap()
}

fn on_raft(blocks: &[Block], params: &SupportParams) -> Vec<PrintedSupport> {
    let heights = heights_of(blocks, params).raised(params.model_bottom());

    with_model(blocks, &heights, params, |model| {
        let areas = find_support_areas(model, params, &|| false)?;

        draw_supports(model, areas, params, &|| false)
    })
    .unwrap()
}

fn lines_of(layer: &PrintedSupport) -> impl Iterator<Item = &SupportLine> {
    layer.parts.iter().flat_map(|part| &part.lines)
}

fn points_of(layer: &PrintedSupport) -> impl Iterator<Item = &Point> {
    lines_of(layer).flat_map(|line| &line.pieces).flat_map(|piece| &piece.path)
}

/// The layers with dense lines, and those with others.
fn count(layers: &[PrintedSupport]) -> (usize, usize) {
    let with =
        |is_dense: bool| layers.iter().filter(|layer| lines_of(layer).any(|line| line.is_dense == is_dense)).count();

    (with(true), with(false))
}

#[test]
fn only_what_hangs_over_gets_branches() {
    let cube = [[[0.0, 20.0], [0.0, 20.0], [0.0, 20.0]]];

    for kind in KINDS {
        let params = with_tree(tree(kind));

        assert!(lines(&overhang(), &params).iter().flat_map(points_of).count() > 500, "{kind:?}");
        assert!(lines(&cube, &params).is_empty(), "{kind:?}");
    }
}

#[test]
fn there_are_as_many_dense_layers_below_the_model_as_wanted() {
    for kind in KINDS {
        for wanted in [0, 1, 3, 4] {
            let params =
                SupportParams { top_interface_layers: wanted, bottom_interface_layers: 0, ..with_tree(tree(kind)) };

            let (dense, others) = count(&lines(&overhang(), &params));

            assert_eq!(dense, wanted as usize, "{kind:?}");
            assert!(others > 0, "{kind:?}");
        }
    }
}

#[test]
fn what_stands_on_the_model_has_dense_layers_too() {
    for kind in KINDS {
        let params = SupportParams { top_interface_layers: 0, bottom_interface_layers: 2, ..with_tree(tree(kind)) };
        let branches = areas(&table(), &params);
        let floors: Vec<&BranchLayer> =
            branches.iter().filter(|layer| layer.areas.iter().any(|area| area.part == BranchPart::Floor)).collect();

        // The foot is 2 mm high.
        assert!(!floors.is_empty(), "{kind:?}");
        assert!(floors.iter().all(|layer| (2.0..3.0).contains(&layer.top)), "{kind:?}");
    }
}

#[test]
fn dense_layers_on_the_model_are_as_dense_as_wanted() {
    let length = |kind, bottom_interface_gap| {
        let params = SupportParams {
            top_interface_layers: 0,
            bottom_interface_layers: 6,
            bottom_interface_gap,
            ..with_tree(tree(kind))
        };

        let layers = lines(&table(), &params);
        let dense = layers.iter().flat_map(lines_of).filter(|line| line.is_dense);

        dense.flat_map(|line| &line.pieces).map(|piece| path_length(&piece.path)).sum::<f64>()
    };

    for kind in KINDS {
        assert!(length(kind, 0.0) > length(kind, 4.0) * 1.5, "{kind:?}");
    }
}

#[test]
fn nothing_stands_on_the_model_if_it_may_not() {
    for kind in KINDS {
        let anywhere = lines(&table(), &with_tree(tree(kind)));
        let params = SupportParams { is_on_bed_only: true, ..with_tree(tree(kind)) };
        let on_bed = lines(&table(), &params);

        // The roof is as wide as the foot, and branches from its edge get around that.
        assert!(anywhere.iter().flat_map(points_of).count() > 1000, "{kind:?}");
        assert_ne!(anywhere, on_bed, "{kind:?}");

        for point in on_bed.iter().filter(|layer| layer.top < 1.9).flat_map(points_of) {
            let is_in_foot = [point.x, point.y].into_iter().all(|at| (0..20_000_000).contains(&at));

            assert!(!is_in_foot, "{kind:?}: {point:?}");
        }
    }
}

#[test]
fn layers_follow_each_other_and_are_no_higher_than_the_nozzle_is_wide() {
    let params = with_tree(tree(TreeKind::Slim));
    let layers = lines(&overhang(), &params);

    assert!(layers.len() > 10);

    for pair in layers.windows(2) {
        let step = pair[1].top - pair[0].top;

        assert!(step > 0.0 && step <= params.nozzle_diameter + 1e-6, "{step}");
    }
}

#[test]
fn a_raft_goes_below_them() {
    let raft = RaftParams { layers: 3, first_layer_height: 0.2, gap: 0.1, expansion: 1.5, is_alone: false };

    for kind in KINDS {
        let params = with_tree(tree(kind));
        let layers = on_raft(&overhang(), &SupportParams { raft: Some(raft), ..params });

        assert!(layers.len() > lines(&overhang(), &params).len(), "{kind:?}");
        assert!(layers[..3].iter().all(|layer| lines_of(layer).count() > 0), "{kind:?}");
    }
}

/// A second one would be higher than the model's first layer, and hide it.
#[test]
fn a_raft_of_one_layer_has_no_second_one() {
    let raft = RaftParams { layers: 1, first_layer_height: 0.2, gap: 0.0, expansion: 1.5, is_alone: false };

    for kind in KINDS {
        let params = SupportParams { raft: Some(raft), ..with_tree(tree(kind)) };
        let layers = on_raft(&overhang(), &params);

        assert!((layers[0].top - 0.2).abs() < 1e-9 && lines_of(&layers[0]).count() > 0, "{kind:?}");
        assert!(layers.windows(2).all(|pair| pair[0].top < pair[1].top), "{kind:?}");
    }
}

#[test]
fn a_raft_needs_no_overhangs() {
    let cube = [[[0.0, 20.0], [0.0, 20.0], [0.0, 2.0]]];
    let raft = RaftParams { layers: 3, first_layer_height: 0.2, gap: 0.1, expansion: 1.5, is_alone: true };
    let params = SupportParams { raft: Some(raft), ..with_tree(tree(TreeKind::Slim)) };

    assert!(on_raft(&cube, &params).len() >= 3);
}

#[test]
fn the_same_print_always_has_the_same_lines() {
    for kind in KINDS {
        // Close together, many branches are as far from several others.
        let close = TreeParams { branch_diameter: 1.0, line_width: 0.4, extra_wall_step: 0.2, ..tree(kind) };

        for tree in [tree(kind), close] {
            let params = with_tree(tree);

            assert_eq!(lines(&overhang(), &params), lines(&overhang(), &params), "{kind:?}");
        }
    }
}

#[test]
fn what_gets_wider_on_the_bed_stays_there() {
    // The ledge ends 2 mm from the side of the bed.
    let blocks = [[[0.0, 20.0], [0.0, 40.0], [0.0, 8.0]], [[19.9, 29.0], [0.0, 40.0], [6.0, 7.9]]];
    let corners = [(-25, -30), (31, -30), (31, 70), (-25, 70)];
    let bed = corners.map(|(x, y)| Point::new(x * 1_000_000, y * 1_000_000));

    let params = SupportParams { first_layer_expansion: 5.0, ..with_tree(tree(TreeKind::Hybrid)) };
    let layers = on_bed(&blocks, &params, &bed);
    let farthest = points_of(&layers[0]).map(|point| point.x as f64 / MM).fold(0.0, f64::max);

    assert!(farthest > 30.0 && farthest <= 31.0, "{farthest}");
}

#[test]
fn only_hybrid_trees_fill_what_is_below_a_wide_overhang() {
    let is_wide = |kind| {
        let layers = areas(&overhang(), &with_tree(tree(kind)));

        layers.iter().flat_map(|layer| &layer.areas).any(|area| area.is_wide)
    };

    assert!(is_wide(TreeKind::Hybrid));
    assert!(!is_wide(TreeKind::Slim) && !is_wide(TreeKind::Strong));
}

#[test]
fn branches_are_wider_on_the_bed() {
    let covered = |brim_width| {
        let tree = TreeParams { brim_width, ..tree(TreeKind::Slim) };
        let layers = areas(&overhang(), &with_tree(tree));

        layers[0].outline.iter().map(Region::area).sum::<f64>() / (MM * MM)
    };

    assert!(covered(Some(3.0)) > covered(Some(0.0)) + 10.0);
    assert!(covered(None) > covered(Some(0.0)));
}

#[test]
fn lines_have_a_width_if_none_is_told() {
    let none = TreeParams { line_width: 0.0, ..tree(TreeKind::Slim) };
    let params = SupportParams { line_width: 0.0, ..with_tree(none) };
    let layers = lines(&overhang(), &params);
    let mut pieces = layers.iter().flat_map(lines_of).filter(|line| !line.is_dense).flat_map(|line| &line.pieces);

    assert!(pieces.all(|piece| piece.flow.width() > 0.3));
}

#[test]
fn they_can_be_stopped() {
    for kind in KINDS {
        let params = with_tree(tree(kind));

        let stopped = with_model(&overhang(), &heights_of(&overhang(), &params), &params, |model| {
            (find_support_areas(model, &params, &|| true), find_support_areas(model, &params, &|| false).unwrap())
        });

        assert_eq!(stopped.0, Err::<SupportAreas, _>(ToolpathError::Cancelled));

        let drawn = with_model(&overhang(), &heights_of(&overhang(), &params), &params, |model| {
            draw_supports(model, stopped.1, &params, &|| true)
        });

        assert_eq!(drawn, Err(ToolpathError::Cancelled));
    }
}

#[test]
fn what_makes_no_sense_is_an_error() {
    let usual = tree(TreeKind::Slim);

    for wrong in [
        TreeParams { branch_distance: 0.0, ..usual },
        TreeParams { branch_diameter: f64::NAN, ..usual },
        TreeParams { brim_width: Some(-1.0), ..usual },
        TreeParams { line_width: f64::INFINITY, ..usual },
    ] {
        let params = with_tree(wrong);
        let find = |model: &Model| find_support_areas(model, &params, &|| false);

        let found = with_model(&overhang(), &heights_of(&overhang(), &params), &params, find);

        assert_eq!(found, Err(ToolpathError::OutOfRange), "{wrong:?}");
    }
}
