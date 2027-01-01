// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: GCodeProcessor.cpp, which follows Marlin's planner.cpp and Klipper's toolhead.py.

//! How fast the head may go from one move into the next. Each firmware has its own rule.

use std::f64::consts::{FRAC_PI_2, SQRT_2};

use crate::planner::{Block, Course};
use crate::reader::{Axes, E};

/// A move on one side of a corner.
#[derive(Clone, Default)]
pub(crate) struct Side {
    pub speed: f32,

    /// At which the printer may start or stop at once.
    pub safe_speed: f32,

    /// The speed of each axis.
    pub feeds: Axes,

    /// Where it goes, with a length of one. Where only the filament moves it is zero.
    pub direction: [f32; 3],

    /// The same, with the filament as a fourth way to go.
    pub wide_direction: [f32; 4],
}

/// Each axis may change its speed by so much at once.
pub(crate) fn by_jerk(last: &Side, next: &Side, jerks: [f32; 4]) -> f32 {
    let was_faster = last.speed > next.speed;
    let slower = if was_faster { next.speed / last.speed } else { last.speed / next.speed };
    let mut corner = if was_faster { next.speed } else { last.speed };
    let mut factor: f32 = 1.0;
    let mut is_limited = false;

    let mut change: [f32; 3] = std::array::from_fn(|axis| {
        let mut out = last.speed * last.direction[axis];

        if was_faster {
            out *= slower;
        }

        (next.speed * next.direction[axis] - out).abs()
    });

    for axis in 0..3 {
        if change[axis] > jerks[axis] {
            factor *= jerks[axis] / change[axis];
            change = change.map(|change| change * factor);
            is_limited = true;
        }
    }

    let (mut out, mut into) = (last.feeds[E] as f32, next.feeds[E] as f32);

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

    if last.safe_speed > threshold && next.safe_speed > threshold { next.safe_speed } else { corner }
}

/// Marlin 2 goes around a corner as if along an arc that is up to `deviation` away from it, in millimetres. Such an arc
/// takes some acceleration, and `limits` are those of the axes.
pub(crate) fn by_deviation(last: &Side, next: &Side, course: &Course, deviation: f32, limits: [f32; 4]) -> f32 {
    const ALMOST_ONE: f32 = 0.999_999;

    /// Less than 45 degrees.
    const SHALLOW: f32 = -std::f32::consts::FRAC_1_SQRT_2;

    let (from, to) = (last.wide_direction, next.wide_direction);
    let cosine = -sum_of(std::array::from_fn(|axis| from[axis] * to[axis]));

    // It goes back the way it came.
    if cosine > ALMOST_ONE {
        return 0.0;
    }

    let cosine = cosine.max(-ALMOST_ONE);
    let sine_of_half = (0.5 * (1.0 - cosine)).sqrt();
    let pull = with_length_one(std::array::from_fn(|axis| to[axis] - from[axis]));
    let mut acceleration = course.acceleration;

    for (part, most) in pull.into_iter().zip(limits) {
        if part != 0.0 && most > 0.0 {
            acceleration = acceleration.min((most / part).abs());
        }
    }

    let mut squared = (acceleration * deviation * sine_of_half) / (1.0 - sine_of_half);

    // Short moves are likely parts of a curve.
    if course.length < 1.0 && cosine < SHALLOW {
        squared = squared.min((course.length * acceleration) / rough_angle(cosine));
    }

    squared.min((next.speed * next.speed).min(last.speed * last.speed)).sqrt()
}

/// The angle that a path turns by, from the cosine between the way back and the way on. Marlin has no time for a better
/// one: it is up to 0.033 off.
fn rough_angle(cosine: f32) -> f32 {
    const PARTS: [f32; 7] = [0.032_843_707, -1.451_838_4, 29.661_54, -131.112_35, 262.813_05, -242.719_96, 84.314_66];

    let sign = if cosine < 0.0 { -1.0 } else { 1.0 };
    let size = sign * cosine;
    let arcsine = PARTS.into_iter().rev().reduce(|sum, part| part + size * sum).unwrap_or_default();

    FRAC_PI_2 as f32 + sign * arcsine
}

/// Klipper does as Marlin 2, but leaves the filament out of it, which has a limit of its own. The way around a corner
/// takes no more than half of each move. `before` is the move that `last` is.
pub(crate) fn as_klipper(last: &Side, next: &Side, before: &Block, course: &Course, deviation: f32) -> f32 {
    /// How much faster the filament may go at once, in millimetres a second.
    const MOST_FILAMENT: f64 = 1.0;

    if last.direction == [0.0; 3] || next.direction == [0.0; 3] {
        return 0.0;
    }

    let squared = |speed: f32| f64::from(speed) * f64::from(speed);
    let share = |side: &Side| side.feeds[E] / f64::from(side.speed);
    let mut limit = squared(next.speed).min(squared(last.speed));
    let change = (share(next) - share(last)).abs();

    if change > 0.0 {
        let most = MOST_FILAMENT / change;
        limit = limit.min(most * most);
    }

    // Worked out again with more digits, as the turns between short moves are small.
    let direction = |side: &Side| {
        let [x, y, z, _] = side.feeds;
        let size = (x * x + y * y + z * z).sqrt();

        if size > 0.0 { [x / size, y / size, z / size] } else { [x, y, z] }
    };

    let (from, to) = (direction(last), direction(next));
    let cosine = (-from[0] * to[0] + -from[1] * to[1] + -from[2] * to[2]).clamp(-1.0, 1.0);
    let sine_of_half = (0.5 * (1.0 - cosine)).sqrt();
    let cosine_of_half = (0.5 * (1.0 + cosine)).sqrt();

    if sine_of_half < 1.0 && cosine_of_half > 0.0 {
        let radius = sine_of_half / (1.0 - sine_of_half);
        let half_tangent = 0.5 * sine_of_half / cosine_of_half;
        let sides = [(course, deviation), (&before.course, before.outlook.deviation)];

        for (course, deviation) in sides {
            let acceleration = f64::from(course.acceleration);
            limit = limit.min(radius * f64::from(deviation) * acceleration);
            limit = limit.min(half_tangent * f64::from(course.length) * acceleration);
        }
    }

    limit.sqrt() as f32
}

/// How far Klipper rounds corners, if it may go around a right angle at `corner_speed`.
pub(crate) fn deviation_of_klipper(corner_speed: f32, acceleration: f32) -> f32 {
    if corner_speed <= 0.0 || acceleration <= 0.0 {
        return 0.0;
    }

    corner_speed * corner_speed * (SQRT_2 as f32 - 1.0) / acceleration
}

pub(crate) fn with_length_one(vector: [f32; 4]) -> [f32; 4] {
    let squared = sum_of(vector.map(|part| part * part));

    if squared > 0.0 { vector.map(|part| part / squared.sqrt()) } else { vector }
}

/// Added up in pairs, as OrcaSlicer's library does.
fn sum_of([x, y, z, e]: [f32; 4]) -> f32 {
    (x + y) + (z + e)
}
