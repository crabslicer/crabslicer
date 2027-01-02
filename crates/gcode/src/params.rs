// SPDX-License-Identifier: AGPL-3.0-only

//! The settings of printing. Those of lines are in [`crabslicer_toolpaths::InfillParams`].

use crabslicer_geometry::{Point, Polygon};

use crate::GcodeError;

/// In millimetres. A brim is made of as many lines as it takes, so a mistake here would take forever.
const WIDEST_BRIM: f64 = 1000.0;

/// From the origin of its solid, in millimetres.
const FURTHEST_EAR: f64 = 1e6;

/// Which dialect of G-code the printer's firmware speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavor {
    /// Marlin 1, with one acceleration for everything.
    MarlinLegacy,

    /// Marlin 2, with an acceleration for travel of its own.
    Marlin,
    Klipper,
    RepRapFirmware,
    Repetier,
}

impl Flavor {
    /// Whether travel has an acceleration of its own, which stays while lines are printed.
    pub fn has_travel_acceleration(self) -> bool {
        matches!(self, Flavor::Marlin | Flavor::RepRapFirmware | Flavor::Repetier)
    }
}

/// A speed that may depend on another one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SpeedShare {
    /// In millimetres a second.
    Absolute(f64),

    /// Of the other speed.
    Percent(f64),
}

impl SpeedShare {
    pub fn of(self, other: f64) -> f64 {
        match self {
            SpeedShare::Absolute(speed) => speed,
            SpeedShare::Percent(percent) => other * percent / 100.0,
        }
    }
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
    pub support: f64,

    /// Of supports next to the model.
    pub support_interface: f64,

    /// Of the walls of the first layer.
    pub first_layer: f64,
    pub first_layer_infill: f64,
    pub travel: f64,
    pub first_layer_travel: f64,

    /// Of going straight up or down. Zero is as other travel.
    pub vertical: f64,

    /// Zero is as fast as the filament melts, as it is for walls and infill.
    pub skirt: f64,

    /// Of short walls. Zero is half the speed of the outer wall.
    pub small_walls: f64,

    /// Walls are short when a circle as long has up to this radius, in millimetres.
    pub small_wall_radius: f64,

    /// The same for short lines of supports, of the speed of others. Zero is half of that.
    pub small_supports: SpeedShare,
    pub small_support_radius: f64,

    /// Over how many layers the speed rises from that of the first layer.
    pub slow_layers: u32,

    /// Where up to a quarter of the width, a half, three quarters or nearly all of it hangs over, of the speed of the wall.
    /// Zero is as fast as that. Nothing is printed slower yet: these only tell where a line may be cut for the fan.
    pub overhangs: [SpeedShare; 4],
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

    /// The most that the printer takes while it prints, and while it travels where that differs. Zero is no limit.
    pub limit: f64,
    pub travel_limit: f64,

    /// Klipper: how much of it is used where the head speeds up only to slow down again, in percent.
    pub in_short_moves: Option<f64>,
}

/// How much the speed may change at once, as in a corner, in millimetres a second. Zero is as `usual`; when that is
/// zero too, the printer's own is left as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Jerks {
    pub usual: f64,
    pub outer_wall: f64,
    pub inner_wall: f64,
    pub top: f64,

    /// Of all infill but tops.
    pub infill: f64,
    pub first_layer: f64,
    pub travel: f64,
    pub first_layer_travel: f64,

    /// The most that the printer takes, to the side and to the back. Zero is no limit.
    pub limits: [f64; 2],

    /// Marlin 2: how far corners may be rounded instead, in millimetres. Zero leaves it as it is.
    pub junction_deviation: f64,
}

/// How much to feed for each kind of line, compared with what it should take.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlowRatios {
    pub all: f64,
    pub top: f64,
    pub bottom: f64,
    pub internal_bridge: f64,

    /// Whether those below come on top of these.
    pub uses_others: bool,
    pub others: OtherFlowRatios,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OtherFlowRatios {
    pub outer_wall: f64,
    pub inner_wall: f64,
    pub overhang: f64,
    pub sparse: f64,
    pub solid: f64,
    pub support: f64,
    pub support_interface: f64,

    /// Of every line of the first layer but the skirt and the brim.
    pub first_layer: f64,
}

impl OtherFlowRatios {
    /// Changes nothing.
    pub const NONE: Self = Self {
        outer_wall: 1.0,
        inner_wall: 1.0,
        overhang: 1.0,
        sparse: 1.0,
        solid: 1.0,
        support: 1.0,
        support_interface: 1.0,
        first_layer: 1.0,
    };
}

/// What the firmware is told never to exceed. The numbers of lists are for x, y, z and the filament.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MachineLimits {
    pub accelerations: [f64; 4],
    pub speeds: [f64; 4],
    pub jerks: [f64; 4],
    pub printing: f64,
    pub retracting: f64,
    pub travel: f64,
    pub junction_deviation: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Filament {
    /// In millimetres.
    pub diameter: f64,

    /// How much to feed, compared with what the lines should take.
    pub flow_ratio: f64,

    /// How many mm³ can be melted in a second. Zero is no limit, but then no speed may be zero.
    pub max_volume: f64,

    /// How early the firmware feeds more or less before the speed changes, in seconds. `None` leaves it as it is.
    pub pressure_advance: Option<f64>,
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

    /// How much of it is done after wiping, in percent, as far as that is left.
    pub after_wipe: f64,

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

    /// Lifts only between these heights. A `lift_below` of zero is no limit.
    pub lift_above: f64,
    pub lift_below: f64,

    /// How much more is pushed forward than was pulled back, or less when negative.
    pub return_extra: f64,

    /// Leaves it to the firmware how far and how fast.
    pub is_by_firmware: bool,
}

/// Fans are in percent, times in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cooling {
    pub fan_min: f64,
    pub fan_max: f64,

    /// How many layers are printed without a fan, so that they stick to the bed.
    pub layers_without_fan: u32,

    /// Of the first layer, when it is not printed without one.
    pub first_layer_fan: Option<u32>,

    /// The fan speeds up until this layer, counted from one. Zero is at once.
    pub full_fan_layer: u32,

    /// Layers that take less time than this get more fan, up to the most.
    pub fan_layer_time: f64,
    pub overhang_fan: u32,

    /// `None` is that of overhangs.
    pub internal_bridge_fan: Option<u32>,

    /// Of supports next to the model. `None` is as usual.
    pub support_interface_fan: Option<u32>,

    /// Prints slower where a layer would take less than `least_layer_time`.
    pub slows_down: bool,
    pub least_layer_time: f64,

    /// In millimetres a second.
    pub least_speed: f64,
    pub keeps_outer_wall_speed: bool,

    /// Never lets the fan stop, but runs it at the least speed.
    pub keeps_fan_on: bool,

    /// The fan does not turn with less than this, so it gets this much instead. Zero is no limit.
    pub weakest_fan: u32,

    /// Whether overhangs and bridges have a fan speed of their own.
    pub knows_overhangs: bool,

    /// Walls are cooled as overhangs where no more than this share of their width lies on what is below. `None` cools all
    /// outer walls.
    pub overhang_overlap: Option<f64>,

    /// Of a second fan, where the printer has one.
    pub additional_fan: Option<u32>,

    /// Of one that cleans the air, while it prints and once it is done.
    pub exhaust_fan: Option<u32>,
    pub exhaust_fan_after: Option<u32>,
}

/// Lines around the print, not touching it, that get the filament to flow. Lengths are in millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Skirt {
    pub loops: u32,
    pub distance: f64,

    /// In layers.
    pub height: u32,

    /// Layers that are only of supports have a skirt too where it would otherwise grow by more than this at once.
    pub most_layer_height: f64,

    /// Where it starts, in degrees counter-clockwise from the right.
    pub start_angle: f64,

    /// Goes around more often until this much filament is used. Zero is no more than `loops`.
    pub least_filament: f64,

    /// Of its lines in millimetres, where the first layer has no width of its own. `None` is usual for the nozzle.
    pub width: Option<f64>,
}

/// Flat lines around the first layer that hold the print to the bed. Lengths are in millimetres.
#[derive(Clone, Debug, PartialEq)]
pub struct Brim {
    pub kind: BrimKind,

    /// Of an object on a raft, which has no brim unless another object of the print has one, as in OrcaSlicer.
    pub is_on_raft: bool,

    /// Rounded down to an even number of lines. An automatic brim finds its own.
    pub width: f64,

    /// Between the brim and the model.
    pub gap: f64,

    /// Makes one brim of those that touch. Otherwise the first one has what both would cover.
    pub is_combined: bool,

    /// How much to feed, compared with what its lines should take.
    pub flow_ratio: f64,

    /// Of its lines, where the first layer has no width of its own. `None` is usual for the nozzle.
    pub line_width: Option<f64>,

    /// Gaps up to this between brims that become one are closed.
    pub resolution: f64,

    /// The corners of where it may be, in units, and rectangles in there that it has to leave out. Without any corners,
    /// it may be anywhere.
    pub bed: Polygon,
    pub left_out: Vec<Polygon>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BrimKind {
    None,
    Outside,

    /// In holes.
    Inside,
    Both,

    /// Outside, where the shape of the model needs it.
    Auto(AutoBrim),

    /// Only at corners.
    Ears(BrimEars),

    /// Only where a solid has ears of its own.
    Painted {
        is_only_outside: bool,
    },
}

impl Brim {
    /// Whether a solid with these ears asks for one.
    pub fn is_wanted(&self, ears: &[Ear]) -> bool {
        let is_any = match self.kind {
            BrimKind::None => false,
            BrimKind::Auto(_) => true,
            BrimKind::Painted { .. } => self.width > 0.0 || !ears.is_empty(),
            _ => self.width > 0.0,
        };

        is_any && !self.is_on_raft
    }
}

impl BrimKind {
    pub(crate) fn is_outside(self) -> bool {
        !matches!(self, BrimKind::None | BrimKind::Inside)
    }

    pub(crate) fn is_inside(self) -> bool {
        match self {
            BrimKind::Inside | BrimKind::Both => true,
            BrimKind::Ears(ears) => !ears.is_only_outside,
            BrimKind::Painted { is_only_outside } => !is_only_outside,
            _ => false,
        }
    }
}

/// A disc of brim that was put in one place by hand.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ear {
    /// Its middle, from the origin of the solid, in millimetres.
    pub at: [f32; 2],

    /// In millimetres.
    pub radius: f32,
}

impl Ear {
    pub(crate) fn check(&self) -> Result<(), GcodeError> {
        let is_near = self.at.into_iter().all(|value| f64::from(value.abs()) <= FURTHEST_EAR);

        if is_near && (0.0..=WIDEST_BRIM).contains(&f64::from(self.radius)) {
            Ok(())
        } else {
            Err(GcodeError::OutOfRange)
        }
    }
}

/// What decides how wide an automatic brim is, besides the model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoBrim {
    /// How much wider than usual the filament needs it.
    pub adhesion: f64,

    /// The longer, the less the filament pulls itself off the bed while it cools.
    pub thermal_length: f64,

    /// The fastest that lines are printed, in millimetres a second.
    pub speed: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrimEars {
    /// In degrees. Corners that are wider have no ear.
    pub widest_corner: f64,

    /// Of the outline, what is smaller than this has no corners.
    pub detail: f64,
    pub is_only_outside: bool,
}

/// In degrees Celsius.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Temperatures {
    pub first_layer_nozzle: u32,
    pub nozzle: u32,
    pub first_layer_bed: u32,
    pub bed: u32,

    /// Of the air around the print, where the printer can heat it. Zero leaves it.
    pub chamber: u32,
}

/// Where a wall begins and ends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SeamPosition {
    /// Close to where the nozzle is.
    Nearest,

    /// Where it is hard to see, such as in corners, and in a line from layer to layer.
    Aligned,

    /// The same, but rather not at the front.
    AlignedBack,

    /// As far back as it can be, and in a line from layer to layer.
    #[default]
    Back,
    Random,
}

impl SeamPosition {
    /// Whether it depends on what is easy to see.
    pub fn needs_surface(self) -> bool {
        matches!(self, Self::Nearest | Self::Aligned | Self::AlignedBack)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GcodeParams {
    pub flavor: Flavor,
    pub speeds: Speeds,
    pub accelerations: Accelerations,
    pub jerks: Jerks,
    pub limits: Option<MachineLimits>,
    pub flow: FlowRatios,
    pub filament: Filament,
    pub retraction: Retraction,
    pub cooling: Cooling,
    pub skirt: Skirt,
    pub brim: Brim,
    pub temperatures: Temperatures,

    /// Where walls begin and end, unless somebody says so for a model.
    pub seam_position: SeamPosition,

    /// How far before its start a wall ends, in millimetres, so that the seam is not a bump.
    pub seam_gap: f64,

    /// How wide the widest nozzle of the printer is, in millimetres, also if this print does without it. Seams are kept near
    /// corners by it.
    pub widest_nozzle: f64,

    /// Added to every height, in millimetres.
    pub height_offset: f64,

    /// Where on the bed the objects count from, such as its middle.
    pub position: Point,

    /// The corners of the bed, in units. The head does not circle beyond them. Without any, nobody knows where it ends.
    pub bed: Vec<Point>,

    /// After a line of these, the head wipes on along the branch, and not back along the line.
    pub has_tree_supports: bool,

    /// Lines may be off by this much, in millimetres, to need fewer commands.
    pub resolution: f64,

    /// Counts the filament from the last retraction, instead of from the last command.
    pub is_filament_absolute: bool,

    /// Writes one digit more than usual.
    pub is_precise: bool,

    /// Marlin 2: whether the printer notes how far it is, to go on after the power was out. `None` leaves it as it is.
    pub survives_power_loss: Option<bool>,
}

impl GcodeParams {
    /// OrcaSlicer's own settings, but without a brim, and without slower overhangs, for which the port has no speeds yet.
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
                support: 80.0,
                support_interface: 80.0,
                first_layer: 30.0,
                first_layer_infill: 60.0,
                travel: 120.0,
                first_layer_travel: 120.0,
                vertical: 0.0,
                skirt: 50.0,
                small_walls: 30.0,
                small_wall_radius: 0.0,
                small_supports: SpeedShare::Percent(50.0),
                small_support_radius: 0.0,
                slow_layers: 0,
                overhangs: [SpeedShare::Absolute(0.0); 4],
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
                limit: 0.0,
                travel_limit: 0.0,
                in_short_moves: None,
            },
            jerks: Jerks::default(),
            limits: None,
            flow: FlowRatios {
                all: 1.0,
                top: 1.0,
                bottom: 1.0,
                internal_bridge: 1.0,
                uses_others: false,
                others: OtherFlowRatios::NONE,
            },
            filament: Filament { diameter: 1.75, flow_ratio: 1.0, max_volume: 2.0, pressure_advance: None },
            retraction: Retraction {
                length: 0.8,
                speed: 30.0,
                return_speed: 0.0,
                least_travel: 2.0,
                on_layer_change: false,
                before_wipe: 100.0,
                after_wipe: 0.0,
                wipes: false,
                wipe_length: 1.0,
                wipe_speed: None,
                lift: 0.0,
                lift_kind: LiftKind::Slope,
                lift_slope: 3.0,
                lift_above: 0.0,
                lift_below: 0.0,
                return_extra: 0.0,
                is_by_firmware: false,
            },
            cooling: Cooling {
                fan_min: 20.0,
                fan_max: 100.0,
                layers_without_fan: 1,
                first_layer_fan: None,
                full_fan_layer: 0,
                fan_layer_time: 60.0,
                overhang_fan: 100,
                internal_bridge_fan: None,
                support_interface_fan: None,
                slows_down: true,
                least_layer_time: 5.0,
                least_speed: 10.0,
                keeps_outer_wall_speed: false,
                keeps_fan_on: false,
                weakest_fan: 0,
                knows_overhangs: true,
                overhang_overlap: Some(0.05),
                additional_fan: None,
                exhaust_fan: None,
                exhaust_fan_after: None,
            },
            skirt: Skirt {
                loops: 1,
                distance: 2.0,
                height: 1,
                most_layer_height: 0.75 * nozzle_diameter,
                start_angle: -135.0,
                least_filament: 0.0,
                width: None,
            },
            brim: Brim {
                kind: BrimKind::None,
                is_on_raft: false,
                width: 0.0,
                gap: 0.0,
                is_combined: false,
                flow_ratio: 1.0,
                line_width: None,
                resolution: 0.01,
                bed: Polygon::default(),
                left_out: Vec::new(),
            },
            temperatures: Temperatures {
                first_layer_nozzle: 200,
                nozzle: 200,
                first_layer_bed: 45,
                bed: 45,
                chamber: 0,
            },
            seam_position: SeamPosition::Back,
            seam_gap: 0.1 * nozzle_diameter,
            widest_nozzle: nozzle_diameter,
            height_offset: 0.0,
            position: Point::default(),
            bed: Vec::new(),
            has_tree_supports: false,
            resolution: 0.01,
            is_filament_absolute: false,
            is_precise: false,
            survives_power_loss: None,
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

        let Self { speeds, accelerations, jerks, flow, filament, retraction, cooling, temperatures, .. } = self;
        let Self { skirt, brim, .. } = self;
        let is_usable = |value: f64| (0.0..=MOST).contains(&value);
        let is_speed = |speed: f64| (LEAST_SPEED..=MOST).contains(&speed);
        let is_speed_or_none = |speed: f64| speed == 0.0 || is_speed(speed);
        let is_percent = |percent: f64| (0.0..=100.0).contains(&percent);
        let is_fan = |percent: u32| percent <= 100;
        let is_limited = filament.max_volume > 0.0;

        let from_line = [speeds.outer_wall, speeds.inner_wall, speeds.bridge, speeds.internal_bridge];
        let from_line = [&from_line[..], &[speeds.sparse, speeds.solid, speeds.top]].concat();
        let of_supports = [speeds.support, speeds.support_interface];
        let of_small_supports = of_supports.map(|speed| speeds.small_supports.of(speed));
        let always = [speeds.first_layer, speeds.first_layer_infill, speeds.travel, speeds.first_layer_travel];

        let are_speeds_usable =
            from_line.iter().chain(&of_supports).all(|&speed| is_speed(speed) || speed == 0.0 && is_limited)
                && always.into_iter().chain([retraction.speed]).all(is_speed)
                && [speeds.small_walls, speeds.vertical, speeds.skirt, retraction.return_speed]
                    .into_iter()
                    .chain(of_small_supports)
                    .all(is_speed_or_none)
                && retraction.wipe_speed.is_none_or(is_speed)
                && is_speed(cooling.least_speed);

        let Accelerations { usual, outer_wall, inner_wall, first_layer, travel, first_layer_travel, .. } =
            *accelerations;

        let Accelerations { bridge, sparse, solid, top, limit, travel_limit, .. } = *accelerations;
        let corners = [jerks.usual, jerks.outer_wall, jerks.inner_wall, jerks.top, jerks.infill, jerks.first_layer];

        let overhangs = speeds.overhangs.map(|speed| match speed {
            SpeedShare::Absolute(value) | SpeedShare::Percent(value) => value,
        });

        let limits = self.limits.map(|limits| [limits.accelerations, limits.speeds, limits.jerks].concat());

        let limits = limits.into_iter().flatten().chain(
            self.limits
                .into_iter()
                .flat_map(|limits| [limits.printing, limits.retracting, limits.travel, limits.junction_deviation]),
        );

        let lengths = [
            speeds.small_wall_radius,
            speeds.small_support_radius,
            retraction.length,
            retraction.least_travel,
            retraction.wipe_length,
            retraction.lift,
            cooling.fan_layer_time,
            cooling.least_layer_time,
            skirt.distance,
            skirt.most_layer_height,
            skirt.least_filament,
            brim.resolution,
            self.seam_gap,
            self.widest_nozzle,
            self.resolution,
            retraction.lift_above,
            retraction.lift_below,
            retraction.return_extra.abs(),
            jerks.travel,
            jerks.first_layer_travel,
            jerks.limits[0],
            jerks.limits[1],
            jerks.junction_deviation,
            accelerations.in_short_moves.unwrap_or(0.0),
            filament.pressure_advance.unwrap_or(0.0),
        ];

        let is_ratio = |ratio: f64| (0.01..=100.0).contains(&ratio);
        let ratios = [filament.flow_ratio, flow.all, flow.top, flow.bottom, flow.internal_bridge, brim.flow_ratio];

        let others = flow.uses_others.then(|| {
            let OtherFlowRatios { outer_wall, inner_wall, overhang, sparse, solid, .. } = flow.others;
            let OtherFlowRatios { support, support_interface, first_layer, .. } = flow.others;

            [outer_wall, inner_wall, overhang, sparse, solid, support, support_interface, first_layer]
        });

        let is_every_number_usable =
            [usual, outer_wall, inner_wall, first_layer, travel, first_layer_travel, bridge, sparse, solid, top]
                .into_iter()
                .chain(lengths)
                .chain(corners)
                .chain(overhangs)
                .chain(limits)
                .chain([filament.max_volume, limit, travel_limit])
                .all(is_usable)
                && (0.1..=100.0).contains(&filament.diameter)
                && ratios.into_iter().chain(others.into_iter().flatten()).all(is_ratio);

        let fans = [
            cooling.first_layer_fan,
            cooling.internal_bridge_fan,
            cooling.support_interface_fan,
            cooling.additional_fan,
            cooling.exhaust_fan,
            cooling.exhaust_fan_after,
        ];

        let percents = [retraction.before_wipe, retraction.after_wipe, cooling.fan_min, cooling.fan_max];
        let is_near = |point: &Point| point.x.unsigned_abs().max(point.y.unsigned_abs()) <= FURTHEST;

        let is_kind_usable = match brim.kind {
            BrimKind::None | BrimKind::Outside | BrimKind::Inside | BrimKind::Both | BrimKind::Painted { .. } => true,
            BrimKind::Auto(AutoBrim { adhesion, thermal_length, speed }) => {
                is_ratio(adhesion) && is_speed(thermal_length) && is_usable(speed)
            }
            BrimKind::Ears(BrimEars { widest_corner, detail, .. }) => {
                (0.0..=180.0).contains(&widest_corner) && is_usable(detail)
            }
        };

        let is_brim_usable = is_kind_usable
            && [brim.width, brim.gap].into_iter().all(|length| (0.0..=WIDEST_BRIM).contains(&length))
            && brim.left_out.iter().chain([&brim.bed]).flat_map(|polygon| &polygon.points).all(is_near);

        let is_rest_usable = percents.into_iter().all(is_percent)
            && cooling.overhang_overlap.is_none_or(|overlap| (0.0..=1.0).contains(&overlap))
            && (0.1..=89.0).contains(&retraction.lift_slope)
            && (-360.0..=360.0).contains(&skirt.start_angle)
            && [cooling.overhang_fan, cooling.weakest_fan].into_iter().all(is_fan)
            && fans.into_iter().flatten().all(is_fan)
            && skirt.loops <= 1000
            && self.height_offset.abs() <= 100.0
            && is_near(&self.position)
            && self.bed.iter().all(is_near);

        let Temperatures { first_layer_nozzle, nozzle, first_layer_bed, bed, chamber } = *temperatures;
        let hottest = [first_layer_nozzle, nozzle, first_layer_bed, bed, chamber];

        if are_speeds_usable
            && is_every_number_usable
            && is_rest_usable
            && is_brim_usable
            && hottest.into_iter().all(|degrees| degrees <= HOTTEST)
        {
            Ok(())
        } else {
            Err(GcodeError::OutOfRange)
        }
    }
}
