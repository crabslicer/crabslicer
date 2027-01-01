// SPDX-License-Identifier: AGPL-3.0-only

//! Follows G-code with the port and with OrcaSlicer's own estimator, and compares every move and its time. The G-code
//! is that of a model on every printer, and then random commands that no slicer would put together.

use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use crabslicer_mesh::TriangleMesh;
use crabslicer_profiles::{Plan, Settings};
use crabslicer_simulation::{Course, Move, MoveKind, Role, Simulation, simulate};

use crate::whole::{Task, make, tasks, texts_of};
use crate::{Failure, read_model};

/// What reference/times.cpp gives for each move.
const NUMBERS: usize = 20;
const NAMES: [&str; NUMBERS] = [
    "line",
    "kind",
    "role",
    "layer",
    "extra",
    "x",
    "y",
    "z",
    "filament",
    "speed",
    "width",
    "height",
    "area",
    "fan",
    "temperature",
    "pressure advance",
    "acceleration",
    "jerk",
    "time",
    "real speed",
];
type Row = [f32; NUMBERS];

const Z: usize = 7;
const JERK: usize = 17;
const TIME: usize = 18;
const REAL_SPEED: usize = 19;

/// In the order of OrcaSlicer's numbers for them.
const ROLES: [Role; 20] = [
    Role::Unknown,
    Role::InnerWall,
    Role::OuterWall,
    Role::Overhang,
    Role::Sparse,
    Role::Solid,
    Role::Top,
    Role::Bottom,
    Role::Ironing,
    Role::Bridge,
    Role::InternalBridge,
    Role::Gap,
    Role::Skirt,
    Role::Brim,
    Role::Support,
    Role::SupportInterface,
    Role::SupportTransition,
    Role::PrimeTower,
    Role::Custom,
    Role::Mixed,
];

fn row(step: &Move) -> Row {
    let kind = match step.kind {
        MoveKind::Retract => 1,
        MoveKind::Unretract => 2,
        MoveKind::Seam => 3,
        MoveKind::ToolChange => 4,
        MoveKind::Travel => 8,
        MoveKind::Wipe => 9,
        MoveKind::Extrude => 10,
    };

    let role = ROLES.iter().position(|role| *role == step.role).unwrap_or(ROLES.len());
    let [x, y, z] = step.to;

    [
        step.line as f32,
        kind as f32,
        role as f32,
        step.layer as f32,
        0.0,
        x,
        y,
        z,
        step.filament,
        step.speed,
        step.width,
        step.height,
        step.area,
        step.fan,
        step.temperature,
        step.pressure_advance,
        step.acceleration,
        step.jerk,
        step.time,
        0.0,
    ]
}

fn is_path(step: &Move) -> bool {
    matches!(step.kind, MoveKind::Extrude | MoveKind::Travel | MoveKind::Wipe)
}

/// Where OrcaSlicer splits a move to show its speed, with the speed there, and the speed at its end.
fn speeds(course: &Course, from: [f32; 3], to: [f32; 3]) -> (Vec<([f32; 3], f32)>, f32) {
    const LEAST: f64 = 1e-4;
    let wide = |value: f32| f64::from(value);
    let Course { length, top_speed, end_speed, fast_from, slow_from, .. } = *course;
    let mut splits = Vec::new();

    let mut split = |at: f32| {
        let part = at / length;
        let place: [f32; 3] = std::array::from_fn(|axis| (1.0 - part) * from[axis] + part * to[axis]);

        let is_apart = |other: [f32; 3]| {
            let [x, y, z]: [f32; 3] = std::array::from_fn(|axis| place[axis] - other[axis]);

            wide((x * x + y * y + z * z).sqrt()) > LEAST
        };

        if is_apart(from) && is_apart(to) {
            splits.push((place, top_speed));
        }
    };

    if LEAST < wide(fast_from) && wide(fast_from) < wide(length) - LEAST {
        split(fast_from);
    }

    let slows_down = wide(length - slow_from) > LEAST;

    if slows_down && wide(slow_from) > wide(fast_from) + LEAST {
        split(slow_from);
    }

    let is_steady = wide(((slow_from - fast_from) - length).abs()) < LEAST;

    (splits, if is_steady || !slows_down { top_speed } else { end_speed })
}

/// The first seam, and the move that its wall begins after, if that is still part of the start G-code.
fn seam_from_preparation(moves: &[Move]) -> Option<(usize, usize)> {
    let is_wall = |step: &Move| step.kind == MoveKind::Extrude && step.role == Role::OuterWall;
    let start = moves.iter().position(is_wall)?.checked_sub(1).filter(|start| moves[*start].is_preparation)?;
    let seam = moves.iter().position(|step| step.kind == MoveKind::Seam)?;

    // Another wall may have come first, without a seam.
    moves[start + 1..seam].iter().all(|step| step.kind == MoveKind::Extrude).then_some((start, seam))
}

/// OrcaSlicer has no seam where the height of the start G-code, as it has it, is too far from that of the wall. Takes
/// such a seam away, and gives the original's row that stands in its place.
fn take_far_seam(moves: &mut Vec<Move>, original: &[Row]) -> Option<usize> {
    let (start, seam) = seam_from_preparation(moves)?;
    let mut given = original.iter().enumerate().filter(|(_, row)| row[4] == 0.0);
    let (from, to) = (moves[start].to, moves[seam - 1].to);
    let by = [to[0] - from[0], to[1] - from[1], to[2] - given.nth(start)?.1[Z]];

    if by.iter().map(|by| by * by).sum::<f32>() < 0.0625 {
        return None;
    }

    let (index, given) = given.nth(seam - start - 1)?;
    moves.remove(seam);
    // Digits are lost at a seam, and so the move after one seems to go somewhere.
    moves.get_mut(seam)?.jerk = given[JERK];

    Some(index)
}

/// The port's moves as OrcaSlicer has them. `original` are its own, for what is different on purpose.
fn as_original(moves: &[Move], original: &[Row]) -> Vec<Row> {
    let mut rows: Vec<Row> = moves.iter().map(row).collect();
    let mut given = original.iter().filter(|row| row[4] == 0.0);
    let mut splits = vec![Vec::new(); moves.len()];

    // During the start G-code, OrcaSlicer puts all moves at the height of the first layer.
    for (row, step) in rows.iter_mut().zip(moves) {
        if let Some(given) = given.next().filter(|_| step.is_preparation && step.kind != MoveKind::Seam) {
            row[Z] = given[Z];
        }
    }

    if let Some((start, seam)) = seam_from_preparation(moves) {
        rows[seam][Z] = 0.5 * (rows[seam - 1][Z] + rows[start][Z]);
    }

    let place = |row: &Row| [row[5], row[6], row[7]];

    for index in 0..moves.len() {
        let step = &moves[index];

        // OrcaSlicer gives the time of the move after a seam to the seam, and no real speed to either.
        if index > 0 && moves[index - 1].kind == MoveKind::Seam {
            rows[index - 1][TIME] = step.time;
            rows[index][TIME] = 0.0;
            continue;
        }

        // The last move may be left without a time.
        if !is_path(step) || step.course.length == 0.0 {
            continue;
        }

        let from = index.checked_sub(1).map_or([0.0; 3], |before| place(&rows[before]));
        let (places, end) = speeds(&step.course, from, place(&rows[index]));
        splits[index] = places;
        rows[index][REAL_SPEED] = end;

        if index > 0 && !is_path(&moves[index - 1]) {
            rows[index - 1][REAL_SPEED] = step.course.start_speed;
        }

        // Unless the time was already worked out before the seam was there.
        if moves.get(index + 1).is_some_and(|next| next.kind == MoveKind::Seam) {
            rows[index + 1][REAL_SPEED] = end;
        }
    }

    let mut all = Vec::new();

    for (row, splits) in rows.into_iter().zip(splits) {
        for (place, speed) in splits {
            let mut split = row;
            split[4] = 1.0;
            split[5..8].copy_from_slice(&place);
            split[TIME] = 0.0;
            split[REAL_SPEED] = speed;
            all.push(split);
        }

        all.push(row);
    }

    all
}

fn follow(reference: &Path, job: &Path, settings: &Settings, gcode: &str) -> Result<([f32; 3], Vec<Row>), Failure> {
    let mut text: String = texts_of(settings).map(|(key, text)| format!("{key}\t{text}\n")).collect();
    let _ = write!(text, "\n{gcode}");
    std::fs::write(job, text)?;

    let output = Command::new(reference).arg(job).output()?;

    if !output.status.success() {
        return Err(format!("the reference failed: {}", output.status).into());
    }

    let numbers: Vec<f32> = output.stdout.as_chunks().0.iter().map(|bytes| f32::from_ne_bytes(*bytes)).collect();
    let (times, rows) = numbers.split_first_chunk().ok_or("nothing from the reference")?;

    Ok((*times, rows.as_chunks().0.to_vec()))
}

/// What differs first, if anything does.
fn difference(simulation: &Simulation, times: [f32; 3], original: &[Row], gcode: &str) -> Option<String> {
    /// How many moves the digits matter for that are lost at a seam.
    const SHAKEN: usize = 10;

    let mut moves = simulation.moves.clone();
    let taken = take_far_seam(&mut moves, original);
    let is_shaken = |index: usize| taken.is_some_and(|taken| (taken..taken + SHAKEN).contains(&index));
    let own = as_original(&moves, original);

    for (index, (own, original)) in own.iter().zip(original).enumerate() {
        for (number, name) in NAMES.iter().enumerate() {
            let is_seam = original[1] == 3.0;
            // Some of the numbers of a split are shown in between, and its filament and time have no meaning.
            let is_shown = original[4] == 0.0 || number < 8 || number == REAL_SPEED;
            let is_early_seam = is_seam && number == REAL_SPEED && original[number] == 0.0;

            let is_near = is_shaken(index) && (own[number] - original[number]).abs() < 1e-5 * original[number].abs();

            if is_shown && !is_early_seam && !is_near && own[number] != original[number] {
                let line = gcode.lines().nth(original[0] as usize - 1).unwrap_or_default();

                return Some(format!(
                    "move {index}, {name}: original {:?}, port {:?}, at line {} “{line}”",
                    original[number], own[number], original[0]
                ));
            }
        }
    }

    if own.len() != original.len() {
        return Some(format!("{} moves, not {}", own.len(), original.len()));
    }

    let own = [simulation.time, simulation.preparation_time, simulation.first_layer_time];

    (own != times)
        .then(|| format!("times in total, to prepare and of the first layer: original {times:?}, port {own:?}"))
}

enum Outcome {
    Same { moves: usize, seconds: f32 },
    Different(String),
    NotMade,
}

fn compare_gcode(reference: &Path, job: &Path, plan: &Plan, gcode: &str) -> Result<Outcome, Failure> {
    let simulation = simulate(gcode, &plan.printer(), &|| false)?;
    let (times, rows) = follow(reference, job, &plan.settings, gcode)?;

    Ok(match difference(&simulation, times, &rows, gcode) {
        Some(what) => Outcome::Different(what),
        None => Outcome::Same { moves: simulation.moves.len(), seconds: simulation.time },
    })
}

struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;

        (self.0 >> 8) % limit
    }

    fn one<T: Copy>(&mut self, choices: &[T]) -> T {
        choices[self.below(choices.len() as u64) as usize]
    }

    /// Up to `limit`, in thousandths.
    fn number(&mut self, limit: u64) -> f64 {
        self.below(limit * 1000 + 1) as f64 / 1000.0
    }

    fn settings(&mut self, mut settings: Settings) -> Result<Settings, Failure> {
        // The settings are written with six digits.
        let mut set = |key: &str, value: f64| {
            let value = if value < 100.0 { value } else { value.round() };

            settings.set(key, &format!("{value},{value}"))
        };

        for (name, low, high) in [("acceleration", 50, 20_000), ("speed", 3, 500), ("jerk", 0, 20)] {
            for axis in ["x", "y", "z", "e"] {
                set(&format!("machine_max_{name}_{axis}"), low as f64 + self.number(high))?;
            }
        }

        for name in ["extruding", "retracting", "travel"] {
            let value = self.number(10_000) * self.below(4).min(1) as f64;
            set(&format!("machine_max_acceleration_{name}"), value)?;
        }

        set("machine_max_junction_deviation", self.one(&[0.0, 0.0, 0.013, 0.08]))?;
        set("machine_min_extruding_rate", self.one(&[0.0, 0.0, 15.0]))?;
        set("machine_min_travel_rate", self.one(&[0.0, 0.0, 25.0]))?;

        for (key, values) in [
            ("gcode_flavor", &["marlin", "marlin2", "klipper", "reprapfirmware", "repetier"][..]),
            ("machine_load_filament_time", &["0", "17"]),
            ("printer_model", &["any", "Elegoo Centauri Carbon", "elegoo centauri 2", "Elegoo Neptune"]),
            ("z_offset", &["0", "0", "-0.15"]),
            ("filament_diameter", &["1.75", "2.85"]),
            ("retraction_length", &["0.8", "5"]),
            ("retract_restart_extra", &["0", "0.1"]),
            ("deretraction_speed", &["0", "35"]),
        ] {
            settings.set(key, self.one(values))?;
        }

        Ok(settings)
    }

    fn gcode(&mut self) -> String {
        const TYPES: [&str; 9] = [
            "Outer wall",
            "Outer wall",
            "Inner wall",
            "Overhang wall",
            "Bridge",
            "Sparse infill",
            "Skirt",
            "Custom",
            "something else",
        ];

        let mut lines = String::new();
        let mut say = |line: String| lines.push_str(&(line + "\n"));
        let count = self.one(&[3, 40, 400, 1500]);
        let usual = self.one(&[0.02, 0.4, 6.0, 60.0]);
        // Every tenth one or so waits after the print, too.
        let end = self.below(10 * count);
        let (mut at, mut heading, mut turn, mut height) = ([100.0, 100.0], 0.0_f64, 0.1, 0.2);
        let mut ring: Option<([f64; 2], u64)> = None;

        say(self.one(&["M83", "M83", "M82"]).into());

        for index in 0..count {
            if index == end {
                say("; MACHINE_END_GCODE_START".into());
            }

            let [s, t] = [self.number(3), self.number(200)];
            let small = self.number(1) * 0.05 * usual;

            // A loop that ends where it began.
            if let Some((start, left)) = ring {
                if left == 0 {
                    say(format!("G1 X{:.3} Y{:.3} E{small:.5}", start[0], start[1]));
                    say(self.one(&["G1 E-.8 F1800", ";WIPE_START\nG1 X90 E-.3\n;WIPE_END", "G1 X80 Y80 F9000"]).into());
                    (at, ring) = (start, None);
                    continue;
                }

                ring = Some((start, left - 1));
            }

            match if ring.is_some() { 0 } else { self.below(70) } {
                0..=39 => {
                    if self.below(12) == 0 {
                        turn = self.one(&[0.0, 0.05, 0.2, -0.4, 1.5, 3.1]);
                    }

                    heading += turn;
                    let length = usual * (0.1 + self.number(1));
                    at = [at[0] + length * heading.cos(), at[1] + length * heading.sin()];

                    let speed =
                        if self.below(8) == 0 { format!(" F{}", 60 + self.below(18_000)) } else { String::new() };

                    let filament = if self.below(6) > 0 { format!(" E{small:.5}") } else { String::new() };
                    say(format!("G1 X{:.3} Y{:.3}{filament}{speed}", at[0], at[1]));
                }
                40 | 41 => {
                    let (x, y) = (self.number(40) - 20.0, self.number(40) - 20.0);
                    let command = self.one(&["G2", "G3"]);
                    let (i, j) = (self.number(20) - 10.0, self.number(20) - 10.0);
                    let place = self.one(&["", "", "xy", "xyz"]);

                    let middle = match self.below(3) {
                        // With nowhere to go, a radius says nothing.
                        0 if !place.is_empty() => format!("R{:.3}", i * 5.0),
                        1 => format!("I{i:.3}"),
                        _ => format!("I{i:.3} J{j:.3}"),
                    };

                    at = if place.is_empty() { at } else { [at[0] + x, at[1] + y] };

                    let to = match place {
                        "" => String::new(),
                        "xy" => format!("X{:.3} Y{:.3} ", at[0], at[1]),
                        _ => format!("X{:.3} Y{:.3} Z{height:.2} ", at[0], at[1]),
                    };

                    say(format!("{command} {to}{middle} E{small:.5} F{}", 300 + self.below(9000)));
                }
                42..=44 => {
                    height += 0.2;
                    say(format!(";LAYER_CHANGE\n;Z:{height:.2}\n;HEIGHT:0.2\nG1 Z{height:.2} F720"));
                }
                45..=47 => say(format!(";TYPE:{}", self.one(&TYPES))),
                48 => say(format!(";WIDTH:{s}")),
                49 => say(format!(";HEIGHT:{}", self.one(&["0", "0.3", "oops"]))),
                50 | 51 => {
                    say(";TYPE:Outer wall".into());
                    say(format!("G1 X{:.3} Y{:.3} F7800", at[0], at[1]));
                    ring = Some((at, 3 + self.below(20)));
                }
                52 => say(format!("G1 E-{s:.3} F{}", 600 + self.below(3000))),
                53 => say(format!("G1 E{s:.3}")),
                54 => say(format!("{} {}{s:.2}", self.one(&["G4", "G4", "M400"]), self.one(&["S", "P", "; "]))),
                55 => say(self
                    .one(&[
                        "G28", "G28 X", "G28 Z Y", "G28 xZ", "G28 X0", "G29", "M190 S60", "M1", "M191 S60", "M191 S30",
                        "M702 C",
                    ])
                    .into()),
                56 => say(self.one(&["G90", "G90", "G90", "G91\nG1 X1 Y2 Z.1 E.1\nG90", "M82", "M83"]).into()),
                57 => say(format!("G92 {}", self.one(&["E0", "E0", "E5.5", "X10 Y10", "A0", "", "Z1 E1"]))),
                58 => say(format!(
                    "M204 {}{}",
                    self.one(&["S", "P", "T", "R", "P900 T", "S700 T", "T900 P"]),
                    10.0 * t + 100.0
                )),
                59 => say(format!(
                    "M205 {}{:.2}",
                    self.one(&["X", "Y", "Z", "E", "X9 Y", "S", "T", "J0.0", "J0.0"]),
                    s * 4.0
                )),
                60 => say(format!("M566 {}{:.1}", self.one(&["X", "Y", "Z", "E"]), t * 3.0)),
                61 => say(format!("M201 {}{}", self.one(&["X", "Y", "Z", "E", "X500 Y"]), 20.0 * t + 50.0)),
                62 => say(format!("M203 {}{}", self.one(&["X", "Y", "Z", "E", "X50 Y"]), t + 2.0)),
                63 => say(format!(
                    "SET_VELOCITY_LIMIT {}{t}",
                    self.one(&[
                        "ACCEL=",
                        "VELOCITY=",
                        "SQUARE_CORNER_VELOCITY=",
                        "ACCEL=300 ACCEL_TO_DECEL=",
                        "Accel_To_Decel=",
                        "ACCEL_TO_DECEL=90 MINIMUM_CRUISE_RATIO = .",
                        "MINIMUM_CRUISE_RATIO=0.",
                        "MINIMUM_CRUISE_RATIO=",
                        "ACCEL=7e3 VELOCITY=-"
                    ])
                )),
                64 => say(format!("{}{s}", self.one(&["SET_PRESSURE_ADVANCE ADVANCE=", "M900 K", "M572 D0 S"]))),
                65 => say(format!(
                    "{}{t:.0}",
                    self.one(&[
                        "M104 S",
                        "M109 S",
                        "M106 S",
                        "M106 P1 S",
                        "M106 P2 S",
                        "M109 T0 R",
                        "M104 T1 S",
                        "M104 T2 S",
                        "G10 P0 R30 S",
                        "G10 P1 S",
                        "G10 S-"
                    ])
                )),
                66 => say(self
                    .one(&[
                        "M107",
                        "M106",
                        "g1 x5",
                        "G0 X100 Y100 F9000",
                        "T0",
                        "T1",
                        "T0",
                        "; text",
                        "T2",
                        " ;TYPE:Skirt",
                    ])
                    .into()),
                67 if self.below(2) == 0 => {
                    let [length, number] = [self.number(300), self.number(400)];

                    say(format!(
                        "M6211 L{length:.1} T0 {}{number:.1}",
                        self.one(&["", "K", "M", "N", "P", "S", "S200 R"])
                    ));
                }
                67 => say(self.one(&["G10", "G11", "G22", "G23", "M221 S95", "M221 S100", "SYNC T2"]).into()),
                68 => say(self
                    .one(&[
                        "M401",
                        "M402",
                        "M402 X F1200",
                        "G20\nG1 X4 Y4 E.1 F90\nG21",
                        "M132 X Y Z E",
                        "SAVE_GCODE_STATE",
                        "SAVE_GCODE_STATE NAME=a",
                        "RESTORE_GCODE_STATE",
                        "restore_gcode_state name=a MOVE=1",
                        "RESTORE_GCODE_STATE MOVE=1 MOVE_SPEED=70x NAME=a",
                        "RESTORE_GCODE_STATE NAME=b MOVE=1",
                    ])
                    .into()),
                _ => say(self.one(&[";WIPE_START", ";WIPE_END", ";WIPE_END"]).into()),
            }
        }

        // As any print does, this travels from the start G-code to the first line, where the heights are the same again.
        let is_first = |line: &&str| line.starts_with(";TYPE:") && *line != ";TYPE:Custom";

        if let Some(first) = lines.lines().find(is_first).map(|line| format!("{line}\n")) {
            lines = lines.replacen(&first, &format!("{first}G1 X90 Y95 F6000\n"), 1);
        }

        lines
    }
}

enum Job<'a> {
    Printer(&'a Task),
    Random(usize),
}

pub fn compare(reference: &Path, folder: &Path, model: &Path, rounds: &str) -> Result<bool, Failure> {
    let rounds: usize = rounds.parse()?;
    let mesh: TriangleMesh = read_model(model)?;
    let only = std::env::var("ONLY").unwrap_or_default();
    let tasks = tasks(folder)?;
    let base = tasks.iter().find(|task| Plan::from_settings(task.settings.clone()).is_ok()).ok_or("no printer")?;
    let printers = tasks.iter().filter(|task| task.name.contains(&only)).map(Job::Printer);
    // `ONLY="random 7"` is that one alone.
    let alone: Option<usize> = only.strip_prefix("random ").and_then(|round| round.parse().ok());
    let random = (0..rounds).filter(|round| alone.is_none_or(|alone| alone == *round));
    let all: Vec<Job> = printers.chain(random.map(Job::Random)).collect();

    let jobs = std::env::temp_dir().join(format!("crabslicer-times-{}", std::process::id()));
    std::fs::create_dir_all(&jobs)?;

    let run = |job: &Path, task: &Job| -> Result<Outcome, Failure> {
        match task {
            Job::Printer(task) => match make(&mesh, task)? {
                Ok(made) => compare_gcode(reference, job, &made.plan, &made.text()),
                Err(_) => Ok(Outcome::NotMade),
            },
            Job::Random(round) => {
                let mut random = Random(0x9e37_79b9_7f4a_7c15_u64.wrapping_mul(2 * *round as u64 + 1));
                let plan = Plan::from_settings(random.settings(base.settings.clone())?)?;

                compare_gcode(reference, job, &plan, &random.gcode())
            }
        }
    };

    let next = AtomicUsize::new(0);

    let work = |worker: usize| {
        let job = jobs.join(format!("{worker}.txt"));
        let mut outcomes = Vec::new();

        while let Some(task) = all.get(next.fetch_add(1, Ordering::Relaxed)) {
            let outcome = run(&job, task).unwrap_or_else(|failure| Outcome::Different(failure.to_string()));

            // With `DUMP=folder`, what the original was asked where something differs.
            if let (Some(folder), Outcome::Different(_)) = (std::env::var_os("DUMP"), &outcome) {
                let _ = std::fs::copy(&job, Path::new(&folder).join("times.txt"));
            }

            outcomes.push((task, outcome));
        }

        outcomes
    };

    let work = &work;
    // The reference runs beside each thread, and half the processors are left for other work.
    let workers = std::thread::available_parallelism().map_or(1, |count| count.get().div_ceil(2));

    let outcomes: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..workers).map(|worker| scope.spawn(move || work(worker))).collect();

        threads.into_iter().flat_map(|thread| thread.join().unwrap_or_default()).collect()
    });

    std::fs::remove_dir_all(&jobs)?;

    let (mut same, mut different, mut not_made, mut all_moves, mut all_hours) = ([0, 0], 0, 0, 0, 0.0);

    for (job, outcome) in &outcomes {
        match outcome {
            Outcome::Same { moves, seconds } => {
                same[usize::from(matches!(job, Job::Random(_)))] += 1;
                all_moves += moves;
                all_hours += f64::from(*seconds) / 3600.0;
            }
            Outcome::Different(what) => {
                different += 1;

                if different <= 20 {
                    match job {
                        Job::Printer(task) => println!("DIFFER {}: {what}", task.name),
                        Job::Random(round) => println!("DIFFER random {round}: {what}"),
                    }
                }
            }
            Outcome::NotMade => not_made += 1,
        }
    }

    println!(
        "{} prints and {} random G-codes identical, with {all_moves} moves that take {all_hours:.0} hours; \
         {different} differ, and {not_made} prints are not made",
        same[0], same[1]
    );

    Ok(different == 0 && all_moves > 0 && outcomes.len() == all.len())
}
