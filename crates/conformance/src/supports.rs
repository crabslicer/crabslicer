// SPDX-License-Identifier: AGPL-3.0-only

//! Areas of supports in the form in which the reference prints them, and their settings as it reads them.

use std::fmt::Write;

use crabslicer_geometry::{Bounds, Point, Polygon, Region};
use crabslicer_mesh::{Transform, TriangleMesh};
use crabslicer_slicing::RegionParams;
use crabslicer_supports::{
    BrimRoom, InterfacePattern, PrintedSupport, RaftParams, ShapeStyle, SupportAreas, SupportLayer, SupportParams,
    Threshold, TreeParams,
};
use crabslicer_toolpaths::{BridgeLines, Flow, InfillParams, Length, LineWidths, WallParams};

use crate::Layers;
use crate::infill::Print;

const EXPECT: &str = "these widths are usable";

/// A print with supports, on a bed in the coordinates of the model.
#[derive(Clone)]
pub struct Supported {
    pub print: Print,
    pub params: SupportParams,
    pub bed: Vec<Point>,
}

/// A bed of whole millimetres, which is this much wider on all sides than the model and the supports around it.
pub fn bed_around(mesh: &TriangleMesh, params: &RegionParams, more: i64) -> Vec<Point> {
    let Transform(rows) = params.slice.transform;

    let place = |vertex: &[f32; 3]| {
        let [x, y, z] = vertex.map(f64::from);
        let [x, y] = [rows[0], rows[1]].map(|[a, b, c, more]| a * x + b * y + c * z + more);

        Point::new(x.floor() as i64, y.floor() as i64)
    };

    let Bounds { min, max } = Bounds::of(mesh.vertices.iter().map(place)).unwrap_or_default().grown(more + 1);
    let corners = [(min.x, min.y), (max.x, min.y), (max.x, max.y), (min.x, max.y)];

    corners.map(|(x, y)| Point::new(x * 1_000_000, y * 1_000_000)).to_vec()
}

pub fn bed_line(bed: &[Point]) -> String {
    let corners: Vec<String> =
        bed.iter().map(|corner| format!("{}x{}", corner.x / 1_000_000, corner.y / 1_000_000)).collect();

    format!("setting\tprintable_area\t{}\n", corners.join(","))
}

/// What is the same for the supports as for the rest of the print.
pub fn supports_for(print: &Print, line_width: f64, width: f64) -> SupportParams {
    let (infill, walls) = (&print.infill, &print.walls);
    let first_layer_width = infill.widths.first_layer.unwrap_or(width);

    SupportParams {
        flow: Flow::new(width as f32, infill.layer_height as f32).expect(EXPECT),
        first_layer_flow: Flow::new(first_layer_width as f32, infill.first_layer_height as f32).expect(EXPECT),
        layer_height: infill.layer_height,
        nozzle_diameter: infill.nozzle_diameter.into(),
        line_width,
        outer_wall: walls.flows.outer,
        inner_wall: walls.flows.inner,
        bridges: infill.bridges,
        has_thick_bridges: infill.has_thick_bridges,
        has_overhang_walls: walls.finds_overhangs,
        ..SupportParams::usual(0.4, 0.2).expect(EXPECT)
    }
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

/// A name, and what is printed in which way.
type SupportCase = (&'static str, Print, SupportParams);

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

    prints
}

/// The lines after the numbers that reference/slice_mesh.cpp reads.
pub fn support_lines(params: &SupportParams) -> String {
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
        _ if params.tree.is_some() => "organic",
        ShapeStyle::Snug => "snug",
        ShapeStyle::Grid => "grid",
    };

    let tree = params.tree.unwrap_or_default();

    let base_pattern = match params.tree {
        Some(tree) if !tree.is_filled => "default",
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
        ("bridge_flow", params.bridges.ratio.to_string()),
        ("bridge_line_width", params.bridges.width.unwrap_or(0.0).to_string()),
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

    top.chain(bottom).chain(dense).chain(supports.between.into_iter().map(named("between"))).collect()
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
