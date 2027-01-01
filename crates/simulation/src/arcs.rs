// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: GCodeProcessor.cpp and ArcWelder.hpp, which follow Marlin and Prusa's firmware.

//! Arcs. The printer makes many short moves of each.

use std::f64::consts::PI;

use crabslicer_gcode::Flavor;
use crabslicer_geometry::math::{acos, atan2, cos, cosf, sin, sinf};

use crate::SimulationError;
use crate::line::Line;
use crate::planner::LEAST;
use crate::reader::{Axes, E, MM_PER_INCH, PER_SECOND, Reader, size_of};

/// The place on the arc is worked out anew after this many moves, as small errors add up.
const MOVES_AT_ONCE: usize = 25;

/// More than any printer makes of one arc.
const MOST_MOVES: f64 = 100_000.0;

impl Reader {
    pub(crate) fn go_around(&mut self, line: Line, is_clockwise: bool) -> Result<(), SimulationError> {
        let words = line.move_words();
        let to: Axes = std::array::from_fn(|axis| self.place(axis, words.axes[axis]));
        let Some(mut middle) = self.middle_of(line, to, is_clockwise) else { return Ok(()) };

        if self.is_inches {
            middle = middle.map(|value| value * MM_PER_INCH);
        }

        let from = self.from;
        let center = [from[0] + f64::from(middle[0]), from[1] + f64::from(middle[1])];
        let start = [from[0] - center[0], from[1] - center[1]];
        let end = [to[0] - center[0], to[1] - center[1]];
        let up = to[2] - from[2];

        let is_circle = (to[0] - from[0]).abs() < LEAST && (to[1] - from[1]).abs() < LEAST;

        let angle = if is_circle {
            2.0 * PI
        } else {
            let angle = atan2(start[0] * end[1] - start[1] * end[0], start[0] * end[0] + start[1] * end[1]);
            let angle = if angle < 0.0 { angle + 2.0 * PI } else { angle };

            if is_clockwise { angle - 2.0 * PI } else { angle }
        };

        let radius = (start[0] * start[0] + start[1] * start[1]).sqrt();
        let length = angle * radius;

        if (length * length + up * up).sqrt() < 0.001 {
            return Ok(());
        }

        let arc = Arc {
            to,
            middle,
            center,
            angle,
            radius,
            speed: words.speed.map(|speed| speed as f32 * PER_SECOND),
            filament: words.axes[E].map(|_| (to[E] - from[E]) as f32),
        };

        if self.flavor == Flavor::Marlin { self.follow_as_marlin(&arc) } else { self.follow(&arc) }
    }

    /// Where the middle of the circle is, from the start.
    fn middle_of(&self, line: Line, to: Axes, is_clockwise: bool) -> Option<[f32; 2]> {
        if !line.has('R') {
            let offset = |letter| if line.has(letter) { line.number(letter) } else { Some(0.0) };

            return (line.has('I') || line.has('J')).then_some([offset('I')?, offset('J')?]);
        }

        let radius = line.number('R').filter(|radius| *radius != 0.0)?;
        let [from, to] = [self.from, to].map(|place| [place[0] as f32, place[1] as f32]);
        let across = [to[0] - from[0], to[1] - from[1]];
        let away = radius * radius / (across[0] * across[0] + across[1] * across[1]) - 0.25;
        let away = if away > 0.0 { away.sqrt() } else { 0.0 };
        let aside = [-across[1] * away, across[0] * away];
        let is_left = (radius > 0.0) != is_clockwise;

        let middle: [f32; 2] = std::array::from_fn(|axis| {
            let middle = 0.5 * (from[axis] + to[axis]);
            let center = if is_left { middle + aside[axis] } else { middle - aside[axis] };

            (f64::from(center) - self.from[axis]) as f32
        });

        // Without a way to go, there is no circle with that radius.
        middle.iter().all(|value| value.is_finite()).then_some(middle)
    }

    fn count(&self, moves: f64) -> Result<usize, SimulationError> {
        if moves <= MOST_MOVES { Ok(moves as usize) } else { Err(SimulationError::ArcTooLong(self.line)) }
    }

    fn follow_as_marlin(&mut self, arc: &Arc) -> Result<(), SimulationError> {
        /// How far the short moves may be from the arc, how many there are in a second, and how long they are.
        const MOST_AWAY: f32 = 0.02;

        const LEAST_A_SECOND: f32 = 50.0;
        const LENGTHS: [f32; 2] = [0.1, 2.0];

        let [x, y] = arc.middle;
        let radius = size_of([x, y, 0.0]);
        let speed = arc.speed.unwrap_or(self.speed);
        let length = (8.0 * radius * MOST_AWAY).sqrt().min(speed * (1.0 / LEAST_A_SECOND));
        let length = length.clamp(LENGTHS[0], LENGTHS[1]);
        let flat = (f64::from(radius) * arc.angle.abs()) as f32;
        let count = self.count(f64::from(flat / length + 0.8))?.max(1);

        let is_up = arc.to[2] != self.from[2];
        let share = 1.0 / count as f32;
        let step = arc.angle as f32 * share;
        let (cosine, sine) = (cosf(step), sinf(step));
        let up = ((arc.to[2] - self.from[2]) * f64::from(share)) as f32;
        let filament = arc.filament.map_or(0.0, |filament| filament * share);

        let mut left = MOVES_AT_ONCE;
        let mut spoke = [-x, -y];
        let mut place = self.from;
        let mut before = self.from;

        for index in 1..count {
            left -= 1;

            spoke = if left > 0 {
                [spoke[0] * cosine - spoke[1] * sine, spoke[0] * sine + spoke[1] * cosine]
            } else {
                left = MOVES_AT_ONCE;
                let turned = index as f32 * step;
                let (cosine, sine) = (cosf(turned), sinf(turned));

                [-x * cosine + y * sine, -x * sine - y * cosine]
            };

            place[0] = arc.center[0] + f64::from(spoke[0]);
            place[1] = arc.center[1] + f64::from(spoke[1]);
            place[2] += f64::from(up);
            place[E] += f64::from(filament);

            self.go_on(place, before, up != 0.0, arc, index == 1);
            before = place;
        }

        self.go_on(arc.to, before, is_up, arc, count == 1);

        Ok(())
    }

    fn follow(&mut self, arc: &Arc) -> Result<(), SimulationError> {
        const MOST_AWAY: f64 = 0.0125;

        let inner = arc.radius - MOST_AWAY;
        let wide = arc.angle.abs();

        let count = if inner >= LEAST {
            self.count((wide / (2.0 * acos(inner / arc.radius))).ceil())?
        } else if wide < PI || arc.radius * (1.0 + cos(PI - 0.5 * wide)) < MOST_AWAY {
            1
        } else {
            2
        };

        let is_up = arc.to[2] != self.from[2];
        let share = 1.0 / count as f64;
        let step = arc.angle * share;
        let up = (arc.to[2] - self.from[2]) * share;
        let filament = arc.filament.map_or(0.0, |filament| f64::from(filament) * share);
        let squared = step * step;
        let (cosine, sine) = (1.0 - 0.5 * squared, step - squared * step / 6.0);

        let [x, y] = arc.middle.map(f64::from);
        let mut left = MOVES_AT_ONCE;
        let mut spoke = [self.from[0] - arc.center[0], self.from[1] - arc.center[1]];
        let mut place = self.from;
        let mut before = self.from;

        for index in 1..count {
            spoke = if left > 0 {
                left -= 1;
                // The firmware keeps one of the two with fewer digits.
                let along = (spoke[0] * sine + spoke[1] * cosine) as f32;

                [spoke[0] * cosine - spoke[1] * sine, along.into()]
            } else {
                left = MOVES_AT_ONCE;
                let turned = index as f64 * step;
                let (cosine, sine) = (cos(turned), sin(turned));

                [-x * cosine + y * sine, -x * sine - y * cosine]
            };

            place = [arc.center[0] + spoke[0], arc.center[1] + spoke[1], place[2] + up, place[E] + filament];
            self.go_on(place, before, up != 0.0, arc, index == 1);
            before = place;
        }

        self.go_on(arc.to, before, is_up, arc, count == 1);

        Ok(())
    }

    /// One short move. It goes through the same as a command, so its words are made as that would have them.
    fn go_on(&mut self, to: Axes, before: Axes, is_up: bool, arc: &Arc, is_first: bool) {
        self.from = self.to;

        let words: Axes = std::array::from_fn(|axis| {
            let is_relative = self.is_relative || axis == E && self.is_filament_relative;
            let value = if is_relative { to[axis] - before[axis] } else { to[axis] };

            if self.is_inches { value / f64::from(MM_PER_INCH) } else { value }
        });

        let axes =
            [Some(words[0]), Some(words[1]), is_up.then_some(words[2]), arc.filament.is_some().then_some(words[E])];

        let speed = arc.speed.filter(|_| is_first).map(|speed| f64::from(speed) / f64::from(PER_SECOND));

        self.go_to(axes, speed, true);
    }
}

struct Arc {
    to: Axes,

    /// Of the circle, from the start of the arc.
    middle: [f32; 2],
    center: [f64; 2],

    /// Negative when clockwise.
    angle: f64,
    radius: f64,

    /// In millimetres a second, if the command has one.
    speed: Option<f32>,
    filament: Option<f32>,
}
