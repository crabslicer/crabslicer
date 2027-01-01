// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.4.2: GCodeWriter.cpp and Extruder.cpp.

//! Writes single commands, and keeps track of what the printer is doing.

use std::f64::consts::PI;
use std::fmt::Write;

use crabslicer_geometry::math;

use crate::format::{FILAMENT_DIGITS, PLACE_DIGITS, general, is_same_place, push_word, rounded_to};
use crate::params::{Flavor, GcodeParams, LiftKind, MachineLimits, Retraction};

/// In millimetres.
pub const EPSILON: f64 = 1e-4;

/// In millimetres a second. Less of a change is not worth a command.
const LEAST_JERK: f64 = 0.01;

/// In millimetres. Less is not worth a command.
const LEAST_FILAMENT: f64 = 1e-6;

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
    /// How much more is pushed forward again.
    return_extra: f64,
    /// Where the filament is, if that is counted at all.
    filament: f64,
    print_acceleration: u32,
    travel_acceleration: u32,
    jerk: f64,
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
            return_extra: 0.0,
            filament: 0.0,
            print_acceleration: 0,
            travel_acceleration: 0,
            jerk: 0.0,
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

    /// Metric, places counted from the corner of the bed, and filament counted from the last command or retraction.
    pub fn units(&mut self) {
        self.text.push_str("G90\nG21\n");
        self.text.push_str(if self.params.is_filament_absolute {
            "M82 ; use absolute distances for extrusion\nG92 E0\n"
        } else {
            "M83 ; use relative distances for extrusion\n"
        });
    }

    pub fn nozzle_temperature(&mut self, degrees: u32, waits: bool) {
        if self.params.flavor == Flavor::RepRapFirmware {
            let _ = writeln!(self.text, "G10 S{degrees} ; set nozzle temperature");

            if waits {
                self.text.push_str("M116 ; wait for temperature to be reached\n");
            }

            return;
        }

        let (code, rest) = if waits { (109, " and wait for it to be reached") } else { (104, "") };
        let _ = writeln!(self.text, "M{code} S{degrees} ; set nozzle temperature{rest}");
    }

    /// Waits for it, helped by the second fan where there is one.
    pub fn heat_chamber(&mut self, degrees: u32) {
        let [on, off] =
            if self.params.cooling.additional_fan.is_some() { ["M106 P2 S255 \n", "M106 P2 S0 \n"] } else { [""; 2] };
        let _ = write!(self.text, "{on}M191 S{degrees} ;set chamber_temperature and wait for it to be reached\n{off}");
    }

    pub fn stop_heating_chamber(&mut self) {
        self.text.push_str("M141 S0;set chamber_temperature\n");
    }

    /// When something else has the printer heat its bed and wait.
    pub fn bed_is_heated(&mut self, degrees: u32) {
        self.bed = (degrees, true);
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
        let limit = self.params.accelerations.limit as u32;
        let acceleration = if limit > 0 { acceleration.min(limit) } else { acceleration };

        if acceleration == 0 || acceleration == self.print_acceleration {
            return;
        }

        self.print_acceleration = acceleration;

        let _ = match self.params.flavor {
            Flavor::MarlinLegacy => writeln!(self.text, "M204 S{acceleration}"),
            Flavor::Marlin | Flavor::RepRapFirmware => writeln!(self.text, "M204 P{acceleration}"),
            Flavor::Repetier => writeln!(self.text, "M201 X{acceleration} Y{acceleration}"),
            Flavor::Klipper => {
                writeln!(self.text, "SET_VELOCITY_LIMIT{}", self.klipper_acceleration(acceleration))
            }
        };
    }

    fn klipper_acceleration(&self, acceleration: u32) -> String {
        let share = self.params.accelerations.in_short_moves;
        let in_short_moves = share.map(|percent| f64::from(acceleration) * percent / 100.0);
        let in_short_moves = in_short_moves.map(|value| format!(" ACCEL_TO_DECEL={}", general(value)));

        format!(" ACCEL={acceleration}{}", in_short_moves.unwrap_or_default())
    }

    fn set_travel_acceleration(&mut self, acceleration: u32) {
        let has_own = self.params.flavor.has_travel_acceleration();
        let limit = self.params.accelerations.travel_limit as u32;
        let acceleration = if limit > 0 { acceleration.min(limit) } else { acceleration };
        let last = if has_own { &mut self.travel_acceleration } else { &mut self.print_acceleration };

        if acceleration == 0 || acceleration == *last {
            return;
        }

        *last = acceleration;

        let _ = match self.params.flavor {
            Flavor::Marlin | Flavor::RepRapFirmware => writeln!(self.text, "M204 T{acceleration}"),
            Flavor::Repetier => writeln!(self.text, "M202 X{acceleration} Y{acceleration}"),
            _ => writeln!(self.text, "M204 S{acceleration}"),
        };
    }

    /// The limits for x and y, for which zero is none.
    fn limited_jerk(&self, jerk: f64) -> [f64; 2] {
        self.params.jerks.limits.map(|limit| if limit > 0.0 { jerk.min(limit) } else { jerk })
    }

    pub fn set_jerk(&mut self, jerk: f64) {
        if jerk < LEAST_JERK || (jerk - self.jerk).abs() < EPSILON {
            return;
        }

        self.jerk = jerk;
        let [x, y] = self.limited_jerk(jerk);

        let _ = match self.params.flavor {
            Flavor::Klipper => {
                writeln!(self.text, "SET_VELOCITY_LIMIT SQUARE_CORNER_VELOCITY={}", general(x.min(y)))
            }
            Flavor::Repetier => writeln!(self.text, "M207 X{}", general(x.min(y))),
            _ => writeln!(self.text, "M205 X{} Y{}", general(x), general(y)),
        };
    }

    /// For the line or the travel that comes next. Zeros leave both as they are.
    pub fn set_motion(&mut self, acceleration: u32, jerk: f64, is_travel: bool) {
        if self.params.flavor != Flavor::Klipper {
            if is_travel {
                self.set_travel_acceleration(acceleration);
            } else {
                self.set_print_acceleration(acceleration);
            }

            return self.set_jerk(jerk);
        }

        // Klipper has one command for both.
        let limit = self.params.accelerations.limit as u32;
        let acceleration = if limit > 0 { acceleration.min(limit) } else { acceleration };
        let [x, y] = self.limited_jerk(jerk);
        let jerk = x.min(y);
        let mut words = String::new();

        if acceleration != 0 && acceleration != self.print_acceleration {
            self.print_acceleration = acceleration;
            words = self.klipper_acceleration(acceleration);
        }

        if jerk > LEAST_JERK && (jerk - self.jerk).abs() >= EPSILON {
            self.jerk = jerk;
            let _ = write!(words, " SQUARE_CORNER_VELOCITY={}", general(jerk));
        }

        if !words.is_empty() {
            let _ = writeln!(self.text, "SET_VELOCITY_LIMIT{words}");
        }
    }

    pub fn set_junction_deviation(&mut self, deviation: f64) {
        if self.params.flavor == Flavor::Marlin && deviation > 0.0 {
            let _ = writeln!(self.text, "M205 J{deviation:.3}");
        }
    }

    pub fn set_pressure_advance(&mut self, seconds: f64) {
        const DIGITS: i32 = 4;
        let value = rounded_to(seconds, DIGITS);

        let _ = match self.params.flavor {
            Flavor::Klipper => write!(self.text, "SET_PRESSURE_ADVANCE ADVANCE={value};"),
            Flavor::RepRapFirmware => write!(self.text, "M572 D0 S{value};"),
            Flavor::Repetier => write!(self.text, "M233 X{value} Y{value} ;"),
            _ => write!(self.text, "M900 K{value};"),
        };

        self.text.push_str(" Override pressure advance value\n");
    }

    /// Whether the printer notes how far it is.
    pub fn set_power_loss_recovery(&mut self, is_on: bool) {
        if self.params.flavor == Flavor::Marlin {
            let _ = writeln!(self.text, "M413 S{}", u8::from(is_on));
        }
    }

    /// Tells the firmware what never to exceed.
    pub fn set_limits(&mut self, limits: &MachineLimits) {
        let flavor = self.params.flavor;

        if !matches!(flavor, Flavor::MarlinLegacy | Flavor::Marlin | Flavor::RepRapFirmware) {
            return;
        }

        let whole = |value: f64| (value + 0.5) as i64;
        let is_reprap = flavor == Flavor::RepRapFirmware;
        // RepRapFirmware counts in minutes.
        let factor = if is_reprap { 60.0 } else { 1.0 };
        let [printing, retracting, travel] = [limits.printing, limits.retracting, limits.travel].map(whole);

        let [x, y, z, e] = limits.accelerations.map(whole);
        let _ = writeln!(self.text, "M201 X{x} Y{y} Z{z} E{e}");
        let [x, y, z, e] = limits.speeds.map(|speed| whole(speed * factor));
        let _ = writeln!(self.text, "M203 X{x} Y{y} Z{z} E{e}");

        let _ = match flavor {
            Flavor::RepRapFirmware => {
                writeln!(self.text, "M204 P{printing} T{travel} ; sets acceleration (P, T), mm/sec^2")
            }
            Flavor::Marlin => writeln!(
                self.text,
                "M204 P{printing} R{retracting} T{travel} ; sets acceleration (P, T) and retract acceleration (R), \
                 mm/sec^2"
            ),
            _ => writeln!(self.text, "M204 P{printing} R{retracting} T{printing}"),
        };

        let (code, unit) = if is_reprap { (566, "min") } else { (205, "sec") };
        let [x, y, z, e] = limits.jerks.map(|jerk| jerk * factor);
        let _ = writeln!(self.text, "M{code} X{x:.2} Y{y:.2} Z{z:.2} E{e:.2} ; sets the jerk limits, mm/{unit}");
        self.set_junction_deviation(limits.junction_deviation);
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

    /// Of going up or down.
    fn vertical_speed(&self) -> f64 {
        let own = self.params.speeds.vertical;

        if own > 0.0 { 60.0 * own } else { self.travel_speed() }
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
                self.spiral_to(target[2], [-along_y, along_x]);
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

    fn spiral_to(&mut self, height: f64, [to_x, to_y]: [f64; 2]) {
        // Into how many straight pieces the circle is cut.
        let segments = (8.0 * (0.01 / self.params.resolution)).round().clamp(4.0, 16.0) as i32;
        let [x, y, start] = self.position;
        let (center_x, center_y) = (x + to_x, y + to_y);
        let radius = (to_x * to_x + to_y * to_y).sqrt();
        let start_angle = math::atan2(y - center_y, x - center_x);

        let _ = writeln!(self.text, "G1 F{}", general(self.vertical_speed()));

        let mut place = |x: f64, y: f64, z: f64| {
            let _ = writeln!(self.text, "G1 X{} Y{} Z{}", general(x), general(y), general(z));
        };

        for segment in 1..segments {
            let share = f64::from(segment) / f64::from(segments);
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
        self.command(&[('Z', height), ('F', self.vertical_speed())]);
    }

    pub fn is_at_height(&self, height: f64) -> bool {
        is_same_place(self.position[2], height)
    }

    pub fn lift_next_travel(&mut self) {
        let Retraction { lift, lift_above, lift_below, .. } = self.params.retraction;
        let height = self.position[2];

        if height < lift_above || lift_below != 0.0 && height > lift_below {
            return;
        }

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

        let filament = self.feed(filament);
        self.command(&[('X', x), ('Y', y), ('E', filament)]);
    }

    /// What to write to feed this much filament.
    fn feed(&mut self, length: f64) -> f64 {
        if !self.params.is_filament_absolute {
            return length;
        }

        self.filament += length;

        self.filament
    }

    /// Pulls the filament back until it is `length` back.
    pub fn retract(&mut self, length: f64) {
        let Retraction { is_by_firmware, return_extra, speed, .. } = self.params.retraction;
        // The firmware knows how long it is, so any length does.
        let length = if is_by_firmware { 1.0 } else { length };
        let missing = (length - self.retracted).max(0.0);

        self.retracted += missing;
        self.return_extra = return_extra;

        let filament = self.feed(-missing);

        if missing < LEAST_FILAMENT {
            return;
        }

        if is_by_firmware {
            self.text.push_str("G10 ; retract\n");
        } else {
            self.command(&[('E', filament), ('F', whole_speed(speed))]);
        }
    }

    pub fn unretract(&mut self) {
        let length = std::mem::take(&mut self.retracted) + std::mem::take(&mut self.return_extra);
        let filament = self.feed(length);
        let retraction = &self.params.retraction;
        let return_speed = whole_speed(retraction.return_speed);
        let speed = if return_speed > 0.0 { return_speed } else { whole_speed(retraction.speed) };

        if length.abs() < LEAST_FILAMENT {
            return;
        }

        if retraction.is_by_firmware {
            self.text.push_str("G11 ; unretract\n");
            self.count_filament_from_here();
        } else {
            self.command(&[('E', filament), ('F', speed)]);
        }
    }

    /// Keeps the numbers small, and so exact.
    pub fn count_filament_from_here(&mut self) {
        if self.params.is_filament_absolute && self.filament.abs() >= LEAST_FILAMENT {
            self.filament = 0.0;
            self.text.push_str("G92 E0\n");
        }
    }
}

/// Millimetres a second, rounded, to millimetres a minute.
fn whole_speed(speed: f64) -> f64 {
    (speed + 0.5).floor() * 60.0
}

/// Both in percent. A fan that turns at all gets at least the `weakest`.
pub fn fan_command(speed: u32, weakest: u32) -> String {
    let speed = if speed > 0 { speed.max(weakest) } else { 0 };

    format!("M106 S{}\n", (255.5 * f64::from(speed) / 100.0) as u32)
}

/// Of the second fan, in percent.
pub fn additional_fan_command(speed: u32) -> String {
    format!("M106 P2 S{}\n", (255.0 * f64::from(speed) / 100.0) as u32)
}

/// Of the one that cleans the air, in percent.
pub fn exhaust_fan_command(speed: u32) -> String {
    format!("M106 P3 S{}\n", (f64::from(speed) / 100.0 * 255.0) as u32)
}
