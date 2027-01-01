// SPDX-License-Identifier: AGPL-3.0-only

//! G-code in the form in which the reference prints it, and its settings in the form in which it reads them.

use crabslicer_gcode::{
    Accelerations, Cooling, Filament, Flavor, Gcode, GcodeParams, LiftKind, Object, OverhangSpeed, Retraction, Skirt,
    Solid, Speeds, Temperatures,
};
use crabslicer_geometry::{Point, Region};
use crabslicer_slicing::{LayerHeights, find_surfaces};
use crabslicer_toolpaths::{
    Infill, InfillParams, LayerWalls, Length, LineWidths, OverhangReversal, Pattern, VariableWidth, WallParams,
    WallSequence, find_fill_areas, make_infill, make_walls,
};

use crate::cases::Part;
use crate::infill::{Print, infill_numbers};
use crate::{Failure, Layers};

/// A part with its lines.
pub struct MadePart<'a> {
    layers: &'a [Vec<Region>],
    heights: LayerHeights,
    copies: &'a [Point],
    walls: Vec<LayerWalls>,
    infill: Vec<Vec<Infill>>,
}

impl<'a> MadePart<'a> {
    pub fn new(
        layers: &'a [Vec<Region>],
        heights: LayerHeights,
        part: &'a Part,
        print: &Print,
    ) -> Result<Self, Failure> {
        let layers = &layers[part.layers.clone()];
        let never = || false;
        let surfaces = find_surfaces(layers, &print.surfaces, &never)?;
        let walls = make_walls(layers, &print.walls, &never)?;
        let areas = find_fill_areas(layers, &heights, &surfaces, &walls, &print.infill, &never)?;
        let infill = make_infill(&areas, &heights, &print.infill, &never)?;

        Ok(Self { layers, heights, copies: &part.copies, walls, infill })
    }

    pub fn object(&self) -> Object<'_> {
        let solid = Solid { layers: self.layers, heights: &self.heights, copies: self.copies };

        Object { solid, walls: &self.walls, infill: &self.infill }
    }
}

/// What reference/gcode_text.cpp reads of the parts: for each the first layer, the one after the last, and the copies.
pub fn part_lines(parts: &[Part]) -> String {
    let line = |part: &Part| {
        let copies: String = part.copies.iter().map(|copy| format!(" {} {}", copy.x, copy.y)).collect();

        format!("text\tobject\t{} {}{copies}\n", part.layers.start, part.layers.end)
    };

    parts.iter().map(line).collect()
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
    numbers.push(params.seam_gap);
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
        OverhangSpeed::Absolute(speed) => [speed, 0.0],
        OverhangSpeed::Percent(percent) => [percent, 1.0],
    }));

    numbers.push(params.bed.len() as f64);
    numbers.extend(params.bed.iter().flat_map(|corner| [corner.x, corner.y].map(|value| value as f64 * 1e-6)));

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

    let overhang_speeds = [
        OverhangSpeed::Percent(80.0),
        OverhangSpeed::Absolute(50.0),
        OverhangSpeed::Absolute(0.0),
        OverhangSpeed::Percent(15.0),
    ];

    let with_retraction = |params: &GcodeParams, retraction| GcodeParams { retraction, ..params.clone() };
    let with_cooling = |params: &GcodeParams, cooling| GcodeParams { cooling, ..params.clone() };
    let with_skirt = |params: &GcodeParams, skirt| GcodeParams { skirt, ..params.clone() };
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
                Skirt { loops: 3, distance: 5.5, height: 4, start_angle: 20.0, least_filament: 60.0, width: None },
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
        ("gcode, little room", print(usual), little_room),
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
    ]
}
