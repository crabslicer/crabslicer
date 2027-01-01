// SPDX-License-Identifier: AGPL-3.0-only

//! What the printer does at any moment of a print, from its G-code.

use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use crabslicer_simulation::{Move, MoveKind, Role, Simulation};
use crabslicer_view::glam::Vec3;
use crabslicer_view::{LineKind, Moment, Print, Stroke};

/// Times and counts are kept for every so many steps, and added up from there.
const EVERY: usize = 256;

/// What a step is, as its number in [`KINDS`].
type Kind = u8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Line(LineKind),
    Travel,
    Retraction,
    Still,
}

const KINDS: [(&str, Group); 18] = [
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
    ("Start and end", Group::Line(LineKind::Other)),
    ("Other line", Group::Line(LineKind::Other)),
    ("Travel", Group::Travel),
    ("Wipe", Group::Travel),
    ("Retraction", Group::Retraction),
    ("Back from retraction", Group::Still),
    ("Loading filament", Group::Still),
    ("Nothing yet", Group::Still),
];
const TRAVEL: Kind = 12;
const NOTHING: Kind = 17;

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
        (MoveKind::Extrude, Role::Custom) => 10,
        (MoveKind::Extrude, _) => 11,
        (MoveKind::Travel, _) => TRAVEL,
        (MoveKind::Wipe, _) => 13,
        (MoveKind::Retract, _) => 14,
        (MoveKind::Unretract, _) => 15,
        (MoveKind::ToolChange, _) => 16,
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
    /// Pulling the filament back and pushing it forward again, and loading it.
    pub retraction: Total,
}

impl Totals {
    pub fn all(&self) -> Total {
        let mut all = self.travel;
        self.lines.iter().chain([&self.retraction]).for_each(|total| all.add(*total));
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
    /// Of the line, across it.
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
    unused: u16,
}

impl Step {
    pub fn name(&self) -> &'static str {
        KINDS[usize::from(self.kind)].0
    }

    pub fn group(&self) -> Group {
        KINDS[usize::from(self.kind)].1
    }

    /// Width and height of a line, and how many cubic millimetres a second it takes.
    pub fn line_size(&self) -> Option<([f32; 2], f32)> {
        let size = [self.width, self.height].map(|length| f32::from(length) / 1000.0);
        matches!(self.group(), Group::Line(_)).then_some((size, self.area * self.speed))
    }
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
    retractions: usize,
}

impl Before {
    fn add(&mut self, step: &Step) {
        self.time += f64::from(step.time);

        match step.group() {
            Group::Line(_) => self.lines += 1,
            Group::Travel => self.travels += 1,
            Group::Retraction => self.retractions += 1,
            Group::Still => {}
        }
    }
}

/// What is shown besides the lines.
#[derive(Clone, Copy)]
pub struct Extras {
    pub travels: bool,
    pub retractions: bool,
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

        for step in simulation.moves.iter().filter(|step| step.kind != MoveKind::Seam) {
            while layer_ends.len() < (step.layer as usize).min(layers.saturating_sub(1)) {
                layer_ends.push(steps.len() as u32);
            }

            let [x, y, z] = step.to;
            let moving = step.course.time();
            steps.push(Step {
                to: [x - middle[0], y - middle[1], z],
                time: step.time,
                line: step.line,
                speed: step.speed,
                area: step.area,
                width: micrometres(step.width),
                height: micrometres(step.height),
                kind: kind_of(step),
                fan: step.fan.round() as u8,
                temperature: steps_of(step.temperature, 1.0),
                real_speed: if moving > 0.0 { step.course.length / moving } else { step.speed },
                acceleration: steps_of(step.acceleration, 0.1),
                jerk: steps_of(step.jerk, 100.0),
                pressure_advance: steps_of(step.pressure_advance, 10_000.0),
                unused: 0,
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
                Group::Retraction | Group::Still => totals.retraction.time += time,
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

    /// Where the nozzle is.
    pub fn nozzle(&self, at: At) -> [f32; 3] {
        let from = self.start(at.done);

        match self.steps.get(at.done) {
            Some(step) if at.into > 0.0 => {
                let part = (at.into / f64::from(step.time)).min(1.0) as f32;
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
                Group::Retraction => print.add_retraction(from),
                Group::Still => {}
            }
        }

        print
    }

    /// What [`Playback::print`] shows at a moment: travels and retractions of this layer only.
    pub fn moment(&self, at: At, extras: Extras, scale: &Scale) -> Moment {
        let now = self.before(at.done);
        let layer = self.before(self.layer(self.layer_at(at)).start);
        let nozzle = self.nozzle(at);
        let from = self.start(at.done);
        let current = self.steps.get(at.done).filter(|_| at.into > 0.0);
        let range = |is_shown: bool, from: usize, to: usize| if is_shown { [from.min(to), to] } else { [0; 2] };

        Moment {
            lines: now.lines,
            line: current.and_then(|_| self.stroke(at.done, nozzle, scale)),
            travels: range(extras.travels, layer.travels, now.travels),
            travel: current.filter(|step| extras.travels && step.group() == Group::Travel).map(|_| [from, nozzle]),
            retractions: range(extras.retractions, layer.retractions, now.retractions),
            nozzle: extras.nozzle.then_some(Vec3::from(nozzle)),
            ..Moment::default()
        }
    }
}

/// Finds the lines of a long text.
pub struct Text {
    /// Where every so many lines begin.
    starts: Vec<usize>,
}

impl Text {
    pub fn new(text: &str) -> Self {
        let ends = text.bytes().enumerate().filter(|(_, byte)| *byte == b'\n').map(|(index, _)| index + 1);
        Self { starts: std::iter::once(0).chain(ends).step_by(EVERY).collect() }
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
        Step { to: [x, 0.0, 0.2], time, line: 1, speed: 50.0, width: 400, height: 200, kind, ..Step::zeroed() }
    }

    /// Two layers, each of a travel, a line, and a retraction that takes no time.
    fn playback() -> Playback {
        let layer = [step(10.0, 1.0, TRAVEL), step(20.0, 2.0, 0), step(20.0, 0.0, 14)];
        Playback::from_steps([layer, layer].concat(), vec![3, 6], [0.0; 2])
    }

    const PLAIN: Scale = Scale { by: ColorBy::LineType, low: 0.0, high: 0.0 };
    const ALL: Extras = Extras { travels: true, retractions: true, nozzle: true };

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

        assert_eq!((moment.lines, moment.travels, moment.retractions), (0, [0, 1], [0, 0]));
        assert_eq!(moment.line.map(|line| (line.from, line.to)), Some(([10.0, 0.0], [15.0, 0.0])));
        assert_eq!(moment.nozzle, Some(Vec3::new(15.0, 0.0, 0.2)));

        // Lines of the layers below stay, and travels do not.
        let moment = playback.moment(At { done: 6, into: 0.0 }, ALL, &PLAIN);
        assert_eq!((moment.lines, moment.travels, moment.retractions), (2, [1, 2], [1, 2]));
        assert_eq!(playback.print(&PLAIN).lines.len(), 2);

        let none = Extras { travels: false, retractions: false, nozzle: false };
        let moment = playback.moment(At { done: 0, into: 0.5 }, none, &PLAIN);
        assert_eq!((moment.travels, moment.travel, moment.nozzle), ([0; 2], None, None));
    }

    #[test]
    fn adds_up_time_and_filament() {
        let layer = [
            step(10.0, 1.0, TRAVEL),
            Step { area: 0.08, ..step(20.0, 2.0, 0) },
            Step { area: 0.1, ..step(50.0, 4.0, 3) },
            step(50.0, 0.5, 14),
            step(50.0, 0.25, 15),
        ];
        let playback = Playback::from_steps(layer.to_vec(), vec![5], [0.0; 2]);
        let totals = playback.totals;
        let is_near = |total: Total, time: f64, volume: f64| {
            assert!(total.time == time && (total.volume - volume).abs() < 1e-4, "{total:?}");
        };

        is_near(totals.lines[LineKind::OuterWall as usize], 2.0, 0.8);
        is_near(totals.lines[LineKind::Sparse as usize], 4.0, 3.0);
        is_near(totals.travel, 1.0, 0.0);
        is_near(totals.retraction, 0.75, 0.0);
        is_near(totals.all(), playback.time(), 3.8);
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
    }

    #[test]
    fn tells_the_time() {
        assert_eq!(clock(0.9), "0:00:00");
        assert_eq!(clock(36_605.0), "10:10:05");
        assert_eq!(ColorBy::LayerTime.text(8.26), "8.3 s");
        assert_eq!(ColorBy::LayerTime.text(90.0), "0:01:30");
    }
}
