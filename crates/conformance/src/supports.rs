// SPDX-License-Identifier: AGPL-3.0-only

//! Areas of supports in the form in which the reference prints them, and their settings as it reads them.

use std::fmt::Write;

use crabslicer_geometry::{Polygon, Region};
use crabslicer_supports::{
    BrimRoom, InterfacePattern, PrintedSupport, ShapeStyle, SupportAreas, SupportLayer, SupportParams, Threshold,
};
use crabslicer_toolpaths::{BridgeLines, Flow, InfillParams, Length, LineWidths, WallParams};

use crate::Layers;
use crate::infill::Print;

/// Settings that between them reach every part of the search for what needs support, and of the way down.
pub fn supported_prints() -> Vec<(&'static str, Print, SupportParams)> {
    let expect = "these widths are usable";
    let walls = WallParams::usual(0.4, 0.2).expect(expect);
    let usual = InfillParams::usual(0.4, 0.2);

    let widths =
        LineWidths { outer_wall: 0.42, inner_wall: 0.45, sparse: 0.5, solid: 0.42, top: 0.4, first_layer: Some(0.6) };

    let uneven = InfillParams { first_layer_height: 0.3, layer_height: 0.16, widths, ..usual };
    let print = |infill| Print::new(infill, walls).expect(expect);

    let first_layer_flow = |infill: &InfillParams, width: f64| {
        let width = infill.widths.first_layer.unwrap_or(width);

        Flow::new(width as f32, infill.first_layer_height as f32).expect(expect)
    };

    // What is the same for the supports as for the rest of the print.
    let for_print = |print: &Print, line_width: f64, width: f64| {
        let (infill, walls) = (&print.infill, &print.walls);

        SupportParams {
            flow: Flow::new(width as f32, infill.layer_height as f32).expect(expect),
            first_layer_flow: first_layer_flow(infill, width),
            layer_height: infill.layer_height,
            nozzle_diameter: infill.nozzle_diameter.into(),
            line_width,
            outer_wall: walls.flows.outer,
            inner_wall: walls.flows.inner,
            bridges: infill.bridges,
            has_thick_bridges: infill.has_thick_bridges,
            has_overhang_walls: walls.finds_overhangs,
            ..SupportParams::usual(0.4, 0.2).expect(expect)
        }
    };

    let plain = print(usual);
    let other = print(uneven);
    let bridges = BridgeLines { width: Some(0.38), ratio: 0.9 };
    let mut thick = print(InfillParams { has_thick_bridges: true, bridges, ..uneven });
    let thread = bridges.flow(0.4, thick.walls.flows.inner, true).expect(expect);
    thick.walls.flows.overhang = thread;
    thick.walls.first_layer_flows.overhang = thread;

    let of_plain = for_print(&plain, 0.45, 0.42);
    let of_other = for_print(&other, 0.42, 0.36);
    let of_thick = for_print(&thick, 0.42, 0.4);

    let snug = ShapeStyle::Snug;
    let all = Threshold::Angle(80.0);

    vec![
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
        (
            "supports, thick bridges without dense layers below",
            thick,
            SupportParams { threshold: all, bottom_interface_layers: 0, has_wall: true, ..of_thick },
        ),
    ]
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

    let settings = [
        ("enable_support", yes(true)),
        ("support_type", if params.finds_overhangs { "normal(auto)" } else { "normal(manual)" }.to_owned()),
        ("support_style", if params.style == ShapeStyle::Snug { "snug" } else { "grid" }.to_owned()),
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
        ("support_base_pattern", if params.is_crossed { "rectilinear-grid" } else { "rectilinear" }.to_owned()),
        ("support_interface_pattern", pattern.to_owned()),
        ("support_interface_spacing", params.top_interface_gap.to_string()),
        ("support_bottom_interface_spacing", params.bottom_interface_gap.to_string()),
        ("tree_support_wall_count", yes(params.has_wall)),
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

    top.chain(bottom).chain(supports.between.into_iter().map(named("between"))).collect()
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
