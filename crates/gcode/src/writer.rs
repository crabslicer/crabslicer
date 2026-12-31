// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.4.2: GCodeWriter.cpp and Extruder.cpp.

//! Writes single commands, and keeps track of what the printer is doing.

use std::f64::consts::PI;
use std::fmt::Write;

use crabslicer_geometry::math;

use crate::format::{FILAMENT_DIGITS, PLACE_DIGITS, general, is_same_place, push_word};
use crate::params::{Flavor, GcodeParams, LiftKind};

/// In millimetres.
pub const EPSILON: f64 = 1e-4;

/// In millimetres. Less is not worth a command.
const LEAST_FILAMENT: f64 = 1e-6;

/// Into how many straight pieces the circle of a spiral lift is cut.
const SPIRAL_SEGMENTS: i32 = 8;

pub struct Writer {
    pub text: String,
    params: GcodeParams,
    pub is_first_layer: bool,
    /// Where the head is, in millimetres on the bed.
    pub position: [f64; 3],
    /// Before the first move, nobody knows where the head is.
    is_position_known: bool,
    /// How far above its layer the head is.
    lifted: f64,
    /// How far the next travel lifts it.
    to_lift: f64,
    lift_slope: f64,
    /// In millimetres a minute.
    pub speed: f64,
    /// How much filament is pulled back.
    retracted: f64,
    print_acceleration: u32,
    travel_acceleration: u32,
    /// The last one set, and whether the printer waited for it.
    bed: (u32, bool),
}

impl Writer {
    pub fn new(params: &GcodeParams) -> Self {
        Self {
            text: String::new(),
            params: *params,
            is_first_layer: true,
            position: [0.0, 0.0, 0.0],
            is_position_known: false,
            lifted: 0.0,
            to_lift: 0.0,
            lift_slope: params.retraction.lift_slope * PI / 180.0,
            speed: 3600.0,
            retracted: 0.0,
            print_acceleration: 0,
            travel_acceleration: 0,
            bed: (0, true),
        }
    }

    fn command(&mut self, words: &[(char, f64)]) {
        self.text.push_str("G1");

        for &(letter, value) in words {
            push_word(&mut self.text, letter, value, if letter == 'E' { FILAMENT_DIGITS } else { PLACE_DIGITS });
        }

        self.text.push('\n');
    }

    /// Metric, places counted from the corner of the bed, and filament counted from the last command.
    pub fn units(&mut self) {
        self.text.push_str("G90\nG21\nM83 ; use relative distances for extrusion\n");
    }

    pub fn nozzle_temperature(&mut self, degrees: u32, waits: bool) {
        let (code, rest) = if waits { (109, " and wait for it to be reached") } else { (104, "") };
        let _ = writeln!(self.text, "M{code} S{degrees} ; set nozzle temperature{rest}");
    }

    pub fn bed_temperature(&mut self, degrees: u32, waits: bool) {
        let (last, has_waited) = self.bed;

        if degrees == last && (!waits || has_waited) {
            return;
        }

        self.bed = (degrees, waits);
        let (code, rest) = if waits { (190, " and wait for it to be reached") } else { (140, "") };
        let _ = writeln!(self.text, "M{code} S{degrees} ; set bed temperature{rest}");
    }

    pub fn set_print_acceleration(&mut self, acceleration: u32) {
        if acceleration == 0 || acceleration == self.print_acceleration {
            return;
        }

        self.print_acceleration = acceleration;
        let letter = if self.params.flavor == Flavor::Marlin { 'P' } else { 'S' };
        let _ = writeln!(self.text, "M204 {letter}{acceleration}");
    }

    pub fn set_travel_acceleration(&mut self, acceleration: u32) {
        if self.params.flavor == Flavor::MarlinLegacy {
            return self.set_print_acceleration(acceleration);
        }

        if acceleration != 0 && acceleration != self.travel_acceleration {
            self.travel_acceleration = acceleration;
            let _ = writeln!(self.text, "M204 T{acceleration}");
        }
    }

    /// In millimetres a minute. `marker` is for the cooling, which takes it out again.
    pub fn set_speed(&mut self, speed: f64, marker: &str) {
        self.speed = speed;
        self.command(&[('F', speed)]);
        self.text.pop();
        self.text.push_str(marker);
        self.text.push('\n');
    }

    fn travel_speed(&self) -> f64 {
        let speeds = &self.params.speeds;

        60.0 * if self.is_first_layer { speeds.first_layer_travel } else { speeds.travel }
    }

    /// Straight to a place, lifted on the way if [`Writer::lift_next_travel`] was called. `is_height_new` goes to its
    /// height even when the head could stay a little above it.
    pub fn travel_to(&mut self, target: [f64; 3], is_height_new: bool) {
        let speed = self.travel_speed();

        if self.to_lift.abs() > EPSILON {
            let mut target = target;
            let lifted = self.to_lift + self.position[2];

            if (!self.is_position_known || self.position != target) && lifted > target[2] {
                self.lifted = lifted - target[2];
                target[2] = lifted;
            }

            self.to_lift = 0.0;
            self.lift_towards(target, speed);
            self.move_to(target, speed);
        } else if !is_height_new && !self.changes_height(target[2]) {
            self.stay_above(target[2]);
            self.command(&[('X', target[0]), ('Y', target[1]), ('F', speed)]);
            self.position[0] = target[0];
            self.position[1] = target[1];
        } else {
            self.lifted = 0.0;
            // OrcaSlicer does not go slower here on the first layer, unlike with other travel.
            self.move_to(target, 60.0 * self.params.speeds.travel);
        }

        self.is_position_known = true;
    }

    fn lift_towards(&mut self, target: [f64; 3], speed: f64) {
        let [x, y, z] = self.position;
        let [dx, dy, dz] = [target[0] - x, target[1] - y, target[2] - z];
        let length = (dx * dx + dy * dy).sqrt();

        if dz <= 0.0 || length == 0.0 {
            return;
        }

        match self.params.retraction.lift_kind {
            LiftKind::Straight => self.go_to_height(target[2]),
            LiftKind::Spiral if self.is_position_known => {
                let radius = dz / (2.0 * PI * math::atan(self.lift_slope));
                let [along_x, along_y] = [radius * (dx / length), radius * (dy / length)];
                self.spiral_to(target[2], [-along_y, along_x], speed);
            }
            LiftKind::Slope if self.is_position_known && math::atan2(dz, length) < self.lift_slope => {
                let slope = math::tan(self.lift_slope);
                let along = |part: f64| part / length * dz / slope;
                self.command(&[('X', along(dx) + x), ('Y', along(dy) + y), ('Z', dz + z), ('F', speed)]);
            }
            _ => {}
        }
    }

    fn move_to(&mut self, target: [f64; 3], speed: f64) {
        let [x, y, z] = target;

        if self.is_position_known {
            self.command(&[('X', x), ('Y', y), ('Z', z), ('F', speed)]);
        } else {
            self.command(&[('X', x), ('Y', y), ('F', speed)]);
            self.go_to_height(z);
        }

        self.position = target;
    }

    fn spiral_to(&mut self, height: f64, [to_x, to_y]: [f64; 2], speed: f64) {
        let [x, y, start] = self.position;
        let (center_x, center_y) = (x + to_x, y + to_y);
        let radius = (to_x * to_x + to_y * to_y).sqrt();
        let start_angle = math::atan2(y - center_y, x - center_x);

        let _ = writeln!(self.text, "G1 F{}", general(speed));

        let mut place = |x: f64, y: f64, z: f64| {
            let _ = writeln!(self.text, "G1 X{} Y{} Z{}", general(x), general(y), general(z));
        };

        for segment in 1..SPIRAL_SEGMENTS {
            let share = f64::from(segment) / f64::from(SPIRAL_SEGMENTS);
            let angle = start_angle + 2.0 * PI * share;

            place(
                center_x + radius * math::cos(angle),
                center_y + radius * math::sin(angle),
                start + (height - start) * share,
            );
        }

        place(x, y, height);
        self.position[2] = height;
    }

    /// Whether going to a layer at `height` moves the head, or it is above that anyway.
    pub fn changes_height(&self, height: f64) -> bool {
        let current = self.position[2];

        if self.lifted > 0.0 {
            !(height >= current - self.lifted && height <= current)
        } else {
            (current - height).abs() >= EPSILON
        }
    }

    fn stay_above(&mut self, height: f64) {
        self.lifted -= height - (self.position[2] - self.lifted);

        if self.lifted.abs() < EPSILON {
            self.lifted = 0.0;
        }
    }

    /// Straight down or up to a layer.
    pub fn go_to_layer(&mut self, height: f64) {
        self.lifted = 0.0;
        self.go_to_height(height);
    }

    fn go_to_height(&mut self, height: f64) {
        self.position[2] = height;
        self.command(&[('Z', height), ('F', self.travel_speed())]);
    }

    pub fn is_at_height(&self, height: f64) -> bool {
        is_same_place(self.position[2], height)
    }

    pub fn lift_next_travel(&mut self) {
        let lift = self.params.retraction.lift;

        if self.lifted == 0.0 && self.to_lift == 0.0 && lift > 0.0 {
            self.to_lift = lift;
        }
    }

    /// Goes straight to a place while it feeds `filament` millimetres, or pulls back as many when negative.
    pub fn extrude_to(&mut self, [x, y]: [f64; 2], filament: f64) {
        self.position[0] = x;
        self.position[1] = y;

        if filament.abs() <= f64::EPSILON {
            return self.command(&[('X', x), ('Y', y)]);
        }

        if filament < 0.0 {
            self.retracted -= filament;
        }

        self.command(&[('X', x), ('Y', y), ('E', filament)]);
    }

    /// Pulls the filament back until it is `length` back.
    pub fn retract(&mut self, length: f64) {
        let missing = (length - self.retracted).max(0.0);

        self.retracted += missing;

        if missing >= LEAST_FILAMENT {
            self.command(&[('E', -missing), ('F', whole_speed(self.params.retraction.speed))]);
        }
    }

    pub fn unretract(&mut self) {
        let length = std::mem::take(&mut self.retracted);
        let retraction = &self.params.retraction;
        let return_speed = whole_speed(retraction.return_speed);
        let speed = if return_speed > 0.0 { return_speed } else { whole_speed(retraction.speed) };

        if length >= LEAST_FILAMENT {
            self.command(&[('E', length), ('F', speed)]);
        }
    }
}

/// Millimetres a second, rounded, to millimetres a minute.
fn whole_speed(speed: f64) -> f64 {
    (speed + 0.5).floor() * 60.0
}

/// In percent.
pub fn fan_command(speed: u32) -> String {
    format!("M106 S{}\n", (255.5 * f64::from(speed) / 100.0) as u32)
}
