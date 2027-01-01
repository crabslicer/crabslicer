// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: ElegooGCodeProcessorHelper.cpp.

//! Printers that change the filament themselves: how long that takes. It is one command in the G-code, and the printer
//! flushes what is left of the filament before.

use crate::line::Line;

/// How much is flushed, in millimetres of filament.
const FLUSHED: [f32; 2] = [10.0, 1000.0];
/// In millimetres a minute, as are all speeds here.
const TAIL_SPEED: f32 = 400.0;

/// Which printer it is, as each does it in its own way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilamentChanger {
    /// Elegoo Centauri, and Centauri Carbon.
    Centauri,

    /// Elegoo Centauri 2, and Centauri Carbon 2.
    Centauri2,

    /// Another printer by Elegoo. Nothing tells how long it takes.
    Elegoo,
}

impl FilamentChanger {
    /// From the name of the printer's model.
    pub fn of_model(name: &str) -> Option<Self> {
        match &name.to_ascii_lowercase()[..] {
            "elegoo centauri" | "elegoo centauri carbon" => Some(Self::Centauri),
            "elegoo centauri 2" | "elegoo centauri carbon 2" => Some(Self::Centauri2),
            name => name.starts_with("elegoo").then_some(Self::Elegoo),
        }
    }

    /// In seconds, from where the head is. `flushed` is in millimetres of filament.
    pub(crate) fn time(self, line: Line, flushed: f32, from: [f64; 2]) -> f32 {
        let flushed = flushed.clamp(FLUSHED[0], FLUSHED[1]);

        match self {
            Self::Centauri => time_of_centauri(line, flushed, from),
            Self::Centauri2 => time_of_centauri_2(line, flushed),
            Self::Elegoo => 0.0,
        }
    }
}

fn time_of_centauri(line: Line, flushed: f32, [x, y]: [f64; 2]) -> f32 {
    /// Changing and heating, and wiping after each part that is flushed.
    const START: f32 = 18.2;

    const WIPING: f32 = 2.8;
    const MOST_AT_ONCE: f32 = 73.0;
    const SPEED: f32 = 500.0;
    const TRAVEL_SPEED: f32 = 5000.0;
    const PARKED: [f64; 2] = [256.0, 0.0];

    let cooling = word(line, 'P', 5000.0, [0.0, 20_000.0]) * 0.001;
    let away = ((y - PARKED[1]).abs() + (x - PARKED[0]).abs()) as f32;
    let mut time = START + away / TRAVEL_SPEED * 60.0;
    let mut left = flushed;

    while left > 0.0 {
        let length = left.min(MOST_AT_ONCE);
        left -= length;

        let feeding = if length >= MOST_AT_ONCE {
            time_to_feed(30.0, SPEED) + time_to_feed(35.0, SPEED) + time_to_feed(10.0, TAIL_SPEED)
        } else {
            time_to_feed(length, SPEED)
        };

        time += feeding + time_to_feed(2.0, TAIL_SPEED) + cooling + WIPING;
    }

    time
}

fn time_of_centauri_2(line: Line, flushed: f32) -> f32 {
    const START: f32 = 31.0;
    const WIPING: f32 = 5.0;

    /// How much is flushed at the speed of the filament before.
    const OLD: f32 = 15.0;

    const RETRACT_SPEED: f32 = 1800.0;
    const SPEEDS: [f32; 2] = [10.0, 600.0];
    const TEMPERATURES: [f32; 2] = [185.0, 350.0];

    /// In degrees a second.
    const COOLING: f32 = 1.36;

    let at_once = word(line, 'K', 75.0, [10.0, 300.0]);
    let old_speed = word(line, 'M', 300.0, SPEEDS);
    let speed = word(line, 'N', 300.0, SPEEDS);
    let waiting = word(line, 'P', 3000.0, [0.0, 20_000.0]) * 0.001;

    let times = ((flushed - OLD).max(0.0) / at_once).ceil().max(1.0);

    let feed =
        |speed: f32| time_to_feed((at_once - 10.0).max(0.0), speed) + time_to_feed(at_once.min(10.0), TAIL_SPEED);

    let between = feed(speed) + time_to_feed(6.0, RETRACT_SPEED) + waiting + WIPING;

    let mut time = START + time_to_feed(OLD.min(flushed), old_speed);
    time += (times - 1.0) * between;
    time += feed(speed * 0.8) + time_to_feed(4.0, RETRACT_SPEED) + waiting + WIPING;

    let printing = line.number('S').unwrap_or(0.0);
    let hot = word(line, 'R', printing + 20.0, TEMPERATURES);
    let cool = word(line, 'S', 250.0, TEMPERATURES);

    if cool < hot { time + (hot - cool) / COOLING } else { time }
}

fn word(line: Line, letter: char, usual: f32, [least, most]: [f32; 2]) -> f32 {
    line.number(letter).unwrap_or(usual).clamp(least, most)
}

fn time_to_feed(length: f32, speed: f32) -> f32 {
    if length > 0.0 { length / speed * 60.0 } else { 0.0 }
}
