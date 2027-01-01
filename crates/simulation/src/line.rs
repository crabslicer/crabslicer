// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.4.2: GCodeReader.hpp and GCodeReader.cpp.

//! One line of G-code: a command, and words of a letter and a number.

/// Larger numbers are mistakes, and are read as no number at all.
const MOST: f64 = 1e9;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Line<'a> {
    /// Without what ends it.
    pub raw: &'a str,
}

/// The numbers that a move may have.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Words {
    /// X, Y, Z and the filament.
    pub axes: [Option<f32>; 4],
    pub speed: Option<f32>,
    /// P: which fan, for one.
    pub index: Option<f32>,
    /// There is a letter with a number that means nothing here.
    pub has_unknown: bool,
}

impl<'a> Line<'a> {
    /// The lines of a file, whichever way they end.
    pub fn all(text: &'a str) -> impl Iterator<Item = Self> {
        let mut rest = text;

        std::iter::from_fn(move || {
            if rest.is_empty() {
                return None;
            }

            let end = rest.find(['\r', '\n']).unwrap_or(rest.len());
            let (raw, after) = rest.split_at(end);
            let after = after.strip_prefix('\r').unwrap_or(after);
            rest = after.strip_prefix('\n').unwrap_or(after);

            Some(Self { raw })
        })
    }

    fn code(self) -> &'a str {
        self.raw.split(';').next().unwrap_or_default()
    }

    pub fn command(self) -> &'a str {
        self.code().split(is_space).find(|word| !word.is_empty()).unwrap_or_default()
    }

    /// The words after the command.
    fn words(self) -> impl Iterator<Item = &'a str> {
        // With nothing before it, a comment has no command.
        self.code().split(is_space).filter(|word| !word.is_empty()).skip(1)
    }

    pub fn has(self, letter: char) -> bool {
        self.words().any(|word| word.starts_with(letter))
    }

    /// The number after a letter. One that is missing is zero, and there may be a space before it.
    pub fn number(self, letter: char) -> Option<f32> {
        let code = self.code();

        self.words().filter(|word| word.starts_with(letter)).find_map(|word| {
            let number = &word[letter.len_utf8()..];

            if number.is_empty() {
                // The words are parts of the code, so this is where the word ends in it.
                let end = word.as_ptr() as usize + word.len() - code.as_ptr() as usize;
                let next = code[end..].split(is_space).find(|word| !word.is_empty()).unwrap_or_default();
                let starts_number = next.starts_with(|c: char| c.is_ascii_digit() || "+-.".contains(c));

                return if starts_number { read(next) } else { Some(0.0) };
            }

            read(number)
        })
    }

    /// Those of a move. Here a letter needs its number right after it, and the last one counts.
    pub fn move_words(self) -> Words {
        let mut words = Words::default();

        for word in self.words() {
            let Some(letter) = word.chars().next().filter(char::is_ascii_uppercase) else { continue };
            let Some(number) = read(&word[1..]).filter(|_| !word[1..].starts_with('+')) else { continue };

            match letter {
                'X' => words.axes[0] = Some(number),
                'Y' => words.axes[1] = Some(number),
                'Z' => words.axes[2] = Some(number),
                'E' => words.axes[3] = Some(number),
                'F' => words.speed = Some(number),
                'P' => words.index = Some(number),
                'I' | 'J' => {}
                _ => words.has_unknown = true,
            }
        }

        words
    }

    /// What Klipper's `NAME=value` says, after a space. It is zero where there is no number.
    pub fn setting(self, name: &str) -> Option<f32> {
        self.settings(name).next().map(number_at_start)
    }

    /// As [`Self::setting`], but the last one that has a number.
    pub fn last_setting(self, name: &str) -> Option<f32> {
        let has_number = |text: &&str| text.starts_with(|c: char| c.is_ascii_digit() || c == '.');

        self.settings(name).filter(has_number).last().map(number_at_start)
    }

    /// What follows each `NAME=`.
    fn settings(self, name: &str) -> impl Iterator<Item = &'a str> {
        let raw = self.raw;

        raw.match_indices(name).filter_map(move |(start, name)| {
            let is_apart = raw[..start].ends_with(|c: char| c.is_ascii_whitespace());
            let value = raw[start + name.len()..].trim_ascii_start().strip_prefix('=')?;

            is_apart.then_some(value.trim_ascii_start())
        })
    }
}

fn is_space(c: char) -> bool {
    c == ' ' || c == '\t'
}

fn read(text: &str) -> Option<f32> {
    // Words such as "nan" are numbers for Rust, but not for a printer.
    let is_number = text.bytes().all(|byte| byte.is_ascii_digit() || b"+-.eE".contains(&byte));
    let number: f64 = text.parse().ok().filter(|_| is_number)?;

    (number.abs() <= MOST).then_some(number as f32)
}

/// Digits with at most one point, as far as they go.
fn number_at_start(text: &str) -> f32 {
    let whole = text.bytes().take_while(u8::is_ascii_digit).count();
    let has_point = text[whole..].starts_with('.');
    let rest = text.bytes().skip(whole + 1).take_while(u8::is_ascii_digit).count();
    let length = if has_point { whole + 1 + rest } else { whole };

    read(&text[..length]).unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(raw: &str) -> Line<'_> {
        Line { raw }
    }

    #[test]
    fn lines_end_in_any_way() {
        let lines: Vec<&str> = Line::all("a\nb\r\n\n\rc").map(|line| line.raw).collect();

        assert_eq!(lines, ["a", "b", "", "", "c"]);
        assert_eq!(Line::all("a\n").count(), 1);
        assert_eq!(Line::all("").count(), 0);
    }

    #[test]
    fn words_follow_the_command() {
        let moving = line(" G1\tX10 Y-.5 E1e-1 F600 X20 Zfast ; X30");

        assert_eq!(moving.command(), "G1");
        assert_eq!(moving.move_words().axes, [Some(20.0), Some(-0.5), None, Some(0.1)]);
        assert_eq!(moving.move_words().speed, Some(600.0));
        assert!(moving.has('Z') && !moving.move_words().has_unknown);
        assert!(line("G92 A0").move_words().has_unknown);
        assert_eq!(line(";G1 X1").command(), "");
        assert_eq!(line("").command(), "");
    }

    #[test]
    fn a_letter_may_be_apart_from_its_number() {
        assert_eq!(line("M106 S255").number('S'), Some(255.0));
        assert_eq!(line("M106 S 255").number('S'), Some(255.0));
        assert_eq!(line("M106 S").number('S'), Some(0.0));
        assert_eq!(line("M106 S P1").number('S'), Some(0.0));
        assert_eq!(line("M106 S1é S2").number('S'), Some(2.0));
        assert_eq!(line("M106 é S1").number('é'), Some(0.0));
        assert_eq!(line("M106 Snan S1e30").number('S'), None);
    }

    #[test]
    fn reads_settings_of_klipper() {
        let limits = line("SET_VELOCITY_LIMIT ACCEL=5000 ACCEL_TO_DECEL=2500 SQUARE_CORNER_VELOCITY = 7.5");

        assert_eq!(limits.setting("ACCEL"), Some(5000.0));
        assert_eq!(limits.setting("SQUARE_CORNER_VELOCITY"), Some(7.5));
        assert_eq!(limits.setting("VELOCITY"), None);
        assert_eq!(line("A ACCEL=fast").setting("ACCEL"), Some(0.0));
        assert_eq!(line("A ACCEL=1.2.3").setting("ACCEL"), Some(1.2));
        assert_eq!(line("A ADVANCE=1 ADVANCE=.02 ADVANCE=x").last_setting("ADVANCE"), Some(0.02));
    }
}
