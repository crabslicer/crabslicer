// SPDX-License-Identifier: AGPL-3.0-only

//! Says in plain words what a line of G-code does.

use crate::playback::{Deed, Group};

/// What the line does. `deed` is how the printer moves by it, if it does.
pub fn explain(line: &str, deed: Option<&Deed>) -> String {
    let (code, comment) = line.split_once(';').unwrap_or((line, ""));
    let mut words = code.split_ascii_whitespace();

    let Some(command) = words.next() else { return explain_comment(comment.trim()) };
    let words = Words { command: command.to_ascii_uppercase(), rest: words.collect() };

    explain_heat(&words)
        .or_else(|| explain_motion(&words, deed))
        .or_else(|| explain_printer(&words))
        .or_else(|| explain_klipper(&words))
        .unwrap_or_else(|| {
            let name = &words.command;
            let digits = name.trim_start_matches(['G', 'M', 'T']);

            if name.len() == digits.len() + 1 && digits.starts_with(|c: char| c.is_ascii_digit()) {
                format!("{name} is a special command of some printers")
            } else {
                format!("Runs {name} in your printer")
            }
        })
}

fn explain_comment(comment: &str) -> String {
    let value = |name| comment.strip_prefix(name).map(str::trim);
    let length = |name| value(name)?.parse().ok().map(number);

    if let Some(role) = value("TYPE:") {
        return match role {
            "Custom" => "The printer's own start or end comes next".into(),
            role => format!("Comes next: {}", role.to_lowercase()),
        };
    }

    if let Some(top) = length("Z:") {
        return format!("The top of the layer is at {top} mm");
    }

    if let Some(height) = length("HEIGHT:") {
        return format!("The next lines are {height} mm high");
    }

    if let Some(width) = length("WIDTH:") {
        return format!("The next lines are {width} mm wide");
    }

    match comment {
        "" => String::new(),
        "LAYER_CHANGE" => "A new layer begins".into(),
        "WIPE_START" => "A wipe begins".into(),
        "WIPE_END" => "The wipe ends".into(),
        _ => "A note, which the printer skips".into(),
    }
}

struct Words<'a> {
    /// In capitals.
    command: String,
    rest: Vec<&'a str>,
}

impl Words<'_> {
    fn has(&self, letter: char) -> bool {
        self.rest.iter().any(|word| word.starts_with([letter, letter.to_ascii_lowercase()]))
    }

    fn number(&self, letter: char) -> Option<f32> {
        let letters = [letter, letter.to_ascii_lowercase()];
        self.rest.iter().find_map(|word| word.strip_prefix(letters)?.parse().ok())
    }

    /// What Klipper's `NAME=value` says.
    fn setting(&self, name: &str) -> Option<&str> {
        self.rest.iter().find_map(|word| {
            let (key, value) = word.split_once('=')?;

            key.eq_ignore_ascii_case(name).then_some(value)
        })
    }

    fn setting_number(&self, name: &str) -> Option<f32> {
        self.setting(name)?.parse().ok()
    }

    /// Those of X, Y, Z and E that are there.
    fn axes(&self) -> Vec<&'static str> {
        let all = [('X', "X"), ('Y', "Y"), ('Z', "Z"), ('E', "the filament")];
        all.into_iter().filter(|(letter, _)| self.has(*letter)).map(|(_, name)| name).collect()
    }
}

/// With two decimals at most, and fewer for large numbers.
fn number(value: f32) -> String {
    let text = if value.abs() < 10.0 { format!("{value:.2}") } else { format!("{value:.1}") };
    text.trim_end_matches('0').trim_end_matches('.').replace("-0", if value.abs() < 0.005 { "0" } else { "-0" })
}

/// "X, Y and Z".
fn list(names: &[impl AsRef<str>]) -> String {
    match names {
        [] => String::new(),
        [one] => one.as_ref().into(),
        [most @ .., last] => {
            let most: Vec<&str> = most.iter().map(AsRef::as_ref).collect();

            format!("{} and {}", most.join(", "), last.as_ref())
        }
    }
}

fn explain_heat(words: &Words) -> Option<String> {
    let (what, waits) = match &words.command[..] {
        "M104" => ("nozzle", false),
        "M109" => ("nozzle", true),
        "M140" => ("bed", false),
        "M190" => ("bed", true),
        "M141" => ("chamber", false),
        "M191" => ("chamber", true),
        _ => return None,
    };

    let what = match words.number('T').filter(|_| what == "nozzle") {
        Some(tool) => format!("nozzle of tool {tool}"),
        None => what.into(),
    };

    Some(match words.number('S').or_else(|| words.number('R')) {
        Some(0.0) => format!("Turns the heating of the {what} off"),
        Some(heat) if waits => format!("Waits until the {what} is at {} °C", number(heat)),
        Some(heat) => format!("Heats the {what} to {} °C, without waiting", number(heat)),
        None => format!("Sets the temperature of the {what}"),
    })
}

fn explain_motion(words: &Words, deed: Option<&Deed>) -> Option<String> {
    Some(match &words.command[..] {
        "G0" | "G1" | "G2" | "G3" => match (deed, words.number('F')) {
            (Some(deed), _) => explain_deed(deed, matches!(&words.command[..], "G2" | "G3")),
            (None, Some(speed)) if words.rest.len() == 1 => format!("Sets the speed to {} mm/s", number(speed / 60.0)),
            _ => "Stays where it is".into(),
        },
        "G4" => {
            let seconds = words.number('S').or_else(|| words.number('P').map(|value| value / 1000.0));

            match seconds.filter(|seconds| *seconds > 0.0) {
                Some(seconds) => format!("Waits for {} seconds", number(seconds)),
                None => "Waits until all moves are done".into(),
            }
        }
        // RepRapFirmware uses it for the heat of a tool too.
        "G10" if words.has('P') => "Sets up a tool, such as its temperature".into(),
        "G10" | "G22" => "Pulls the filament back, as far as the printer is set to".into(),
        "G11" | "G23" => "Pushes the filament forward again".into(),
        "G17" => "Curves are flat, along X and Y".into(),
        "G20" => "Counts in inches from here".into(),
        "G21" => "Counts in millimetres from here".into(),
        "G28" => {
            let axes = words.axes();
            let axes = if axes.is_empty() { vec!["X", "Y", "Z"] } else { axes };

            format!("Goes home, to find where zero is for {}", list(&axes))
        }
        "G29" => "Measures how even the bed is".into(),
        "G90" => "Counts places from the corner of the bed".into(),
        "G91" => "Counts places from where the nozzle is".into(),
        "G92" => {
            let all = [('X', "X"), ('Y', "Y"), ('Z', "Z"), ('E', "the filament")];

            let set = all
                .into_iter()
                .filter_map(|(letter, name)| words.number(letter).map(|value| format!("{name} as {}", number(value))));

            let set: Vec<String> = set.collect();

            if set.is_empty() { "Counts from zero here".into() } else { format!("Counts {} from here", list(&set)) }
        }
        "M82" => "Counts filament from the beginning".into(),
        "M83" => "Counts filament for each move by itself".into(),
        "M400" => "Waits until all moves are done".into(),
        _ => return None,
    })
}

fn explain_deed(deed: &Deed, is_curve: bool) -> String {
    let length = number(deed.length);
    let speed = format!("at {} mm/s", number(deed.speed.round()));
    let curve = if is_curve { ", in a curve" } else { "" };

    // Some travels move the filament too.
    let filament = match number(deed.filament.abs()) {
        amount if amount == "0" => String::new(),
        amount if deed.filament < 0.0 => format!(", and pulls {amount} mm of filament back"),
        amount => format!(", and pushes {amount} mm of filament forward"),
    };

    match deed.group {
        Group::Line(_) => {
            let what = match deed.name {
                "Start and end" => " outside the model".into(),
                "Other line" => String::new(),
                name => format!(" of {}", name.to_lowercase()),
            };

            format!("Prints {length} mm{what}{curve}, {speed}")
        }
        Group::Travel if deed.is_upright && deed.up > 0.0 => format!("Lifts the nozzle by {length} mm{filament}"),
        Group::Travel if deed.is_upright => format!("Lowers the nozzle by {length} mm{filament}"),
        Group::Travel => format!("Travels {length} mm without printing{curve}, {speed}{filament}"),
        Group::Wipe => format!("Wipes the nozzle along {length} mm of the line"),
        Group::Retraction => format!("Pulls {} mm of filament back", number(deed.filament.abs())),
        Group::Restart if deed.filament == 0.0 => "Stays where it is".into(),
        Group::Restart => format!("Pushes {} mm of filament forward", number(deed.filament)),
        Group::Still => "Stays where it is".into(),
    }
}

fn explain_printer(words: &Words) -> Option<String> {
    let value = words.number('S');
    let percent = |value: Option<f32>| value.map_or("100".into(), number);

    Some(match &words.command[..] {
        "M0" | "M1" | "M25" | "M601" | "PAUSE" => "Pauses the print".into(),
        "M600" => "Pauses to change the filament".into(),
        "M17" => "Turns the motors on".into(),
        "M18" | "M84" => match &words.axes()[..] {
            [] if value.is_some() => "Sets after how long the motors turn off".into(),
            [] => "Turns the motors off".into(),
            axes => format!("Turns the motors off for {}", list(axes)),
        },
        "M73" => match (words.number('P'), words.number('R')) {
            (Some(done), Some(left)) => format!("Shows {done} % done, and {left} minutes left"),
            (Some(done), None) => format!("Shows {done} % done"),
            _ => "Shows how far the print is".into(),
        },
        "M106" | "M107" => {
            let fan = match words.number('P').filter(|fan| *fan != 1.0 && *fan != 0.0) {
                Some(fan) => format!("fan {fan}"),
                None => "the fan".into(),
            };

            let speed = if words.command == "M107" { 0.0 } else { value.unwrap_or(255.0) };

            if speed == 0.0 { format!("Turns {fan} off") } else { format!("Runs {fan} at {:.0} %", speed / 2.55) }
        }
        "M115" => "Asks for the version of the printer's software".into(),
        "M117" => match words.rest.join(" ") {
            text if text.is_empty() => "Clears the message on the printer".into(),
            text => format!("Shows “{text}” on the printer"),
        },
        "M201" => "Limits the acceleration of each axis".into(),
        "M203" => "Limits the speed of each axis".into(),
        "M204" => match value {
            Some(value) => format!("Sets the acceleration to {} mm/s²", number(value)),
            None => {
                let all = [('P', "lines"), ('R', "retractions"), ('T', "travel")];

                let set = all.into_iter().filter_map(|(letter, name)| {
                    words.number(letter).map(|value| format!("{} for {name}", number(value)))
                });

                format!("Sets mm/s²: {}", list(&set.collect::<Vec<_>>()))
            }
        },
        "M205" | "M566" => "Limits sudden changes of speed".into(),
        "M211" if value == Some(0.0) => "Lets the nozzle go past the ends of the axes".into(),
        "M211" => "Keeps the nozzle within the ends of the axes".into(),
        "M220" => format!("Moves at {} % of the speeds in the file", percent(value)),
        "M221" => format!("Pushes out {} % of the filament in the file", percent(value)),
        "M300" => "Beeps".into(),
        "M420" if value == Some(0.0) => "Stops making up for an uneven bed".into(),
        "M420" => "Makes up for an uneven bed, as measured before".into(),
        "M572" | "M900" => {
            let value = value.filter(|_| words.command == "M572").or_else(|| words.number('K'));

            format!("Sets pressure advance{}", value.map_or(String::new(), |value| format!(" to {value}")))
        }
        "M862.1" | "M862.2" | "M862.3" | "M862.4" | "M862.5" | "M862.6" => {
            "Checks that the file is for this printer".into()
        }
        command => {
            let tool: u32 = command.strip_prefix('T')?.parse().ok()?;

            format!("Chooses tool {tool}, or filament {}", tool.checked_add(1)?)
        }
    })
}

fn explain_klipper(words: &Words) -> Option<String> {
    Some(match &words.command[..] {
        "BED_MESH_CALIBRATE" => "Measures how even the bed is".into(),
        "BED_MESH_PROFILE" => "Saves or loads how even the bed is".into(),
        "BED_MESH_CLEAR" => "Stops making up for an uneven bed".into(),
        "QUAD_GANTRY_LEVEL" | "Z_TILT_ADJUST" => "Levels the printer with its motors".into(),
        "SET_FAN_SPEED" => {
            let fan = words.setting("FAN").unwrap_or("a fan");

            match words.setting_number("SPEED") {
                Some(speed) => format!("Runs {fan} at {:.0} %", speed * 100.0),
                None => format!("Sets the speed of {fan}"),
            }
        }
        "SET_PRESSURE_ADVANCE" => match words.setting("ADVANCE") {
            Some(value) => format!("Sets pressure advance to {value}"),
            None => "Sets pressure advance".into(),
        },
        "SET_PRINT_STATS_INFO" => "Tells the printer which layer it is on".into(),
        "SET_VELOCITY_LIMIT" => {
            let all = [
                ("VELOCITY", "the speed to", " mm/s"),
                ("ACCEL", "the acceleration to", " mm/s²"),
                ("SQUARE_CORNER_VELOCITY", "the speed in corners to", " mm/s"),
            ];

            let set = all.into_iter().filter_map(|(key, name, unit)| {
                words.setting_number(key).map(|value| format!("{name} {}{unit}", number(value)))
            });

            let set: Vec<String> = set.collect();

            if set.is_empty() { "Limits speeds and accelerations".into() } else { format!("Limits {}", list(&set)) }
        }
        "TIMELAPSE_TAKE_FRAME" => "Takes a picture for a timelapse".into(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use crabslicer_view::LineKind;

    use super::*;

    const LINE: Deed = Deed {
        group: Group::Line(LineKind::Sparse),
        name: "Sparse infill",
        length: 0.5,
        up: 0.0,
        is_upright: false,
        filament: 0.0,
        speed: 80.0,
    };

    #[test]
    fn says_how_it_moves() {
        let said = |line, deed| explain(line, Some(&deed));
        let travel = Deed { group: Group::Travel, name: "Travel", length: 12.34, speed: 120.0, ..LINE };
        let lift = Deed { length: 0.4, up: 0.4, is_upright: true, ..travel };
        let back = Deed { group: Group::Retraction, name: "Retraction", length: 0.0, filament: -0.8, ..LINE };

        assert_eq!(said("G1 X117.1 Y124.2 E.00876", LINE), "Prints 0.5 mm of sparse infill, at 80 mm/s");
        assert_eq!(said("G2 X1 I1 E1", LINE), "Prints 0.5 mm of sparse infill, in a curve, at 80 mm/s");
        assert_eq!(said("G1 X1 F7200", travel), "Travels 12.3 mm without printing, at 120 mm/s");
        assert_eq!(said("G1 Z.6", lift), "Lifts the nozzle by 0.4 mm");

        let lift_back = Deed { filament: -34.0, ..lift };

        assert_eq!(said("G1 Z68 E-34", lift_back), "Lifts the nozzle by 0.4 mm, and pulls 34 mm of filament back");
        assert_eq!(said("G1 Z.2", Deed { up: -0.4, ..lift }), "Lowers the nozzle by 0.4 mm");
        assert_eq!(said("G1 E-.8 F1800", back), "Pulls 0.8 mm of filament back");

        let forward = Deed { group: Group::Restart, filament: 0.8, ..back };

        assert_eq!(said("G1 E.8 F1800", forward), "Pushes 0.8 mm of filament forward");
    }

    #[test]
    fn says_what_a_command_does() {
        for (line, expected) in [
            ("G1 F600", "Sets the speed to 10 mm/s"),
            ("M104 S220 ; set nozzle temperature", "Heats the nozzle to 220 °C, without waiting"),
            ("M109 S220", "Waits until the nozzle is at 220 °C"),
            ("M140 S0", "Turns the heating of the bed off"),
            ("M104 T1 S200", "Heats the nozzle of tool 1 to 200 °C, without waiting"),
            ("G28 X0 ; home X axis", "Goes home, to find where zero is for X"),
            ("G28", "Goes home, to find where zero is for X, Y and Z"),
            ("G92 E0", "Counts the filament as 0 from here"),
            ("G4", "Waits until all moves are done"),
            ("G4 P500", "Waits for 0.5 seconds"),
            ("M106 S102", "Runs the fan at 40 %"),
            ("M106 P2 S0", "Turns fan 2 off"),
            ("M107", "Turns the fan off"),
            ("M204 S300", "Sets the acceleration to 300 mm/s²"),
            ("M204 P1500 T2000", "Sets mm/s²: 1500 for lines and 2000 for travel"),
            ("M117 Hello you", "Shows “Hello you” on the printer"),
            ("M900 K0.04", "Sets pressure advance to 0.04"),
            ("T1", "Chooses tool 1, or filament 2"),
            ("SET_VELOCITY_LIMIT ACCEL=5000", "Limits the acceleration to 5000 mm/s²"),
            ("SET_FAN_SPEED FAN=filter SPEED=0.5", "Runs filter at 50 %"),
            ("PRINT_START BED=60", "Runs PRINT_START in your printer"),
            ("M9999 S1", "M9999 is a special command of some printers"),
            (";LAYER_CHANGE", "A new layer begins"),
            (";HEIGHT:0.199999", "The next lines are 0.2 mm high"),
            (";TYPE:Outer wall", "Comes next: outer wall"),
            ("; made with love", "A note, which the printer skips"),
            ("", ""),
        ] {
            assert_eq!(explain(line, None), expected, "{line}");
        }
    }

    #[test]
    fn is_ready_for_anything() {
        for line in ["G", "M", "T", "T9999999999", "T4294967295", "é X1", "G1 é", "G1 X", "=", "M106 Snan", "  ;", "\t"]
        {
            explain(line, None);
        }

        assert_eq!([0.001, -0.001, 0.25, -0.8, 100.0, 12.34].map(number), ["0", "0", "0.25", "-0.8", "100", "12.3"]);
    }
}
