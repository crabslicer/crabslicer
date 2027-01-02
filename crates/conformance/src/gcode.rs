// SPDX-License-Identifier: AGPL-3.0-only

//! G-code in the form in which the reference prints it, and its settings in the form in which it reads them.

use std::collections::BTreeMap;

use crabslicer_gcode::{
    Accelerations, AutoBrim, Brim, BrimEars, BrimKind, Cooling, Ear, Filament, Flavor, FlowRatios, Gcode, GcodeParams,
    LiftKind, ModelSurface, Object, OtherFlowRatios, OwnSettings, PrintedRegion, Retraction, SeamRequests, Skirt,
    Solid, SpeedShare, Speeds, Temperatures, starts_with_lines,
};
use crabslicer_geometry::{Point, Polygon, Region};
use crabslicer_mesh::TriangleMesh;
use crabslicer_profiles::Plan;
use crabslicer_slicing::{LayerHeights, SliceParams, find_surfaces};
use crabslicer_supports::{
    BrimRoom, InterfacePattern, Model, ModelRegion, PrintedSupport, RaftParams, Requests, ShapeStyle, SupportParams,
    Threshold, TreeKind, TreeParams, draw_supports, find_support_areas,
};
use crabslicer_toolpaths::{
    Infill, InfillParams, LayerWalls, Length, LineWidths, OverhangReversal, Pattern, VariableWidth, WallParams,
    WallSequence, find_fill_areas, make_infill, make_walls,
};

use crate::asked::AskedSeams;
use crate::cases::Part;
use crate::infill::{Print, infill_numbers};
use crate::supports::{Place, on_raft, own_width, support_lines, supports_for};
use crate::{Failure, Layers};

/// A part with its lines.
pub struct MadePart<'a> {
    layers: &'a [Vec<Region>],
    heights: LayerHeights,
    model_height: f64,
    copies: &'a [Point],
    walls: Vec<LayerWalls>,
    infill: Vec<Vec<Infill>>,
    supports: Vec<PrintedSupport>,
    ears: &'a [Ear],
    seams: Option<SeamRequests>,
    surface: Option<&'a ModelSurface>,

    /// If it has settings of its own.
    pub own: Option<&'a Plan>,
}

impl<'a> MadePart<'a> {
    /// Without a height, the model ends on top of its last layer.
    pub fn new(
        layers: &'a [Vec<Region>],
        heights: LayerHeights,
        model_height: Option<f64>,
        part: &'a Part,
        print: &Print,
        supports: Option<&SupportParams>,
        place: &Place,
    ) -> Result<Self, Failure> {
        let layers = &layers[part.layers.clone()];
        let never = || false;
        let surfaces = find_surfaces(layers, &print.surfaces, &never)?;
        let walls = make_walls(layers, &print.walls, &never)?;
        let areas = find_fill_areas(layers, &heights, &surfaces, &walls, &print.infill, &never)?;
        let infill = make_infill(&areas, &heights, &print.infill, &never)?;

        let Place { bed, size } = place;

        let region = ModelRegion {
            layers,
            surfaces: &surfaces,
            walls: &walls,
            areas: &areas,
            fills: &infill,
            lines: print.lines(),
        };

        let model =
            Model { heights: &heights, layers, regions: &[region], bed, size: *size, requests: &Requests::default() };

        let supports = match supports {
            Some(params) => draw_supports(&model, find_support_areas(&model, params, &never)?, params, &never)?,
            None => Vec::new(),
        };

        // Models are of single precision.
        let last = heights.tops().last().map_or(0.0, |&top| f64::from(top as f32));
        let model_height = model_height.unwrap_or(last);

        Ok(Self {
            layers,
            heights,
            model_height,
            copies: &part.copies,
            walls,
            infill,
            supports,
            ears: &part.ears,
            seams: None,
            surface: None,
            own: None,
        })
    }

    /// `params` are those that `mesh` was cut with. The surface is that of the model, if it is known.
    pub fn with_seams(
        mut self,
        asked: &AskedSeams,
        mesh: &TriangleMesh,
        params: &SliceParams,
        surface: Option<&'a ModelSurface>,
    ) -> Result<Self, Failure> {
        self.surface = surface;

        if !asked.is_empty() {
            self.seams = Some(asked.requests(mesh, &self.heights.middles(), params)?);
        }

        Ok(self)
    }

    pub fn region(&self) -> [PrintedRegion<'_>; 1] {
        [PrintedRegion::whole(&self.walls, &self.infill)]
    }

    /// `regions` is what [`Self::region`] gives.
    pub fn object<'b>(&'b self, regions: &'b [PrintedRegion<'b>]) -> Object<'b> {
        let solid = Solid {
            layers: self.layers,
            heights: &self.heights,
            model_height: self.model_height,
            has_lines_on_bed: starts_with_lines(&self.walls, &self.infill),
            copies: self.copies,
            supports: &self.supports,
            ears: self.ears,
            seams: self.seams.as_ref(),
            surface: self.surface,
            own: self.own.map(|plan| OwnSettings { print: &plan.infill, gcode: &plan.gcode }),
        };

        Object { solid, regions }
    }
}

/// What reference/gcode_text.cpp reads of the parts: for each the first layer, the one after the last, and the copies,
/// and then the ears of each.
pub fn part_lines(parts: &[Part]) -> String {
    let line = |part: &Part| {
        let copies: String = part.copies.iter().map(|copy| format!(" {} {}", copy.x, copy.y)).collect();

        format!("text\tobject\t{} {}{copies}\n", part.layers.start, part.layers.end)
    };

    let ears = |part: &Part| {
        let ears: String = part.ears.iter().map(|Ear { at: [x, y], radius }| format!("{x} {y} {radius} ")).collect();

        format!("text\tears\t{ears}\n")
    };

    parts.iter().map(line).chain(parts.iter().map(ears)).collect()
}

/// The settings of supports as the reference reads them, over its numbers.
pub fn lines_with_supports(print: &Print, params: &GcodeParams, supports: &SupportParams) -> String {
    let GcodeParams { speeds, cooling, flow, .. } = params;

    let small = match speeds.small_supports {
        SpeedShare::Absolute(speed) => speed.to_string(),
        SpeedShare::Percent(percent) => format!("{percent}%"),
    };

    let mut settings = vec![
        ("print_flow_ratio", flow.all.to_string()),
        ("support_speed", speeds.support.to_string()),
        ("support_interface_speed", speeds.support_interface.to_string()),
        ("small_support_perimeter_speed", small),
        ("small_support_perimeter_threshold", speeds.small_support_radius.to_string()),
        ("support_material_interface_fan_speed", cooling.support_interface_fan.map_or(-1, i64::from).to_string()),
    ];

    if flow.uses_others {
        let others = flow.others;
        settings.push(("set_other_flow_ratios", "1".to_owned()));

        settings.extend(
            [
                ("outer_wall_flow_ratio", others.outer_wall),
                ("inner_wall_flow_ratio", others.inner_wall),
                ("overhang_flow_ratio", others.overhang),
                ("sparse_infill_flow_ratio", others.sparse),
                ("internal_solid_infill_flow_ratio", others.solid),
                ("support_flow_ratio", others.support),
                ("support_interface_flow_ratio", others.support_interface),
                ("first_layer_flow_ratio", others.first_layer),
            ]
            .map(|(name, ratio)| (name, ratio.to_string())),
        );
    }

    // The numbers have the brim.
    let of_supports = support_lines(print, supports);
    let of_supports = of_supports.lines().filter(|line| !line.starts_with("setting\tbrim_")).map(str::to_owned);
    let others = settings.iter().map(|(name, value)| format!("setting\t{name}\t{value}"));

    of_supports.chain(others).map(|line| line + "\n").collect()
}

/// Each line of a part, in place of the regions of other stages.
fn lines(text: &str) -> Vec<(String, Region)> {
    /// OrcaSlicer leaves this in, but nothing reads it.
    const LEFT_OVER: &str = ";_SET_FAN_SPEED_CHANGING_LAYER";

    let lines = text.lines().filter(|&line| line != LEFT_OVER);

    lines.map(|line| (line.to_owned(), Region::default())).collect()
}

pub fn decode(text: &str) -> Layers {
    text.split("=== part ===\n").skip(1).map(lines).collect()
}

pub fn named_gcode(gcode: Gcode) -> Layers {
    [gcode.start].iter().chain(&gcode.layers).chain([&gcode.end]).map(|text| lines(text)).collect()
}

/// How PLA, PETG, TPU and PC hold on to the bed and shrink.
const MATERIALS: [(f64, f64); 4] = [(1.0, 200.0), (2.0, 100.0), (0.5, 1000.0), (1.0, 40.0)];

/// What reference/gcode_text.cpp reads.
pub fn gcode_numbers(print: &Print, params: &GcodeParams) -> Vec<f64> {
    let yes = |value: bool| f64::from(u8::from(value));
    let GcodeParams { speeds, accelerations, filament, retraction, cooling, skirt, temperatures, .. } = params;

    let mut numbers = infill_numbers(print);
    numbers.push(yes(params.flavor == Flavor::Marlin));
    numbers.extend([speeds.outer_wall, speeds.inner_wall, speeds.bridge, speeds.internal_bridge, speeds.sparse]);
    numbers.extend([speeds.solid, speeds.top, speeds.first_layer, speeds.first_layer_infill, speeds.travel]);
    numbers.extend([speeds.first_layer_travel, speeds.skirt, speeds.small_walls, speeds.small_wall_radius]);
    numbers.push(speeds.slow_layers.into());
    numbers.extend([accelerations.usual, accelerations.outer_wall, accelerations.inner_wall]);
    numbers.extend([accelerations.first_layer, accelerations.travel, accelerations.first_layer_travel]);
    numbers.extend([accelerations.bridge, accelerations.sparse, accelerations.solid, accelerations.top]);
    numbers.extend([filament.diameter, filament.flow_ratio, filament.max_volume]);
    numbers.extend([retraction.length, retraction.speed, retraction.return_speed, retraction.least_travel]);
    numbers.extend([yes(retraction.on_layer_change), retraction.before_wipe, yes(retraction.wipes)]);
    numbers.extend([retraction.wipe_length, yes(retraction.wipe_speed.is_none())]);
    numbers.push(retraction.wipe_speed.unwrap_or(1.0));
    numbers.push(retraction.lift);

    numbers.push(match retraction.lift_kind {
        LiftKind::Straight => 1.0,
        LiftKind::Slope => 2.0,
        LiftKind::Spiral => 3.0,
    });

    numbers.push(retraction.lift_slope);

    numbers.extend([
        cooling.fan_min,
        cooling.fan_max,
        cooling.layers_without_fan.into(),
        cooling.full_fan_layer.into(),
    ]);

    numbers.extend([cooling.fan_layer_time, cooling.overhang_fan.into()]);
    numbers.push(cooling.internal_bridge_fan.map_or(-1.0, f64::from));
    numbers.extend([yes(cooling.slows_down), cooling.least_layer_time, cooling.least_speed]);
    numbers.extend([cooling.keeps_outer_wall_speed, cooling.keeps_fan_on].map(yes));
    numbers.extend([skirt.loops.into(), skirt.distance, skirt.height.into(), skirt.start_angle, skirt.least_filament]);
    numbers.extend([params.seam_position as usize as f64, params.seam_gap]);
    numbers.extend([temperatures.first_layer_nozzle, temperatures.nozzle].map(f64::from));
    numbers.extend([temperatures.first_layer_bed, temperatures.bed].map(f64::from));
    numbers.extend([params.height_offset, params.position.x as f64, params.position.y as f64]);
    numbers.push(cooling.first_layer_fan.map_or(-1.0, f64::from));
    numbers.extend([yes(params.is_precise), retraction.after_wipe]);

    // Which of OrcaSlicer's choices it is.
    numbers.push(match cooling.overhang_overlap {
        None => 0.0,
        Some(overlap) if overlap >= 0.9 => 1.0,
        Some(overlap) if overlap >= 0.75 => 2.0,
        Some(overlap) if overlap >= 0.5 => 3.0,
        Some(overlap) if overlap >= 0.25 => 4.0,
        Some(_) => 5.0,
    });

    numbers.extend(speeds.overhangs.into_iter().flat_map(|speed| match speed {
        SpeedShare::Absolute(speed) => [speed, 0.0],
        SpeedShare::Percent(percent) => [percent, 1.0],
    }));

    numbers.push(params.bed.len() as f64);
    numbers.extend(params.bed.iter().flat_map(|corner| [corner.x, corner.y].map(|value| value as f64 * 1e-6)));

    let Brim { kind, width, gap, flow_ratio, resolution, .. } = params.brim;
    let usual_ears = BrimEars { widest_corner: 125.0, detail: 1.0, is_only_outside: false };

    let ears = match kind {
        BrimKind::Ears(ears) => ears,
        BrimKind::Painted { is_only_outside } => BrimEars { is_only_outside, ..usual_ears },
        _ => usual_ears,
    };

    numbers.push(match kind {
        BrimKind::Auto(_) => 0.0,
        BrimKind::Ears(_) => 1.0,
        BrimKind::Painted { .. } => 2.0,
        BrimKind::Outside => 3.0,
        BrimKind::Inside => 4.0,
        BrimKind::Both => 5.0,
        BrimKind::None => 6.0,
    });

    numbers.extend([width, gap, flow_ratio, ears.widest_corner, ears.detail, yes(ears.is_only_outside)]);
    numbers.extend([yes(params.brim.is_combined), resolution]);

    // The number of a material in the reference that has these, and the speed of supports, which is the fastest there.
    let (material, speed) = match kind {
        BrimKind::Auto(AutoBrim { adhesion, thermal_length, speed }) => {
            let is_same = |&(a, b): &(f64, f64)| a == adhesion && b == thermal_length;
            // For a profile, its name is in the settings that come after the numbers.
            let material = MATERIALS.iter().position(is_same).unwrap_or(0);

            (material, speed)
        }
        _ => (0, 0.0),
    };

    numbers.extend([material as f64, speed]);

    numbers
}

/// Settings that between them reach every part of the export.
pub fn printed(variable_width: Option<VariableWidth>) -> Vec<(&'static str, Print, GcodeParams)> {
    let expect = "these widths are usable";
    let walls = WallParams { variable_width, ..WallParams::usual(0.4, 0.2).expect(expect) };
    let print = |infill| Print::new(infill, walls).expect(expect);

    let usual = InfillParams::usual(0.4, 0.2);

    let widths =
        LineWidths { outer_wall: 0.42, inner_wall: 0.45, sparse: 0.5, solid: 0.42, top: 0.4, first_layer: Some(0.6) };

    let uneven = InfillParams { first_layer_height: 0.3, layer_height: 0.16, widths, ..usual };
    let grid = InfillParams { sparse_pattern: Pattern::Grid, sparse_density: 15.0, ..uneven };

    let zigzag = InfillParams {
        sparse_pattern: Pattern::Rectilinear,
        top_pattern: Pattern::Rectilinear,
        bottom_pattern: Pattern::Rectilinear,
        solid_pattern: Pattern::Rectilinear,
        ..usual
    };

    let plain = GcodeParams::usual(0.4);
    let on_bed = GcodeParams { position: Point::new(110_000_000, 105_123_457), ..plain.clone() };

    let modern = GcodeParams {
        flavor: Flavor::Marlin,
        speeds: Speeds {
            outer_wall: 120.0,
            inner_wall: 200.0,
            sparse: 270.0,
            solid: 250.0,
            top: 150.0,
            travel: 500.0,
            first_layer_travel: 250.0,
            small_walls: 0.0,
            small_wall_radius: 6.5,
            slow_layers: 6,
            ..plain.speeds
        },
        accelerations: Accelerations {
            usual: 10_000.0,
            outer_wall: 5_000.0,
            inner_wall: 0.0,
            first_layer_travel: 6_000.0,
            bridge: 1_000.0,
            sparse: 9_000.4,
            solid: 8_000.5,
            top: 2_000.0,
            ..plain.accelerations
        },
        filament: Filament { diameter: 1.75, flow_ratio: 0.98, max_volume: 21.0, pressure_advance: None },
        retraction: Retraction {
            wipes: true,
            before_wipe: 70.0,
            lift: 0.4,
            lift_kind: LiftKind::Spiral,
            return_speed: 45.0,
            least_travel: 1.0,
            on_layer_change: true,
            ..plain.retraction
        },
        temperatures: Temperatures { first_layer_nozzle: 220, nozzle: 215, first_layer_bed: 60, bed: 55, chamber: 0 },
        ..on_bed.clone()
    };

    let precise = GcodeParams {
        is_precise: true,
        retraction: Retraction { before_wipe: 30.0, after_wipe: 20.0, ..modern.retraction },
        ..modern.clone()
    };

    // Not much larger than some of the models, so that there is no room to circle next to the edge.
    let corners = [(95, 90), (125, 90), (125, 120), (95, 120)];
    let corners = corners.map(|(x, y)| Point::new(x * 1_000_000, y * 1_000_000));
    let little_room = GcodeParams { bed: corners.to_vec(), ..modern.clone() };

    let overhang_speeds =
        [SpeedShare::Percent(80.0), SpeedShare::Absolute(50.0), SpeedShare::Absolute(0.0), SpeedShare::Percent(15.0)];

    let with_retraction = |params: &GcodeParams, retraction| GcodeParams { retraction, ..params.clone() };
    let with_cooling = |params: &GcodeParams, cooling| GcodeParams { cooling, ..params.clone() };
    let with_skirt = |params: &GcodeParams, skirt| GcodeParams { skirt, ..params.clone() };

    let with_brim = |params: &GcodeParams, kind, width, gap| {
        let bed = Polygon::new(params.bed.clone());
        // What the reference has where the first layer has no width of its own.
        let line_width = Some(usual.widths.inner_wall);

        GcodeParams { brim: Brim { kind, width, gap, line_width, bed, ..plain.brim.clone() }, ..params.clone() }
    };

    let combined = |params: GcodeParams| GcodeParams { brim: Brim { is_combined: true, ..params.brim }, ..params };
    let ears = BrimEars { widest_corner: 125.0, detail: 1.0, is_only_outside: false };

    let painted = |is_only_outside| BrimKind::Painted { is_only_outside };

    let automatic = |material: usize, speed| {
        let (adhesion, thermal_length) = MATERIALS[material];

        BrimKind::Auto(AutoBrim { adhesion, thermal_length, speed })
    };

    let long_layers = Cooling { least_layer_time: 60.0, fan_layer_time: 300.0, ..plain.cooling };

    vec![
        ("gcode", print(usual), plain.clone()),
        ("gcode, on the bed", print(uneven), on_bed.clone()),
        ("gcode, modern", print(usual), modern.clone()),
        ("gcode, modern, turned", print(grid), modern.clone()),
        (
            "gcode, sloped lift",
            print(zigzag),
            with_retraction(&modern, Retraction { lift_kind: LiftKind::Slope, wipe_length: 2.0, ..modern.retraction }),
        ),
        (
            "gcode, straight lift",
            print(uneven),
            with_retraction(
                &on_bed,
                Retraction { lift: 0.6, lift_kind: LiftKind::Straight, on_layer_change: true, ..plain.retraction },
            ),
        ),
        (
            "gcode, slow wipe",
            print(grid),
            with_retraction(
                &modern,
                Retraction {
                    wipe_speed: Some(24.0),
                    before_wipe: 0.0,
                    wipe_length: 0.5,
                    lift: 0.0,
                    ..modern.retraction
                },
            ),
        ),
        (
            "gcode, no retraction",
            print(usual),
            with_retraction(&plain, Retraction { length: 0.0, lift: 0.2, wipes: true, ..plain.retraction }),
        ),
        ("gcode, slowed down", print(usual), with_cooling(&modern, long_layers)),
        (
            "gcode, slowed down but outside",
            print(uneven),
            with_cooling(
                &modern,
                Cooling {
                    keeps_outer_wall_speed: true,
                    keeps_fan_on: true,
                    full_fan_layer: 9,
                    overhang_fan: 80,
                    internal_bridge_fan: Some(45),
                    least_speed: 20.0,
                    least_layer_time: 25.0,
                    ..long_layers
                },
            ),
        ),
        (
            "gcode, not slowed down",
            print(zigzag),
            with_cooling(
                &plain,
                Cooling {
                    slows_down: false,
                    layers_without_fan: 3,
                    full_fan_layer: 5,
                    internal_bridge_fan: Some(0),
                    fan_max: 70.0,
                    overhang_fan: 60,
                    ..plain.cooling
                },
            ),
        ),
        (
            "gcode, skirts",
            print(uneven),
            with_skirt(
                &on_bed,
                Skirt { loops: 3, distance: 5.5, height: 4, start_angle: 20.0, least_filament: 60.0, ..plain.skirt },
            ),
        ),
        ("gcode, no skirt", print(usual), with_skirt(&plain, Skirt { loops: 0, ..plain.skirt })),
        (
            "gcode, own accelerations",
            print(grid),
            GcodeParams {
                accelerations: Accelerations { usual: 0.0, ..plain.accelerations },
                height_offset: -0.05,
                seam_gap: 0.0,
                speeds: Speeds {
                    sparse: 0.0,
                    inner_wall: 0.0,
                    small_walls: 17.0,
                    small_wall_radius: 20.0,
                    ..plain.speeds
                },
                ..plain.clone()
            },
        ),
        (
            "gcode, outer first",
            Print::new(
                InfillParams { walls: 4, has_thick_bridges: true, ..uneven },
                WallParams { sequence: WallSequence::OuterInner, ..walls },
            )
            .expect(expect),
            GcodeParams { flavor: Flavor::MarlinLegacy, height_offset: 0.12, seam_gap: 0.3, ..modern.clone() },
        ),
        (
            "gcode, reversed walls",
            Print::new(
                usual,
                WallParams {
                    overhang_reversal: Some(OverhangReversal {
                        threshold: Length::Percent(50.0),
                        is_only_inside: false,
                    }),
                    ..walls
                },
            )
            .expect(expect),
            on_bed.clone(),
        ),
        ("gcode, precise", print(grid), precise),
        ("gcode, little room", print(usual), little_room.clone()),
        (
            "gcode, overhangs cooled",
            print(usual),
            with_cooling(&modern, Cooling { overhang_overlap: Some(0.5), first_layer_fan: Some(30), ..plain.cooling }),
        ),
        (
            "gcode, overhangs cooled early",
            print(uneven),
            GcodeParams {
                speeds: Speeds { overhangs: overhang_speeds, ..modern.speeds },
                cooling: Cooling {
                    overhang_overlap: Some(0.9),
                    first_layer_fan: Some(20),
                    layers_without_fan: 0,
                    full_fan_layer: 7,
                    ..plain.cooling
                },
                ..modern.clone()
            },
        ),
        (
            "gcode, overhangs cooled late",
            print(grid),
            GcodeParams {
                speeds: Speeds { overhangs: overhang_speeds, ..plain.speeds },
                cooling: Cooling { overhang_overlap: Some(0.25), ..plain.cooling },
                ..plain.clone()
            },
        ),
        (
            "gcode, outer walls cooled",
            print(usual),
            with_cooling(&plain, Cooling { overhang_overlap: None, ..plain.cooling }),
        ),
        ("gcode, no walls", print(InfillParams { walls: 0, ..grid }), modern.clone()),
        ("gcode, single wall", print(InfillParams { walls: 1, ..usual }), modern.clone()),
        ("gcode, brim", print(usual), with_brim(&plain, BrimKind::Outside, 5.0, 0.0)),
        ("gcode, brim inside", print(uneven), with_brim(&modern, BrimKind::Inside, 3.0, 0.1)),
        ("gcode, brim on both sides", print(grid), combined(with_brim(&modern, BrimKind::Both, 12.0, 0.2))),
        ("gcode, large brim", print(usual), with_brim(&modern, BrimKind::Both, 30.0, 0.0)),
        ("gcode, large brim combined", print(usual), combined(with_brim(&modern, BrimKind::Outside, 30.0, 0.15))),
        ("gcode, brim, little room", print(usual), with_brim(&little_room, BrimKind::Both, 8.0, 0.1)),
        // Low models only need one at speeds that no printer has.
        ("gcode, automatic brim", print(usual), with_brim(&modern, automatic(0, 300.0), 0.0, 0.1)),
        ("gcode, automatic brim, PETG", print(uneven), combined(with_brim(&on_bed, automatic(1, 40_000.0), 0.0, 0.0))),
        ("gcode, automatic brim, TPU", print(grid), with_brim(&modern, automatic(2, 400_000.0), 5.0, 0.0)),
        ("gcode, automatic brim, PC", print(zigzag), combined(with_brim(&plain, automatic(3, 60_000.0), 0.0, 0.1))),
        ("gcode, brim ears", print(usual), with_brim(&modern, BrimKind::Ears(ears), 5.0, 0.0)),
        (
            "gcode, many brim ears outside",
            print(uneven),
            with_brim(
                &modern,
                BrimKind::Ears(BrimEars { widest_corner: 180.0, detail: 0.0, is_only_outside: true }),
                8.0,
                0.1,
            ),
        ),
        (
            "gcode, sharp brim ears",
            print(grid),
            combined(with_brim(
                &modern,
                BrimKind::Ears(BrimEars { widest_corner: 91.0, detail: 2.0, ..ears }),
                10.0,
                0.05,
            )),
        ),
        (
            "gcode, brim without a skirt",
            print(usual),
            GcodeParams {
                brim: Brim { flow_ratio: 0.9, ..with_brim(&modern, BrimKind::Both, 4.0, 0.0).brim },
                ..with_skirt(&modern, Skirt { loops: 0, ..plain.skirt })
            },
        ),
        ("gcode, painted brim ears", print(usual), with_brim(&modern, painted(false), 5.0, 0.0)),
        ("gcode, painted brim ears outside", print(uneven), with_brim(&on_bed, painted(true), 0.0, 0.1)),
        ("gcode, painted brim ears combined", print(grid), combined(with_brim(&plain, painted(false), 0.0, 0.2))),
        ("gcode, painted brim ears, little room", print(usual), with_brim(&little_room, painted(false), 3.0, 0.05)),
    ]
}

/// Settings that between them reach every part of the export that supports have a say in.
pub fn printed_with_supports(
    variable_width: Option<VariableWidth>,
) -> Vec<(&'static str, Print, GcodeParams, SupportParams)> {
    let by_name: BTreeMap<_, _> =
        printed(variable_width).into_iter().map(|(name, print, params)| (name, (print, params))).collect();

    // What the reference has where the supports have a width of their own.
    let line_width = 0.44;
    let all = Threshold::Angle(80.0);

    let based_on = |name: &str| {
        let (print, mut params) = by_name[name].clone();
        params.skirt.width = Some(line_width);

        let has_brim = params.brim.kind != BrimKind::None;

        let (is_outside, is_inside) = match params.brim.kind {
            BrimKind::Outside => (true, false),
            BrimKind::Inside => (false, true),
            BrimKind::Both => (true, true),
            _ => (false, false),
        };

        let supports = SupportParams {
            threshold: all,
            brim: has_brim.then_some(BrimRoom { is_outside, is_inside, gap: params.brim.gap }),
            ..supports_for(&print, line_width, 0.38)
        };

        // What comes after them in the order of OrcaSlicer's settings.
        params.skirt.most_layer_height = supports.most_height.max(supports.layer_height);

        (print, params, supports)
    };

    let mut cases = Vec::new();

    let mut add = |name, (print, params, supports): (Print, GcodeParams, SupportParams)| {
        cases.push((name, print, params, supports));
    };

    add("gcode, supports", based_on("gcode"));

    let (print, mut params, supports) = based_on("gcode, modern, turned");
    params.speeds = Speeds { support: 150.0, support_interface: 70.0, ..params.speeds };
    params.cooling = Cooling { support_interface_fan: Some(90), fan_min: 20.0, ..params.cooling };
    add("gcode, supports, fast", (print, params, SupportParams { angle: 30.0, ..supports }));

    let (print, mut params, supports) = based_on("gcode, modern");
    params.skirt = Skirt { loops: 2, height: 10_000, most_layer_height: 0.2, ..params.skirt };
    let thin = SupportParams { most_height: 0.15, least_height: 0.05, has_wall: true, ..supports };
    add("gcode, supports, high skirt", (print, params, thin));

    let (print, mut params, supports) = based_on("gcode, straight lift");
    params.skirt = Skirt { loops: 1, height: 6, ..params.skirt };
    params.speeds = Speeds {
        small_supports: SpeedShare::Absolute(20.0),
        small_support_radius: 4.5,
        support: 90.0,
        support_interface: 45.0,
        ..params.speeds
    };

    let concentric = InterfacePattern::Concentric;

    add(
        "gcode, supports, small ones slower",
        (print, params, SupportParams { interface_pattern: concentric, style: ShapeStyle::Snug, ..supports }),
    );

    let (print, mut params, supports) = based_on("gcode, brim on both sides");
    params.speeds = Speeds { small_supports: SpeedShare::Percent(30.0), small_support_radius: 2.0, ..params.speeds };
    add("gcode, supports, brim", (print, params, SupportParams { first_layer_expansion: 0.0, ..supports }));

    let (print, params, supports) = based_on("gcode, brim");
    add("gcode, supports on the bed, brim", (print, params, SupportParams { is_on_bed_only: true, ..supports }));

    let (print, params, supports) = based_on("gcode, brim ears");
    add("gcode, supports, brim ears", (print, params, SupportParams { is_crossed: true, ..supports }));

    let (print, params, supports) = based_on("gcode, painted brim ears outside");
    add("gcode, supports, painted brim ears", (print, params, supports));

    let (print, mut params, supports) = based_on("gcode, brim without a skirt");
    params.is_precise = true;
    add("gcode, supports, precise", (print, params, SupportParams { style: ShapeStyle::Snug, ..supports }));

    let (print, mut params, supports) = based_on("gcode, sloped lift");
    params.cooling = Cooling {
        least_layer_time: 60.0,
        fan_layer_time: 300.0,
        support_interface_fan: Some(0),
        first_layer_fan: Some(35),
        keeps_outer_wall_speed: true,
        ..params.cooling
    };

    add("gcode, supports, cooled", (print, params, supports));

    let (print, mut params, supports) = based_on("gcode, on the bed");
    params.flow = FlowRatios {
        all: 1.02,
        uses_others: true,
        others: OtherFlowRatios {
            outer_wall: 0.97,
            inner_wall: 1.01,
            overhang: 0.9,
            sparse: 1.1,
            solid: 0.95,
            support: 0.8,
            support_interface: 1.2,
            first_layer: 1.05,
        },
        ..params.flow
    };

    params.filament.max_volume = 4.0;
    params.cooling.support_interface_fan = Some(100);
    let of_model = SupportParams { has_own_heights: false, ..supports };
    add("gcode, supports, other amounts", (print, params, of_model));

    let (mut print, params, supports) = based_on("gcode, modern");
    print.surfaces.is_fully_supported = true;
    let touching = SupportParams { top_gap: 0.0, bottom_interface_layers: 1, top_interface_layers: 2, ..supports };
    add("gcode, supports, touching", (print, params, touching));

    let (print, mut params, supports) = based_on("gcode");
    params.skirt.loops = 0;
    let few = SupportParams { finds_overhangs: false, enforced_layers: 30, line_gap: 0.5, ..supports };
    add("gcode, supports, enforced", (print, params, few));

    // Trees stay on the bed, which needs room for most of the test models.
    let with_trees = |(print, mut params, supports): (Print, GcodeParams, SupportParams), tree: TreeParams| {
        let Point { x, y } = params.position;
        let [x, y] = [x, y].map(|middle| middle / 1_000_000);
        let corners = [(x - 300, y - 250), (x + 300, y - 250), (x + 300, y + 250), (x - 300, y + 250)];
        params.bed = corners.map(|(x, y)| Point::new(x * 1_000_000, y * 1_000_000)).to_vec();
        params.brim.bed = Polygon::new(params.bed.clone());

        params.has_tree_supports = true;
        let line_width = own_width(&supports);
        let resolution = params.brim.resolution;
        let tree = TreeParams { resolution, line_width, extra_wall_step: line_width / 2.0, ..tree };

        (print, params, SupportParams { tree: Some(tree), ..supports })
    };

    let tree = TreeParams::default();

    add("gcode, trees", with_trees(based_on("gcode"), tree));

    let (print, mut params, supports) = with_trees(based_on("gcode, modern, turned"), TreeParams { walls: 2, ..tree });
    params.speeds = Speeds { support: 150.0, support_interface: 70.0, ..params.speeds };
    params.cooling = Cooling { support_interface_fan: Some(90), fan_min: 20.0, ..params.cooling };
    params.skirt = Skirt { loops: 2, height: 10_000, most_layer_height: 0.2, ..params.skirt };
    add("gcode, trees, fast", (print, params, SupportParams { top_interface_layers: 0, ..supports }));

    let thick = TreeParams { walls: 1, branch_diameter: 4.0, tip_diameter: 1.2, longest_bridge: 0.0, ..tree };
    let (print, mut params, supports) = with_trees(based_on("gcode, brim on both sides"), thick);
    params.speeds = Speeds { small_supports: SpeedShare::Percent(30.0), small_support_radius: 2.0, ..params.speeds };
    add("gcode, trees, brim", (print, params, SupportParams { first_layer_expansion: 0.0, ..supports }));

    let filled = TreeParams { is_filled: true, branch_diameter: 6.0, ..tree };
    let (print, params, supports) = with_trees(based_on("gcode, straight lift"), filled);
    add("gcode, filled trees", (print, params, SupportParams { is_crossed: true, line_gap: 1.0, ..supports }));

    let (mut print, params, supports) =
        with_trees(based_on("gcode, on the bed"), TreeParams { longest_bridge: 0.0, ..tree });
    print.surfaces.is_fully_supported = true;
    add("gcode, trees, touching", (print, params, SupportParams { top_gap: 0.0, is_on_bed_only: true, ..supports }));

    // Those that are not organic.
    let usual = TreeParams { angle: 45.0, branch_distance: 5.0, branch_diameter: 5.0, ..tree };
    let slim = TreeParams { kind: TreeKind::Slim, ..usual };
    let strong = TreeParams { kind: TreeKind::Strong, ..usual };
    let hybrid = TreeParams { kind: TreeKind::Hybrid, ..usual };

    add("gcode, slim trees", with_trees(based_on("gcode"), slim));

    let (print, mut params, supports) = with_trees(based_on("gcode, modern, turned"), strong);
    params.speeds = Speeds { support: 150.0, support_interface: 70.0, ..params.speeds };
    params.cooling = Cooling { support_interface_fan: Some(90), fan_min: 20.0, ..params.cooling };
    params.skirt = Skirt { loops: 2, height: 10_000, most_layer_height: 0.2, ..params.skirt };
    add("gcode, strong trees, fast", (print, params, supports));

    let (print, params, supports) = with_trees(based_on("gcode, painted brim ears combined"), hybrid);
    add("gcode, hybrid trees, painted brim ears", (print, params, supports));

    let (print, mut params, supports) = with_trees(based_on("gcode, brim on both sides"), hybrid);
    params.speeds = Speeds { small_supports: SpeedShare::Percent(30.0), small_support_radius: 4.0, ..params.speeds };
    add("gcode, hybrid trees, brim", (print, params, supports));

    let filled = TreeParams { is_filled: true, walls: 1, ..slim };
    let (print, params, supports) = with_trees(based_on("gcode, straight lift"), filled);
    add("gcode, filled slim trees", (print, params, SupportParams { bottom_interface_layers: 2, ..supports }));

    // Only without bridges, all of the model is held up.
    let held = TreeParams { walls: 2, longest_bridge: 0.0, ..strong };
    let (mut print, params, supports) = with_trees(based_on("gcode, on the bed"), held);
    print.surfaces.is_fully_supported = true;
    let touching = SupportParams { top_gap: 0.0, is_on_bed_only: true, ..supports };
    add("gcode, strong trees, touching", (print, params, touching));

    // A raft is its own brim.
    let with_raft = |(print, mut params, supports): (Print, GcodeParams, SupportParams), raft: RaftParams| {
        let (print, supports) = on_raft(print, SupportParams { brim: None, ..supports }, raft);
        params.brim.kind = BrimKind::None;

        (print, params, supports)
    };

    let raft = RaftParams { layers: 3, first_layer_height: 0.2, gap: 0.1, expansion: 1.5, is_alone: false };
    let alone = RaftParams { is_alone: true, ..raft };

    add("gcode, raft", with_raft(based_on("gcode"), alone));

    let (print, mut params, supports) = with_raft(based_on("gcode, modern, turned"), RaftParams { layers: 2, ..raft });
    params.speeds = Speeds { slow_layers: 5, support: 150.0, support_interface: 70.0, ..params.speeds };
    params.cooling = Cooling { support_interface_fan: Some(90), fan_min: 20.0, ..params.cooling };
    add("gcode, raft, supports, fast", (print, params, supports));

    let (print, mut params, supports) = with_raft(based_on("gcode, modern"), RaftParams { layers: 5, ..alone });
    params.skirt = Skirt { loops: 2, height: 4, most_layer_height: 0.2, ..params.skirt };
    add("gcode, high raft, skirt", (print, params, supports));

    let (print, mut params, supports) = with_raft(based_on("gcode, sloped lift"), RaftParams { layers: 1, ..alone });
    params.speeds.slow_layers = 3;
    params.skirt.loops = 0;
    add("gcode, raft of one layer", (print, params, supports));

    let (print, mut params, supports) = with_raft(based_on("gcode, on the bed"), RaftParams { gap: 0.3, ..raft });
    params.speeds.slow_layers = 2;
    params.cooling.support_interface_fan = Some(100);

    let of_model = SupportParams { has_own_heights: false, ..supports };
    add("gcode, raft, supports, other heights", (print, params, of_model));

    let (print, params, supports) =
        with_raft(with_trees(based_on("gcode, brim"), tree), RaftParams { layers: 2, ..raft });

    add("gcode, raft, trees", (print, params, supports));

    let (print, params, supports) =
        with_raft(with_trees(based_on("gcode, brim"), hybrid), RaftParams { layers: 3, ..raft });

    add("gcode, raft, hybrid trees", (print, params, supports));

    cases
}
