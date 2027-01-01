// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: GCodeProcessor.cpp.

//! Goes through the commands and keeps what the printer would know: where it is, how fast it may go, how warm it is.

use std::collections::BTreeMap;
use std::f64::consts::PI;

use crabslicer_gcode::{Flavor, MachineLimits};
use crabslicer_geometry::math::{atan2, cosf};

use crate::corners::{Side, as_klipper, by_deviation, by_jerk, deviation_of_klipper, with_length_one};
use crate::klipper::{Klipper, Outlook};
use crate::line::{Line, Words, leading_number};
use crate::planner::{Block, LEAST, Planner, fastest_start};
use crate::{Course, FilamentChanger, FirmwareRetraction, Move, MoveKind, Printer, Role, Simulation, SimulationError};

pub(crate) const MM_PER_INCH: f32 = 25.4;
/// From millimetres a minute, as G-code has it, to millimetres a second.
pub(crate) const PER_SECOND: f32 = 1.0 / 60.0;

const USUAL_ACCELERATION: f32 = 1500.0;
const USUAL_TRAVEL_ACCELERATION: f32 = 1250.0;
const USUAL_HEIGHT: f32 = 0.2;
const USUAL_WIDTH: f32 = 0.4;
const WIPE_SIZE: f32 = 0.05;

/// How long the printer takes to measure its bed, and to warm the air around the print, in seconds.
const BED_LEVELING: f32 = 260.0;
const CHAMBER_HEATING: f32 = 720.0;

/// What OrcaSlicer takes for printers that it has no limits for.
const USUAL_LIMITS: MachineLimits = MachineLimits {
    accelerations: [1000.0, 1000.0, 500.0, 5000.0],
    speeds: [500.0, 500.0, 12.0, 120.0],
    jerks: [10.0, 10.0, 0.2, 2.5],
    printing: 1500.0,
    retracting: 1500.0,
    travel: 0.0,
    junction_deviation: 0.01,
};

/// Larger numbers mean other things to some printers.
const LAST_TOOL: u32 = 254;

/// Lines between two looks at whether to go on.
const LINES_AT_ONCE: u32 = 4096;

/// X, Y, Z and the filament.
pub(crate) type Axes = [f64; 4];
pub(crate) const E: usize = 3;

/// Reads the G-code of a print, and follows it. It is for one filament.
pub fn simulate(
    gcode: &str,
    printer: &Printer,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Simulation, SimulationError> {
    let mut reader = Reader::new(printer);

    for line in Line::all(gcode) {
        if reader.line.is_multiple_of(LINES_AT_ONCE) && is_cancelled() {
            return Err(SimulationError::Cancelled);
        }

        reader.read(line)?;
    }

    Ok(reader.finish())
}

/// An acceleration, and the most that the printer takes. Zero is no limit.
#[derive(Clone, Copy)]
struct Limited {
    value: f32,
    most: f32,
}

impl Limited {
    fn new(most: f32, usual: f32) -> Self {
        Self { value: if most > 0.0 { most } else { usual }, most }
    }

    fn set(&mut self, value: f32) {
        self.value = if self.most == 0.0 { value } else { value.min(self.most) };
    }
}

/// What the printer may do at most, for X, Y, Z and the filament, and at least.
struct Limits {
    accelerations: [f32; 4],
    speeds: [f32; 4],
    jerks: [f32; 4],
    junction_deviation: f32,

    /// While it prints, and while it travels.
    least_speeds: [f32; 2],
}

/// What Klipper remembers under a name.
#[derive(Clone)]
struct State {
    origin: Axes,
    place: Axes,
    is_relative: bool,
    is_filament_relative: bool,
    speed: f32,
}

pub(crate) struct Reader {
    pub flavor: Flavor,
    filament_diameter: f32,
    load_time: f32,
    changer: Option<FilamentChanger>,
    retraction: FirmwareRetraction,
    height_offset: f32,

    limits: Limits,
    printing: Limited,
    retracting: Limited,
    traveling: Limited,

    /// How much filament is fed, compared with what the G-code says.
    flow: f32,

    /// The one being read, counted from one.
    pub line: u32,

    /// How many of them were moves.
    move_lines: u32,
    layer: u32,
    pub is_inches: bool,
    pub is_relative: bool,
    pub is_filament_relative: bool,
    pub from: Axes,
    pub to: Axes,

    /// Where the G-code's own zero is.
    origin: Axes,

    /// Repetier can go back to a place.
    kept: Option<(Axes, f32)>,

    /// Klipper can go back to many.
    states: BTreeMap<String, State>,
    pub speed: f32,

    role: Role,
    is_wiping: bool,
    is_preparation: bool,
    has_filament: bool,

    /// The last that the G-code chose, though there is only the first.
    tool: u32,
    has_measured_bed: bool,

    /// After the print, what the printer waits for does not count.
    is_at_end: bool,

    /// As the comments say. Zero until they do.
    told_width: f32,
    told_height: f32,
    width: f32,
    height: f32,
    area: f32,
    last_printed_height: f32,
    fan: f32,
    temperature: f32,
    pressure_advance: f32,

    /// Whether an outer wall is being printed, and where it began.
    is_on_outer_wall: bool,
    wall_start: Option<[f32; 3]>,

    last: Side,
    planner: Planner,
    moves: Vec<Move>,
}

impl Reader {
    fn new(printer: &Printer) -> Self {
        let flavor = printer.flavor;
        let limits = if flavor == Flavor::Repetier { USUAL_LIMITS } else { printer.limits };
        let has_least_speeds = !matches!(flavor, Flavor::Repetier | Flavor::RepRapFirmware);
        let travel = if flavor.has_travel_acceleration() { limits.travel as f32 } else { 0.0 };

        Self {
            flavor,
            filament_diameter: printer.filament_diameter as f32,
            load_time: printer.load_time as f32,
            changer: printer.changer,
            retraction: printer.retraction,
            height_offset: printer.height_offset as f32,
            limits: Limits {
                accelerations: limits.accelerations.map(|value| value as f32),
                speeds: limits.speeds.map(|value| value as f32),
                jerks: limits.jerks.map(|value| value as f32),
                junction_deviation: limits.junction_deviation as f32,
                least_speeds: printer.least_speeds.map(|value| if has_least_speeds { value as f32 } else { 0.0 }),
            },
            printing: Limited::new(limits.printing as f32, USUAL_ACCELERATION),
            retracting: Limited::new(limits.retracting as f32, USUAL_ACCELERATION),
            traveling: Limited::new(travel, USUAL_TRAVEL_ACCELERATION),
            flow: 1.0,
            line: 0,
            move_lines: 0,
            layer: 0,
            is_inches: false,
            is_relative: false,
            is_filament_relative: false,
            from: Axes::default(),
            to: Axes::default(),
            origin: Axes::default(),
            kept: None,
            states: BTreeMap::new(),
            speed: 0.0,
            role: Role::Unknown,
            is_wiping: false,
            is_preparation: false,
            has_filament: false,
            tool: 0,
            has_measured_bed: false,
            is_at_end: false,
            told_width: 0.0,
            told_height: 0.0,
            width: 0.0,
            height: 0.0,
            area: 0.0,
            last_printed_height: 0.0,
            fan: 0.0,
            temperature: 0.0,
            pressure_advance: 0.0,
            is_on_outer_wall: false,
            wall_start: None,
            last: Side::default(),
            planner: Planner::new((flavor == Flavor::Klipper).then(Klipper::default)),
            moves: Vec::new(),
        }
    }

    fn finish(mut self) -> Simulation {
        for wipe in self.moves.iter_mut().filter(|step| step.kind == MoveKind::Wipe) {
            (wipe.width, wipe.height) = (WIPE_SIZE, WIPE_SIZE);
        }

        self.planner.end(&mut self.moves);

        Simulation {
            moves: self.moves,
            time: self.planner.time as f32,
            preparation_time: self.planner.preparation,
            first_layer_time: self.planner.first_layer,
        }
    }

    fn read(&mut self, line: Line) -> Result<(), SimulationError> {
        self.line += 1;
        self.from = self.to;

        let command = line.command();

        if let Some(comment) = line.comment() {
            self.read_comment(comment);

            return Ok(());
        }

        // Commands may be in small letters, but not in both.
        let in_capitals = command.to_ascii_uppercase();

        let is_klipper = self.flavor == Flavor::Klipper;

        if is_klipper {
            match &in_capitals[..] {
                "SET_VELOCITY_LIMIT" => {
                    return {
                        self.limit_as_klipper(line);

                        Ok(())
                    };
                }
                "SET_PRESSURE_ADVANCE" => {
                    self.pressure_advance = line.last_setting("ADVANCE").unwrap_or(self.pressure_advance);

                    return Ok(());
                }
                "SAVE_GCODE_STATE" => {
                    self.keep_state(line);

                    return Ok(());
                }
                "RESTORE_GCODE_STATE" => {
                    self.restore_state(line);

                    return Ok(());
                }
                _ => {}
            }
        }

        if command != in_capitals && command.bytes().any(|byte| byte.is_ascii_uppercase()) {
            return Ok(());
        }

        let number = |letter| line.number(letter);

        match &in_capitals[..] {
            "G0" | "G1" => self.go(line.move_words()),
            "G2" => return self.go_around(line, true),
            "G3" => return self.go_around(line, false),
            "G4" => self.seconds_of(line).into_iter().for_each(|seconds| self.stop(seconds)),
            "M400" => {
                let seconds = self.seconds_of(line);

                // Klipper stops even if it is not told to wait.
                if (is_klipper || seconds.is_some()) && !(self.is_at_end && seconds.is_some()) {
                    self.stop(seconds.unwrap_or(0.0));
                }
            }
            "G10" if self.flavor == Flavor::RepRapFirmware && self.is_about_tool(line) => {
                if number('P').is_none_or(|tool| tool as i32 == 0) {
                    self.temperature = number('S').map_or(self.temperature, |temperature| temperature.max(0.0));
                }
            }
            "G10" => self.retract(-self.retraction.length, self.retraction.speed),
            "G11" => {
                self.retract(self.retraction.length + self.retraction.return_extra, self.retraction.return_speed);
            }
            "G20" => self.is_inches = true,
            "G21" => self.is_inches = false,
            "G22" => self.add(MoveKind::Retract),
            "G23" => self.add(MoveKind::Unretract),
            "G28" => {
                let named = line.homed_axes();
                let is_all = named == [false; 3];
                let [x, y, z] = named.map(|is_named| (is_named || is_all).then_some(0.0));
                self.go(Words { axes: [x, y, z, None], ..Words::default() });
            }
            // Some printers do it in parts, with a command for each.
            "G29" => {
                if !self.has_measured_bed {
                    self.has_measured_bed = true;
                    self.stop(BED_LEVELING);
                }
            }
            "G90" => self.is_relative = false,
            "G91" => self.is_relative = true,
            "G92" => self.count_from(line.move_words()),
            "M1" => self.stop(0.0),
            "M82" => self.is_filament_relative = false,
            "M83" => self.is_filament_relative = true,
            "M104" => self.heat(line, number('S')),
            "M106" => {
                // Without a number it is the one that cools the print.
                if !line.has('P') || line.move_words().index == Some(1.0) {
                    self.fan = number('S').map_or(100.0, |speed| (100.0 / 255.0) * speed);
                }
            }
            "M107" => self.fan = 0.0,
            "M190" if is_klipper => self.stop(0.0),
            "M109" => {
                if is_klipper {
                    self.stop(0.0);
                }

                self.heat(line, number('R').or_else(|| number('S')));
            }
            "M132" => {
                for (axis, letter) in ['X', 'Y', 'Z', 'E'].into_iter().enumerate() {
                    if line.has(letter) {
                        self.origin[axis] = 0.0;
                    }
                }
            }
            "M191" if number('S').is_some_and(|temperature| temperature > 40.0) => self.stop(CHAMBER_HEATING),
            "M201" => {
                let scale = if self.is_inches && self.flavor != Flavor::RepRapFirmware { MM_PER_INCH } else { 1.0 };
                change(&mut self.limits.accelerations, line, scale);
            }
            "M203" if self.flavor != Flavor::Repetier => {
                let scale = if self.flavor == Flavor::RepRapFirmware { PER_SECOND } else { 1.0 };
                change(&mut self.limits.speeds, line, scale);
            }
            "M204" if is_klipper => {
                let least = || Some(number('P')?.min(number('T')?));
                number('S').or_else(least).into_iter().for_each(|value| self.accelerate_as_klipper(value));
            }
            "M204" => {
                if let Some(both) = number('S') {
                    self.printing.set(both);
                    self.traveling.set(both);
                    number('T').into_iter().for_each(|value| self.retracting.set(value));
                } else {
                    number('P').into_iter().for_each(|value| self.printing.set(value));
                    number('R').into_iter().for_each(|value| self.retracting.set(value));
                    number('T').into_iter().for_each(|value| self.traveling.set(value));
                }
            }
            "M205" => {
                if let Some(both) = line.move_words().axes[0] {
                    self.limits.jerks[1] = both as f32;
                }

                change(&mut self.limits.jerks, line, 1.0);

                self.limits.least_speeds = [
                    number('S').unwrap_or(self.limits.least_speeds[0]),
                    number('T').unwrap_or(self.limits.least_speeds[1]),
                ];

                self.limits.junction_deviation = number('J').unwrap_or(self.limits.junction_deviation);
            }
            "M221" => {
                if let (Some(percent), None) = (number('S'), number('T')) {
                    self.flow = percent * 0.01;
                }
            }
            "M401" if self.flavor == Flavor::Repetier => self.kept = Some((self.from, self.speed)),
            "M402" if self.flavor == Flavor::Repetier => self.go_back(line),
            "M566" => change(&mut self.limits.jerks, line, PER_SECOND),
            "M572" => self.pressure_advance = number('S').unwrap_or(self.pressure_advance).max(0.0),
            // It stays chosen, so `T0` does not load it again.
            "M702" if line.has('C') => self.stop(0.0),
            "M900" => self.pressure_advance = number('K').unwrap_or(self.pressure_advance).max(0.0),
            "M6211" => self.change_filament(line),
            "SYNC" => {
                if let Some(seconds) = number('T') {
                    self.stop(seconds);
                }
            }
            command => {
                let tool = command.strip_prefix('T').unwrap_or_default();
                let digits = tool.bytes().take_while(u8::is_ascii_digit).count();

                if let Some(tool) = tool[..digits].parse().ok().filter(|tool| *tool <= LAST_TOOL) {
                    self.tool = tool;

                    // There is only the first.
                    if tool == 0 {
                        self.load();
                    }
                }
            }
        }

        Ok(())
    }

    /// The slicer says what it does in comments, with nothing before them.
    fn read_comment(&mut self, comment: &str) {
        if let Some(role) = comment.strip_prefix("TYPE:") {
            self.role = Role::named(role);

            if self.role == Role::OuterWall {
                self.watch_outer_wall(true);
            }

            self.is_preparation = self.role == Role::Custom && self.move_lines == 0;
        } else if comment.starts_with("WIPE_START") {
            self.is_wiping = true;
        } else if comment.starts_with("WIPE_END") {
            self.is_wiping = false;
        } else if let Some(height) = comment.strip_prefix("HEIGHT:") {
            self.told_height = told(height).unwrap_or(self.told_height);
        } else if let Some(width) = comment.strip_prefix("WIDTH:") {
            self.told_width = told(width).unwrap_or(self.told_width);
        } else if comment == "LAYER_CHANGE" {
            self.layer += 1;
        } else if comment == " MACHINE_END_GCODE_START" {
            self.is_at_end = true;
        }
    }

    /// How long a command tells the printer to wait.
    fn seconds_of(&self, line: Line) -> Option<f32> {
        line.number('S').or_else(|| line.number('P').map(|value| (f64::from(value) * 0.001) as f32))
    }

    /// RepRapFirmware's G10 says something of a tool, when it says anything.
    fn is_about_tool(&self, line: Line) -> bool {
        let [x, y, z, _] = line.move_words().axes;
        ['P', 'R', 'S', 'L'].into_iter().any(|letter| line.has(letter)) || [x, y, z].iter().any(Option::is_some)
    }

    fn heat(&mut self, line: Line, temperature: Option<f32>) {
        // Another tool may be meant, and the one in use is the first whatever its number.
        let is_ours = |tool: f32| tool as i32 == self.tool as i32 || tool >= 0.0 && tool as u32 == 0;

        if let Some(temperature) = temperature.filter(|_| line.number('T').is_none_or(is_ours)) {
            self.temperature = temperature;
        }
    }

    /// Here the G-code may go beyond what the printer's profile says.
    fn accelerate_as_klipper(&mut self, acceleration: f32) {
        if acceleration > 0.0 {
            self.printing.value = acceleration;
            self.traveling.value = acceleration;
        }
    }

    fn limit_as_klipper(&mut self, line: Line) {
        const STEADY_SHARE: &str = "MINIMUM_CRUISE_RATIO";
        let is_share = |value: f32| (0.0..1.0).contains(&value);

        // It replaces the older way to say the same.
        let has_share =
            line.number_parameters().any(|(name, value)| name.eq_ignore_ascii_case(STEADY_SHARE) && is_share(value));

        for (name, value) in line.number_parameters() {
            let klipper = self.planner.klipper.iter_mut();

            match &name.to_ascii_uppercase()[..] {
                "ACCEL" => self.accelerate_as_klipper(value),
                STEADY_SHARE if is_share(value) => klipper.for_each(|klipper| klipper.set_steady_share(value)),
                "ACCEL_TO_DECEL" if value > 0.0 && !has_share => klipper.for_each(|klipper| klipper.set_braking(value)),
                "SQUARE_CORNER_VELOCITY" => self.limits.jerks[..2].fill(value),
                "VELOCITY" if value > 0.0 => self.limits.speeds[..2].fill(value),
                _ => {}
            }
        }
    }

    fn keep_state(&mut self, line: Line) {
        let state = State {
            origin: self.origin,
            place: self.to,
            is_relative: self.is_relative,
            is_filament_relative: self.is_filament_relative,
            speed: self.speed,
        };

        self.states.insert(name_of_state(line), state);
    }

    fn restore_state(&mut self, line: Line) {
        let Some(state) = self.states.get(&name_of_state(line)).cloned() else { return };

        self.origin[..E].copy_from_slice(&state.origin[..E]);

        // It may go back, too.
        if line.parameter("MOVE").is_some_and(|text| text != "0") {
            let speed = line.parameter("MOVE_SPEED").and_then(leading_number);
            let speed = speed.filter(|speed| speed.is_finite() && *speed > 0.0).unwrap_or(state.speed);
            let axis = |axis: usize| Some(state.place[axis] - state.origin[axis]);

            self.is_relative = false;
            self.go_to([axis(0), axis(1), axis(2), None], Some(f64::from(speed) / f64::from(PER_SECOND)), false);
        }

        self.is_relative = state.is_relative;
        self.is_filament_relative = state.is_filament_relative;
        self.speed = state.speed;
        // The filament stays where it is, and is counted as it was. OrcaSlicer keeps fewer digits of it.
        self.origin[E] = state.origin[E];
        self.to[E] = f64::from(state.place[E] as f32);
    }

    fn stop(&mut self, seconds: f32) {
        self.planner.stop(&mut self.moves, seconds, None);
    }

    /// The printer knows itself how to pull the filament back.
    fn retract(&mut self, length: f64, speed: f64) {
        // It is none of the G-code's own moves.
        self.move_lines = self.move_lines.wrapping_sub(1);
        let speed_before = self.speed;

        self.go(Words {
            axes: [None, None, None, Some(f64::from(length as f32))],
            speed: Some(f64::from((speed * 60.0) as f32)),
            ..Words::default()
        });

        self.speed = speed_before;
    }

    fn count_from(&mut self, words: Words) {
        let scale = if self.is_inches { MM_PER_INCH } else { 1.0 };

        for axis in 0..E {
            if let Some(value) = words.axes[axis] {
                self.origin[axis] = self.to[axis] - f64::from(value as f32 * scale);
            }
        }

        match words.axes[E] {
            // Counting on from a large number would lose the small steps.
            Some(value) => self.to[E] = f64::from(value as f32 * scale),
            None => self.stop(0.0),
        }

        if words.axes == [None; 4] && !words.has_unknown {
            self.origin = self.to;
        }
    }

    fn go_back(&mut self, line: Line) {
        let Some((place, speed)) = self.kept else { return };

        // OrcaSlicer takes no notice of which axes and what speed the command names, but for this.
        if !['X', 'Y', 'Z'].into_iter().any(|axis| line.has(axis)) {
            for (from, place) in self.from.iter_mut().zip(place).take(E) {
                *from = f64::from(place as f32);
            }
        }

        self.from[E] = f64::from(place[E] as f32);
        self.speed = speed;
    }

    fn change_filament(&mut self, line: Line) {
        let Some(changer) = self.changer else { return };
        let length = line.number('L').filter(|length| *length > 0.0);
        let tool = line.number('T').filter(|tool| *tool >= 0.0 && tool.round() == 0.0);
        let (Some(length), Some(_)) = (length, tool) else { return };

        self.temperature = line.number('S').unwrap_or(self.temperature);
        self.load_time = changer.time(line, length, [self.from[0], self.from[1]]);
        self.load();
    }

    fn load(&mut self) {
        if self.has_filament {
            return;
        }

        self.has_filament = true;
        self.add(MoveKind::ToolChange);

        // The time goes to this, and not to whichever move is next.
        self.planner.push(Block {
            kind: MoveKind::ToolChange,
            index: self.moves.len() - 1,
            is_first_layer: self.layer <= 1,
            is_preparation: self.is_preparation,
            course: Course::default(),
            wanted_speed: 0.0,
            most_start_speed: 0.0,
            safe_speed: 0.0,
            is_long: false,
            has_changed: false,
            outlook: Outlook::default(),
        });

        self.planner.stop(&mut self.moves, self.load_time, Some(MoveKind::ToolChange));
    }

    /// Where a word of a command leads to.
    pub fn place(&self, axis: usize, value: Option<f64>) -> f64 {
        let Some(value) = value else { return self.from[axis] };
        let is_relative = self.is_relative || axis == E && self.is_filament_relative;
        let value = if self.is_inches { value * f64::from(MM_PER_INCH) } else { value };

        if is_relative { self.from[axis] + value } else { self.origin[axis] + value }
    }

    fn go(&mut self, words: Words) {
        // Klipper's numbers keep all their digits, as the turns between short moves are small.
        let is_klipper = self.flavor == Flavor::Klipper;
        let kept = |value: f64| if is_klipper { value } else { f64::from(value as f32) };
        self.go_to(words.axes.map(|value| value.map(kept)), words.speed.map(kept), false);
    }

    /// Part of an arc has the height of the line that the arc is.
    pub fn go_to(&mut self, axes: [Option<f64>; 4], speed: Option<f64>, is_in_arc: bool) {
        self.move_lines = self.move_lines.wrapping_add(1);

        for (axis, value) in axes.into_iter().enumerate() {
            self.to[axis] = self.place(axis, value);
        }

        if let Some(speed) = speed {
            self.speed = (speed * f64::from(PER_SECOND)) as f32;
        }

        let by: Axes = std::array::from_fn(|axis| self.to[axis] - self.from[axis]);

        if by.iter().all(|by| by.abs() as f32 == 0.0) {
            return;
        }

        let is_up = by[2] != 0.0;
        let is_across = by[0] != 0.0 || by[1] != 0.0;

        let kind = if self.is_wiping {
            MoveKind::Wipe
        } else if by[E] > 0.0 && is_across {
            MoveKind::Extrude
        } else if is_across || is_up {
            MoveKind::Travel
        } else if by[E] < 0.0 {
            MoveKind::Retract
        } else {
            MoveKind::Unretract
        };

        if kind == MoveKind::Extrude {
            self.measure_line(by, is_in_arc);
        }

        // A seam comes first, so that the time goes to the move. OrcaSlicer's goes to the seam.
        self.find_seam(kind);
        self.plan(by, kind);
        self.planner.advance(&mut self.moves);
        self.add(kind);
    }

    /// How wide and high the line is, as the slicer said or from how much filament it takes.
    fn measure_line(&mut self, by: Axes, is_in_arc: bool) {
        let length = (by[0] * by[0] + by[1] * by[1] + by[2] * by[2]).sqrt() as f32;
        let radius = 0.5 * self.filament_diameter;
        let volume = (f64::from(PI as f32 * (radius * radius)) * by[E]) as f32;

        self.area = volume / length;

        if self.told_height > 0.0 {
            self.height = self.told_height;
        } else if !is_in_arc && self.to[2] > f64::from(self.last_printed_height) + LEAST {
            self.height = (self.to[2] - f64::from(self.last_printed_height)) as f32;
        }

        if self.height == 0.0 {
            self.height = USUAL_HEIGHT;
        }

        if self.to[2] == 0.0 {
            self.to[2] = f64::from(self.height);
        }

        if !is_in_arc {
            self.last_printed_height = self.to[2] as f32;
        }

        let filament_area = |radius: f32| f64::from((PI * f64::from(radius * radius)) as f32);
        let of_rectangle = |radius| by[E] * filament_area(radius) / f64::from(length * self.height);

        self.width = if self.told_width > 0.0 {
            self.told_width
        } else {
            match self.role {
                Role::OuterWall => of_rectangle(1.05 * radius) as f32,
                // Nothing presses them flat.
                Role::Bridge | Role::InternalBridge | Role::Unknown => {
                    (f64::from(self.filament_diameter) * (by[E] / f64::from(length)).sqrt()) as f32
                }
                _ => (of_rectangle(radius) + f64::from((1.0 - 0.25 * PI) as f32 * self.height)) as f32,
            }
        };

        if self.width == 0.0 {
            self.width = USUAL_WIDTH;
        }

        self.width = self.width.min(f32::max(2.0, 4.0 * self.height));
    }

    /// How fast the move may go, and how fast it may start.
    fn plan(&mut self, by: Axes, kind: MoveKind) {
        let squared = (by[0] * by[0] + by[1] * by[1] + by[2] * by[2]) as f32;
        let length = if squared > 0.0 { squared.sqrt() } else { by[E].abs() as f32 };
        let per_length = 1.0 / length;
        let is_only_filament = by[..E] == [0.0; 3];

        let mut speed = self.speed.max(self.limits.least_speeds[usize::from(by[E] == 0.0)]);
        let mut direction = [by[0], by[1], by[2]].map(|by| by as f32);

        if !is_only_filament {
            let size = size_of(direction);
            direction = direction.map(|part| part / size);
        }

        let is_klipper = self.flavor == Flavor::Klipper;

        if is_klipper {
            let most = self.limits.speeds[0];

            if most > 0.0 && !is_only_filament {
                speed = speed.min(most);
            }
        } else if let Some(most) = self.fastest_around(by, direction) {
            speed = speed.min(most);
        }

        // Klipper has one limit for X and Y together, and one for the filament where that is not fed along a line.
        let is_line = by[E] >= 0.0 && (by[0] != 0.0 || by[1] != 0.0);
        let has_limit = |axis: usize| !is_klipper || axis == 2 || axis == E && !is_line;

        let feeds = |speed: f32| {
            let mut feeds: Axes = by.map(|by| f64::from(speed) * by * f64::from(per_length));
            feeds[E] *= f64::from(self.flow);

            feeds
        };

        let mut feeds = feeds(speed);
        let mut factor: f32 = 1.0;

        for (axis, (feed, most)) in feeds.iter().zip(self.limits.speeds).enumerate() {
            if *feed != 0.0 && most != 0.0 && has_limit(axis) {
                factor = factor.min((f64::from(most) / feed.abs()) as f32);
            }
        }

        speed *= factor;

        if factor < 1.0 {
            feeds = feeds.map(|feed| feed * f64::from(factor));
        }

        let mut acceleration = match kind {
            _ if is_klipper && is_only_filament => {
                let most = self.limits.accelerations[E];

                if most > 0.0 { most } else { self.retracting.value }
            }
            _ if is_klipper => self.printing.value,
            MoveKind::Travel => self.traveling.value,
            _ if is_only_filament => self.retracting.value,
            _ => self.printing.value,
        };

        for (axis, (by, most)) in by.iter().zip(self.limits.accelerations).enumerate() {
            // Elsewhere, OrcaSlicer takes no limit for one of zero.
            if !has_limit(axis) || is_klipper && most <= 0.0 {
                continue;
            }

            let part = by.abs() * f64::from(per_length);

            if f64::from(acceleration) * by.abs() * f64::from(per_length) > f64::from(most) {
                acceleration = (f64::from(most) / part) as f32;
            }
        }

        let course = Course { length, acceleration, ..Course::default() };

        let mut side =
            Side { speed, safe_speed: 0.0, feeds, direction, wide_direction: with_length_one(by.map(|by| by as f32)) };

        let before = self.planner.last().filter(|_| self.last.speed > 0.0001);
        let mut outlook = Outlook::default();
        let mut most_start_speed = 0.0;
        let deviation = self.limits.junction_deviation;

        if let Some(klipper) = &self.planner.klipper {
            let braking = klipper.braking_of(self.printing.value);
            outlook.deviation = deviation_of_klipper(self.limits.jerks[0], self.printing.value);
            outlook.gain = 2.0 * length * acceleration.min(braking);

            if let Some(before) = before {
                let (start, most) = (before.most_start_speed, &before.course);
                let reachable = (start * start + 2.0 * most.length * most.acceleration).sqrt();
                let corner = as_klipper(&self.last, &side, before, &course, outlook.deviation);
                let steady = before.outlook.most_start + before.outlook.gain;

                most_start_speed = corner.min(reachable);
                outlook.most_start = (most_start_speed * most_start_speed).min(steady);
            }
        } else if self.flavor == Flavor::Marlin && deviation > 0.0 {
            if before.is_some() {
                most_start_speed = by_deviation(&self.last, &side, &course, deviation, self.limits.accelerations);
            }
        } else {
            let jerks = self.limits.jerks;
            let over = feeds.iter().zip(jerks).filter(|(feed, jerk)| feed.abs() > f64::from(*jerk));

            side.safe_speed = over.fold(speed, |safe, (_, jerk)| safe.min(jerk));
            most_start_speed = if before.is_some() { by_jerk(&self.last, &side, jerks) } else { side.safe_speed };
        }

        let safe_speed = side.safe_speed;
        let fastest = fastest_start(acceleration, safe_speed, length);

        let mut block = Block {
            kind,
            index: self.moves.len(),
            is_first_layer: self.layer <= 1,
            is_preparation: self.is_preparation,
            course: Course { start_speed: most_start_speed.min(fastest), end_speed: safe_speed, ..course },
            wanted_speed: speed,
            most_start_speed,
            safe_speed,
            is_long: speed <= fastest,
            has_changed: true,
            outlook,
        };

        block.plan();

        self.planner.push(block);
        self.last = side;
    }

    /// Curves come as many short lines. What pulls outwards in them is kept below the acceleration.
    fn fastest_around(&self, by: Axes, direction: [f32; 3]) -> Option<f32> {
        let flat = |[x, y, _]: [f32; 3]| {
            let squared = x * x + y * y;
            let size = squared.sqrt();

            (squared > 0.0).then(|| [x / size, y / size])
        };

        let (before, after) = (flat(self.last.direction)?, flat(direction)?);
        let change = [after[0] - before[0], after[1] - before[1]];
        let change = (change[0] * change[0] + change[1] * change[1]).sqrt();

        // Neither a straight line nor a corner.
        if !(change < 0.5 && change > 0.00001) {
            return None;
        }

        let dot = before[0] * after[0] + before[1] * after[1];
        let cross = before[0] * after[1] - before[1] * after[0];
        let angle = atan2(cross.into(), dot.into()) as f32;
        let sine_of_half = ((1.0 - cosf(angle)) * 0.5).sqrt();
        let radius = ((by[0] * by[0] + by[1] * by[1]).sqrt() * 0.5 / f64::from(sine_of_half)) as f32;

        Some((self.printing.value * radius).sqrt())
    }

    /// How much the speed of each axis may change at once.
    fn jerks(&self, acceleration: f32) -> [f32; 4] {
        let deviation = self.limits.junction_deviation;

        if self.flavor != Flavor::Marlin || deviation <= 0.0 {
            return self.limits.jerks;
        }

        // Marlin 2 says how far corners may be rounded instead.
        self.limits.accelerations.map(|most| {
            let acceleration = if acceleration <= 0.0 { self.printing.value } else { acceleration };

            let acceleration = match (most > 0.0, acceleration > 0.0) {
                (true, true) => acceleration.min(most),
                (true, false) => most,
                _ => acceleration,
            };

            if acceleration > 0.0 { (deviation * acceleration * 2.5).sqrt() } else { 0.0 }
        })
    }

    fn watch_outer_wall(&mut self, is_on: bool) {
        if is_on && !self.is_on_outer_wall {
            self.wall_start = None;
        }

        self.is_on_outer_wall = is_on;
    }

    /// An outer wall that ends about where it began has a seam there.
    fn find_seam(&mut self, kind: MoveKind) {
        /// A quarter of a millimetre, squared.
        const NEAR: f32 = 0.0625;

        let is_outer_wall = kind == MoveKind::Extrude && self.role == Role::OuterWall;
        let place = self.moves.last().map_or([0.0; 3], |last| last.to);

        if is_outer_wall {
            self.watch_outer_wall(true);
            self.wall_start.get_or_insert(place);

            return;
        }

        if !self.is_on_outer_wall || kind == MoveKind::Extrude && self.role == Role::Overhang {
            return;
        }

        let Some(start) = self.wall_start else { return };
        let away: [f32; 3] = std::array::from_fn(|axis| place[axis] - start[axis]);

        if away.into_iter().map(|by| by * by).sum::<f32>() < NEAR {
            let to = self.to;
            let middle: [f32; 3] = std::array::from_fn(|axis| 0.5 * (place[axis] + start[axis]));

            self.to[..E].copy_from_slice(&[middle[0], middle[1], middle[2] + self.height_offset].map(f64::from));
            self.add(MoveKind::Seam);
            // OrcaSlicer keeps fewer digits of it.
            self.to = [f64::from(to[0] as f32), f64::from(to[1] as f32), f64::from(to[2] as f32), to[E]];
        }

        self.watch_outer_wall(false);
    }

    /// Adds a move from `from` to `to`.
    fn add(&mut self, kind: MoveKind) {
        let by: Axes = std::array::from_fn(|axis| self.to[axis] - self.from[axis]);
        let [x, y, z, e] = by.map(|by| by.abs() as f32 > 0.0);

        let acceleration = match kind {
            MoveKind::Travel => self.traveling.value,
            MoveKind::Retract | MoveKind::Unretract => self.retracting.value,
            _ => self.printing.value,
        };

        let jerks = self.jerks(acceleration);

        let jerk = match (x, y, z, e) {
            (false, false, false, true) => jerks[E],
            (false, false, true, _) => jerks[2],
            (true, false, ..) => jerks[0],
            (false, true, ..) => jerks[1],
            _ => jerks[0].min(jerks[1]),
        };

        let layer = self.layer.max(1) - 1;
        let [to_x, to_y, to_z] = [self.to[0], self.to[1], self.to[2] - f64::from(self.height_offset)];

        // A seam belongs to the wall before it.
        let line = match self.moves.last() {
            Some(last) if kind == MoveKind::Seam => last.line,
            _ => self.line,
        };

        self.moves.push(Move {
            line,
            kind,
            role: self.role,
            layer,
            is_preparation: self.is_preparation,
            to: [to_x, to_y, to_z].map(|value| value as f32),
            filament: by[E] as f32,
            speed: self.speed,
            width: self.width,
            height: self.height,
            area: self.area,
            fan: self.fan,
            temperature: self.temperature,
            pressure_advance: self.pressure_advance,
            acceleration,
            jerk,
            time: 0.0,
            course: Course::default(),
        });
    }
}

fn name_of_state(line: Line) -> String {
    line.parameter("NAME").unwrap_or("default").to_owned()
}

/// The length of a vector, added up as OrcaSlicer's library does.
pub(crate) fn size_of([x, y, z]: [f32; 3]) -> f32 {
    (x * x + y * y + z * z).sqrt()
}

/// A number that is the whole rest of a comment.
fn told(text: &str) -> Option<f32> {
    text.parse().ok().filter(|number: &f32| number.is_finite())
}

/// Sets those of four numbers that a command names.
fn change(numbers: &mut [f32; 4], line: Line, scale: f32) {
    for (number, value) in numbers.iter_mut().zip(line.move_words().axes) {
        *number = value.map_or(*number, |value| value as f32 * scale);
    }
}
