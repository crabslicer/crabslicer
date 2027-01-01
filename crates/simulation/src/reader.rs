// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.4.2: GCodeProcessor.cpp.

//! Goes through the commands and keeps what the printer would know: where it is, how fast it may go, how warm it is.

use std::f64::consts::PI;

use crabslicer_gcode::{Flavor, MachineLimits};
use crabslicer_geometry::math::{atan2, cosf};

use crate::line::{Line, Words};
use crate::planner::{Block, LEAST, Planner, fastest_start};
use crate::{Course, FirmwareRetraction, Move, MoveKind, Printer, Role, Simulation, SimulationError};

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

/// How the last move went, for the corner after it.
#[derive(Default)]
struct Last {
    speed: f32,
    safe_speed: f32,
    /// Of the filament.
    feed: f64,
    direction: [f32; 3],
}

pub(crate) struct Reader {
    pub flavor: Flavor,
    filament_diameter: f32,
    load_time: f32,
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
    pub speed: f32,

    role: Role,
    is_wiping: bool,
    is_preparation: bool,
    has_filament: bool,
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

    last: Last,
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
            speed: 0.0,
            role: Role::Unknown,
            is_wiping: false,
            is_preparation: false,
            has_filament: false,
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
            last: Last::default(),
            planner: Planner::default(),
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

        if let Some(comment) = line.raw.strip_prefix(';') {
            self.read_comment(comment);
            return Ok(());
        }

        // Commands may be in small letters, but not in both.
        let in_capitals = command.to_ascii_uppercase();

        if self.flavor == Flavor::Klipper {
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
            "G4" | "M400" => {
                let seconds = number('S').or_else(|| number('P').map(|value| (f64::from(value) * 0.001) as f32));

                if let Some(seconds) = seconds {
                    self.stop(seconds);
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
                let named = ['X', 'Y', 'Z'].map(|axis| line.has(axis));
                let is_all = named == [false; 3];
                let [x, y, z] = named.map(|is_named| (is_named || is_all).then_some(0.0));
                self.go(Words { axes: [x, y, z, None], ..Words::default() });
            }
            "G29" => self.stop(BED_LEVELING),
            "G90" => self.is_relative = false,
            "G91" => self.is_relative = true,
            "G92" => self.count_from(line.move_words()),
            "M1" => self.stop(0.0),
            "M82" => self.is_filament_relative = false,
            "M83" => self.is_filament_relative = true,
            "M104" => self.temperature = number('S').unwrap_or(self.temperature),
            "M106" => {
                // Without a number it is the one that cools the print.
                if !line.has('P') || line.move_words().index == Some(1.0) {
                    self.fan = number('S').map_or(100.0, |speed| (100.0 / 255.0) * speed);
                }
            }
            "M107" => self.fan = 0.0,
            "M109" => match (number('R'), number('T')) {
                (Some(temperature), Some(tool)) if (0.0..1.0).contains(&tool) => self.temperature = temperature,
                (Some(_), Some(_)) => {}
                (Some(temperature), None) => self.temperature = temperature,
                (None, _) => self.temperature = number('S').unwrap_or(self.temperature),
            },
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
                    self.limits.jerks[1] = both;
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
            "SYNC" => {
                if let Some(seconds) = number('T') {
                    self.stop(seconds);
                }
            }
            command => {
                let tool = command.strip_prefix('T').unwrap_or_default();
                let digits = tool.bytes().take_while(u8::is_ascii_digit).count();

                // There is only the first.
                if tool[..digits].parse() == Ok(0_u32) {
                    self.load();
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
        }
    }

    fn limit_as_klipper(&mut self, line: Line) {
        if let Some(corner) = line.setting("SQUARE_CORNER_VELOCITY") {
            self.limits.jerks[..2].fill(corner);
        }

        if let Some(acceleration) = line.setting("ACCEL") {
            self.printing.set(acceleration);
            self.traveling.set(acceleration);
        }

        if let Some(speed) = line.setting("VELOCITY") {
            self.limits.speeds[..2].fill(speed);
        }
    }

    fn stop(&mut self, seconds: f32) {
        self.planner.stop(&mut self.moves, seconds, None);
    }

    /// The printer knows itself how to pull the filament back.
    fn retract(&mut self, length: f64, speed: f64) {
        // It is none of the G-code's own moves.
        self.move_lines = self.move_lines.wrapping_sub(1);
        self.go(Words {
            axes: [None, None, None, Some(length as f32)],
            speed: Some((speed * 60.0) as f32),
            ..Words::default()
        });
    }

    fn count_from(&mut self, words: Words) {
        let scale = if self.is_inches { MM_PER_INCH } else { 1.0 };

        for axis in 0..E {
            if let Some(value) = words.axes[axis] {
                self.origin[axis] = self.to[axis] - f64::from(value * scale);
            }
        }

        match words.axes[E] {
            // Counting on from a large number would lose the small steps.
            Some(value) => self.to[E] = f64::from(value * scale),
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
        self.go_to(words.axes.map(|value| value.map(f64::from)), words.speed.map(f64::from), false);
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

        if let Some(most) = self.fastest_around(by, direction) {
            speed = speed.min(most);
        }

        let feeds = |speed: f32| {
            let mut feeds: Axes = by.map(|by| f64::from(speed) * by * f64::from(per_length));
            feeds[E] *= f64::from(self.flow);
            feeds
        };
        let mut feeds = feeds(speed);
        let mut factor: f32 = 1.0;

        for (feed, most) in feeds.iter().zip(self.limits.speeds) {
            if *feed != 0.0 && most != 0.0 {
                factor = factor.min((f64::from(most) / feed.abs()) as f32);
            }
        }

        speed *= factor;

        if factor < 1.0 {
            feeds = feeds.map(|feed| feed * f64::from(factor));
        }

        let mut acceleration = match kind {
            MoveKind::Travel => self.traveling.value,
            _ if is_only_filament => self.retracting.value,
            _ => self.printing.value,
        };

        for (by, most) in by.iter().zip(self.limits.accelerations) {
            let part = by.abs() * f64::from(per_length);

            if f64::from(acceleration) * by.abs() * f64::from(per_length) > f64::from(most) {
                acceleration = (f64::from(most) / part) as f32;
            }
        }

        let jerks = self.jerks(self.printing.value);
        let mut safe_speed = speed;

        for (feed, jerk) in feeds.iter().zip(jerks) {
            if feed.abs() > f64::from(jerk) {
                safe_speed = safe_speed.min(jerk);
            }
        }

        let most_start_speed = self.corner_speed(speed, safe_speed, direction, feeds[E], jerks);
        let fastest = fastest_start(acceleration, safe_speed, length);

        let mut block = Block {
            kind,
            index: self.moves.len(),
            is_first_layer: self.layer <= 1,
            is_preparation: self.is_preparation,
            course: Course {
                length,
                acceleration,
                start_speed: most_start_speed.min(fastest),
                end_speed: safe_speed,
                ..Course::default()
            },
            wanted_speed: speed,
            most_start_speed,
            safe_speed,
            is_long: speed <= fastest,
            has_changed: true,
        };
        block.plan();

        self.planner.push(block);
        self.last = Last { speed, safe_speed, feed: feeds[E], direction };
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

    /// The fastest that the head may go around the corner from the last move to this one.
    fn corner_speed(&self, speed: f32, safe_speed: f32, direction: [f32; 3], feed: f64, jerks: [f32; 4]) -> f32 {
        let last = &self.last;

        if self.planner.is_empty() || last.speed <= 0.0001 {
            return safe_speed;
        }

        let was_faster = last.speed > speed;
        let slower = if was_faster { speed / last.speed } else { last.speed / speed };
        let mut corner = if was_faster { speed } else { last.speed };
        let mut factor: f32 = 1.0;
        let mut is_limited = false;

        let mut change: [f32; 3] = std::array::from_fn(|axis| {
            let mut out = last.speed * last.direction[axis];

            if was_faster {
                out *= slower;
            }

            (speed * direction[axis] - out).abs()
        });

        for axis in 0..3 {
            if change[axis] > jerks[axis] {
                factor *= jerks[axis] / change[axis];
                change = change.map(|change| change * factor);
                is_limited = true;
            }
        }

        let (mut out, mut into) = (last.feed as f32, feed as f32);

        if was_faster {
            out *= slower;
        }

        if is_limited {
            out *= factor;
            into *= factor;
        }

        // The filament may go on the same way, or turn around.
        let change = if out > into {
            if into > 0.0 || out < 0.0 { out - into } else { out.max(-into) }
        } else if into < 0.0 || out > 0.0 {
            into - out
        } else {
            into.max(-out)
        };

        if change > jerks[E] {
            factor *= jerks[E] / change;
            is_limited = true;
        }

        if is_limited {
            corner *= factor;
        }

        // When it has to slow down that much anyway, stopping and starting again is as fast.
        let threshold = corner * 0.99;

        if last.safe_speed > threshold && safe_speed > threshold { safe_speed } else { corner }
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
        *number = value.map_or(*number, |value| value * scale);
    }
}
