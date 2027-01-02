// SPDX-License-Identifier: AGPL-3.0-only
// Partly ported from OrcaSlicer 2.5.5: test_support_material.cpp, test_tree_support.cpp.

//! What a raft is for.

use crabslicer_geometry::{Bounds, path_length};
use crabslicer_slicing::LayerHeights;
use crabslicer_supports::{
    PrintedSupport, RaftParams, ShapeStyle, SupportLine, SupportParams, TreeParams, draw_supports, find_support_areas,
};
use crabslicer_toolpaths::ToolpathError;

use crate::{Block, MM, heights_of, overhang, usual, with_model};

const CUBE: [Block; 1] = [[[0.0, 20.0], [0.0, 20.0], [0.0, 20.0]]];

fn with_raft(layers: u32, params: SupportParams) -> SupportParams {
    let raft = RaftParams { layers, first_layer_height: 0.2, gap: 0.1, expansion: 1.5, is_alone: false };

    SupportParams { raft: Some(raft), ..params }
}

fn with_tree() -> SupportParams {
    SupportParams { tree: Some(TreeParams::default()), ..usual() }
}

fn try_lines(
    blocks: &[Block],
    heights: &LayerHeights,
    params: &SupportParams,
) -> Result<Vec<PrintedSupport>, ToolpathError> {
    with_model(blocks, heights, params, |model| {
        let areas = find_support_areas(model, params, &|| false)?;

        draw_supports(model, areas, params, &|| false)
    })
}

fn lines(blocks: &[Block], params: &SupportParams) -> Vec<PrintedSupport> {
    try_lines(blocks, &heights_of(blocks, params).raised(params.model_bottom()), params).unwrap()
}

fn lines_of(layer: &PrintedSupport) -> impl Iterator<Item = &SupportLine> {
    layer.parts.iter().flat_map(|part| &part.lines)
}

/// In millimetres.
fn length(layer: &PrintedSupport) -> f64 {
    lines_of(layer).flat_map(|line| &line.pieces).map(|piece| path_length(&piece.path)).sum::<f64>() / MM
}

/// How far to the left the middles of the lines go, in millimetres.
fn left(layer: &PrintedSupport) -> f64 {
    let points = lines_of(layer).flat_map(|line| &line.pieces).flat_map(|piece| &piece.path);

    Bounds::of(points.copied()).unwrap().min.x as f64 / MM
}

#[test]
fn a_cube_gets_as_many_layers_as_wanted() {
    for params in [usual(), with_tree()] {
        for count in [1, 2, 3, 6] {
            let params = with_raft(count, params);
            let raft = lines(&CUBE, &params);

            assert_eq!(raft.len(), count as usize);
            assert!(raft.iter().all(|layer| length(layer) > 0.0));

            // The model hovers over it.
            let gap = params.model_bottom() - raft.last().unwrap().top;

            assert!((gap - 0.1).abs() < 1e-9, "{gap}");
        }
    }
}

#[test]
fn layers_of_a_raft_lie_on_each_other() {
    let raft = lines(&CUBE, &with_raft(6, usual()));

    assert!((raft[0].top - raft[0].height).abs() < 1e-9);

    for pair in raft.windows(2) {
        assert!((pair[1].top - pair[1].height - pair[0].top).abs() < 1e-9);
    }
}

#[test]
fn a_raft_is_wider_than_the_model_and_widest_on_the_bed() {
    let raft = lines(&CUBE, &with_raft(3, SupportParams { style: ShapeStyle::Snug, ..usual() }));
    let (first, last) = (left(&raft[0]), left(&raft[2]));

    assert!((-1.5..-1.0).contains(&last), "{last}");
    assert!(first < last - 1.0, "{first} {last}");
}

#[test]
fn only_what_touches_the_model_is_dense() {
    let raft = lines(&CUBE, &with_raft(6, usual()));
    let is_dense: Vec<bool> = raft.iter().map(|layer| lines_of(layer).all(|line| line.is_dense)).collect();

    assert_eq!(is_dense, [false, false, false, true, true, true]);
}

#[test]
fn supports_stand_on_the_raft() {
    for params in [usual(), with_tree()] {
        let params = with_raft(3, params);
        let with_supports = lines(&overhang(), &params);
        let raft = params.raft.map(|raft| RaftParams { is_alone: true, ..raft });
        let alone = lines(&overhang(), &SupportParams { raft, ..params });

        assert_eq!(alone.len(), 3);
        assert!(with_supports.len() > 10);
        assert!(with_supports.iter().skip(3).any(|layer| layer.top > params.model_bottom() + 5.0));
    }
}

#[test]
fn what_makes_no_sense_is_an_error() {
    let params = with_raft(3, usual());
    let raft = params.raft.unwrap();
    let heights = heights_of(&CUBE, &params);
    let raised = heights.clone().raised(params.model_bottom());

    for raft in [
        RaftParams { layers: 0, ..raft },
        RaftParams { first_layer_height: 0.0, ..raft },
        RaftParams { gap: -1.0, ..raft },
        RaftParams { expansion: f64::NAN, ..raft },
    ] {
        let wrong = SupportParams { raft: Some(raft), ..params };

        assert!(try_lines(&CUBE, &raised, &wrong).is_err(), "{raft:?}");
    }

    // The model still stands on the bed.
    assert!(try_lines(&CUBE, &heights, &params).is_err());
    assert!(try_lines(&CUBE, &raised, &params).is_ok());
}
