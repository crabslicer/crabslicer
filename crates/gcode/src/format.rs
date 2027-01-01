// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: GCodeWriter.cpp (GCodeFormatter).

//! Numbers as they are written in G-code.

/// How many digits after the point numbers get.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Digits {
    /// Of X, Y and Z.
    pub place: i32,

    /// Of E.
    pub filament: i32,
}

impl Digits {
    pub const SPEED: i32 = 3;

    pub fn new(is_precise: bool) -> Self {
        if is_precise { Self { place: 4, filament: 6 } } else { Self { place: 3, filament: 5 } }
    }

    pub fn of(self, letter: char) -> i32 {
        match letter {
            'E' => self.filament,
            'F' => Self::SPEED,
            _ => self.place,
        }
    }
}

/// The number that is read back once this one is written.
pub fn as_written(value: f64, digits: i32) -> f64 {
    (value * 10f64.powi(digits)).round() * [1.0, 1e-1, 1e-2, 1e-3, 1e-4, 1e-5, 1e-6][digits as usize]
}

/// Adds a space, the letter and the number, without zeros that say nothing: ` X.5`.
pub fn push_word(text: &mut String, letter: char, value: f64, digits: i32) {
    let whole = (value * 10f64.powi(digits)).round() as i64;
    let digits = digits as usize;
    let padded = format!("{:0>digits$}", whole.unsigned_abs());
    let (before, after) = padded.split_at(padded.len() - digits);
    let after = after.trim_end_matches('0');

    text.push(' ');
    text.push(letter);

    if whole < 0 {
        text.push('-');
    }

    text.push_str(before);

    if !after.is_empty() {
        text.push('.');
        text.push_str(after);
    } else if before.is_empty() {
        text.push('0');
    }
}

/// Six digits that count, as C's `%g` writes them.
pub fn general(value: f64) -> String {
    rounded_to(value, 6)
}

/// The same with another number of digits.
pub fn rounded_to(value: f64, count: i32) -> String {
    if value == 0.0 || !value.is_finite() {
        return value.to_string();
    }

    let without_zeros = |text: &str| {
        let is_decimal = text.contains('.');

        if is_decimal { text.trim_end_matches('0').trim_end_matches('.').to_owned() } else { text.to_owned() }
    };

    let scientific = format!("{value:.*e}", count as usize - 1);
    let (digits, exponent) = scientific.split_once('e').expect("this format has an exponent");
    let exponent: i32 = exponent.parse().expect("the exponent is a whole number");

    if (-4..count).contains(&exponent) {
        return without_zeros(&format!("{value:.*}", (count - 1 - exponent) as usize));
    }

    let sign = if exponent < 0 { '-' } else { '+' };

    format!("{}e{sign}{:02}", without_zeros(digits), exponent.abs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_have_no_needless_zeros() {
        for (value, digits, expected) in [
            (0.0, 3, " X0"),
            (0.5, 3, " X.5"),
            (-0.005, 3, " X-.005"),
            (-0.0004, 3, " X0"),
            (12.0, 3, " X12"),
            (100.25, 3, " X100.25"),
            (7200.0, 3, " X7200"),
            (-1.234567, 5, " X-1.23457"),
            (0.0625, 3, " X.063"),
        ] {
            let mut text = String::new();
            push_word(&mut text, 'X', value, digits);

            assert_eq!(text, expected);
        }
    }

    #[test]
    fn general_numbers_are_as_in_c() {
        for (value, expected) in [
            (0.2, "0.2"),
            (0.2f32.into(), "0.2"),
            (0.449999988079071, "0.45"),
            (12.3456789, "12.3457"),
            (123456.7, "123457"),
            (1234567.0, "1.23457e+06"),
            (0.00001234, "1.234e-05"),
            (-7200.0, "-7200"),
            (0.0, "0"),
            (-0.0, "-0"),
        ] {
            assert_eq!(general(value), expected);
        }
    }
}
