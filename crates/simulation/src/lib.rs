// SPDX-License-Identifier: AGPL-3.0-only

//! Follows G-code as a printer would, without one.
//!
//! [`simulate`] reads the commands back and gives every move: from where to where, for which kind of line, how wide,
//! how fast, and how long it takes. The times are OrcaSlicer's estimate. It knows nothing of where the G-code comes
//! from, so that it shows what is printed and not what was meant.

mod arcs;
mod changer;
mod corners;
mod klipper;
mod line;
mod planner;
mod reader;

use std::fmt;

use crabslicer_gcode::{Flavor, MachineLimits};

pub use changer::FilamentChanger;
pub use planner::Course;
pub use reader::simulate;

/// What has to be known of the printer and its filament.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Printer {
    pub flavor: Flavor,

    /// Until the G-code changes them. Not used for Repetier, for which OrcaSlicer has limits of its own.
    pub limits: MachineLimits,

    /// It goes no slower than this while it prints and while it travels, in millimetres a second.
    pub least_speeds: [f64; 2],

    /// Of the filament, in millimetres.
    pub filament_diameter: f64,

    /// How long it takes to load the filament at the start, in seconds.
    pub load_time: f64,

    /// If it has a command of its own to change the filament.
    pub changer: Option<FilamentChanger>,

    /// Where the printer itself knows how to pull the filament back.
    pub retraction: FirmwareRetraction,

    /// What the G-code has added to every height, in millimetres.
    pub height_offset: f64,
}

/// What G10 and G11 do. Lengths are in millimetres, and speeds in millimetres a second.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FirmwareRetraction {
    pub length: f64,
    pub speed: f64,

    /// How much more is pushed forward than was pulled back.
    pub return_extra: f64,
    pub return_speed: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MoveKind {
    /// Prints a line.
    Extrude,
    Travel,

    /// Goes back over a line with the filament pulled back.
    Wipe,
    Retract,
    Unretract,

    /// No move, but where an outer wall ends where it began.
    Seam,

    /// Loads the filament.
    ToolChange,
}

/// What a line is for, as the G-code's comments say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Role {
    #[default]
    Unknown,
    InnerWall,
    OuterWall,
    Overhang,
    Sparse,
    Solid,
    Top,
    Bottom,
    Ironing,
    Bridge,
    InternalBridge,
    Gap,
    Skirt,
    Brim,
    Support,
    SupportInterface,
    SupportTransition,
    PrimeTower,

    /// The printer's own start and end.
    Custom,
    Mixed,
}

impl Role {
    fn named(name: &str) -> Self {
        match name {
            "Inner wall" => Self::InnerWall,
            "Outer wall" => Self::OuterWall,
            "Overhang wall" => Self::Overhang,
            "Sparse infill" => Self::Sparse,
            "Internal solid infill" => Self::Solid,
            "Top surface" => Self::Top,
            "Bottom surface" => Self::Bottom,
            "Ironing" => Self::Ironing,
            "Bridge" => Self::Bridge,
            "Internal Bridge" => Self::InternalBridge,
            "Gap infill" => Self::Gap,
            "Skirt" => Self::Skirt,
            "Brim" => Self::Brim,
            "Support" => Self::Support,
            "Support interface" => Self::SupportInterface,
            "Support transition" => Self::SupportTransition,
            "Prime tower" => Self::PrimeTower,
            "Custom" => Self::Custom,
            "Multiple" => Self::Mixed,
            _ => Self::Unknown,
        }
    }
}

/// Lengths are in millimetres, and speeds in millimetres a second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Move {
    /// The line of the G-code, counted from one. An arc is many moves of the same line.
    pub line: u32,
    pub kind: MoveKind,
    pub role: Role,

    /// Counted from zero. What comes before the first layer belongs to that.
    pub layer: u32,

    /// Part of what the printer does before it prints.
    pub is_preparation: bool,

    /// Where it ends. It starts where the move before ends, or at the origin.
    pub to: [f32; 3],

    /// How much filament is pushed forward, or pulled back when negative.
    pub filament: f32,

    /// As the G-code says. [`Move::course`] has the real one.
    pub speed: f32,
    pub width: f32,
    pub height: f32,

    /// Of the line, across it, in square millimetres. While nothing is printed, that of the last line.
    pub area: f32,

    /// In percent.
    pub fan: f32,

    /// Of the nozzle, in degrees Celsius.
    pub temperature: f32,
    pub pressure_advance: f32,

    /// In millimetres a second, each second, before the limits of each axis.
    pub acceleration: f32,

    /// How much the speed may change at once.
    pub jerk: f32,

    /// In seconds, with what the printer waits before it goes on.
    pub time: f32,
    pub course: Course,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Simulation {
    pub moves: Vec<Move>,

    /// Of the whole print in seconds. Heating up is not in it, as nothing tells how long that takes.
    pub time: f32,

    /// Before the first line of the model, and for all of the first layer with that.
    pub preparation_time: f32,
    pub first_layer_time: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SimulationError {
    /// `is_cancelled` said so.
    Cancelled,

    /// An arc in this line, counted from one, is too long to follow.
    ArcTooLong(u32),
}

impl fmt::Display for SimulationError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Cancelled => write!(f, "cancelled"),
            Self::ArcTooLong(line) => write!(f, "the arc in line {line} of the G-code is too long"),
        }
    }
}

impl std::error::Error for SimulationError {}
