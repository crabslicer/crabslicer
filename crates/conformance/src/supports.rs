// SPDX-License-Identifier: AGPL-3.0-only

//! Areas of supports in the form in which the reference prints them, and their settings as it reads them.

use std::fmt::Write;

use crabslicer_geometry::{Bounds, Point, Polygon, Region};
use crabslicer_mesh::{Transform, TriangleMesh};
use crabslicer_slicing::RegionParams;
use crabslicer_supports::{
    BranchArea, BranchLayer, BranchPart, BrimRoom, InterfacePattern, PrintedSupport, RaftParams, ShapeStyle,
    SupportAreas, SupportLayer, SupportParams, Threshold, TreeKind, TreeParams,
};
use crabslicer_toolpaths::{BridgeLines, Flow, InfillParams, Length, LineWidths, WallParams};

use crate::Layers;
use crate::asked::{Asked, Asks};
use crate::infill::Print;

const EXPECT: &str = "these widths are usable";

/// A print with supports, on a bed in the coordinates of the model.
#[derive(Clone)]
pub struct Supported {
    pub print: Print,
    pub params: SupportParams,
    pub place: Place,
    pub asked: Asked,
}

/// Where there is room, and how large the model is around the origin.
#[derive(Clone)]
pub struct Place {
    pub bed: Vec<Point>,
    pub size: [i64; 2],
}

/// Of whole millimetres. As the origin need not be in the middle of a model, this is for the side that is further away.
pub fn size_around(mesh: &TriangleMesh, params: &RegionParams) -> [i64; 2] {
    let Bounds { min, max } = bounds_of(mesh, params);

    [(min.x, max.x), (min.y, max.y)].map(|(min, max)| 2_000_000 * max.max(-min))
}

pub fn size_line([x, y]: [i64; 2]) -> String {
    format!("text\tsize\t{x} {y}\n")
}

/// A bed of whole millimetres, which is this much wider on all sides than the model and the supports around it.
pub fn bed_around(mesh: &TriangleMesh, params: &RegionParams, more: i64) -> Vec<Point> {
    let Bounds { min, max } = bounds_of(mesh, params).grown(more);
    let corners = [(min.x, min.y), (max.x, min.y), (max.x, max.y), (min.x, max.y)];

    corners.map(|(x, y)| Point::new(x * 1_000_000, y * 1_000_000)).to_vec()
}

/// In whole millimetres, with one more on all sides.
fn bounds_of(mesh: &TriangleMesh, params: &RegionParams) -> Bounds {
    let Transform(rows) = params.slice.transform;

    let place = |vertex: &[f32; 3]| {
        let [x, y, z] = vertex.map(f64::from);
        let [x, y] = [rows[0], rows[1]].map(|[a, b, c, more]| a * x + b * y + c * z + more);

        Point::new(x.floor() as i64, y.floor() as i64)
    };

    Bounds::of(mesh.vertices.iter().map(place)).unwrap_or_default().grown(1)
}

pub fn bed_line(bed: &[Point]) -> String {
    let corners: Vec<String> =
        bed.iter().map(|corner| format!("{}x{}", corner.x / 1_000_000, corner.y / 1_000_000)).collect();

    format!("setting\tprintable_area\t{}\n", corners.join(","))
}

/// What is the same for the supports as for the rest of the print.
pub fn supports_for(print: &Print, line_width: f64, width: f64) -> SupportParams {
    let infill = &print.infill;
    let first_layer_width = infill.widths.first_layer.unwrap_or(width);

    SupportParams {
        flow: Flow::new(width as f32, infill.layer_height as f32).expect(EXPECT),
        first_layer_flow: Flow::new(first_layer_width as f32, infill.first_layer_height as f32).expect(EXPECT),
        layer_height: infill.layer_height,
        nozzle_diameter: infill.nozzle_diameter.into(),
        line_width,
        brim_flow: Flow::new(
            infill.widths.first_layer.unwrap_or(infill.widths.inner_wall) as f32,
            infill.first_layer_height as f32,
        )
        .expect(EXPECT),
        has_thick_bridges: infill.has_thick_bridges,
        ..SupportParams::usual(0.4, 0.2).expect(EXPECT)
    }
}

/// How wide the lines are, with more digits than in their flow.
pub fn own_width(params: &SupportParams) -> f64 {
    (f64::from(params.flow.width()) * 1e6).round() / 1e6
}

/// The same on a raft, where no layer of the model is the first one.
pub fn on_raft(mut print: Print, params: SupportParams, raft: RaftParams) -> (Print, SupportParams) {
    print.infill.raft_layers = raft.layers as usize;
    print.walls.raft_layers = raft.layers as usize;
    print.surfaces.first_layer_width = None;

    let raft = RaftParams { first_layer_height: print.infill.first_layer_height, ..raft };

    (print, SupportParams { raft: Some(raft), ..params })
}

/// Rafts of all kinds, below models with and without supports.
fn prints_on_rafts(plain: (Print, SupportParams), other: (Print, SupportParams), tree: TreeParams) -> Vec<SupportCase> {
    let all = Threshold::Angle(80.0);
    let raft = RaftParams { layers: 3, first_layer_height: 0.2, gap: 0.1, expansion: 1.5, is_alone: false };
    let alone = RaftParams { is_alone: true, ..raft };

    let with = |name, (print, params): (Print, SupportParams), raft| {
        let (print, params) = on_raft(print, params, raft);

        (name, print, params)
    };

    let supports = |params| (plain.0, SupportParams { threshold: all, ..params });
    let uneven = |params| (other.0, SupportParams { threshold: all, ..params });
    let trees = |tree| SupportParams { tree: Some(tree), ..plain.1 };
    let other_trees = |tree| SupportParams { tree: Some(tree), ..other.1 };

    vec![
        with("raft", plain, alone),
        with("raft, uneven", other, RaftParams { layers: 4, gap: 0.25, ..alone }),
        with("raft of one layer", plain, RaftParams { layers: 1, ..alone }),
        with("raft of one layer, touching", other, RaftParams { layers: 1, gap: 0.0, expansion: 0.0, ..alone }),
        with("raft of two layers", plain, RaftParams { layers: 2, expansion: 0.0, ..alone }),
        with("raft of five layers, touching", other, RaftParams { layers: 5, gap: 0.0, expansion: 4.0, ..alone }),
        with(
            "raft, dense",
            (
                plain.0,
                SupportParams {
                    top_interface_gap: 0.0,
                    line_gap: 0.5,
                    first_layer_density: 40.0,
                    first_layer_expansion: 0.0,
                    interface_pattern: InterfacePattern::Concentric,
                    has_wall: true,
                    ..plain.1
                },
            ),
            RaftParams { layers: 6, ..alone },
        ),
        with(
            "raft without layers of its own height",
            (other.0, SupportParams { has_own_heights: false, top_interface_layers: 0, angle: 30.0, ..other.1 }),
            RaftParams { layers: 2, gap: 0.3, ..alone },
        ),
        with("raft, supports", supports(plain.1), raft),
        with("raft, supports, uneven", uneven(other.1), RaftParams { layers: 2, gap: 0.25, ..raft }),
        with("raft of one layer, supports", supports(plain.1), RaftParams { layers: 1, ..raft }),
        with(
            "raft, supports without layers of their own height",
            uneven(SupportParams { has_own_heights: false, ..other.1 }),
            RaftParams { layers: 4, gap: 0.3, ..raft },
        ),
        with(
            "raft, supports, touching",
            supports(SupportParams { top_gap: 0.0, bottom_gap: 0.0, is_crossed: true, ..plain.1 }),
            RaftParams { layers: 5, expansion: 0.0, ..raft },
        ),
        with(
            "raft, supports, one layer",
            uneven(SupportParams { has_own_heights: false, top_gap: 0.0, style: ShapeStyle::Snug, ..other.1 }),
            RaftParams { layers: 1, expansion: 3.0, ..raft },
        ),
        with(
            "raft, supports on the bed without dense layers",
            supports(SupportParams {
                top_interface_layers: 0,
                is_on_bed_only: true,
                leaves_out_small: true,
                ..plain.1
            }),
            RaftParams { gap: 0.4, ..raft },
        ),
        with(
            "raft, supports, high layers",
            uneven(SupportParams {
                most_height: 0.32,
                top_interface_layers: 1,
                has_wall: true,
                angle: 45.0,
                ..other.1
            }),
            RaftParams { layers: 7, gap: 1.0, ..raft },
        ),
        with(
            "raft, enforced supports",
            (plain.0, SupportParams { finds_overhangs: false, enforced_layers: 20, ..plain.1 }),
            RaftParams { layers: 2, ..raft },
        ),
        with("raft, tree settings", (plain.0, trees(tree)), alone),
        with("raft, trees", supports(trees(tree)), raft),
        with("raft, trees, uneven", uneven(other_trees(tree)), RaftParams { layers: 4, gap: 0.7, ..raft }),
        with("raft of one layer, trees", supports(trees(tree)), RaftParams { layers: 1, ..raft }),
        with(
            "raft, filled trees",
            uneven(other_trees(TreeParams { is_filled: true, walls: 2, ..tree })),
            RaftParams { layers: 2, expansion: 0.0, ..raft },
        ),
        with(
            "raft, trees, touching",
            supports(SupportParams { top_gap: 0.0, has_own_heights: false, ..trees(tree) }),
            RaftParams { layers: 5, expansion: 5.0, ..raft },
        ),
        with(
            "raft, trees without dense layers",
            uneven(SupportParams { top_interface_layers: 0, ..other_trees(TreeParams { walls: 1, ..tree }) }),
            raft,
        ),
    ]
}

/// Slim, strong and hybrid trees, with and without a raft.
fn prints_with_branches(
    plain: (Print, SupportParams),
    other: (Print, SupportParams),
    thick: (Print, SupportParams),
    tree: TreeParams,
) -> Vec<SupportCase> {
    let all = Threshold::Angle(80.0);
    let raft = RaftParams { layers: 3, first_layer_height: 0.2, gap: 0.1, expansion: 1.5, is_alone: false };
    let usual = TreeParams { angle: 45.0, branch_distance: 5.0, branch_diameter: 5.0, ..tree };
    let slim = TreeParams { kind: TreeKind::Slim, ..usual };
    let strong = TreeParams { kind: TreeKind::Strong, ..usual };
    let hybrid = TreeParams { kind: TreeKind::Hybrid, ..usual };

    // With lines as wide as those of the supports.
    let with = |(print, params): (Print, SupportParams), tree: TreeParams| {
        let line_width = own_width(&params);
        let tree = TreeParams { line_width, extra_wall_step: line_width / 2.0, ..tree };

        (print, SupportParams { tree: Some(tree), threshold: all, ..params })
    };

    let case = |name, (print, params): (Print, SupportParams)| (name, print, params);

    let on_a_raft = |name, (print, params): (Print, SupportParams), raft| {
        let (print, params) = on_raft(print, params, raft);

        (name, print, params)
    };

    let changed = |from, tree, change: &dyn Fn(&mut SupportParams)| {
        let (print, mut params) = with(from, tree);
        change(&mut params);

        (print, params)
    };

    vec![
        case("supports, slim trees", with(plain, slim)),
        case("supports, slim trees, uneven", with(other, slim)),
        case("supports, strong trees", with(plain, strong)),
        case("supports, strong trees, uneven", with(other, strong)),
        case("supports, hybrid trees", with(plain, hybrid)),
        case("supports, hybrid trees, uneven", with(other, hybrid)),
        case(
            "supports, slim trees on bed",
            changed(plain, TreeParams { walls: 1, ..slim }, &|params| params.is_on_bed_only = true),
        ),
        case(
            "supports, strong trees on bed",
            changed(other, TreeParams { walls: 2, brim_width: Some(3.0), ..strong }, &|params| {
                params.is_on_bed_only = true;
            }),
        ),
        case(
            "supports, hybrid trees on bed",
            changed(thick, TreeParams { brim_width: Some(0.0), ..hybrid }, &|params| {
                params.is_on_bed_only = true;
                params.first_layer_expansion = 0.0;
            }),
        ),
        case(
            "supports, slim trees without dense layers",
            changed(other, TreeParams { angle: 60.0, diameter_angle: 15.0, ..slim }, &|params| {
                params.top_interface_layers = 0;
                params.bottom_interface_layers = 0;
            }),
        ),
        case(
            "supports, strong trees that touch",
            changed(plain, TreeParams { is_only_far: true, branch_diameter: 2.0, ..strong }, &|params| {
                params.top_gap = 0.0;
                params.bottom_gap = 0.0;
                params.side_gap = 0.8;
                params.bottom_interface_layers = 1;
                params.interface_pattern = InterfacePattern::Interlaced;
            }),
        ),
        case(
            "supports, hybrid trees that touch",
            changed(other, TreeParams { branch_distance: 3.0, angle: 30.0, ..hybrid }, &|params| {
                params.top_gap = 0.0;
                params.interface_pattern = InterfacePattern::Grid;
                params.bottom_interface_layers = 3;
                params.angle = 30.0;
            }),
        ),
        case(
            "supports, slim trees with layers of the model",
            changed(other, TreeParams { diameter_angle: 0.0, ..slim }, &|params| {
                params.has_own_heights = false;
                params.interface_pattern = InterfacePattern::Concentric;
                params.top_interface_layers = 4;
            }),
        ),
        case(
            "supports, filled slim trees",
            changed(plain, TreeParams { is_filled: true, branch_distance: 2.0, ..slim }, &|params| {
                params.line_gap = 1.0;
                params.top_gap = 0.35;
                params.bottom_gap = 0.5;
                params.leaves_out_bridges = true;
                params.leaves_out_small = false;
            }),
        ),
        case(
            "supports, filled hybrid trees",
            changed(thick, TreeParams { is_filled: true, walls: 1, longest_bridge: 3.0, ..hybrid }, &|params| {
                params.is_crossed = true;
                params.first_layer_expansion = 5.0;
                params.interface_pattern = InterfacePattern::Rectilinear;
                params.top_interface_layers = 1;
            }),
        ),
        case(
            "supports, hollow hybrid trees",
            changed(plain, TreeParams { fills_wide_parts: false, ..hybrid }, &|params| {
                params.expansion = 0.5;
                params.top_interface_gap = 0.0;
            }),
        ),
        case(
            "supports, strong trees, enforced",
            changed(thick, strong, &|params| {
                params.finds_overhangs = false;
                params.enforced_layers = 40;
            }),
        ),
        case("supports, slim trees, usual", changed(plain, slim, &|params| params.threshold = plain.1.threshold)),
        on_a_raft("raft, slim trees", with(plain, slim), raft),
        on_a_raft("raft, strong trees, uneven", with(other, strong), RaftParams { layers: 4, gap: 0.7, ..raft }),
        on_a_raft("raft, hybrid trees", with(plain, hybrid), RaftParams { layers: 2, ..raft }),
        on_a_raft("raft of one layer, slim trees", with(other, slim), RaftParams { layers: 1, ..raft }),
        on_a_raft(
            "raft, hybrid trees, touching",
            changed(other, TreeParams { walls: 2, ..hybrid }, &|params| params.top_gap = 0.0),
            RaftParams { layers: 6, gap: 0.0, expansion: 4.0, ..raft },
        ),
        on_a_raft("raft, slim tree settings", with(plain, slim), RaftParams { is_alone: true, ..raft }),
    ]
}

/// A name, and what is printed in which way.
type SupportCase = (&'static str, Print, SupportParams);

/// Supports where they are asked for, with and without those that are found.
pub fn asked_prints() -> Vec<(SupportCase, Asks)> {
    let painted = Asks { paints: true, ..Asks::default() };
    let shapes = Asks { has_shapes: true, ..Asks::default() };
    let both = Asks { paints: true, has_shapes: true, only_blocks: false, is_mirrored: false };
    let blocked = Asks { only_blocks: true, ..both };

    let mirrored = Asks { is_mirrored: true, ..painted };

    let all = supported_prints();

    let case = |name: &'static str, from: &str, asks: Asks, is_manual: bool, change: &dyn Fn(&mut SupportParams)| {
        let &(_, print, mut params) = all.iter().find(|(name, ..)| *name == from).expect("there is such a case");
        params.finds_overhangs = !is_manual;
        params.enforced_layers = 0;
        change(&mut params);

        ((name, print, params), asks)
    };

    let same = |_: &mut SupportParams| ();
    let in_one_step = |params: &mut SupportParams| params.top_gap = 0.0;

    let on_bed = |params: &mut SupportParams| params.is_on_bed_only = true;

    vec![
        case("asked, painted", "supports", painted, false, &same),
        case("asked, painted, manual", "supports, uneven", painted, true, &same),
        case("asked, painted, manual on bed", "supports, on bed", painted, true, &same),
        case("asked, painted, small ones too", "supports, small ones too", painted, false, &same),
        case("asked, shapes", "supports, snug", shapes, false, &same),
        case("asked, shapes, manual", "supports, layers of the model", shapes, true, &same),
        case("asked, both on bed", "supports, snug on bed", both, false, &same),
        case("asked, both, touching", "supports, touching", both, true, &same),
        case("asked, blocked", "supports, uneven", blocked, false, &same),
        case("asked, both, first layers", "supports, wider", both, false, &|params| params.enforced_layers = 20),
        case("asked, both on a raft", "raft, supports", both, true, &same),
        case("asked, trees, painted", "supports, trees, usual", painted, false, &same),
        case("asked, trees, painted, manual", "supports, trees, all", painted, true, &same),
        case("asked, trees, shapes", "supports, trees, all", shapes, false, &same),
        case("asked, trees, both on bed", "supports, trees on bed", both, true, &same),
        case("asked, trees, both, touching", "supports, trees that touch", both, false, &same),
        case("asked, trees, blocked", "supports, filled trees", blocked, false, &same),
        case("asked, trees, both on a raft", "raft, trees, uneven", both, false, &same),
        case("asked, slim trees, painted", "supports, slim trees", painted, false, &same),
        case("asked, slim trees, painted, manual", "supports, slim trees, uneven", painted, true, &same),
        case("asked, slim trees, touching", "supports, slim trees, uneven", both, true, &in_one_step),
        case("asked, strong trees, painted", "supports, strong trees, uneven", painted, true, &same),
        case("asked, strong trees, shapes", "supports, strong trees", shapes, false, &same),
        case("asked, strong trees, blocked", "supports, strong trees", blocked, false, &same),
        case("asked, hybrid trees, both", "supports, hybrid trees", both, false, &same),
        case("asked, hybrid trees on bed", "supports, hybrid trees, uneven", both, true, &on_bed),
        case("asked, slim trees on a raft", "raft, slim trees", both, true, &same),
        case("asked, mirrored", "supports", mirrored, false, &same),
        case("asked, mirrored, manual", "supports, uneven", mirrored, true, &same),
        case("asked, mirrored, trees", "supports, trees, all", mirrored, true, &same),
        case("asked, mirrored, slim trees", "supports, slim trees, uneven", mirrored, true, &same),
        case("asked, mirrored, strong trees", "supports, strong trees, uneven", mirrored, true, &same),
        case("asked, mirrored, hybrid trees", "supports, hybrid trees", mirrored, false, &same),
    ]
}

/// Settings that between them reach every part of the search for what needs support, and of the way down.
pub fn supported_prints() -> Vec<SupportCase> {
    let walls = WallParams::usual(0.4, 0.2).expect(EXPECT);
    let usual = InfillParams::usual(0.4, 0.2);

    let widths =
        LineWidths { outer_wall: 0.42, inner_wall: 0.45, sparse: 0.5, solid: 0.42, top: 0.4, first_layer: Some(0.6) };

    let uneven = InfillParams { first_layer_height: 0.3, layer_height: 0.16, widths, ..usual };
    let print = |infill| Print::new(infill, walls).expect(EXPECT);

    let plain = print(usual);
    let other = print(uneven);
    let bridges = BridgeLines { width: Some(0.38), ratio: 0.9 };
    let mut thick = print(InfillParams { has_thick_bridges: true, bridges, ..uneven });
    let thread = bridges.flow(0.4, thick.walls.flows.inner, true).expect(EXPECT);
    thick.walls.flows.overhang = thread;
    thick.walls.first_layer_flows.overhang = thread;

    let of_plain = supports_for(&plain, 0.45, 0.42);
    let of_other = supports_for(&other, 0.42, 0.36);
    let of_thick = supports_for(&thick, 0.42, 0.4);

    let tree = TreeParams { resolution: walls.resolution, ..TreeParams::default() };
    let snug = ShapeStyle::Snug;
    let all = Threshold::Angle(80.0);

    let mut prints = vec![
        ("supports", plain, of_plain),
        ("supports, uneven", other, SupportParams { threshold: Threshold::Angle(45.0), angle: 30.0, ..of_other }),
        ("supports, snug", plain, SupportParams { style: snug, threshold: all, ..of_plain }),
        ("supports, on bed", plain, SupportParams { is_on_bed_only: true, threshold: all, ..of_plain }),
        (
            "supports, snug on bed",
            other,
            SupportParams {
                style: snug,
                is_on_bed_only: true,
                threshold: Threshold::Overlap(Length::Percent(50.0)),
                ..of_other
            },
        ),
        (
            "supports, layers of the model",
            plain,
            SupportParams { has_own_heights: false, top_gap: 0.25, bottom_gap: 0.5, threshold: all, ..of_plain },
        ),
        (
            "supports, layers of the model without a gap",
            other,
            SupportParams {
                has_own_heights: false,
                top_interface_layers: 0,
                bottom_interface_layers: 0,
                top_gap: 0.0,
                bottom_gap: 0.0,
                threshold: all,
                ..of_other
            },
        ),
        ("supports, touching", plain, SupportParams { top_gap: 0.0, threshold: all, ..of_plain }),
        (
            "supports, touching with layers of the model",
            other,
            SupportParams { has_own_heights: false, top_gap: 0.0, threshold: all, ..of_other },
        ),
        ("supports, touching below", plain, SupportParams { bottom_gap: 0.0, threshold: all, ..of_plain }),
        (
            "supports, without bridges",
            plain,
            SupportParams { leaves_out_bridges: true, threshold: Threshold::Angle(50.0), ..of_plain },
        ),
        (
            "supports, thick bridges",
            thick,
            SupportParams { threshold: Threshold::Angle(60.0), least_height: 0.07, most_height: 0.24, ..of_thick },
        ),
        (
            "supports, without thick bridges",
            thick,
            SupportParams { leaves_out_bridges: true, has_own_heights: false, threshold: all, ..of_thick },
        ),
        (
            "supports, small ones too",
            plain,
            SupportParams {
                leaves_out_small: false,
                threshold: Threshold::Overlap(Length::Millimetres(0.0)),
                ..of_plain
            },
        ),
        (
            "supports, wider",
            other,
            SupportParams { expansion: 0.7, side_gap: 0.8, line_gap: 0.3, threshold: all, ..of_other },
        ),
        ("supports, enforced", plain, SupportParams { finds_overhangs: false, enforced_layers: 40, ..of_plain }),
        (
            "supports, enforced on bed",
            other,
            SupportParams { enforced_layers: 25, is_on_bed_only: true, least_height: 0.12, ..of_other },
        ),
        (
            "supports, overlap",
            other,
            SupportParams {
                threshold: Threshold::Overlap(Length::Millimetres(0.3)),
                top_gap: 0.11,
                bottom_gap: 0.37,
                least_height: 0.12,
                most_height: 0.3,
                angle: 45.0,
                ..of_other
            },
        ),
        (
            "supports, a wall and crossed lines",
            plain,
            SupportParams {
                has_wall: true,
                is_crossed: true,
                threshold: all,
                interface_pattern: InterfacePattern::Grid,
                first_layer_density: 60.0,
                brim: Some(BrimRoom { is_outside: true, is_inside: false, gap: 0.1 }),
                ..of_plain
            },
        ),
        (
            "supports, interlaced and crossed",
            other,
            SupportParams {
                is_crossed: true,
                threshold: all,
                interface_pattern: InterfacePattern::Interlaced,
                top_interface_gap: 0.0,
                bottom_interface_gap: 0.2,
                bottom_interface_layers: 1,
                angle: 20.0,
                line_gap: 1.0,
                first_layer_expansion: 0.0,
                first_layer_gap: 1.0,
                brim: Some(BrimRoom { is_outside: true, is_inside: true, gap: 0.3 }),
                ..of_other
            },
        ),
        (
            "supports, concentric",
            plain,
            SupportParams {
                style: snug,
                threshold: all,
                interface_pattern: InterfacePattern::Concentric,
                top_interface_layers: 5,
                bottom_interface_layers: 0,
                top_interface_gap: 0.3,
                first_layer_expansion: 7.0,
                brim: Some(BrimRoom { is_outside: false, is_inside: true, gap: 0.2 }),
                ..of_plain
            },
        ),
        (
            "supports, dense only below",
            other,
            SupportParams {
                threshold: all,
                interface_pattern: InterfacePattern::Rectilinear,
                top_interface_layers: 0,
                bottom_interface_layers: 4,
                bottom_interface_gap: 0.0,
                line_gap: 0.0,
                brim: Some(BrimRoom { is_outside: false, is_inside: false, gap: 0.1 }),
                ..of_other
            },
        ),
        (
            "supports, snug and dense",
            thick,
            SupportParams {
                style: snug,
                threshold: all,
                interface_pattern: InterfacePattern::Rectilinear,
                top_interface_gap: 0.0,
                bottom_interface_gap: 1.0,
                bottom_interface_layers: 2,
                ..of_thick
            },
        ),
        ("supports, trees, usual", plain, SupportParams { tree: Some(tree), ..of_plain }),
        (
            "supports, trees, all",
            other,
            SupportParams { tree: Some(tree), threshold: all, top_interface_layers: 2, ..of_other },
        ),
        (
            "supports, trees on bed",
            plain,
            SupportParams {
                tree: Some(TreeParams { walls: 2, branch_diameter: 5.0, tip_density: 60.0, ..tree }),
                threshold: all,
                is_on_bed_only: true,
                ..of_plain
            },
        ),
        (
            "supports, trees without dense layers",
            other,
            SupportParams {
                tree: Some(TreeParams { walls: 1, angle: 60.0, slow_angle: 50.0, ..tree }),
                threshold: Threshold::Overlap(Length::Percent(50.0)),
                top_interface_layers: 0,
                bottom_interface_layers: 0,
                ..of_other
            },
        ),
        (
            "supports, trees that touch",
            plain,
            SupportParams {
                tree: Some(TreeParams { diameter_angle: 15.0, tip_diameter: 1.5, is_only_far: true, ..tree }),
                threshold: all,
                top_gap: 0.0,
                bottom_gap: 0.0,
                side_gap: 0.8,
                bottom_interface_layers: 1,
                ..of_plain
            },
        ),
        (
            "supports, filled trees",
            other,
            SupportParams {
                tree: Some(TreeParams { is_filled: true, branch_distance: 3.0, longest_bridge: 3.0, ..tree }),
                threshold: all,
                has_wall: true,
                top_gap: 0.3,
                bottom_gap: 0.5,
                top_interface_layers: 1,
                bottom_interface_layers: 0,
                leaves_out_bridges: true,
                leaves_out_small: false,
                interface_pattern: InterfacePattern::Rectilinear,
                ..of_other
            },
        ),
        (
            "supports, trees, enforced",
            thick,
            SupportParams {
                tree: Some(tree),
                finds_overhangs: false,
                enforced_layers: 40,
                expansion: 0.5,
                brim: Some(BrimRoom { is_outside: true, is_inside: false, gap: 0.1 }),
                ..of_thick
            },
        ),
        (
            "supports, thick bridges without dense layers below",
            thick,
            SupportParams { threshold: all, bottom_interface_layers: 0, has_wall: true, ..of_thick },
        ),
    ];

    // Lines as wide as of a large nozzle.
    let wide =
        LineWidths { outer_wall: 0.7, inner_wall: 0.7, sparse: 0.7, solid: 0.7, top: 0.7, first_layer: Some(0.875) };

    let large = InfillParams { first_layer_height: 0.35, widths: wide, ..InfillParams::usual(0.7, 0.35) };
    let large = Print::new(large, WallParams::usual(0.7, 0.35).expect(EXPECT)).expect(EXPECT);
    let of_large = SupportParams { line_gap: 4.5, top_interface_gap: 0.9, ..supports_for(&large, 0.7, 0.875) };

    for (name, tree) in [("raft, wide lines", None), ("raft, wide lines, tree settings", Some(tree))] {
        let raft = RaftParams { layers: 6, first_layer_height: 0.35, gap: 0.25, expansion: 1.5, is_alone: true };
        let (print, params) = on_raft(large, SupportParams { tree, ..of_large }, raft);
        prints.push((name, print, params));
    }

    prints.append(&mut prints_on_rafts((plain, of_plain), (other, of_other), tree));
    prints.append(&mut prints_with_branches((plain, of_plain), (other, of_other), (thick, of_thick), tree));

    prints
}

/// The lines after the numbers that reference/slice_mesh.cpp reads.
pub fn support_lines(print: &Print, params: &SupportParams) -> String {
    let yes = |value: bool| u8::from(value).to_string();

    let (angle, overlap) = match params.threshold {
        Threshold::Angle(angle) => (angle, "50%".to_owned()),
        Threshold::Overlap(Length::Percent(percent)) => (0.0, format!("{percent}%")),
        Threshold::Overlap(Length::Millimetres(length)) => (0.0, length.to_string()),
    };

    let pattern = match params.interface_pattern {
        InterfacePattern::Auto => "auto",
        InterfacePattern::Rectilinear => "rectilinear",
        InterfacePattern::Interlaced => "rectilinear_interlaced",
        InterfacePattern::Grid => "grid",
        InterfacePattern::Concentric => "concentric",
    };

    let brim = match params.brim {
        None => "no_brim",
        Some(BrimRoom { is_outside: true, is_inside: true, .. }) => "outer_and_inner",
        Some(BrimRoom { is_outside: true, .. }) => "outer_only",
        Some(BrimRoom { is_inside: true, .. }) => "inner_only",
        Some(_) => "auto_brim",
    };

    let kind = match (params.tree.is_some(), params.finds_overhangs) {
        (false, true) => "normal(auto)",
        (false, false) => "normal(manual)",
        (true, true) => "tree(auto)",
        (true, false) => "tree(manual)",
    };

    let style = match params.style {
        _ if let Some(tree) = params.tree => match tree.kind {
            TreeKind::Organic => "organic",
            TreeKind::Slim => "tree_slim",
            TreeKind::Strong => "tree_strong",
            TreeKind::Hybrid => "tree_hybrid",
        },
        ShapeStyle::Snug => "snug",
        ShapeStyle::Grid => "grid",
    };

    let tree = params.tree.unwrap_or_default();

    let base_pattern = match params.tree {
        Some(tree) if !tree.is_filled && (tree.kind == TreeKind::Organic || tree.fills_wide_parts) => "default",
        Some(tree) if !tree.is_filled => "hollow",
        _ if params.is_crossed => "rectilinear-grid",
        _ => "rectilinear",
    };

    let walls = if params.tree.is_some() { tree.walls } else { u32::from(params.has_wall) };

    let raft = params.raft.unwrap_or(RaftParams {
        layers: 0,
        first_layer_height: 0.0,
        gap: 0.1,
        expansion: 1.5,
        is_alone: false,
    });

    let settings = [
        ("enable_support", yes(!raft.is_alone)),
        ("raft_layers", raft.layers.to_string()),
        ("raft_contact_distance", raft.gap.to_string()),
        ("raft_expansion", raft.expansion.to_string()),
        ("support_type", kind.to_owned()),
        ("support_style", style.to_owned()),
        ("support_base_pattern_spacing", params.line_gap.to_string()),
        ("support_angle", params.angle.to_string()),
        ("support_line_width", params.flow.width().to_string()),
        ("line_width", params.line_width.to_string()),
        ("support_threshold_angle", angle.to_string()),
        ("support_threshold_overlap", overlap),
        ("enforce_support_layers", params.enforced_layers.to_string()),
        ("support_on_build_plate_only", yes(params.is_on_bed_only)),
        ("bridge_no_support", yes(params.leaves_out_bridges)),
        ("support_remove_small_overhang", yes(params.leaves_out_small)),
        ("support_expansion", params.expansion.to_string()),
        ("support_top_z_distance", params.top_gap.to_string()),
        ("support_bottom_z_distance", params.bottom_gap.to_string()),
        ("support_object_xy_distance", params.side_gap.to_string()),
        ("support_interface_top_layers", params.top_interface_layers.to_string()),
        ("support_interface_bottom_layers", params.bottom_interface_layers.to_string()),
        ("independent_support_layer_height", yes(params.has_own_heights)),
        ("min_layer_height", params.least_height.to_string()),
        ("max_layer_height", params.most_height.to_string()),
        ("support_base_pattern", base_pattern.to_owned()),
        ("support_interface_pattern", pattern.to_owned()),
        ("support_interface_spacing", params.top_interface_gap.to_string()),
        ("support_bottom_interface_spacing", params.bottom_interface_gap.to_string()),
        ("tree_support_wall_count", walls.to_string()),
        ("tree_support_branch_angle_organic", tree.angle.to_string()),
        ("tree_support_branch_angle", tree.angle.to_string()),
        ("tree_support_branch_distance", tree.branch_distance.to_string()),
        ("tree_support_branch_diameter", tree.branch_diameter.to_string()),
        ("tree_support_auto_brim", yes(tree.brim_width.is_none())),
        ("tree_support_brim_width", tree.brim_width.unwrap_or_default().to_string()),
        ("tree_support_angle_slow", tree.slow_angle.to_string()),
        ("tree_support_branch_distance_organic", tree.branch_distance.to_string()),
        ("tree_support_branch_diameter_organic", tree.branch_diameter.to_string()),
        ("tree_support_branch_diameter_angle", tree.diameter_angle.to_string()),
        ("tree_support_tip_diameter", tree.tip_diameter.to_string()),
        ("tree_support_top_rate", format!("{}%", tree.tip_density)),
        ("max_bridge_length", tree.longest_bridge.to_string()),
        ("support_critical_regions_only", yes(tree.is_only_far)),
        ("min_feature_size", format!("{}%", tree.least_feature)),
        ("raft_first_layer_density", format!("{}%", params.first_layer_density)),
        ("raft_first_layer_expansion", params.first_layer_expansion.to_string()),
        ("support_object_first_layer_gap", params.first_layer_gap.to_string()),
        ("brim_type", brim.to_owned()),
        ("brim_width", yes(params.brim.is_some())),
        ("brim_object_gap", params.brim.map_or(0.0, |brim| brim.gap).to_string()),
        ("bridge_flow", print.infill.bridges.ratio.to_string()),
        ("bridge_line_width", print.infill.bridges.width.unwrap_or(0.0).to_string()),
    ];

    settings.iter().fold(String::new(), |mut lines, (name, value)| {
        let _ = writeln!(lines, "setting\t{name}\t{value}");

        lines
    })
}

/// Each layer of the supports is one, and they are all in one list.
pub fn named_supports(supports: SupportAreas) -> Layers {
    let named = |kind: &'static str| {
        move |layer: SupportLayer| {
            let [top, bottom, height] = [layer.top, layer.bottom, layer.height].map(f64::to_bits);
            let bridge = if layer.is_bridge { "/bridge" } else { "" };
            let heading = (format!("{kind}/{top:x}/{bottom:x}/{height:x}{bridge}"), Region::default());

            let of_kind = |kind: &'static str, polygons: Vec<Polygon>| {
                polygons.into_iter().map(move |polygon| (kind.to_owned(), Region::new(polygon, Vec::new())))
            };

            std::iter::once(heading)
                .chain(of_kind("area", layer.areas))
                .chain(of_kind("overhang", layer.overhangs))
                .collect()
        }
    };

    let top = supports.top_contacts.into_iter().map(named("top"));
    let bottom = supports.bottom_contacts.into_iter().map(named("bottom"));

    let dense = supports.dense.into_iter().map(named("dense"));

    let between = supports.between.into_iter().map(named("between"));
    let branches = supports.branches.into_iter().filter(|layer| !layer.areas.is_empty()).map(named_branches);

    top.chain(bottom).chain(dense).chain(between).chain(branches).collect()
}

fn named_branches(layer: BranchLayer) -> Vec<(String, Region)> {
    let [top, height] = [layer.top, layer.height].map(f64::to_bits);
    let mut named = vec![(format!("branches/{top:x}/{height:x}"), Region::default())];

    for BranchArea { part, region, interface, is_wide, has_extra_wall } in layer.areas {
        let part = match part {
            BranchPart::Base => "base",
            BranchPart::Roof => "roof",
            BranchPart::Floor => "floor",
            BranchPart::LowestRoof => "first-roof",
        };

        let name = format!("{part}/{interface}/{}{}", u8::from(is_wide), u8::from(has_extra_wall));
        named.push((name, region));
    }

    let outline = layer.outline.iter().flat_map(Region::polygons).cloned();
    named.extend(outline.map(|polygon| ("outline".to_owned(), Region::new(polygon, Vec::new()))));

    named
}

/// Each layer that is printed is one, with what it covers and each piece of a line.
pub fn named_lines(layers: Vec<PrintedSupport>) -> Layers {
    layers.into_iter().map(named_layer).collect()
}

fn named_layer(layer: PrintedSupport) -> Vec<(String, Region)> {
    let [top, height] = [layer.top, layer.height].map(f64::to_bits);
    let mut named = vec![(format!("printed/{top:x}/{height:x}"), Region::default())];

    for area in layer.areas {
        for polygon in area.polygons() {
            named.push(("covered".to_owned(), Region::new(polygon.clone(), Vec::new())));
        }
    }

    for part in layer.parts {
        if part.keeps_order {
            named.push(("in-order".to_owned(), Region::default()));
        }

        for line in part.lines {
            let role = if line.is_dense { "dense" } else { "base" };
            let role = if line.is_loop { format!("loop/{role}") } else { role.to_owned() };
            let count = line.pieces.len();

            for (index, piece) in line.pieces.into_iter().enumerate() {
                let [width, height, area] =
                    [piece.flow.width(), piece.flow.height(), piece.flow.area() as f32].map(|number| number.to_bits());

                let name = format!("{role}/{}/{count}/{width:x}/{height:x}/{area:x}", index + 1);
                named.push((name, Region::new(Polygon { points: piece.path }, Vec::new())));
            }
        }

        if part.keeps_order {
            named.push(("end".to_owned(), Region::default()));
        }
    }

    named
}
