// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: GCodeProcessor.cpp, which follows Klipper's toolhead.py.

//! Klipper's own way to plan speeds. It gives each move the highest speed that it can keep for a part of its length, so
//! that short moves do not speed up only to slow down again. Here, speeds are squared: those rise steadily with length.

use crate::planner::Block;

/// How many seconds of moves it looks at: while it prints, and when it starts from standing still. Each comes twice: as
/// it is now, and for a printer old enough to be told how hard to brake.
const AHEAD: [f32; 2] = [0.15, 0.25];
const AHEAD_AT_START: [f32; 2] = [1.0, 2.0];

/// The share of a move that is done at a steady speed, until the G-code says another.
const STEADY_SHARE: f32 = 0.5;

#[derive(Debug)]
pub(crate) struct Klipper {
    steady_share: f32,

    /// The older way to say it: how hard to brake, where the head speeds up only to slow down again.
    braking: Option<f32>,

    /// Seconds of moves until it plans them.
    left: f32,
    is_starting: bool,
}

/// What is known of a move before those after it are.
#[derive(Clone, Debug, Default)]
pub(crate) struct Outlook {
    /// How far corners may be rounded, in millimetres.
    pub deviation: f32,

    /// The highest speed at its start, squared, and how much more it may be at its end, if it is to have a steady part.
    pub most_start: f32,
    pub gain: f32,

    /// The highest speed, squared, for the moves after it that do not get faster.
    top: f32,
}

impl Default for Klipper {
    fn default() -> Self {
        Self { steady_share: STEADY_SHARE, braking: None, left: AHEAD_AT_START[0], is_starting: true }
    }
}

impl Klipper {
    pub fn set_steady_share(&mut self, share: f32) {
        if self.is_starting && self.braking.is_some() {
            self.left -= 1.0;
        }

        self.steady_share = share;
        self.braking = None;
    }

    pub fn set_braking(&mut self, acceleration: f32) {
        if self.is_starting && self.braking.is_none() {
            self.left += 1.0;
        }

        self.braking = Some(acceleration);
    }

    /// The acceleration for moves that would have no steady part, when it is otherwise `acceleration`.
    pub fn braking_of(&self, acceleration: f32) -> f32 {
        self.braking.map_or(acceleration * (1.0 - self.steady_share), |braking| acceleration.min(braking))
    }

    /// The printer stood still.
    pub fn start_over(&mut self) {
        self.left = AHEAD_AT_START[usize::from(self.braking.is_some())];
        self.is_starting = true;
    }

    /// Another move waits.
    pub fn pass(&mut self, block: &Block) {
        self.left -= block.course.length / block.wanted_speed;
    }

    pub fn is_due(&self) -> bool {
        self.left <= 0.0
    }

    /// Plans the moves, and gives how many of them are settled. All are, unless more will come.
    pub fn plan(&mut self, blocks: &mut [Block], will_go_on: bool) -> usize {
        self.left = AHEAD[usize::from(self.braking.is_some())];
        self.is_starting = false;

        let mut settled = if will_go_on { None } else { Some(blocks.len()) };
        let (mut next, mut next_steady, mut top) = (0.0_f32, 0.0_f32, 0.0_f32);
        let mut waiting = 0;

        // Backwards, as each has to slow down in time for the next.
        for (index, block) in blocks.iter_mut().enumerate().rev() {
            let reachable = next + 2.0 * block.course.length * block.course.acceleration;
            let start = (block.most_start_speed * block.most_start_speed).min(reachable);
            let reachable_steady = next_steady + block.outlook.gain;
            let start_steady = block.outlook.most_start.min(reachable_steady);
            let wanted = block.wanted_speed * block.wanted_speed;

            waiting += 1;
            block.course.top_speed = -1.0;

            // It gets faster somewhere in this one.
            if start_steady < reachable_steady {
                if start_steady + block.outlook.gain > next_steady || waiting > 1 {
                    // The speed of this one may still change, but not that of those before.
                    if settled.is_none() && top > 0.0 {
                        settled = Some(index);
                    }

                    top = wanted.min(0.5 * (start_steady + reachable_steady));
                }

                block.course.top_speed = (0.5 * (start + reachable)).min(wanted).min(top);
                waiting = 0;
            }

            block.course.start_speed = start;
            block.course.end_speed = next;
            block.outlook.top = top;
            (next, next_steady) = (start, start_steady);
        }

        let settled = settled.unwrap_or(0);
        let mut top_before = 0.0;

        for block in &mut blocks[..settled] {
            let course = &mut block.course;
            let mut top = course.top_speed;

            if top < 0.0 {
                top = course.start_speed.min(top_before);
                top_before = top;
            } else {
                top_before = block.outlook.top;
            }

            let (start, end) = (course.start_speed.min(top), course.end_speed.min(top));
            let per_speed = if course.acceleration > 0.0 { 0.5 / course.acceleration } else { 0.0 };

            [course.start_speed, course.end_speed, course.top_speed] = [start, end, top].map(f32::sqrt);
            course.fast_from = (top - start) * per_speed;
            course.slow_from = course.length - (top - end) * per_speed;
        }

        settled
    }
}
