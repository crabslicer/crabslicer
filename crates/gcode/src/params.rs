// SPDX-License-Identifier: AGPL-3.0-only

//! The settings of printing. Those of lines are in [`crabslicer_toolpaths::InfillParams`].

use crabslicer_geometry::Point;

use crate::GcodeError;

/// Which dialect of G-code the printer's firmware speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavor {
    /// Marlin 1, with one acceleration for everything.
    MarlinLegacy,
    /// Marlin 2, with an acceleration for travel of its own.
    Marlin,
}

/// In millimetres a second. A line's speed of zero stands for as fast as the filament melts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Speeds {
    pub outer_wall: f64,
    pub inner_wall: f64,
    pub bridge: f64,
    pub internal_bridge: f64,
    pub sparse: f64,
    pub solid: f64,
    pub top: f64,
    /// Of the walls of the first layer.
    pub first_layer: f64,
    pub first_layer_infill: f64,
    pub travel: f64,
    pub first_layer_travel: f64,
    pub skirt: f64,
    /// Of short walls. Zero is half the speed of the outer wall.
    pub small_walls: f64,
    /// Walls are short when a circle as long has up to this radius, in millimetres.
    pub small_wall_radius: f64,
    /// Over how many layers the speed rises from that of the first layer.
    pub slow_layers: u32,
}

/// In millimetres a second, each second. Zero is as `usual`; when that is zero too, the printer's own are left as they
/// are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Accelerations {
    pub usual: f64,
    pub outer_wall: f64,
    pub inner_wall: f64,
    pub first_layer: f64,
    pub travel: f64,
    pub first_layer_travel: f64,
    pub bridge: f64,
    pub sparse: f64,
    pub solid: f64,
    pub top: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Filament {
    /// In millimetres.
    pub diameter: f64,
    /// How much to feed, compared with what the lines should take.
    pub flow_ratio: f64,
    /// How many mm³ can be melted in a second. Zero is no limit, but then no speed may be zero.
    pub max_volume: f64,
}

/// How the head is lifted while it travels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiftKind {
    /// Straight up, and then across.
    Straight,
    /// Up while it goes across.
    Slope,
    /// Up along a circle, which tears off the thread.
    Spiral,
}

/// Pulling the filament back before travel, so that it does not drip. Lengths are in millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Retraction {
    pub length: f64,
    pub speed: f64,
    /// Of pushing the filament forward again. Zero is the same speed.
    pub return_speed: f64,
    /// Shorter travel goes without.
    pub least_travel: f64,
    pub on_layer_change: bool,
    /// How much of it is done before wiping, in percent.
    pub before_wipe: f64,
    /// Goes back over the line just printed first.
    pub wipes: bool,
    pub wipe_length: f64,
    /// In millimetres a second. `None` is the speed of the line just printed.
    pub wipe_speed: Option<f64>,
    /// Zero stays on the layer.
    pub lift: f64,
    pub lift_kind: LiftKind,
    /// How steep it goes up, in degrees, unless it goes straight up.
    pub lift_slope: f64,
}

/// Fans are in percent, times in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cooling {
    pub fan_min: f64,
    pub fan_max: f64,
    /// How many layers are printed without a fan, so that they stick to the bed.
    pub layers_without_fan: u32,
    /// The fan speeds up until this layer, counted from one. Zero is at once.
    pub full_fan_layer: u32,
    /// Layers that take less time than this get more fan, up to the most.
    pub fan_layer_time: f64,
    pub overhang_fan: u32,
    /// `None` is that of overhangs.
    pub internal_bridge_fan: Option<u32>,
    /// Prints slower where a layer would take less than `least_layer_time`.
    pub slows_down: bool,
    pub least_layer_time: f64,
    /// In millimetres a second.
    pub least_speed: f64,
    pub keeps_outer_wall_speed: bool,
    /// Never lets the fan stop, but runs it at the least speed.
    pub keeps_fan_on: bool,
}

/// Lines around the print, not touching it, that get the filament to flow. Lengths are in millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Skirt {
    pub loops: u32,
    pub distance: f64,
    /// In layers.
    pub height: u32,
    /// Where it starts, in degrees counter-clockwise from the right.
    pub start_angle: f64,
    /// Goes around more often until this much filament is used. Zero is no more than `loops`.
    pub least_filament: f64,
}

/// In degrees Celsius.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Temperatures {
    pub first_layer_nozzle: u32,
    pub nozzle: u32,
    pub first_layer_bed: u32,
    pub bed: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GcodeParams {
    pub flavor: Flavor,
    pub speeds: Speeds,
    pub accelerations: Accelerations,
    pub filament: Filament,
    pub retraction: Retraction,
    pub cooling: Cooling,
    pub skirt: Skirt,
    pub temperatures: Temperatures,
    /// How far before its start a wall ends, in millimetres, so that the seam is not a bump.
    pub seam_gap: f64,
    /// Added to every height, in millimetres.
    pub height_offset: f64,
    /// Where on the bed the model's own origin is.
    pub position: Point,
}

impl GcodeParams {
    /// OrcaSlicer's own settings, but without slower overhangs, for which the port has no speeds yet.
    pub fn usual(nozzle_diameter: f64) -> Self {
        Self {
            flavor: Flavor::MarlinLegacy,
            speeds: Speeds {
                outer_wall: 60.0,
                inner_wall: 60.0,
                bridge: 25.0,
                internal_bridge: 37.5,
                sparse: 100.0,
                solid: 100.0,
                top: 100.0,
                first_layer: 30.0,
                first_layer_infill: 60.0,
                travel: 120.0,
                first_layer_travel: 120.0,
                skirt: 50.0,
                small_walls: 30.0,
                small_wall_radius: 0.0,
                slow_layers: 0,
            },
            accelerations: Accelerations {
                usual: 500.0,
                outer_wall: 500.0,
                inner_wall: 10_000.0,
                first_layer: 300.0,
                travel: 10_000.0,
                first_layer_travel: 10_000.0,
                bridge: 250.0,
                sparse: 500.0,
                solid: 500.0,
                top: 500.0,
            },
            filament: Filament { diameter: 1.75, flow_ratio: 1.0, max_volume: 2.0 },
            retraction: Retraction {
                length: 0.8,
                speed: 30.0,
                return_speed: 0.0,
                least_travel: 2.0,
                on_layer_change: false,
                before_wipe: 100.0,
                wipes: false,
                wipe_length: 1.0,
                wipe_speed: None,
                lift: 0.0,
                lift_kind: LiftKind::Slope,
                lift_slope: 3.0,
            },
            cooling: Cooling {
                fan_min: 20.0,
                fan_max: 100.0,
                layers_without_fan: 1,
                full_fan_layer: 0,
                fan_layer_time: 60.0,
                overhang_fan: 100,
                internal_bridge_fan: None,
                slows_down: true,
                least_layer_time: 5.0,
                least_speed: 10.0,
                keeps_outer_wall_speed: false,
                keeps_fan_on: false,
            },
            skirt: Skirt { loops: 1, distance: 2.0, height: 1, start_angle: -135.0, least_filament: 0.0 },
            temperatures: Temperatures { first_layer_nozzle: 200, nozzle: 200, first_layer_bed: 45, bed: 45 },
            seam_gap: 0.1 * nozzle_diameter,
            height_offset: 0.0,
            position: Point::default(),
        }
    }

    /// A printer does what it is told, so nothing that makes no sense gets through.
    pub(crate) fn check(&self) -> Result<(), GcodeError> {
        /// Speeds, lengths and the like above this are mistakes.
        const MOST: f64 = 1e6;
        /// In millimetres a second. Slower than this, a print would never end.
        const LEAST_SPEED: f64 = 0.01;
        /// In degrees. No printer gets hotter.
        const HOTTEST: u32 = 600;
        /// In units: more than any bed, also of the coarser scale.
        const FURTHEST: u64 = 1_000_000_000_000;

        let Self { speeds, accelerations, filament, retraction, cooling, skirt, temperatures, .. } = self;
        let is_usable = |value: f64| (0.0..=MOST).contains(&value);
        let is_speed = |speed: f64| (LEAST_SPEED..=MOST).contains(&speed);
        let is_speed_or_none = |speed: f64| speed == 0.0 || is_speed(speed);
        let is_percent = |percent: f64| (0.0..=100.0).contains(&percent);
        let is_fan = |percent: u32| percent <= 100;
        let is_limited = filament.max_volume > 0.0;

        let from_line = [speeds.outer_wall, speeds.inner_wall, speeds.bridge, speeds.internal_bridge];
        let from_line = [&from_line[..], &[speeds.sparse, speeds.solid, speeds.top]].concat();
        let always = [speeds.first_layer, speeds.first_layer_infill, speeds.travel, speeds.first_layer_travel];

        let are_speeds_usable = from_line.iter().all(|&speed| is_speed(speed) || speed == 0.0 && is_limited)
            && always.into_iter().chain([speeds.skirt, retraction.speed]).all(is_speed)
            && [speeds.small_walls, retraction.return_speed].into_iter().all(is_speed_or_none)
            && retraction.wipe_speed.is_none_or(is_speed)
            && is_speed(cooling.least_speed);

        let Accelerations { usual, outer_wall, inner_wall, first_layer, travel, first_layer_travel, .. } =
            *accelerations;
        let Accelerations { bridge, sparse, solid, top, .. } = *accelerations;
        let lengths = [
            speeds.small_wall_radius,
            retraction.length,
            retraction.least_travel,
            retraction.wipe_length,
            retraction.lift,
            cooling.fan_layer_time,
            cooling.least_layer_time,
            skirt.distance,
            skirt.least_filament,
            self.seam_gap,
        ];

        let is_every_number_usable =
            [usual, outer_wall, inner_wall, first_layer, travel, first_layer_travel, bridge, sparse, solid, top]
                .into_iter()
                .chain(lengths)
                .chain([filament.max_volume])
                .all(is_usable)
                && (0.1..=100.0).contains(&filament.diameter)
                && (0.01..=100.0).contains(&filament.flow_ratio);

        let is_rest_usable = [retraction.before_wipe, cooling.fan_min, cooling.fan_max].into_iter().all(is_percent)
            && (0.1..=89.0).contains(&retraction.lift_slope)
            && (-360.0..=360.0).contains(&skirt.start_angle)
            && is_fan(cooling.overhang_fan)
            && cooling.internal_bridge_fan.is_none_or(is_fan)
            && skirt.loops <= 1000
            && self.height_offset.abs() <= 100.0
            && self.position.x.unsigned_abs().max(self.position.y.unsigned_abs()) <= FURTHEST;
        let hottest =
            [temperatures.first_layer_nozzle, temperatures.nozzle, temperatures.first_layer_bed, temperatures.bed];

        if are_speeds_usable
            && is_every_number_usable
            && is_rest_usable
            && hottest.into_iter().all(|degrees| degrees <= HOTTEST)
        {
            Ok(())
        } else {
            Err(GcodeError::OutOfRange)
        }
    }
}
