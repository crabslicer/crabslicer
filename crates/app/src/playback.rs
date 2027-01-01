// SPDX-License-Identifier: AGPL-3.0-only

//! What the printer does at any moment of a print, from its G-code.

use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use crabslicer_simulation::{Move, MoveKind, Role, Simulation};
use crabslicer_view::glam::Vec3;
use crabslicer_view::{LineKind, Mark, Moment, Print, Stroke};

/// Times and counts are kept for every so many steps, and added up from there.
const EVERY: usize = 256;

/// What a step is, as its number in [`KINDS`].
type Kind = u8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Line(LineKind),
    Travel,

    /// Goes back over a line with the filament pulled back.
    Wipe,
    Retraction,

    /// The filament is pushed forward again.
    Restart,
    Still,
}

const KINDS: [(&str, Group); 21] = [
    ("Outer wall", Group::Line(LineKind::OuterWall)),
    ("Inner wall", Group::Line(LineKind::InnerWall)),
    ("Overhang wall", Group::Line(LineKind::Overhang)),
    ("Sparse infill", Group::Line(LineKind::Sparse)),
    ("Internal solid infill", Group::Line(LineKind::Solid)),
    ("Top surface", Group::Line(LineKind::Top)),
    ("Bottom surface", Group::Line(LineKind::Bottom)),
    ("Bridge", Group::Line(LineKind::Bridge)),
    ("Internal bridge", Group::Line(LineKind::Bridge)),
    ("Skirt", Group::Line(LineKind::Other)),
    ("Brim", Group::Line(LineKind::Other)),
    ("Start and end", Group::Line(LineKind::Other)),
    ("Other line", Group::Line(LineKind::Other)),
    ("Travel", Group::Travel),
    ("Wipe", Group::Wipe),
    ("Retraction", Group::Retraction),
    ("Restart", Group::Restart),
    ("Loading filament", Group::Still),
    ("Nothing yet", Group::Still),
    ("Support", Group::Line(LineKind::Support)),
    ("Support interface", Group::Line(LineKind::SupportInterface)),
];
const TRAVEL: Kind = 13;
const NOTHING: Kind = 18;
/// Added to the kind where an outer wall ends where it began.
const SEAM: Kind = 0x80;

fn kind_of(step: &Move) -> Kind {
    match (step.kind, step.role) {
        (MoveKind::Extrude, Role::OuterWall) => 0,
        (MoveKind::Extrude, Role::InnerWall) => 1,
        (MoveKind::Extrude, Role::Overhang) => 2,
        (MoveKind::Extrude, Role::Sparse) => 3,
        (MoveKind::Extrude, Role::Solid) => 4,
        (MoveKind::Extrude, Role::Top) => 5,
        (MoveKind::Extrude, Role::Bottom) => 6,
        (MoveKind::Extrude, Role::Bridge) => 7,
        (MoveKind::Extrude, Role::InternalBridge) => 8,
        (MoveKind::Extrude, Role::Skirt) => 9,
        (MoveKind::Extrude, Role::Brim) => 10,
        (MoveKind::Extrude, Role::Custom) => 11,
        (MoveKind::Extrude, Role::Support) => 19,
        (MoveKind::Extrude, Role::SupportInterface) => 20,
        (MoveKind::Extrude, _) => 12,
        (MoveKind::Travel, _) => TRAVEL,
        (MoveKind::Wipe, _) => 14,
        (MoveKind::Retract, _) => 15,
        (MoveKind::Unretract, _) => 16,
        (MoveKind::ToolChange, _) => 17,
        (MoveKind::Seam, _) => NOTHING,
    }
}

/// What gives the lines their color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorBy {
    LineType,
    Speed,
    RealSpeed,
    Flow,
    LineWidth,
    LineHeight,
    LayerTime,

    /// So that one slow layer does not make all others look the same.
    LayerTimeLog,
    Fan,
    Temperature,
    Acceleration,
    Jerk,
    PressureAdvance,
}

impl ColorBy {
    /// Those with a value for each line, and so a scale of colors.
    pub const VALUES: [ColorBy; 12] = [
        ColorBy::Speed,
        ColorBy::RealSpeed,
        ColorBy::Flow,
        ColorBy::LineWidth,
        ColorBy::LineHeight,
        ColorBy::LayerTime,
        ColorBy::LayerTimeLog,
        ColorBy::Fan,
        ColorBy::Temperature,
        ColorBy::Acceleration,
        ColorBy::Jerk,
        ColorBy::PressureAdvance,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ColorBy::LineType => "Line type",
            ColorBy::Speed => "Speed",
            ColorBy::RealSpeed => "Real speed",
            ColorBy::Flow => "Flow",
            ColorBy::LineWidth => "Line width",
            ColorBy::LineHeight => "Line height",
            ColorBy::LayerTime => "Layer time",
            ColorBy::LayerTimeLog => "Layer time (logarithmic)",
            ColorBy::Fan => "Fan",
            ColorBy::Temperature => "Nozzle temperature",
            ColorBy::Acceleration => "Acceleration",
            ColorBy::Jerk => "Jerk",
            ColorBy::PressureAdvance => "Pressure advance",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            ColorBy::Speed => "As the G-code says",
            ColorBy::RealSpeed => "On average along each line, with speeding up and slowing down",
            ColorBy::Jerk => "How much the speed may change at once",
            ColorBy::Acceleration => "As the G-code says, before the limits of each axis",
            _ => "",
        }
    }

    /// A value with its unit.
    pub fn text(self, value: f32) -> String {
        match self {
            ColorBy::LineType => String::new(),
            ColorBy::Speed | ColorBy::RealSpeed => format!("{value:.0} mm/s"),
            ColorBy::Flow => format!("{value:.1} mm³/s"),
            ColorBy::LineWidth | ColorBy::LineHeight => format!("{value:.2} mm"),
            ColorBy::LayerTime | ColorBy::LayerTimeLog if value < 60.0 => format!("{value:.1} s"),
            ColorBy::LayerTime | ColorBy::LayerTimeLog => clock(value.into()),
            ColorBy::Fan => format!("{value:.0} %"),
            ColorBy::Temperature => format!("{value:.0} °C"),
            ColorBy::Acceleration => format!("{value:.0} mm/s²"),
            ColorBy::Jerk => format!("{value:.1} mm/s"),
            ColorBy::PressureAdvance => format!("{value:.3}"),
        }
    }
}

/// The values of the lines of a print, from the first color to the last.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    pub by: ColorBy,
    pub low: f32,
    pub high: f32,
}

impl Scale {
    /// Where a value is between low, 0, and high, 1.
    fn part(&self, value: f32) -> f32 {
        let part = match self.by {
            ColorBy::LayerTimeLog => (value / self.low).ln() / (self.high / self.low).ln(),
            _ => (value - self.low) / (self.high - self.low),
        };

        if self.is_flat() { 0.5 } else { part.clamp(0.0, 1.0) }
    }

    pub fn middle(&self) -> f32 {
        match self.by {
            ColorBy::LayerTimeLog => (self.low * self.high).sqrt(),
            _ => (self.low + self.high) / 2.0,
        }
    }

    /// Whether all lines have the same value.
    pub fn is_flat(&self) -> bool {
        self.low == self.high
    }
}

/// How long something takes in all, in seconds, and how much filament, in cubic millimetres.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Total {
    pub time: f64,
    pub volume: f64,
}

impl Total {
    fn add(&mut self, other: Total) {
        self.time += other.time;
        self.volume += other.volume;
    }
}

/// What a whole print takes, by what the printer does.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Totals {
    /// In the order of the kinds of lines.
    pub lines: [Total; LineKind::ALL.len()],
    pub travel: Total,
    pub wipe: Total,
    pub retraction: Total,
    pub restart: Total,

    /// Loading the filament.
    pub other: Total,
}

impl Totals {
    pub fn all(&self) -> Total {
        let mut all = Total::default();
        let others = [&self.travel, &self.wipe, &self.retraction, &self.restart, &self.other];
        self.lines.iter().chain(others).for_each(|total| all.add(*total));

        all
    }
}

/// One move of the printer, as small as it can be. In millimetres from the middle of the bed, and seconds.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct Step {
    /// It starts where the one before ends.
    pub to: [f32; 3],
    pub time: f32,

    /// Of the G-code, counted from one.
    pub line: u32,

    /// As the G-code says.
    pub speed: f32,

    /// Of the line, across it. Where there is no line, how many millimetres of filament are pushed forward.
    area: f32,

    /// In micrometres.
    width: u16,
    height: u16,
    kind: Kind,

    /// In percent.
    pub fan: u8,

    /// Of the nozzle, in degrees Celsius.
    temperature: u16,

    /// On average, without what the printer waits.
    real_speed: f32,

    /// In steps of 10 mm/s².
    acceleration: u16,

    /// In steps of 0.01 mm/s.
    jerk: u16,

    /// In steps of 0.0001.
    pressure_advance: u16,

    /// The real speed at the start, at most and at the end, in steps of 0.02 mm/s.
    speeds: [u16; 3],
}

impl Step {
    pub fn name(&self) -> &'static str {
        KINDS[usize::from(self.kind & !SEAM)].0
    }

    pub fn group(&self) -> Group {
        KINDS[usize::from(self.kind & !SEAM)].1
    }

    /// Width and height of a line, and how many cubic millimetres a second it takes.
    pub fn line_size(&self) -> Option<([f32; 2], f32)> {
        let size = [self.width, self.height].map(|length| f32::from(length) / 1000.0);
        matches!(self.group(), Group::Line(_)).then_some((size, self.area * self.speed))
    }
}

/// How the nozzle gets through a step: it waits, speeds up, goes on, and slows down. Each takes some seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Course {
    waiting: f32,
    rising: f32,
    steady: f32,
    falling: f32,

    /// At the start, at most and at the end, in millimetres a second.
    speeds: [f32; 3],
}

impl Course {
    fn new(step: &Step, length: f32) -> Self {
        let speeds @ [start, top, end] = step.speeds.map(|speed| f32::from(speed) / 50.0);
        let moving = if step.real_speed > 0.0 { (length / step.real_speed).min(step.time) } else { 0.0 };

        if moving <= 0.0 {
            return Self { waiting: step.time, ..Self::default() };
        }

        // At its top speed all the way, it would get this much farther.
        let missing = top * moving - length;
        let (up, down) = ((top - start).max(0.0), (top - end).max(0.0));
        let changes = up * up + down * down;

        let (rising, falling) = if missing > 0.0 && changes > 0.0 {
            let acceleration = changes / (2.0 * missing);
            let (rising, falling) = (up / acceleration, down / acceleration);
            // Speeds are rounded, so that both could take a little too long.
            let fit = (moving / (rising + falling)).min(1.0);

            (rising * fit, falling * fit)
        } else {
            (0.0, 0.0)
        };

        // Rounding must not make it less than nothing.
        let steady = (moving - rising - falling).max(0.0);

        Self { waiting: step.time - moving, rising, steady, falling, speeds }
    }

    /// The speed at each time where it begins to change otherwise.
    fn corners(&self) -> [[f32; 2]; 6] {
        let [start, top, end] = self.speeds;
        let moves = self.waiting;
        let is_fast = moves + self.rising;
        let slows = is_fast + self.steady;

        [[0.0, 0.0], [moves, 0.0], [moves, start], [is_fast, top], [slows, top], [slows + self.falling, end]]
    }

    fn speed(&self, seconds: f64) -> f32 {
        let corners = self.corners();
        // Of pieces that take no time, the last counts.
        let next = corners.iter().position(|[time, _]| f64::from(*time) > seconds);
        let Some(next) = next.filter(|next| *next > 0) else { return self.speeds[2] };
        let ([from, low], [to, high]) = (corners[next - 1], corners[next]);

        low + (high - low) * (seconds as f32 - from) / (to - from)
    }

    /// How far it is after some seconds, where the end is 1.
    fn part(&self, seconds: f64) -> f32 {
        let corners = self.corners();

        let far = |until: f32| -> f32 {
            let pieces = corners.windows(2).map(|piece| {
                let ([from, low], [to, high]) = (piece[0], piece[1]);
                let passed = (until - from).clamp(0.0, to - from);
                let speed = if to > from { low + (high - low) * passed / (to - from) } else { high };

                (low + speed) / 2.0 * passed
            });

            pieces.sum()
        };

        let whole = far(f32::INFINITY);

        if whole > 0.0 { (far(seconds as f32) / whole).min(1.0) } else { 1.0 }
    }
}

/// The real speed for a while, as part of a graph.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub group: Group,

    /// What the G-code asks for.
    pub wanted: f32,

    /// In seconds from now, and millimetres a second.
    pub points: [[f32; 2]; 6],
}

/// What a line of the G-code makes the nozzle do, which may take more than one step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Deed {
    pub group: Group,
    pub name: &'static str,

    /// In millimetres, as the others.
    pub length: f32,
    pub up: f32,

    /// It goes straight up or down.
    pub is_upright: bool,

    /// How much is pushed forward, where there is no line.
    pub filament: f32,

    /// What the G-code asks for, in millimetres a second.
    pub speed: f32,
}

/// How many steps are done, and for how many seconds the next has been going on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct At {
    pub done: usize,
    pub into: f64,
}

/// What came before a step.
#[derive(Clone, Copy, Default)]
struct Before {
    time: f64,
    lines: usize,
    travels: usize,
    wipes: usize,

    /// For each [`Mark`].
    marks: [usize; 3],
}

impl Before {
    fn add(&mut self, step: &Step) {
        self.time += f64::from(step.time);

        match step.group() {
            Group::Line(_) => self.lines += 1,
            Group::Travel => self.travels += 1,
            Group::Wipe => self.wipes += 1,
            Group::Retraction => self.marks[Mark::Retraction as usize] += 1,
            Group::Restart => self.marks[Mark::Restart as usize] += 1,
            Group::Still => {}
        }

        self.marks[Mark::Seam as usize] += usize::from(step.kind & SEAM != 0);
    }
}

/// What is shown besides the lines.
#[derive(Clone, Copy, Default)]
pub struct Extras {
    pub travels: bool,
    pub wipes: bool,

    /// Where the filament is pulled back, and where it is pushed forward again.
    pub retractions: bool,

    /// Of all layers so far.
    pub seams: bool,
    pub nozzle: bool,
}

pub struct Playback {
    steps: Vec<Step>,

    /// For each layer, the number of the first step after it.
    layer_ends: Vec<u32>,

    /// Where the nozzle is at first.
    origin: [f32; 3],
    before: Vec<Before>,
    layer_times: Vec<f32>,
    pub totals: Totals,
}

impl Playback {
    /// `middle` is that of the bed, as the printer counts.
    pub fn new(simulation: &Simulation, layers: usize, middle: [f32; 2]) -> Self {
        let mut layer_ends = Vec::with_capacity(layers);
        let mut steps = Vec::with_capacity(simulation.moves.len());
        let steps_of = |value: f32, in_one: f32| (value * in_one).round() as u16;
        let micrometres = |length: f32| steps_of(length, 1000.0);

        for step in &simulation.moves {
            if step.kind == MoveKind::Seam {
                // At the end of the wall, which is as good as the middle between its two ends.
                steps.last_mut().into_iter().for_each(|wall: &mut Step| wall.kind |= SEAM);
                continue;
            }

            while layer_ends.len() < (step.layer as usize).min(layers.saturating_sub(1)) {
                layer_ends.push(steps.len() as u32);
            }

            let [x, y, z] = step.to;
            let course = &step.course;
            let moving = course.time();
            let has_line = matches!(step.kind, MoveKind::Extrude | MoveKind::Wipe);

            steps.push(Step {
                to: [x - middle[0], y - middle[1], z],
                time: step.time,
                line: step.line,
                speed: step.speed,
                area: if has_line { step.area } else { step.filament },
                width: micrometres(step.width),
                height: micrometres(step.height),
                kind: kind_of(step),
                fan: step.fan.round() as u8,
                temperature: steps_of(step.temperature, 1.0),
                real_speed: if moving > 0.0 { course.length / moving } else { step.speed },
                acceleration: steps_of(step.acceleration, 0.1),
                jerk: steps_of(step.jerk, 100.0),
                pressure_advance: steps_of(step.pressure_advance, 10_000.0),
                speeds: [course.start_speed, course.top_speed, course.end_speed].map(|speed| steps_of(speed, 50.0)),
            });
        }

        layer_ends.resize(layers, steps.len() as u32);

        // What the printer waits for at the very end belongs to no move.
        let time: f64 = steps.iter().map(|step| f64::from(step.time)).sum();

        if let Some(last) = steps.last_mut() {
            last.time += (f64::from(simulation.time) - time).max(0.0) as f32;
        }

        Self::from_steps(steps, layer_ends, middle)
    }

    pub fn from_steps(steps: Vec<Step>, layer_ends: Vec<u32>, middle: [f32; 2]) -> Self {
        let mut now = Before::default();
        let mut before = Vec::with_capacity(steps.len() / EVERY + 2);
        let mut totals = Totals::default();
        let mut from = [-middle[0], -middle[1], 0.0];

        for (index, step) in steps.iter().enumerate() {
            if index.is_multiple_of(EVERY) {
                before.push(now);
            }

            now.add(step);

            let length = (0..3).map(|axis| f64::from(step.to[axis] - from[axis]).powi(2)).sum::<f64>().sqrt();
            let time = f64::from(step.time);
            from = step.to;

            match step.group() {
                Group::Line(kind) => {
                    totals.lines[kind as usize].add(Total { time, volume: length * f64::from(step.area) });
                }
                Group::Travel => totals.travel.time += time,
                Group::Wipe => totals.wipe.time += time,
                Group::Retraction => totals.retraction.time += time,
                Group::Restart => totals.restart.time += time,
                Group::Still => totals.other.time += time,
            }
        }

        before.push(now);

        let mut first = 0;

        let layer_times = layer_ends.iter().map(|&end| {
            let layer = &steps[first..end as usize];
            first = end as usize;

            layer.iter().map(|step| step.time).sum()
        });

        Self {
            layer_times: layer_times.collect(),
            totals,
            steps,
            layer_ends,
            origin: [-middle[0], -middle[1], 0.0],
            before,
        }
    }

    /// As the printer counts, and not from the middle of the bed.
    pub fn printer_place(&self, [x, y, z]: [f32; 3]) -> [f32; 3] {
        [x - self.origin[0], y - self.origin[1], z]
    }

    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    pub fn layer_ends(&self) -> &[u32] {
        &self.layer_ends
    }

    /// Of the whole print, in seconds.
    pub fn time(&self) -> f64 {
        self.before.last().map_or(0.0, |before| before.time)
    }

    fn before(&self, step: usize) -> Before {
        if step >= self.steps.len() {
            return self.before.last().copied().unwrap_or_default();
        }

        let mut before = self.before[step / EVERY];
        self.steps[step / EVERY * EVERY..step].iter().for_each(|step| before.add(step));

        before
    }

    pub fn time_at(&self, at: At) -> f64 {
        self.before(at.done).time + at.into
    }

    /// Where the print is after some more seconds.
    pub fn later(&self, at: At, seconds: f64) -> At {
        let wanted = self.time_at(at) + seconds;
        let mark = self.before.partition_point(|before| before.time <= wanted).saturating_sub(1);

        // What is done stays done.
        let mut done = (mark * EVERY).max(at.done).min(self.steps.len());
        let mut time = self.before(done).time;

        while let Some(step) = self.steps.get(done) {
            if time + f64::from(step.time) > wanted {
                return At { done, into: wanted - time };
            }

            time += f64::from(step.time);
            done += 1;
        }

        At { done, into: 0.0 }
    }

    /// The steps of a layer, counted from zero.
    pub fn layer(&self, layer: usize) -> Range<usize> {
        let end = |layer: usize| self.layer_ends.get(layer).map_or(self.steps.len(), |end| *end as usize);
        layer.checked_sub(1).map_or(0, end)..end(layer)
    }

    fn index(&self, at: At) -> Option<usize> {
        let index = if at.into > 0.0 { Some(at.done) } else { at.done.checked_sub(1) };
        index.filter(|index| *index < self.steps.len())
    }

    /// The step that the printer is on, or has just done.
    pub fn step(&self, at: At) -> Step {
        let still = Step { to: self.origin, kind: NOTHING, ..Step::zeroed() };
        self.index(at).map_or(still, |index| self.steps[index])
    }

    /// The value of that step.
    pub fn value_at(&self, at: At, by: ColorBy) -> Option<f32> {
        self.index(at).map(|index| self.value(index, by))
    }

    fn value(&self, index: usize, by: ColorBy) -> f32 {
        let step = &self.steps[index];

        match by {
            ColorBy::LineType => 0.0,
            ColorBy::Speed => step.speed,
            ColorBy::RealSpeed => step.real_speed,
            ColorBy::Flow => step.area * step.speed,
            ColorBy::LineWidth => f32::from(step.width) / 1000.0,
            ColorBy::LineHeight => f32::from(step.height) / 1000.0,
            ColorBy::LayerTime | ColorBy::LayerTimeLog => {
                let layer = self.layer_ends.partition_point(|end| *end as usize <= index);

                self.layer_times.get(layer).copied().unwrap_or_default()
            }
            ColorBy::Fan => step.fan.into(),
            ColorBy::Temperature => step.temperature.into(),
            ColorBy::Acceleration => f32::from(step.acceleration) * 10.0,
            ColorBy::Jerk => f32::from(step.jerk) / 100.0,
            ColorBy::PressureAdvance => f32::from(step.pressure_advance) / 10_000.0,
        }
    }

    /// From the lowest to the highest value among the lines of the model.
    pub fn scale(&self, by: ColorBy) -> Scale {
        let is_of_model = |step: &Step| matches!(step.group(), Group::Line(kind) if kind != LineKind::Other);
        let lines = self.steps.iter().enumerate().filter(|(_, step)| is_of_model(step));
        let values = lines.map(|(index, _)| self.value(index, by));
        let none = [f32::INFINITY, f32::NEG_INFINITY];
        let [low, high] = values.fold(none, |[low, high], value| [low.min(value), high.max(value)]);
        let [low, high] = if low <= high { [low, high] } else { [0.0; 2] };
        // What reads the same is the same.
        let high = if by.text(low) == by.text(high) { low } else { high };

        Scale { by, low, high }
    }

    /// The layer that it belongs to, counted from zero.
    pub fn layer_at(&self, at: At) -> usize {
        let index = if at.into > 0.0 { at.done } else { at.done.saturating_sub(1) };
        let layer = self.layer_ends.partition_point(|end| *end as usize <= index);

        layer.min(self.layer_ends.len().saturating_sub(1))
    }

    fn start(&self, step: usize) -> [f32; 3] {
        step.checked_sub(1).map_or(self.origin, |before| self.steps[before].to)
    }

    fn length(&self, step: usize) -> f32 {
        let (from, to) = (self.start(step), self.steps[step].to);
        (0..3).map(|axis| (to[axis] - from[axis]).powi(2)).sum::<f32>().sqrt()
    }

    fn course(&self, step: usize) -> Course {
        Course::new(&self.steps[step], self.length(step))
    }

    /// The real speed, where the nozzle moves.
    pub fn speed_now(&self, at: At) -> Option<f32> {
        let index = self.index(at).filter(|index| self.length(*index) > 0.0)?;
        Some(self.course(index).speed(if at.into > 0.0 { at.into } else { f64::INFINITY }))
    }

    /// The real speed from so many seconds before now until as many after.
    pub fn graph(&self, at: At, seconds: f32) -> Vec<Piece> {
        /// On each side, for prints of very short lines.
        const MOST: usize = 2000;

        let piece = |step: usize, start: f32| Piece {
            group: self.steps[step].group(),
            wanted: self.steps[step].speed,
            points: self.course(step).corners().map(|[time, speed]| [start + time, speed]),
        };

        let mut pieces = Vec::new();
        let now = -at.into as f32;
        let mut start = now;

        for step in (at.done.saturating_sub(MOST)..at.done).rev() {
            if start < -seconds {
                break;
            }

            start -= self.steps[step].time;
            pieces.push(piece(step, start));
        }

        pieces.reverse();
        start = now;

        for (index, step) in self.steps.iter().enumerate().skip(at.done).take(MOST) {
            if start > seconds {
                break;
            }

            pieces.push(piece(index, start));
            start += step.time;
        }

        pieces
    }

    /// What a line of the G-code makes the printer do, counted from one.
    pub fn steps_of_line(&self, line: usize) -> Range<usize> {
        let start = self.steps.partition_point(|step| (step.line as usize) < line);
        start..start + self.steps[start..].partition_point(|step| step.line as usize == line)
    }

    /// The same, all together.
    pub fn deed_of_line(&self, line: usize) -> Option<Deed> {
        let steps = self.steps_of_line(line);
        let last = &self.steps[steps.clone().last()?];
        let from = self.start(steps.start);

        Some(Deed {
            group: last.group(),
            name: last.name(),
            length: steps.clone().map(|step| self.length(step)).sum(),
            up: last.to[2] - from[2],
            is_upright: last.to[..2] == from[..2],
            filament: self.steps[steps].iter().map(|step| step.area).sum(),
            speed: last.speed,
        })
    }

    /// Where the nozzle is.
    pub fn nozzle(&self, at: At) -> [f32; 3] {
        let from = self.start(at.done);

        match self.steps.get(at.done) {
            Some(step) if at.into > 0.0 => {
                let part = self.course(at.done).part(at.into);
                debug_assert!(step.time > 0.0);

                std::array::from_fn(|axis| from[axis] + (step.to[axis] - from[axis]) * part)
            }
            _ => from,
        }
    }

    fn stroke(&self, index: usize, to: [f32; 3], scale: &Scale) -> Option<Stroke> {
        let (step, from) = (&self.steps[index], self.start(index));
        let Group::Line(kind) = step.group() else { return None };
        let ([width, height], _) = step.line_size()?;

        Some(Stroke {
            from: [from[0], from[1]],
            to: [to[0], to[1]],
            top: to[2],
            width,
            height,
            kind,
            value: scale.part(self.value(index, scale.by)),
        })
    }

    /// All of it, to draw.
    pub fn print(&self, scale: &Scale) -> Print {
        let mut print = Print::default();

        for (index, step) in self.steps.iter().enumerate() {
            let from = self.start(index);

            match step.group() {
                Group::Line(_) => self.stroke(index, step.to, scale).into_iter().for_each(|line| print.lines.add(line)),
                Group::Travel => print.add_travel(from, step.to),
                Group::Wipe => print.add_wipe(from, step.to),
                Group::Retraction => print.add_mark(Mark::Retraction, from),
                Group::Restart => print.add_mark(Mark::Restart, from),
                Group::Still => {}
            }

            if step.kind & SEAM != 0 {
                print.add_mark(Mark::Seam, step.to);
            }
        }

        print
    }

    /// What [`Playback::print`] shows at a moment. Only lines and seams are those of all layers so far.
    pub fn moment(&self, at: At, extras: Extras, scale: &Scale) -> Moment {
        let now = self.before(at.done);
        let layer = self.before(self.layer(self.layer_at(at)).start);
        let nozzle = self.nozzle(at);
        let from = self.start(at.done);
        let current = self.steps.get(at.done).filter(|_| at.into > 0.0);
        let range = |is_shown: bool, from: usize, to: usize| if is_shown { [from.min(to), to] } else { [0; 2] };

        let path =
            |is_shown: bool, group| current.filter(|step| is_shown && step.group() == group).map(|_| [from, nozzle]);

        let marks = |is_shown, mark: Mark| range(is_shown, layer.marks[mark as usize], now.marks[mark as usize]);

        Moment {
            lines: now.lines,
            line: current.and_then(|_| self.stroke(at.done, nozzle, scale)),
            travels: range(extras.travels, layer.travels, now.travels),
            travel: path(extras.travels, Group::Travel),
            wipes: range(extras.wipes, layer.wipes, now.wipes),
            wipe: path(extras.wipes, Group::Wipe),
            marks: [
                marks(extras.retractions, Mark::Retraction),
                marks(extras.retractions, Mark::Restart),
                range(extras.seams, 0, now.marks[Mark::Seam as usize]),
            ],
            nozzle: extras.nozzle.then_some(Vec3::from(nozzle)),
            ..Moment::default()
        }
    }
}

/// Finds the lines of a long text.
pub struct Text {
    /// Where every so many lines begin.
    starts: Vec<usize>,
    count: usize,
}

impl Text {
    pub fn new(text: &str) -> Self {
        let ends = text.bytes().enumerate().filter(|(_, byte)| *byte == b'\n').map(|(index, _)| index + 1);
        let mut starts = vec![0];
        let mut count = 0;

        for end in ends {
            count += 1;

            if count % EVERY == 0 {
                starts.push(end);
            }
        }

        // The last line may not have an end.
        Self { starts, count: count + usize::from(!text.is_empty() && !text.ends_with('\n')) }
    }

    /// How many lines there are.
    pub fn count(&self) -> usize {
        self.count
    }

    /// Where a line begins, counted from zero.
    pub fn start(&self, text: &str, line: usize) -> usize {
        let start = self.starts.get(line / EVERY).map_or(text.len(), |start| *start);
        let before = text[start..].split_inclusive('\n').take(line % EVERY).map(str::len);

        start + before.sum::<usize>()
    }

    /// The line that a byte is in.
    pub fn line_at(&self, text: &str, place: usize) -> usize {
        let mark = self.starts.partition_point(|start| *start <= place) - 1;
        let between = &text.as_bytes()[self.starts[mark]..place];

        mark * EVERY + between.iter().filter(|byte| **byte == b'\n').count()
    }

    /// The lines from one on, counted from zero. `text` is the same as before.
    pub fn lines<'a>(&self, text: &'a str, first: usize) -> impl Iterator<Item = &'a str> + use<'a> {
        let start = self.starts.get(first / EVERY).map_or(text.len(), |start| *start);
        text[start..].lines().skip(first % EVERY)
    }
}

/// Hours, minutes and seconds.
pub fn clock(seconds: f64) -> String {
    let seconds = seconds as u64;
    format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(x: f32, time: f32, kind: Kind) -> Step {
        // Each goes 10 mm at the same speed all the way.
        let real_speed = if time > 0.0 { 10.0 / time } else { 0.0 };
        let speeds = [(real_speed * 50.0) as u16; 3];
        let size = Step { width: 400, height: 200, real_speed, speeds, ..Step::zeroed() };

        Step { to: [x, 0.0, 0.2], time, line: 1, speed: 50.0, kind, ..size }
    }

    /// Two layers, each of a travel, a line, and a retraction that takes no time.
    fn playback() -> Playback {
        let layer = [step(10.0, 1.0, TRAVEL), step(20.0, 2.0, 0), step(20.0, 0.0, 15)];
        Playback::from_steps([layer, layer].concat(), vec![3, 6], [0.0; 2])
    }

    const PLAIN: Scale = Scale { by: ColorBy::LineType, low: 0.0, high: 0.0 };
    const ALL: Extras = Extras { travels: true, wipes: true, retractions: true, seams: true, nozzle: true };

    #[test]
    fn goes_on_as_time_does() {
        let playback = playback();
        let start = At::default();

        assert_eq!(playback.time(), 6.0);
        assert_eq!(playback.later(start, 0.5), At { done: 0, into: 0.5 });
        assert_eq!(playback.later(start, 2.0), At { done: 1, into: 1.0 });
        // The step that takes no time is done as well.
        assert_eq!(playback.later(start, 3.0), At { done: 3, into: 0.0 });
        assert_eq!(playback.later(start, 99.0), At { done: 6, into: 0.0 });
        assert_eq!(playback.later(At { done: 2, into: 0.0 }, 0.0).done, 3);
        assert_eq!(playback.time_at(At { done: 4, into: 0.5 }), 4.5);
    }

    #[test]
    fn shows_what_is_done() {
        let playback = playback();
        let moment = playback.moment(At { done: 1, into: 1.0 }, ALL, &PLAIN);

        assert_eq!((moment.lines, moment.travels, moment.marks[0]), (0, [0, 1], [0, 0]));
        assert_eq!(moment.line.map(|line| (line.from, line.to)), Some(([10.0, 0.0], [15.0, 0.0])));
        assert_eq!(moment.nozzle, Some(Vec3::new(15.0, 0.0, 0.2)));

        // Lines of the layers below stay, and travels do not.
        let moment = playback.moment(At { done: 6, into: 0.0 }, ALL, &PLAIN);

        assert_eq!((moment.lines, moment.travels, moment.marks[0]), (2, [1, 2], [1, 2]));
        assert_eq!(playback.print(&PLAIN).lines.len(), 2);

        let none = Extras::default();
        let moment = playback.moment(At { done: 0, into: 0.5 }, none, &PLAIN);

        assert_eq!((moment.travels, moment.travel, moment.nozzle), ([0; 2], None, None));
    }

    #[test]
    fn adds_up_time_and_filament() {
        let layer = [
            step(10.0, 1.0, TRAVEL),
            Step { area: 0.08, ..step(20.0, 2.0, 0) },
            Step { area: 0.1, ..step(50.0, 4.0, 3) },
            step(50.0, 0.5, 15),
            step(50.0, 0.25, 16),
        ];

        let playback = Playback::from_steps(layer.to_vec(), vec![5], [0.0; 2]);
        let totals = playback.totals;

        let is_near = |total: Total, time: f64, volume: f64| {
            assert!(total.time == time && (total.volume - volume).abs() < 1e-4, "{total:?}");
        };

        is_near(totals.lines[LineKind::OuterWall as usize], 2.0, 0.8);
        is_near(totals.lines[LineKind::Sparse as usize], 4.0, 3.0);
        is_near(totals.travel, 1.0, 0.0);
        is_near(totals.retraction, 0.5, 0.0);
        is_near(totals.restart, 0.25, 0.0);
        is_near(totals.all(), playback.time(), 3.8);
    }

    #[test]
    fn speeds_up_and_slows_down() {
        // It waits for a second, speeds up in one to 20 mm/s, goes on for one, and slows down in half of one to 10.
        let far = 10.0 + 20.0 + 7.5;
        let move_ = Step { time: 3.5, real_speed: far / 2.5, speeds: [0, 1000, 500], ..step(far, 0.0, 0) };
        let playback = Playback::from_steps(vec![Step { to: [0.0, 0.0, 0.2], ..move_ }, move_], vec![2], [0.0; 2]);
        let x = |into| playback.nozzle(At { done: 1, into })[0];
        let is_near = |value: f32, expected: f32| assert!((value - expected).abs() < 0.01, "{value}, not {expected}");

        for (into, expected) in [(0.5, 0.0), (1.0, 0.0), (1.5, 2.5), (2.0, 10.0), (3.0, 30.0), (3.5, far)] {
            is_near(x(into), expected);
        }

        let graph = playback.graph(At { done: 1, into: 1.0 }, 10.0);
        let [before, now] = &graph[..] else { panic!("{graph:?}") };

        // The first only rises 0.2 mm.
        assert!(before.points[0][0] < -1.0 && now.group == Group::Line(LineKind::OuterWall));

        let expected = [[-1.0, 0.0], [0.0, 0.0], [0.0, 0.0], [1.0, 20.0], [2.0, 20.0], [2.5, 10.0]];
        now.points.iter().flatten().zip(expected.iter().flatten()).for_each(|(value, other)| is_near(*value, *other));
        is_near(playback.speed_now(At { done: 1, into: 1.5 }).unwrap(), 10.0);
        is_near(playback.speed_now(At { done: 2, into: 0.0 }).unwrap(), 10.0);

        assert_eq!(playback.speed_now(At::default()), None);
    }

    #[test]
    fn gets_through_any_step() {
        let mut state = 1_u32;

        let mut random = |most: f32| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);

            (state >> 8) as f32 / (1 << 24) as f32 * most
        };

        for _ in 0..20_000 {
            let (length, time) = (random(20.0), random(0.5));
            let speeds = [random(6e4) as u16, random(6e4) as u16, random(6e4) as u16];
            let step = Step { time, real_speed: random(300.0), speeds, ..step(length, time, 0) };
            let course = Course::new(&step, length);
            let corners = course.corners();

            assert!(corners.windows(2).all(|pair| pair[0][0] <= pair[1][0]), "{corners:?}");

            let parts = [0.0, 0.2, 0.5, 0.9, 1.0, 1.1].map(|part| course.part(f64::from(time) * part));

            assert!(parts.is_sorted() && parts.iter().all(|part| (0.0..=1.0).contains(part)), "{parts:?} {course:?}");
            assert!(course.speed(f64::from(time) * 0.5).is_finite());
        }
    }

    #[test]
    fn marks_seams_of_all_layers() {
        let layer = [step(10.0, 1.0, SEAM), step(20.0, 1.0, 14), step(20.0, 0.5, 15), step(20.0, 0.5, 16)];
        let playback = Playback::from_steps([layer, layer].concat(), vec![4, 8], [0.0; 2]);
        let moment = playback.moment(At { done: 8, into: 0.0 }, ALL, &PLAIN);

        assert_eq!((moment.lines, moment.wipes, moment.marks), (2, [1, 2], [[1, 2], [1, 2], [0, 2]]));

        let moment = playback.moment(At { done: 1, into: 0.5 }, ALL, &PLAIN);

        assert_eq!((moment.travel, moment.wipe.is_some()), (None, true));
        assert_eq!(playback.step(At { done: 1, into: 0.0 }).name(), "Outer wall");
    }

    #[test]
    fn finds_what_a_line_does() {
        let lines = [2, 5, 5, 5, 9].map(|line| Step { line, ..step(0.0, 1.0, 0) });
        let playback = Playback::from_steps(lines.to_vec(), vec![5], [0.0; 2]);

        assert_eq!([1, 2, 5, 7, 9, 10].map(|line| playback.steps_of_line(line)), [0..0, 0..1, 1..4, 4..4, 4..5, 5..5]);
    }

    #[test]
    fn colors_lines_from_low_to_high() {
        let line = |x, speed, time| Step { speed, ..step(x, time, 0) };

        // The skirt, and travel, do not count.
        let steps = vec![
            Step { speed: 5.0, ..step(1.0, 1.0, 9) },
            line(2.0, 20.0, 1.0),
            Step { speed: 300.0, ..step(3.0, 2.0, TRAVEL) },
            line(4.0, 60.0, 1.0),
            line(5.0, 40.0, 99.0),
            line(6.0, 40.0, 5.0),
            line(7.0, 40.0, 5.0),
        ];

        let playback = Playback::from_steps(steps, vec![4, 5, 7], [0.0; 2]);

        let parts = |scale: &Scale| -> Vec<f32> {
            [0, 1, 3, 4, 5].map(|index| playback.stroke(index, [0.0; 3], scale).unwrap().value).to_vec()
        };

        let speed = playback.scale(ColorBy::Speed);

        assert_eq!((speed.low, speed.middle(), speed.high, speed.is_flat()), (20.0, 40.0, 60.0, false));
        assert_eq!(parts(&speed), [0.0, 0.0, 1.0, 0.5, 0.5]);

        let time = playback.scale(ColorBy::LayerTime);

        assert_eq!((time.low, time.high), (5.0, 99.0));
        assert_eq!(parts(&time), [0.0, 0.0, 0.0, 1.0, 5.0 / 94.0]);
        assert_eq!(playback.value_at(At { done: 6, into: 0.5 }, ColorBy::LayerTime), Some(10.0));

        let logarithmic = playback.scale(ColorBy::LayerTimeLog);

        assert!((logarithmic.middle() - 22.25).abs() < 0.01);
        assert!((logarithmic.part(logarithmic.middle()) - 0.5).abs() < 1e-6);

        let fan = playback.scale(ColorBy::Fan);

        assert!(fan.is_flat() && parts(&fan) == [0.5; 5]);

        let empty = Playback::from_steps(Vec::new(), Vec::new(), [0.0; 2]);

        assert!(ColorBy::VALUES.iter().all(|by| empty.scale(*by).is_flat()));
    }

    #[test]
    fn knows_its_layers() {
        let playback = playback();

        assert_eq!((playback.layer(0), playback.layer(1)), (0..3, 3..6));

        let layer = |done, into| playback.layer_at(At { done, into });

        assert_eq!([layer(0, 0.0), layer(3, 0.0), layer(3, 0.1), layer(6, 0.0)], [0, 0, 1, 1]);
        assert_eq!(playback.step(At::default()).name(), "Nothing yet");
        assert_eq!(playback.step(At { done: 2, into: 0.0 }).name(), "Outer wall");
    }

    #[test]
    fn counts_the_same_far_into_a_print() {
        let steps: Vec<_> =
            (0..1000).map(|index| step(index as f32, 0.5, if index % 2 == 0 { 0 } else { TRAVEL })).collect();

        let playback = Playback::from_steps(steps, vec![1000], [0.0; 2]);

        assert_eq!(playback.later(At::default(), 300.25), At { done: 600, into: 0.25 });

        let moment = playback.moment(At { done: 601, into: 0.0 }, ALL, &PLAIN);

        assert_eq!((moment.lines, moment.travels), (301, [0, 300]));
        assert_eq!(playback.later(At { done: 990, into: 0.0 }, 99.0).done, 1000);
    }

    #[test]
    fn an_empty_print_is_no_trouble() {
        let playback = Playback::from_steps(Vec::new(), Vec::new(), [0.0; 2]);
        let at = playback.later(At::default(), 1.0);

        assert_eq!((at, playback.layer_at(at), playback.time()), (At::default(), 0, 0.0));
        assert_eq!(playback.moment(at, ALL, &PLAIN).lines, 0);
    }

    #[test]
    fn finds_lines_of_text() {
        let text: String = (0..1000).map(|line| format!("line {line}\n")).collect();
        let lines = Text::new(&text);

        assert_eq!(lines.lines(&text, 600).take(2).collect::<Vec<_>>(), ["line 600", "line 601"]);
        assert_eq!(lines.lines(&text, 998).count(), 2);
        assert_eq!(lines.lines(&text, 5000).count(), 0);
        assert_eq!(Text::new("").lines("", 0).count(), 0);

        assert_eq!(
            [&text[..], &text[..text.len() - 1], "", "\n"].map(|text| Text::new(text).count()),
            [1000, 1000, 0, 1]
        );

        for line in [0, 1, 255, 256, 257, 512, 999] {
            let start = lines.start(&text, line);

            assert!(text[start..].starts_with(&format!("line {line}\n")));
            assert_eq!([start, start + 3].map(|place| lines.line_at(&text, place)), [line; 2]);
        }

        assert_eq!(lines.start(&text, 1000), text.len());
        assert_eq!(lines.start(&text, 5000), text.len());
    }

    #[test]
    fn tells_the_time() {
        assert_eq!(clock(0.9), "0:00:00");
        assert_eq!(clock(36_605.0), "10:10:05");
        assert_eq!(ColorBy::LayerTime.text(8.26), "8.3 s");
        assert_eq!(ColorBy::LayerTime.text(90.0), "0:01:30");
    }
}
