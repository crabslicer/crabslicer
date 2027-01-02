// SPDX-License-Identifier: AGPL-3.0-only

//! What each model is tried with: ordinary layers, planes exactly on its flat faces, turned, and broken.

use std::ops::Range;

use crabslicer_gcode::{Ear, GcodeParams, SeamPosition};
use crabslicer_geometry::Point;
use crabslicer_mesh::{Transform, TriangleMesh};
use crabslicer_slicing::{
    ExpansionDirection, ExpansionLines, RegionParams, SliceParams, SlicingMode, SurfaceParams, TopExpansion,
};
use crabslicer_supports::SupportParams;
use crabslicer_toolpaths::{
    Flow, Flows, InfillParams, Length, LineWidths, OverhangReversal, Pattern, VariableWidth, WallDirection, WallParams,
    WallSequence,
};

use crate::asked::{Asked, AskedSeams, Asks};
use crate::gcode::{printed, printed_with_supports};
use crate::infill::Print;
use crate::supports::{Place, Supported, asked_prints, bed_around, size_around, supported_prints};

pub struct Case {
    pub name: &'static str,
    pub mesh: TriangleMesh,
    pub stage: Stage,
    pub params: RegionParams,
    pub heights: Vec<f32>,
}

/// Some of the model's layers, as an object of its own, and where its copies are.
#[derive(Clone)]
pub struct Part {
    pub layers: Range<usize>,
    pub copies: Vec<Point>,

    /// Where its brim is, if that is painted.
    pub ears: Vec<Ear>,
}

impl Part {
    /// All of a model, where it is.
    pub fn whole(layers: usize) -> Vec<Self> {
        vec![Self { layers: 0..layers, copies: vec![Point::default()], ears: Vec::new() }]
    }

    /// Objects of several heights with copies all around, two of which are as far from the corner of the bed.
    pub fn several(layers: usize) -> Vec<Self> {
        let copies = |places: &[(i64, i64)]| places.iter().map(|&(x, y)| Point::new(x * 1_000, y * 1_000)).collect();

        let parts = [
            (0..layers, copies(&[(0, 0), (70_123, -40_000), (-40_000, 70_123)])),
            (layers / 3..layers, copies(&[(-65_500, -60_001)])),
            (0..layers.div_ceil(2), copies(&[(60_000, 60_000), (-130_000, 5_000)])),
        ];

        parts.into_iter().map(|(layers, copies)| Self { layers, copies, ears: Vec::new() }).collect()
    }

    /// With ears at corners all over a model. Those at higher ones may be inside it, or touch nothing.
    fn with_ears(self, mesh: &TriangleMesh, params: &RegionParams) -> Self {
        const RADII: [f32; 5] = [5.0, 2.5, 8.123_457, 0.3, 0.0];
        const COUNT: usize = 9;

        let Transform([across, deep, _]) = params.slice.transform;
        let step = mesh.vertices.len().div_ceil(COUNT).max(1);

        let ears = mesh.vertices.iter().step_by(step).zip(RADII.into_iter().cycle()).map(|(&[x, y, z], radius)| {
            let at =
                [across, deep].map(|[a, b, c, d]| (a * f64::from(x) + b * f64::from(y) + c * f64::from(z) + d) as f32);

            Ear { at, radius }
        });

        Self { ears: ears.collect(), ..self }
    }
}

/// Everything about a print but the model.
#[derive(Clone)]
pub struct Job {
    pub print: Print,
    pub gcode: GcodeParams,
    pub supports: Option<SupportParams>,
    pub parts: Vec<Part>,

    /// Of each of them.
    pub seams: AskedSeams,
}

#[derive(Clone)]
pub enum Stage {
    Contours,
    Regions,
    Surfaces(SurfaceParams),
    Walls(Box<WallParams>),
    Areas(Box<Print>),

    /// Areas, and the lines in them.
    Fills(Box<Print>),
    Gcode(Box<Job>),
    Supports(Box<Supported>),
}

pub fn cases_for(mesh: &TriangleMesh) -> Vec<Case> {
    use SeamPosition::{Aligned, AlignedBack, Back, Nearest, Random};

    const SEAM_POSITIONS: [SeamPosition; 5] = [Back, Nearest, Aligned, Random, AlignedBack];

    let upright = Transform::IDENTITY;
    let layers = layer_heights(mesh, &upright);
    let on_vertices = vertex_heights(mesh);

    // Neither a right angle nor a round number, moved off the origin.
    let turned = turned(0.7, 0.4, [12.5, -7.25, 3.0]);
    let turned_layers = layer_heights(mesh, &turned);

    use SlicingMode::*;

    let with_mode = |transform, mode| RegionParams {
        slice: SliceParams { mode, transform, ..SliceParams::default() },
        ..RegionParams::default()
    };

    let case = |name, mesh: TriangleMesh, transform, mode, heights: &Vec<f32>| Case {
        name,
        mesh,
        stage: Stage::Contours,
        params: with_mode(transform, mode),
        heights: heights.clone(),
    };

    let region_case = |name, mesh: TriangleMesh, params, heights: &Vec<f32>| Case {
        name,
        mesh,
        stage: Stage::Regions,
        params,
        heights: heights.clone(),
    };

    let surface_case = |name, mesh: TriangleMesh, params, surfaces, heights: &Vec<f32>| Case {
        name,
        mesh,
        stage: Stage::Surfaces(surfaces),
        params,
        heights: heights.clone(),
    };

    let plain = with_mode(upright, Regular);
    // What OrcaSlicer closes gaps by unless told otherwise.
    let closing = RegionParams { closing_radius: 0.049, ..plain };
    let turned_closing = RegionParams { closing_radius: 0.049, ..with_mode(turned, Regular) };

    let usual = SurfaceParams::default();
    let thin = SurfaceParams { outer_wall_width: 0.1, inner_wall_width: 0.12, walls: 1, ..usual };
    let second_bridge = SurfaceParams { has_second_bridge_layer: true, ..usual };
    let supported = SurfaceParams { is_fully_supported: true, ..second_bridge };

    let grown = |distance, margin, direction, has_one_wall| {
        let lines = ExpansionLines { wall_spacing: 0.407, top_width: 0.42 };
        let expansion = TopExpansion { distance, margin, direction, has_one_wall, lines, first_layer_lines: lines };

        SurfaceParams { top_expansion: Some(expansion), ..second_bridge }
    };

    let vase = |layers| SurfaceParams { vase_bottom_layers: Some(layers), ..usual };

    let wall_case = |name, mesh: TriangleMesh, params, walls, heights: &Vec<f32>| Case {
        name,
        mesh,
        stage: Stage::Walls(Box::new(walls)),
        params,
        heights: heights.clone(),
    };

    let walls = wall_params();

    let mut cases = vec![
        case("contours", mesh.clone(), upright, Regular, &layers),
        case("contours, on vertices", mesh.clone(), upright, Regular, &on_vertices),
        case("contours, single plane", mesh.clone(), upright, Regular, &vec![layers[layers.len() / 2]]),
        case("contours, turned", mesh.clone(), turned, Regular, &turned_layers),
        case("contours, positive", mesh.clone(), upright, Positive, &layers),
        case("contours, largest contour", mesh.clone(), upright, PositiveLargestContour, &layers),
        case("contours, missing triangles", without_some_triangles(mesh), upright, Regular, &layers),
        case("contours, flipped triangles", with_some_flipped(mesh), upright, Regular, &layers),
        case("contours, cracked", cracked(mesh), upright, Regular, &layers),
        case("contours, cracked and turned", cracked(mesh), turned, Regular, &turned_layers),
        region_case("regions", mesh.clone(), plain, &layers),
        region_case("regions, on vertices", mesh.clone(), closing, &on_vertices),
        region_case("regions, closing", mesh.clone(), closing, &layers),
        region_case("regions, turned", mesh.clone(), turned_closing, &turned_layers),
        region_case("regions, even-odd", mesh.clone(), with_mode(upright, EvenOdd), &layers),
        region_case("regions, positive", mesh.clone(), with_mode(upright, Positive), &layers),
        region_case("regions, largest", mesh.clone(), with_mode(upright, PositiveLargestContour), &layers),
        region_case("regions, grown", mesh.clone(), RegionParams { extra_offset: 0.3, ..closing }, &layers),
        region_case("regions, shrunk", mesh.clone(), RegionParams { extra_offset: -0.3, ..closing }, &layers),
        region_case("regions, simplified", mesh.clone(), RegionParams { resolution: 0.05, ..closing }, &layers),
        region_case("regions, overlapping", overlapping(mesh), plain, &layers),
        region_case("regions, overlapping, even-odd", overlapping(mesh), with_mode(upright, EvenOdd), &layers),
        region_case("regions, missing triangles", without_some_triangles(mesh), closing, &layers),
        region_case("regions, flipped triangles", with_some_flipped(mesh), closing, &layers),
        region_case("regions, cracked and turned", cracked(mesh), turned_closing, &turned_layers),
        surface_case("surfaces", mesh.clone(), closing, usual, &layers),
        surface_case("surfaces, on vertices", mesh.clone(), closing, usual, &on_vertices),
        surface_case("surfaces, turned", mesh.clone(), turned_closing, usual, &turned_layers),
        surface_case("surfaces, single layer", mesh.clone(), closing, usual, &vec![layers[layers.len() / 2]]),
        surface_case("surfaces, thin walls", mesh.clone(), closing, thin, &layers),
        surface_case("surfaces, second bridge", mesh.clone(), closing, second_bridge, &layers),
        surface_case(
            "surfaces, second thin bridge",
            mesh.clone(),
            turned_closing,
            SurfaceParams { has_second_bridge_layer: true, ..thin },
            &turned_layers,
        ),
        surface_case("surfaces, supported", mesh.clone(), closing, supported, &layers),
        surface_case(
            "surfaces, grown tops",
            mesh.clone(),
            closing,
            grown(2.0, 0.0, ExpansionDirection::Both, false),
            &layers,
        ),
        surface_case(
            "surfaces, tops grown inwards",
            mesh.clone(),
            closing,
            grown(10.0, 0.3, ExpansionDirection::Inward, true),
            &layers,
        ),
        surface_case(
            "surfaces, tops grown outwards",
            mesh.clone(),
            turned_closing,
            grown(3.0, 0.1, ExpansionDirection::Outward, true),
            &turned_layers,
        ),
        surface_case("surfaces, vase", mesh.clone(), closing, vase(3), &layers),
        surface_case("surfaces, vase of one layer", mesh.clone(), closing, vase(1), &layers),
        surface_case("surfaces, vase without a bottom", mesh.clone(), closing, vase(0), &layers),
        surface_case("surfaces, missing triangles", without_some_triangles(mesh), closing, second_bridge, &layers),
        surface_case("surfaces, cracked and turned", cracked(mesh), turned_closing, second_bridge, &turned_layers),
        wall_case("walls, on vertices", mesh.clone(), closing, walls[0].1, &on_vertices),
        wall_case("walls, missing triangles", without_some_triangles(mesh), closing, walls[0].1, &layers),
        wall_case("walls, cracked and turned", cracked(mesh), turned_closing, walls[1].1, &turned_layers),
    ];

    for (index, (name, walls)) in walls.into_iter().enumerate() {
        // Every other one turned, which has overhangs everywhere.
        let (params, heights) = if index % 2 == 0 { (closing, &layers) } else { (turned_closing, &turned_layers) };
        cases.push(wall_case(name, mesh.clone(), params, walls, heights));
    }

    let found = supported_prints().into_iter().map(|case| (case, Asks::default()));

    for (index, ((name, print, supports), asks)) in found.chain(asked_prints()).enumerate() {
        let (params, heights) = if index % 2 == 0 { (closing, &layers) } else { (turned_closing, &turned_layers) };
        let bed = bed_around(mesh, &params, if index % 3 == 0 { 0 } else { 30 });
        let stage = Stage::Supports(Box::new(Supported {
            print,
            params: supports,
            place: Place { bed, size: size_around(mesh, &params) },
            asked: Asked::new(mesh, asks),
        }));

        cases.push(Case { name, mesh: mesh.clone(), stage, params, heights: heights.clone() });
    }

    for variable_width in [None, Some(VariableWidth::default())] {
        let named = |name: &'static str| -> &'static str {
            if variable_width.is_some() { format!("arachne, {name}").leak() } else { name }
        };

        for (index, (name, print)) in prints(variable_width).into_iter().enumerate() {
            let (params, heights) = if index % 2 == 0 { (closing, &layers) } else { (turned_closing, &turned_layers) };
            let areas = Stage::Areas(Box::new(print));
            cases.push(Case { name: named(name), mesh: mesh.clone(), stage: areas, params, heights: heights.clone() });
        }

        for (index, (name, print)) in filled_prints(variable_width).into_iter().enumerate() {
            let (params, heights) = if index % 2 == 0 { (closing, &layers) } else { (turned_closing, &turned_layers) };
            let fills = Stage::Fills(Box::new(print));
            cases.push(Case { name: named(name), mesh: mesh.clone(), stage: fills, params, heights: heights.clone() });
        }

        let without = printed(variable_width).into_iter().map(|(name, print, gcode)| (name, print, gcode, None));
        let with = printed_with_supports(variable_width).into_iter();
        let with = with.map(|(name, print, gcode, supports)| (name, print, gcode, Some(supports)));

        for (index, (name, print, gcode, supports)) in without.chain(with).enumerate() {
            let (params, heights) = if index % 2 == 0 { (closing, &layers) } else { (turned_closing, &turned_layers) };

            for (name, parts) in [
                (name, Part::whole(heights.len())),
                (format!("{name}, several objects").leak(), Part::several(heights.len())),
            ] {
                let parts = parts.into_iter().map(|part| part.with_ears(mesh, &params)).collect();
                let seams = AskedSeams::default();
                let seam_position = SEAM_POSITIONS[index % SEAM_POSITIONS.len()];
                let gcode = GcodeParams { seam_position, ..gcode.clone() };
                let gcode = Stage::Gcode(Box::new(Job { print, gcode, supports, parts, seams }));

                cases.push(Case {
                    name: named(name),
                    mesh: mesh.clone(),
                    stage: gcode,
                    params,
                    heights: heights.clone(),
                });
            }
        }
    }

    cases
}

/// Settings that between them reach every part of the infill.
fn prints(variable_width: Option<VariableWidth>) -> Vec<(&'static str, Print)> {
    let expect = "these widths are usable";
    let walls = WallParams { variable_width, ..WallParams::usual(0.4, 0.2).expect(expect) };
    let print = |infill| Print::new(infill, walls).expect(expect);

    let one_wall = |infill, least_width| {
        let one_wall_on_top = Some(Length::Percent(least_width));

        Print::new(infill, WallParams { one_wall_on_top, ..walls }).expect(expect)
    };

    let usual = InfillParams::usual(0.4, 0.2);

    let widths =
        LineWidths { outer_wall: 0.42, inner_wall: 0.45, sparse: 0.5, solid: 0.42, top: 0.4, first_layer: Some(0.6) };

    let uneven = InfillParams { first_layer_height: 0.3, layer_height: 0.16, widths, ..usual };

    vec![
        ("infill", print(usual)),
        ("infill, uneven", print(uneven)),
        ("infill, grid", print(InfillParams { sparse_pattern: Pattern::Grid, sparse_density: 15.0, ..uneven })),
        ("infill, thick bridges", print(InfillParams { has_thick_bridges: true, walls: 1, ..uneven })),
        (
            "infill, thin shells",
            print(InfillParams {
                top_layers: 1,
                bottom_layers: 1,
                top_thickness: 0.0,
                least_sparse_area: 0.0,
                ..usual
            }),
        ),
        ("infill, no shells", print(InfillParams { top_layers: 0, bottom_layers: 0, ..usual })),
        ("infill, thick shells", print(InfillParams { top_thickness: 2.0, bottom_thickness: 1.5, walls: 3, ..usual })),
        ("infill, no walls", print(InfillParams { walls: 0, ..uneven })),
        ("infill, full", print(InfillParams { sparse_density: 100.0, ..usual })),
        ("infill, none", print(InfillParams { sparse_density: 0.0, ..uneven })),
        ("infill, vase", print(InfillParams { is_vase: true, sparse_density: 0.0, walls: 1, ..usual })),
        ("infill, grown tops", print(uneven).expanded(2.0, 0.0, ExpansionDirection::Both)),
        ("infill, grown tops with one wall", one_wall(uneven, 300.0).expanded(10.0, 0.2, ExpansionDirection::Inward)),
        (
            "infill, grown narrow tops with one wall",
            one_wall(InfillParams { walls: 3, ..usual }, 0.0).expanded(2.0, 0.0, ExpansionDirection::Outward),
        ),
    ]
}

/// Settings that between them draw every pattern, closely and widely spaced, joined and not.
fn filled_prints(variable_width: Option<VariableWidth>) -> Vec<(&'static str, Print)> {
    let expect = "these widths are usable";
    let walls = WallParams { variable_width, ..WallParams::usual(0.4, 0.2).expect(expect) };
    let print = |infill| Print::new(infill, walls).expect(expect);

    let usual = InfillParams::usual(0.4, 0.2);

    let widths =
        LineWidths { outer_wall: 0.42, inner_wall: 0.45, sparse: 0.5, solid: 0.42, top: 0.4, first_layer: Some(0.6) };

    let uneven = InfillParams { first_layer_height: 0.3, layer_height: 0.16, widths, ..usual };

    let sparse =
        |sparse_pattern, sparse_density, params| print(InfillParams { sparse_pattern, sparse_density, ..params });

    let loose = InfillParams { anchor: Length::Millimetres(0.0), longest_anchor: Length::Millimetres(0.0), ..uneven };

    let half_joined =
        InfillParams { anchor: Length::Millimetres(0.0), longest_anchor: Length::Millimetres(2.0), ..usual };

    let joined = InfillParams {
        anchor: Length::Millimetres(1000.0),
        longest_anchor: Length::Millimetres(1000.0),
        walls: 1,
        ..usual
    };

    let short = InfillParams { anchor: Length::Percent(50.0), longest_anchor: Length::Millimetres(5.0), ..uneven };

    let shells = |pattern, params| InfillParams {
        top_pattern: pattern,
        bottom_pattern: pattern,
        solid_pattern: pattern,
        ..params
    };

    vec![
        ("fills", print(usual)),
        ("fills, uneven", print(uneven)),
        ("fills, rectilinear", sparse(Pattern::Rectilinear, 20.0, shells(Pattern::Rectilinear, usual))),
        ("fills, rectilinear, loose", sparse(Pattern::Rectilinear, 35.0, shells(Pattern::Rectilinear, loose))),
        ("fills, aligned", sparse(Pattern::AlignedRectilinear, 10.0, shells(Pattern::AlignedRectilinear, short))),
        ("fills, monotonic", sparse(Pattern::Monotonic, 25.0, shells(Pattern::Monotonic, joined))),
        ("fills, monotonic lines", sparse(Pattern::MonotonicLine, 25.0, shells(Pattern::MonotonicLine, short))),
        ("fills, grid", sparse(Pattern::Grid, 15.0, usual)),
        ("fills, grid, joined", sparse(Pattern::Grid, 40.0, joined)),
        ("fills, triangles", sparse(Pattern::Triangles, 15.0, half_joined)),
        ("fills, triangles, dense", sparse(Pattern::Triangles, 60.0, short)),
        ("fills, stars", sparse(Pattern::Stars, 15.0, usual)),
        ("fills, stars, loose", sparse(Pattern::Stars, 30.0, loose)),
        ("fills, cubic", sparse(Pattern::Cubic, 15.0, short)),
        ("fills, cubic, joined", sparse(Pattern::Cubic, 25.0, joined)),
        ("fills, cross hatch", sparse(Pattern::CrossHatch, 15.0, usual)),
        ("fills, cross hatch, dense", sparse(Pattern::CrossHatch, 45.0, short)),
        ("fills, cross hatch, loose", sparse(Pattern::CrossHatch, 28.0, loose)),
        (
            "fills, cross hatch, full",
            sparse(Pattern::CrossHatch, 99.95, InfillParams { sparse_direction: 0.0, ..usual }),
        ),
        ("fills, grid, dense", sparse(Pattern::Grid, 100.0, InfillParams { is_vase: true, ..half_joined })),
        (
            "fills, open shells",
            sparse(
                Pattern::Grid,
                10.0,
                InfillParams {
                    top_density: 60.0,
                    bottom_density: 40.0,
                    solid_direction: 10.0,
                    sparse_direction: 77.0,
                    ..uneven
                },
            ),
        ),
        (
            "fills, open bridges",
            sparse(
                Pattern::Rectilinear,
                15.0,
                InfillParams {
                    bridge_density: 70.0,
                    internal_bridge_density: 80.0,
                    has_thick_bridges: true,
                    ..shells(Pattern::Rectilinear, uneven)
                },
            ),
        ),
        (
            "fills, crowded bridges",
            sparse(
                Pattern::Cubic,
                15.0,
                InfillParams {
                    bridge_density: 125.0,
                    internal_bridge_density: 110.0,
                    ..shells(Pattern::Monotonic, uneven)
                },
            ),
        ),
        ("fills, no walls", sparse(Pattern::Cubic, 20.0, InfillParams { walls: 0, ..joined })),
    ]
}

/// Settings that between them reach every part of the wall generator.
/// Each with lines of one width, and with lines that vary.
fn wall_params() -> Vec<(&'static str, WallParams)> {
    let even = even_wall_params();

    let variable = even.iter().enumerate().map(|(index, &(name, params))| {
        let name: &str = name.replace("walls", "arachne").leak();

        // Some with settings of their own.
        let variable_width = match index % 4 {
            0 | 2 => VariableWidth::default(),
            1 => VariableWidth {
                transition_length: 60.0,
                transition_angle: 25.0,
                least_width: 60.0,
                least_feature: 10.0,
                spread: 3,
                ..VariableWidth::default()
            },
            _ => VariableWidth {
                transition_margin: 5.0,
                least_length: 2.0,
                first_layer_least_width: 50.0,
                resolution: 0.1,
                deviation: 0.01,
                spread: 2,
                ..VariableWidth::default()
            },
        };

        (name, WallParams { variable_width: Some(variable_width), ..params })
    });

    even.iter().copied().chain(variable).collect()
}

fn even_wall_params() -> Vec<(&'static str, WallParams)> {
    let expect = "these widths are usable";
    let line = |width| Flow::new(width, 0.2).expect(expect);
    let usual = WallParams { variable_width: None, ..WallParams::usual(0.4, 0.2).expect(expect) };

    let uneven = Flows {
        outer: line(0.42),
        inner: line(0.55),
        overhang: Flow::bridge(0.4).expect(expect),
        solid_infill: line(0.5),
    };

    let wide_first = Flows { outer: line(0.6), inner: line(0.65), ..uneven };
    let uneven = WallParams { flows: uneven, first_layer_flows: wide_first, walls: 3, ..usual };
    let reversal = |threshold, is_only_inside| Some(OverhangReversal { threshold, is_only_inside });
    let one_on_top = |width| WallParams { one_wall_on_top: Some(width), ..uneven };

    vec![
        ("walls", usual),
        ("walls, uneven", uneven),
        ("walls, outer first", WallParams { sequence: WallSequence::OuterInner, ..uneven }),
        ("walls, sandwich", WallParams { sequence: WallSequence::InnerOuterInner, walls: 4, ..usual }),
        ("walls, sandwich of three", WallParams { sequence: WallSequence::InnerOuterInner, walls: 3, ..uneven }),
        ("walls, clockwise", WallParams { direction: WallDirection::Clockwise, walls: 5, ..usual }),
        ("walls, not precise", WallParams { is_outer_wall_precise: false, ..uneven }),
        ("walls, no overhangs", WallParams { finds_overhangs: false, ..uneven }),
        ("walls, reversed", WallParams { overhang_reversal: reversal(Length::Percent(50.0), false), ..uneven }),
        ("walls, reversed far", WallParams { overhang_reversal: reversal(Length::Millimetres(0.6), true), ..uneven }),
        ("walls, all reversed", WallParams { overhang_reversal: reversal(Length::Percent(0.0), true), ..usual }),
        (
            "walls, reversed without overhangs",
            WallParams { finds_overhangs: false, overhang_reversal: reversal(Length::Percent(50.0), false), ..uneven },
        ),
        ("walls, one on top", one_on_top(Length::Percent(300.0))),
        ("walls, one on narrow tops", one_on_top(Length::Millimetres(0.1))),
        ("walls, one on grown top", WallParams { has_expanded_top: true, ..one_on_top(Length::Percent(300.0)) }),
        (
            "walls, one on narrow grown tops",
            WallParams { has_expanded_top: true, is_outer_wall_precise: false, ..one_on_top(Length::Millimetres(0.0)) },
        ),
        (
            "walls, one on grown top, sandwich without gaps",
            WallParams {
                has_expanded_top: true,
                finds_gaps: false,
                sequence: WallSequence::InnerOuterInner,
                walls: 5,
                ..one_on_top(Length::Percent(100.0))
            },
        ),
        ("walls, one on top without gaps", WallParams { finds_gaps: false, ..one_on_top(Length::Percent(100.0)) }),
        (
            "walls, one on first layer",
            WallParams {
                has_one_wall_on_first_layer: true,
                has_alternate_extra_wall: true,
                starts_outside_on_first_layer: true,
                ..uneven
            },
        ),
        ("walls, extra without infill", WallParams { has_alternate_extra_wall: true, infill_density: 0.0, ..usual }),
        ("walls, vase", WallParams { vase_bottom_layers: Some(2), walls: 1, has_alternate_extra_wall: true, ..usual }),
        ("walls, single", WallParams { walls: 1, infill_overlap: 80.0, starts_outside_on_first_layer: true, ..usual }),
        ("walls, none", WallParams { walls: 0, ..usual }),
        ("walls, many", WallParams { walls: 40, keeps_arcs: true, resolution: 0.05, ..usual }),
    ]
}

/// The middles of layers: 0.2 mm, or more for a tall model, so that a case stays quick.
fn layer_heights(mesh: &TriangleMesh, transform: &Transform) -> Vec<f32> {
    let row = transform.0[2];

    let heights =
        mesh.vertices.iter().map(|&[x, y, z]| row[0] * x as f64 + row[1] * y as f64 + row[2] * z as f64 + row[3]);

    let (low, high) = heights.fold((f64::MAX, f64::MIN), |(low, high), z| (low.min(z), high.max(z)));
    let step = ((high - low) / 300.0).max(0.2);
    let count = ((high - low) / step).ceil().max(1.0) as usize;

    (0..count).map(|layer| (low + (layer as f64 + 0.5) * step) as f32).collect()
}

/// Exactly the heights of vertices, where flat faces and corners meet the plane.
fn vertex_heights(mesh: &TriangleMesh) -> Vec<f32> {
    let mut heights: Vec<f32> = mesh.vertices.iter().map(|vertex| vertex[2]).collect();
    heights.sort_by(f32::total_cmp);
    heights.dedup();

    let step = heights.len().div_ceil(300);

    heights.into_iter().step_by(step).collect()
}

fn turned(about_z: f64, about_x: f64, [x, y, z]: [f64; 3]) -> Transform {
    let (sz, cz) = about_z.sin_cos();
    let (sx, cx) = about_x.sin_cos();

    Transform([[cz, -sz, 0.0, x], [cx * sz, cx * cz, -sx, y], [sx * sz, sx * cz, cx, z]])
}

fn without_some_triangles(mesh: &TriangleMesh) -> TriangleMesh {
    let kept = mesh.triangles.iter().enumerate().filter(|(index, _)| index % 7 != 3).map(|(_, triangle)| *triangle);

    TriangleMesh::new(mesh.vertices.clone(), kept.collect())
}

/// The model three times, moved a little each time: once along its own sides, and once along nothing.
fn overlapping(mesh: &TriangleMesh) -> TriangleMesh {
    let mut result = TriangleMesh::default();

    for [dx, dy] in [[0.0, 0.0], [1.0, 0.0], [0.37, 0.61]] {
        let first = result.vertices.len() as u32;
        result.vertices.extend(mesh.vertices.iter().map(|&[x, y, z]| [x + dx, y + dy, z]));
        result.triangles.extend(mesh.triangles.iter().map(|triangle| triangle.map(|vertex| vertex + first)));
    }

    result
}

fn with_some_flipped(mesh: &TriangleMesh) -> TriangleMesh {
    let mut broken = mesh.clone();
    broken.triangles.iter_mut().step_by(5).for_each(|triangle| triangle.swap(1, 2));

    broken
}

/// Triangles that share no vertices, each corner moved up to 0.05 mm: every contour must be mended across gaps. No two
/// gaps are equal. Between equals, OrcaSlicer's choice is up to the C++ library's sort and so has no right answer.
fn cracked(mesh: &TriangleMesh) -> TriangleMesh {
    let mut broken = TriangleMesh::default();
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;

    let mut shift = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;

        (state >> 40) as f32 / (1u64 << 24) as f32 * 0.05
    };

    for triangle in &mesh.triangles {
        let first = broken.vertices.len() as u32;

        for &vertex in triangle {
            let [x, y, z] = mesh.vertices[vertex as usize];
            broken.vertices.push([x + shift(), y + shift(), z + shift()]);
        }

        broken.triangles.push([first, first + 1, first + 2]);
    }

    broken
}
