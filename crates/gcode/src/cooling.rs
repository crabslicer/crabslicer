// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: GCode/CoolingBuffer.cpp.

//! Gives each layer time to harden: prints short ones slower, and sets the fan. Works on the text of a layer, where
//! the export left markers.

use std::fmt::Write;
use std::ops::Range;

use crate::params::{Cooling, GcodeParams};
use crate::writer::{EPSILON, additional_fan_command, fan_command};

/// At the end of a line that sets the speed of what is printed next.
pub const SET_SPEED: &str = ";_EXTRUDE_SET_SPEED";
pub const OUTER_WALL: &str = ";_EXTERNAL_PERIMETER";
pub const WIPE: &str = ";_WIPE";
pub const LINE_END: &str = ";_EXTRUDE_END";
pub const OVERHANG_START: &str = ";_OVERHANG_FAN_START";
pub const OVERHANG_END: &str = ";_OVERHANG_FAN_END";
pub const INTERNAL_BRIDGE_START: &str = ";_INTERNAL_BRIDGE_FAN_START";
pub const INTERNAL_BRIDGE_END: &str = ";_INTERNAL_BRIDGE_FAN_END";
pub const SUPPORT_INTERFACE_START: &str = ";_SUPP_INTERFACE_FAN_START";
pub const SUPPORT_INTERFACE_END: &str = ";_SUPP_INTERFACE_FAN_END";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Marker {
    LineEnd,
    OverhangStart,
    OverhangEnd,
    InternalBridgeStart,
    InternalBridgeEnd,
    SupportInterfaceStart,
    SupportInterfaceEnd,
}

/// The speeds of the fan for a layer, where they differ from the usual one.
struct Fans {
    usual: u32,
    overhang: Option<u32>,
    internal_bridge: Option<u32>,
    support_interface: Option<u32>,
}

/// A command that takes time or sets a speed, or a marker.
#[derive(Clone, Debug)]
struct Step {
    text: Range<usize>,
    marker: Option<Marker>,
    is_move: bool,
    has_speed: bool,
    is_outer_wall: bool,
    is_wipe: bool,

    /// Whether what it prints may be slower.
    may_slow: bool,

    /// In millimetres.
    length: f32,

    /// In millimetres a second.
    speed: f32,

    /// In seconds.
    time: f32,
    longest_time: f32,
    is_slowed: bool,
}

impl Step {
    fn is_adjustable(&self) -> bool {
        self.may_slow && self.time < self.longest_time
    }
}

pub struct Cooler {
    params: Cooling,

    /// The usual speed of the last layer.
    fan: Option<u32>,

    /// What the fan was last told.
    current_fan: Option<u32>,
    additional_fan: Option<u32>,
    is_filament_absolute: bool,
    head: Head,
}

/// What the head was last told, across layers.
struct Head {
    /// In millimetres.
    place: [f32; 3],
    filament: f32,

    /// In millimetres a second.
    speed: f32,
}

impl Cooler {
    pub fn new(params: &GcodeParams) -> Self {
        let head = Head { place: [0.0; 3], filament: 0.0, speed: params.speeds.travel as f32 };

        Self {
            params: params.cooling,
            fan: None,
            current_fan: None,
            additional_fan: None,
            is_filament_absolute: params.is_filament_absolute,
            head,
        }
    }

    pub fn cool(&mut self, text: &str, layer: usize) -> String {
        let mut steps = self.read(text);
        let least_speed = self.params.least_speed as f32;

        let time = if self.params.slows_down {
            slow_down(&mut steps, self.params.least_layer_time as f32, least_speed)
        } else {
            total_time(&steps)
        };

        self.write(text, &steps, layer, time)
    }

    fn fans(&self, layer: usize, time: f32) -> Fans {
        let params = &self.params;
        let until = params.layers_without_fan as usize;
        let first = params.first_layer_fan.filter(|_| until == 0);
        let always = |usual: u32| Fans { usual, overhang: None, internal_bridge: None, support_interface: None };

        if let (0, Some(speed)) = (layer, first) {
            return always(speed);
        }

        if layer < until {
            return always(0);
        }

        let mut usual = if params.keeps_fan_on { params.fan_min as u32 } else { 0 };
        let (least_time, fan_time) = (params.least_layer_time as f32, params.fan_layer_time as f32);

        if time < least_time {
            usual = params.fan_max as u32;
        } else if time < fan_time {
            let share = f64::from((time - least_time) / (fan_time - least_time));
            let (min, max) = (f64::from(params.fan_min as f32), f64::from(params.fan_max as f32));
            usual = (share * min + (1.0 - share) * max) as u32;
        }

        let mut overhang = params.overhang_fan;
        let full = params.full_fan_layer as usize;

        if layer + 1 < full {
            let risen = |speed: u32| {
                let speed = speed as f32;

                let risen = if let Some(first) = first {
                    // From that of the first layer.
                    let first = first as f32;

                    first + layer as f32 / (full - 1) as f32 * (speed - first)
                } else {
                    speed * ((layer + 1 - until) as f32 / (full - until) as f32)
                };

                (risen + 0.5) as u32
            };

            usual = risen(usual);
            overhang = risen(overhang);
        }

        let overhang = (overhang > usual).then_some(overhang);

        Fans {
            usual,
            overhang,
            internal_bridge: params.internal_bridge_fan.or(overhang),
            support_interface: params.support_interface_fan,
        }
    }

    /// Finds everything that takes time or sets a speed.
    fn read(&mut self, text: &str) -> Vec<Step> {
        let least_speed = self.params.least_speed as f32;
        let head = &mut self.head;
        let mut steps: Vec<Step> = Vec::new();
        // The step that set the speed of the line being printed, if that may change.
        let mut adjusted: Option<usize> = None;
        let mut has_printed = false;
        let mut start = 0;

        for line in text.split_inclusive('\n') {
            let range = start..start + line.len();
            start = range.end;
            let content = line.trim_end_matches('\n');

            let mut step = Step {
                text: range,
                marker: None,
                // The profile's own G-code may have arcs.
                is_move: ["G1 ", "G0 ", "G2 ", "G3 "].iter().any(|code| line.starts_with(code)),
                has_speed: false,
                is_outer_wall: false,
                is_wipe: false,
                may_slow: false,
                length: 0.0,
                speed: 0.0,
                time: 0.0,
                longest_time: 0.0,
                is_slowed: false,
            };

            let sets_place = line.starts_with("G92 ");

            if !step.is_move && !sets_place {
                step.marker = match content {
                    LINE_END => Some(Marker::LineEnd),
                    OVERHANG_START => Some(Marker::OverhangStart),
                    OVERHANG_END => Some(Marker::OverhangEnd),
                    INTERNAL_BRIDGE_START => Some(Marker::InternalBridgeStart),
                    INTERNAL_BRIDGE_END => Some(Marker::InternalBridgeEnd),
                    SUPPORT_INTERFACE_START => Some(Marker::SupportInterfaceStart),
                    SUPPORT_INTERFACE_END => Some(Marker::SupportInterfaceEnd),
                    _ => continue,
                };

                if step.marker == Some(Marker::LineEnd) {
                    adjusted = None;
                }

                steps.push(step);
                continue;
            }

            let mut new_place = head.place;
            let mut filament = head.filament;

            for word in content.split(';').next().unwrap_or_default().split([' ', '\t']).skip(1) {
                let Some(value) = word.get(1..) else { continue };
                let value = value.parse::<f64>().unwrap_or(0.0) as f32;

                match word.as_bytes()[0] {
                    b'X' => new_place[0] = value,
                    b'Y' => new_place[1] = value,
                    b'Z' => new_place[2] = value,
                    b'E' => filament = value,
                    b'F' => {
                        head.speed = value / 60.0;
                        step.has_speed = true;
                    }
                    _ => {}
                }
            }

            // How much is fed, or where the filament was told to be.
            let fed = if self.is_filament_absolute { filament - head.filament } else { filament };
            head.filament = filament;

            if sets_place {
                head.place = new_place;
                continue;
            }

            let sets_speed = line.contains(SET_SPEED);
            step.is_outer_wall = line.contains(OUTER_WALL);
            step.is_wipe = line.contains(WIPE);
            step.may_slow = sets_speed && !step.is_wipe && !(self.params.keeps_outer_wall_speed && step.is_outer_wall);
            has_printed |= sets_speed;

            if step.may_slow {
                adjusted = Some(steps.len());
            }

            let [dx, dy, dz] = [0, 1, 2].map(|axis| new_place[axis] - head.place[axis]);
            let squared = dx * dx + dy * dy + dz * dz;
            head.place = new_place;
            // OrcaSlicer, too, takes the filament of the last command that had any, which keeps some lines that do nothing.
            step.length = if squared > 0.0 { squared.sqrt() } else { fed.abs() };
            step.speed = head.speed;

            if has_printed {
                step.time = if step.length > 0.0 { step.length / head.speed } else { 0.0 };
                step.longest_time = step.time;

                if adjusted.is_some() {
                    step.longest_time = step.time.max(step.length / least_speed);
                }
            }

            // What is printed counts towards the step that set its speed.
            if let Some(active) = adjusted.and_then(|index| steps.get_mut(index)) {
                active.length += step.length;
                active.time += step.time;
                active.longest_time += step.longest_time;
            } else {
                steps.push(step);
            }
        }

        steps
    }

    fn write(&mut self, text: &str, steps: &[Step], layer: usize, time: f32) -> String {
        let mut out = String::with_capacity(text.len());
        let Fans { usual, overhang, internal_bridge, support_interface } = self.fans(layer, time);
        let weakest = self.params.weakest_fan;

        // The layer before may have ended over nothing.
        if [self.fan, self.current_fan] != [Some(usual); 2] {
            self.fan = Some(usual);
            self.current_fan = Some(usual);
            out.push_str(&fan_command(usual, weakest));
        }

        if let Some(speed) = self.params.additional_fan {
            let speed = if layer < self.params.layers_without_fan as usize { 0 } else { speed };

            if self.additional_fan.replace(speed) != Some(speed) {
                out.push_str(&additional_fan_command(speed));
            }
        }

        let mut position = 0;
        let mut speed = 0;
        let (mut is_over_nothing, mut is_over_sparse, mut is_below_model) = (false, false, false);

        for step in steps {
            out.push_str(&text[position..step.text.start]);
            position = step.text.end;

            let has_changed = match step.marker {
                Some(Marker::OverhangStart) => overhang.is_some() && !std::mem::replace(&mut is_over_nothing, true),
                Some(Marker::InternalBridgeStart) => {
                    internal_bridge.is_some() && !std::mem::replace(&mut is_over_sparse, true)
                }
                Some(Marker::OverhangEnd) => {
                    is_over_nothing = false;

                    true
                }
                Some(Marker::InternalBridgeEnd) => {
                    is_over_sparse = false;

                    true
                }
                Some(Marker::SupportInterfaceStart) => {
                    support_interface.is_some() && !std::mem::replace(&mut is_below_model, true)
                }
                Some(Marker::SupportInterfaceEnd) => {
                    let has_ended = std::mem::take(&mut is_below_model);

                    // OrcaSlicer forgets to take it out where the fan was left as it is.
                    if !has_ended {
                        out.push_str(&text[step.text.clone()]);
                    }

                    has_ended
                }
                Some(Marker::LineEnd) => false,
                None => {
                    write_move(&mut out, &text[step.text.clone()], step, &mut speed);

                    false
                }
            };

            if has_changed {
                let over_nothing = overhang.filter(|_| is_over_nothing);
                let over_sparse = internal_bridge.filter(|_| is_over_sparse);
                let below_model = support_interface.filter(|_| is_below_model);
                let speed = over_nothing.or(over_sparse).or(below_model).unwrap_or(usual);

                if self.current_fan.replace(speed) != Some(speed) {
                    out.push_str(&fan_command(speed, weakest));
                }
            }
        }

        out.push_str(&text[position..]);

        out
    }
}

/// `speed` is the last one written, in millimetres a minute. One that is set already is left out.
fn write_move(out: &mut String, line: &str, step: &Step, speed: &mut i64) {
    if !step.may_slow && !step.is_outer_wall && !step.is_wipe && !step.has_speed {
        return out.push_str(line);
    }

    let end = line.find(';').unwrap_or(line.len());
    let number = line.find(" F").map_or(line.len(), |index| index + 2);
    let rest = line[number..].find([' ', ';', '\n']).map_or(line.len(), |index| number + index);

    let new_speed = if step.is_slowed {
        (60.0 * f64::from(step.speed) + 0.5).floor() as i64
    } else {
        line[number..rest].parse::<f64>().unwrap_or(0.0) as i64
    };

    if new_speed == *speed {
        if step.may_slow || step.is_outer_wall || step.is_wipe || step.length == 0.0 {
            return;
        }

        let before = line[..number - 2].trim_end();

        if before.len() > 2 {
            out.push_str(before);
        }

        out.push_str(&line[rest.min(end)..end]);
    } else if step.is_slowed {
        let _ = write!(out, "{}{new_speed}{}", &line[..number], &line[rest.min(end)..end]);
        *speed = new_speed;
    } else {
        out.push_str(&line[..end]);
        *speed = new_speed;
    }

    if end < line.len() {
        let mut comment = line[end..].to_owned();

        for (is_there, marker) in [(true, SET_SPEED), (step.is_outer_wall, OUTER_WALL), (step.is_wipe, WIPE)] {
            if is_there && (step.may_slow || step.is_outer_wall || step.is_wipe) {
                comment = comment.replacen(marker, "", 1);
            }
        }

        out.push_str(&comment);
    }
}

fn total_time(steps: &[Step]) -> f32 {
    steps.iter().fold(0.0, |sum, step| sum + step.time)
}

/// Makes the fastest lines slower until the layer takes `least_time`, or as long as it can. Gives how long it takes.
fn slow_down(steps: &mut [Step], least_time: f32, least_speed: f32) -> f32 {
    let time = total_time(steps);
    // A little more, since speeds are rounded later.
    let limit = least_time * 1.001;

    let longest =
        steps.iter().fold(0.0, |sum, step| sum + if step.is_adjustable() { step.longest_time } else { step.time });

    // The fastest first, then the ones that stay as they are.
    let mut order: Vec<usize> = (0..steps.len()).collect();

    order.sort_by(|&a, &b| {
        let (a, b) = (&steps[a], &steps[b]);

        b.is_adjustable().cmp(&a.is_adjustable()).then(b.speed.total_cmp(&a.speed))
    });

    let adjustable: Vec<usize> = order.iter().copied().filter(|&index| steps[index].is_adjustable()).collect();

    if time > limit {
        // It is slow enough as it is.
    } else if longest > limit {
        stretch(steps, &adjustable, limit - time, least_speed);
    } else {
        for &index in &adjustable {
            let step = &mut steps[index];
            step.time = step.longest_time;
            step.is_slowed = true;

            if step.time > 0.0 {
                step.speed = step.length / step.time;
            }
        }
    }

    // In this order even if nothing got slower, as the last digit can depend on it, and the fan on that.
    order.iter().fold(0.0, |sum, &index| sum + steps[index].time)
}

/// Brings the fastest lines down to the speed of the next fastest, and so on, until the layer takes `missing` longer.
fn stretch(steps: &mut [Step], fastest_first: &[usize], mut missing: f32, least_speed: f32) {
    let mut first = 0;
    let mut speed = steps[fastest_first[0]].speed;

    loop {
        let is_as_fast = |&&index: &&usize| f64::from(steps[index].speed) > f64::from(speed) - EPSILON;
        first += fastest_first[first..].iter().take_while(is_as_fast).count();

        let next = fastest_first.get(first).map(|&index| steps[index].speed);
        let limit = next.unwrap_or(0.0).max(least_speed);
        let gain = fastest_first.iter().map(|&index| &steps[index]).filter(|step| step.speed > limit);
        let gain = gain.fold(0.0f32, |sum, step| sum + step.time * (step.speed / limit - 1.0));
        let is_enough = gain >= missing;
        let new_speed = if is_enough { speed_for(steps, fastest_first, limit, missing) } else { limit };

        for &index in fastest_first {
            let step = &mut steps[index];

            if step.speed > new_speed {
                step.time *= (step.speed / new_speed).max(1.0);
                step.speed = new_speed;
                step.is_slowed = true;
            }
        }

        missing -= gain;

        match next {
            Some(next) if !is_enough => speed = next,
            _ => return,
        }
    }
}

/// The speed at which all lines faster than that take `missing` longer together. Not below `least`.
fn speed_for(steps: &[Step], candidates: &[usize], mut least: f32, missing: f32) -> f32 {
    const MOST_TRIES: usize = 20;

    let mut new_speed = least;

    for _ in 0..MOST_TRIES {
        let (mut length, mut time) = (0.0f64, f64::from(missing));

        for step in candidates.iter().map(|&index| &steps[index]).filter(|step| step.speed > least) {
            length += f64::from(step.time) * f64::from(step.speed);
            time += f64::from(step.time);
        }

        if time < 0.0 {
            return least;
        }

        new_speed = (length / time) as f32;

        if f64::from(new_speed) < f64::from(least) + EPSILON {
            return new_speed;
        }

        // Lines that turn out to be slower already must not be counted.
        if !candidates.iter().any(|&index| steps[index].speed > least && steps[index].speed < new_speed) {
            return new_speed;
        }

        least = new_speed;
    }

    new_speed
}
