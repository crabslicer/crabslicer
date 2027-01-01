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
    unused: [u8; 2],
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
    /// The fastest line of the model, in millimetres a second.
    pub fastest: f32,
}

impl Playback {
    /// `middle` is that of the bed, as the printer counts.
    pub fn new(simulation: &Simulation, layers: usize, middle: [f32; 2]) -> Self {
        let mut layer_ends = Vec::with_capacity(layers);
        let mut steps = Vec::with_capacity(simulation.moves.len());
        let micrometres = |length: f32| (length * 1000.0).round() as u16;

        for step in simulation.moves.iter().filter(|step| step.kind != MoveKind::Seam) {
            while layer_ends.len() < (step.layer as usize).min(layers.saturating_sub(1)) {
                layer_ends.push(steps.len() as u32);
            }

            let [x, y, z] = step.to;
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
                unused: [0; 2],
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
        let mut fastest = 0.0_f32;

        for (index, step) in steps.iter().enumerate() {
            if index.is_multiple_of(EVERY) {
                before.push(now);
            }

            now.add(step);

            if let Group::Line(kind) = step.group()
                && kind != LineKind::Other
            {
                fastest = fastest.max(step.speed);
            }
        }

        before.push(now);

        Self {
            steps,
            layer_ends,
            origin: [-middle[0], -middle[1], 0.0],
            before,
            fastest: (fastest / 10.0).ceil().max(1.0) * 10.0,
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

    /// The step that the printer is on, or has just done.
    pub fn step(&self, at: At) -> Step {
        let index = if at.into > 0.0 { Some(at.done) } else { at.done.checked_sub(1) };
        let still = Step { to: self.origin, kind: NOTHING, ..Step::zeroed() };
        index.and_then(|index| self.steps.get(index)).copied().unwrap_or(still)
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

    fn stroke(&self, step: &Step, from: [f32; 3], to: [f32; 3]) -> Option<Stroke> {
        let Group::Line(kind) = step.group() else { return None };
        let ([width, height], _) = step.line_size()?;

        Some(Stroke {
            from: [from[0], from[1]],
            to: [to[0], to[1]],
            top: to[2],
            width,
            height,
            kind,
            speed: step.speed / self.fastest,
        })
    }

    /// All of it, to draw.
    pub fn print(&self) -> Print {
        let mut print = Print::default();

        for (index, step) in self.steps.iter().enumerate() {
            let from = self.start(index);

            match step.group() {
                Group::Line(_) => self.stroke(step, from, step.to).into_iter().for_each(|line| print.lines.add(line)),
                Group::Travel => print.add_travel(from, step.to),
                Group::Retraction => print.add_retraction(from),
                Group::Still => {}
            }
        }

        print
    }

    /// What [`Playback::print`] shows at a moment: travels and retractions of this layer only.
    pub fn moment(&self, at: At, extras: Extras) -> Moment {
        let now = self.before(at.done);
        let layer = self.before(self.layer(self.layer_at(at)).start);
        let nozzle = self.nozzle(at);
        let from = self.start(at.done);
        let current = self.steps.get(at.done).filter(|_| at.into > 0.0);
        let range = |is_shown: bool, from: usize, to: usize| if is_shown { [from.min(to), to] } else { [0; 2] };

        Moment {
            lines: now.lines,
            line: current.and_then(|step| self.stroke(step, from, nozzle)),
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
        let moment = playback.moment(At { done: 1, into: 1.0 }, ALL);

        assert_eq!((moment.lines, moment.travels, moment.retractions), (0, [0, 1], [0, 0]));
        assert_eq!(moment.line.map(|line| (line.from, line.to)), Some(([10.0, 0.0], [15.0, 0.0])));
        assert_eq!(moment.nozzle, Some(Vec3::new(15.0, 0.0, 0.2)));

        // Lines of the layers below stay, and travels do not.
        let moment = playback.moment(At { done: 6, into: 0.0 }, ALL);
        assert_eq!((moment.lines, moment.travels, moment.retractions), (2, [1, 2], [1, 2]));
        assert_eq!(playback.print().lines.len(), 2);

        let none = Extras { travels: false, retractions: false, nozzle: false };
        let moment = playback.moment(At { done: 0, into: 0.5 }, none);
        assert_eq!((moment.travels, moment.travel, moment.nozzle), ([0; 2], None, None));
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
        let moment = playback.moment(At { done: 601, into: 0.0 }, ALL);
        assert_eq!((moment.lines, moment.travels), (301, [0, 300]));
        assert_eq!(playback.later(At { done: 990, into: 0.0 }, 99.0).done, 1000);
    }

    #[test]
    fn an_empty_print_is_no_trouble() {
        let playback = Playback::from_steps(Vec::new(), Vec::new(), [0.0; 2]);
        let at = playback.later(At::default(), 1.0);

        assert_eq!((at, playback.layer_at(at), playback.time()), (At::default(), 0, 0.0));
        assert_eq!(playback.moment(at, ALL).lines, 0);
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
    }
}
