// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: GCodeProcessor.cpp, which follows Marlin's planner.cpp.

//! How fast the head really goes. A printer looks some moves ahead, and slows down in time for corners.

use crate::klipper::{Klipper, Outlook};
use crate::{Move, MoveKind};

/// Lengths up to this, in millimetres, are nothing.
pub(crate) const LEAST: f64 = 1e-4;

/// How many moves the printer looks ahead, and how many wait here before those that it is done with are timed.
const QUEUE: usize = 64;
const WAITING: usize = 4 * QUEUE;

/// How the speed changes along a move: it rises steadily, stays, and falls steadily. Speeds are in millimetres a
/// second, and lengths in millimetres.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Course {
    pub length: f32,

    /// In millimetres a second, each second.
    pub acceleration: f32,
    pub start_speed: f32,

    /// The highest. A short move does not get as fast as the G-code says.
    pub top_speed: f32,
    pub end_speed: f32,

    /// How far from the start it stops to speed up, and begins to slow down.
    pub fast_from: f32,
    pub slow_from: f32,
}

impl Course {
    /// Works out the top speed and where it is reached, for a move that may go at `wanted`.
    fn plan(&mut self, wanted: f32) {
        let Self { length, acceleration, start_speed: start, end_speed: end, .. } = *self;
        let mut rise = f32::max(0.0, distance_to_change(start, wanted, acceleration));
        let fall = f32::max(0.0, distance_to_change(wanted, end, -acceleration));
        let mut steady = length - rise - fall;

        self.top_speed = wanted;

        // Too short to get that fast: it slows down as soon as it has to.
        if steady < 0.0 {
            rise = if acceleration == 0.0 {
                0.0
            } else {
                (2.0 * acceleration * length - start * start + end * end) / (4.0 * acceleration)
            };

            rise = rise.max(0.0).min(length);
            steady = 0.0;
            self.top_speed = speed_after(start, rise, acceleration);
        }

        self.fast_from = rise;
        self.slow_from = rise + steady;
    }

    /// In seconds.
    pub fn time(&self) -> f32 {
        let steady = self.slow_from - self.fast_from;
        let steady_time = if self.top_speed != 0.0 { steady / self.top_speed } else { 0.0 };

        time_to_change(self.start_speed, self.fast_from, self.acceleration)
            + steady_time
            + time_to_change(self.top_speed, self.length - self.slow_from, -self.acceleration)
    }
}

fn distance_to_change(from: f32, to: f32, acceleration: f32) -> f32 {
    if acceleration == 0.0 { 0.0 } else { (to * to - from * from) / (2.0 * acceleration) }
}

fn time_to_change(from: f32, distance: f32, acceleration: f32) -> f32 {
    if acceleration == 0.0 { 0.0 } else { (speed_after(from, distance, acceleration) - from) / acceleration }
}

fn speed_after(from: f32, distance: f32, acceleration: f32) -> f32 {
    f32::max(0.0, from * from + 2.0 * acceleration * distance).sqrt()
}

/// The fastest start from which the move can still slow down to `end`.
pub(crate) fn fastest_start(acceleration: f32, end: f32, length: f32) -> f32 {
    speed_after(end, length, acceleration)
}

/// A move that waits to be timed.
#[derive(Clone, Debug)]
pub(crate) struct Block {
    pub kind: MoveKind,

    /// Which of the moves it is.
    pub index: usize,
    pub is_first_layer: bool,
    pub is_preparation: bool,
    pub course: Course,

    /// What the G-code and the printer's limits allow.
    pub wanted_speed: f32,
    pub most_start_speed: f32,

    /// At which the printer may start or stop at once.
    pub safe_speed: f32,

    /// Whether the move is long enough to slow down from its speed to `safe_speed`.
    pub is_long: bool,
    pub has_changed: bool,

    /// What only Klipper's planner needs.
    pub outlook: Outlook,
}

impl Block {
    pub fn plan(&mut self) {
        self.course.plan(self.wanted_speed);
    }

    fn time(&self, is_klipper: bool) -> f64 {
        let Course { length, acceleration, start_speed, top_speed, end_speed, .. } = self.course;

        if !is_klipper || top_speed <= 0.0 {
            return self.course.time().into();
        }

        // From the speeds, as lengths are not exact enough close to a stop.
        let top = f64::from(top_speed);
        let steady = f64::from(length) / top;

        if acceleration <= 0.0 {
            return steady;
        }

        let [rise, fall] = [start_speed, end_speed].map(|speed| top - f64::from(speed));

        steady + (rise * rise + fall * fall) / (2.0 * f64::from(acceleration) * top)
    }
}

/// Time that the printer waits, and the kind of move that it belongs to. `None` is the next one of any kind.
type Wait = (Option<MoveKind>, f32);

#[derive(Debug, Default)]
pub(crate) struct Planner {
    /// For printers with that firmware. All others are taken to plan like Marlin.
    pub klipper: Option<Klipper>,
    blocks: Vec<Block>,
    waits: Vec<Wait>,

    /// A long sum of small numbers, so with more digits than those have.
    pub time: f64,
    pub preparation: f32,
    pub first_layer: f32,
}

impl Planner {
    pub fn new(klipper: Option<Klipper>) -> Self {
        Self { klipper, ..Self::default() }
    }

    pub fn last(&self) -> Option<&Block> {
        self.blocks.last()
    }

    pub fn push(&mut self, block: Block) {
        if let Some(klipper) = self.klipper.as_mut().filter(|_| !self.blocks.is_empty()) {
            klipper.pass(&block);
        }

        self.blocks.push(block);
    }

    /// Times the moves that the printer is done with, once enough are waiting.
    pub fn advance(&mut self, moves: &mut [Move]) {
        if self.klipper.as_ref().map_or(self.blocks.len() > WAITING, Klipper::is_due) {
            self.finish(moves, QUEUE, None, false);
        }
    }

    /// The printer stops, and waits for some seconds.
    pub fn stop(&mut self, moves: &mut [Move], seconds: f32, kind: Option<MoveKind>) {
        self.finish(moves, 0, Some((kind, seconds)), false);
        self.klipper.iter_mut().for_each(Klipper::start_over);
    }

    pub fn end(&mut self, moves: &mut [Move]) {
        self.finish(moves, 0, None, true);
    }

    fn finish(&mut self, moves: &mut [Move], kept: usize, wait: Option<Wait>, is_last: bool) {
        let wait = wait.filter(|(_, seconds)| *seconds > 0.0);

        let least = if self.klipper.is_some() { 1 } else { 2 };

        if self.blocks.len() < least && !(is_last && !self.waits.is_empty()) {
            self.waits.extend(wait);

            return;
        }

        let mut waits: Vec<Wait> = Vec::new();

        for (kind, seconds) in self.waits.drain(..).chain(wait) {
            match waits.last_mut() {
                Some(last) if last.0 == kind => last.1 += seconds,
                _ => waits.push((kind, seconds)),
            }
        }

        let done = if let Some(klipper) = &mut self.klipper {
            klipper.plan(&mut self.blocks, kept > 0)
        } else {
            self.find_speeds();

            self.blocks.len() - kept
        };

        let mut waits = waits.into_iter().peekable();

        for block in &self.blocks[..done] {
            let wait = waits.next_if(|(kind, _)| kind.is_none_or(|kind| kind == block.kind));
            let time = block.time(self.klipper.is_some()) + wait.map_or(0.0, |(_, seconds)| f64::from(seconds));

            self.time += time;
            moves[block.index].time = time as f32;
            moves[block.index].course = block.course;

            if block.is_preparation {
                self.preparation = (f64::from(self.preparation) + time) as f32;
            }

            if block.is_first_layer {
                self.first_layer = (f64::from(self.first_layer) + time) as f32;
            }
        }

        if is_last {
            let left: f32 = waits.map(|(_, seconds)| seconds).sum();
            self.time += f64::from(left);
        } else {
            self.waits = waits.collect();
        }

        self.blocks.drain(..done);

        // The moves before it are done, so its start is settled. Klipper's are only done when what follows cannot change
        // them.
        if let Some(first) = self.blocks.first_mut().filter(|_| self.klipper.is_none()) {
            first.most_start_speed = first.course.start_speed;
        }
    }

    fn find_speeds(&mut self) {
        let blocks = &mut self.blocks;

        // Backwards, so that each can slow down in time for the next.
        for index in (1..blocks.len()).rev() {
            let (next_start, next_changed) = (blocks[index].course.start_speed, blocks[index].has_changed);
            let block = &mut blocks[index - 1];
            let most = block.most_start_speed;

            if block.course.start_speed != most || next_changed {
                let fastest = || fastest_start(block.course.acceleration, next_start, block.course.length);
                let start = if block.is_long { most } else { most.min(fastest()) };

                if block.course.start_speed != start {
                    block.course.start_speed = start;
                    block.has_changed = true;
                }
            }
        }

        // Forwards, as none can start faster than the one before could get.
        for index in 1..blocks.len() {
            let [before, block] = &mut blocks[index - 1..=index] else { continue };

            if !before.is_long && before.course.start_speed < block.course.start_speed {
                let reached = speed_after(before.course.start_speed, before.course.length, before.course.acceleration);

                if reached < block.course.start_speed {
                    block.course.start_speed = reached;
                    block.has_changed = true;
                }
            }
        }

        for index in 1..blocks.len() {
            let [block, next] = &mut blocks[index - 1..=index] else { continue };

            if block.has_changed || next.has_changed {
                block.course.end_speed = next.course.start_speed;
                block.plan();
                block.has_changed = false;
            }
        }

        if let Some(last) = blocks.last_mut() {
            last.course.end_speed = last.safe_speed;
            last.plan();
            last.has_changed = false;
        }
    }
}
