// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: bbs_3mf.cpp (bbs_get_attribute_value_float, bbs_get_attribute_value_int,
// bbs_get_attribute_value_bool, bbs_get_transform_from_3mf_specs_string, bbs_get_unit_factor).

//! Goes through the tags of an XML file, and reads what they say.

use std::borrow::Cow;

use crabslicer_mesh::Transform;
use quick_xml::Reader;
use quick_xml::events::Event;

use crate::zip::Archive;
use crate::{Result, error};

/// A tag that begins.
pub struct Tag<'a> {
    pub name: &'a str,
    attributes: Vec<(&'a str, Cow<'a, str>)>,
}

pub enum Step<'a> {
    Open(&'a Tag<'a>),

    /// Comes after every `Open`, also for a tag that is closed at once.
    Close(&'a str),
    Text(&'a str),
}

/// Calls `see` for each step through a file.
pub fn walk(archive: &Archive, path: &str, mut see: impl FnMut(Step) -> Result<()>) -> Result<()> {
    let mut reader = Reader::from_reader(archive.read(path)?);
    let mut buffer = Vec::new();
    let mut depth = 0_usize;
    let mut has_root = false;
    let broken = |problem: String| error(format!("{path} is damaged: {problem}"));

    loop {
        buffer.clear();

        let event = match reader.read_event_into(&mut buffer) {
            Ok(event) => event,
            Err(problem) => return broken(problem.to_string()),
        };

        let (start, is_empty) = match event {
            Event::Start(start) => (start, false),
            Event::Empty(start) => (start, true),
            Event::End(end) => {
                depth = depth.saturating_sub(1);
                see(Step::Close(end.name().as_ref()))?;
                continue;
            }
            Event::Text(text) => {
                see(Step::Text(&text))?;
                continue;
            }
            Event::Eof if has_root && depth == 0 => return Ok(()),
            Event::Eof => return broken("it ends too early".into()),
            _ => continue,
        };

        let name = start.name();
        let mut tag = Tag { name: name.as_ref(), attributes: Vec::new() };

        for attribute in start.attributes() {
            let attribute = match attribute {
                Ok(attribute) => attribute,
                Err(problem) => return broken(problem.to_string()),
            };

            // Most have nothing to unescape, and are not copied.
            let value = match attribute.value {
                Cow::Borrowed(value) => quick_xml::escape::unescape(value),
                Cow::Owned(value) => quick_xml::escape::unescape(&value).map(|value| value.into_owned().into()),
            };

            match value {
                Ok(value) => tag.attributes.push((attribute.key.into_inner(), value)),
                Err(problem) => return broken(problem.to_string()),
            }
        }

        has_root = true;
        see(Step::Open(&tag))?;

        if is_empty {
            see(Step::Close(tag.name))?;
        } else {
            depth += 1;
        }
    }
}

impl Tag<'_> {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|(key, _)| *key == name).map(|(_, value)| &**value)
    }

    pub fn text(&self, name: &str) -> &str {
        self.get(name).unwrap_or_default()
    }

    /// Zero if it is missing or no number.
    pub fn float(&self, name: &str) -> f32 {
        let text = self.text(name);

        // Neither a plus nor a space may be before it.
        if text.starts_with(|first: char| first == '+' || first.is_ascii_whitespace()) {
            return 0.0;
        }

        leading(text).parse().unwrap_or(0.0)
    }

    /// Zero if it is missing or no number.
    pub fn int(&self, name: &str) -> i32 {
        let text = self.text(name);

        if text.starts_with(|first: char| first.is_ascii_whitespace()) { 0 } else { int(text) }
    }

    /// True if it is missing.
    pub fn is_on(&self, name: &str) -> bool {
        self.get(name).is_none_or(|text| int(text) != 0)
    }

    /// Of twelve numbers, column by column. Anything else changes nothing.
    pub fn transform(&self, name: &str) -> Transform {
        let Some(numbers) = numbers::<12>(self.text(name)) else { return Transform::IDENTITY };
        let mut transform = Transform::IDENTITY;

        for (index, number) in numbers.into_iter().enumerate() {
            transform.0[index % 3][index / 3] = number;
        }

        transform
    }
}

/// As C's `atoi`, but one that is too large becomes the largest there is.
pub fn int(text: &str) -> i32 {
    let text = text.trim_start();
    let sign = text.starts_with(['-', '+']) as usize;
    let digits = text[sign..].bytes().take_while(u8::is_ascii_digit).count();

    match text[..sign + digits].parse::<i64>() {
        Ok(number) => number.clamp(i32::MIN.into(), i32::MAX.into()) as i32,
        Err(_) if digits > 0 => i32::MAX,
        Err(_) => 0,
    }
}

/// As C's `atof`, without its hexadecimal numbers.
pub fn float(text: &str) -> f64 {
    leading(text.trim_start()).parse().unwrap_or(0.0)
}

/// Numbers with spaces between, if there are exactly so many.
fn numbers<const COUNT: usize>(text: &str) -> Option<[f64; COUNT]> {
    let mut numbers = [0.0; COUNT];
    let mut count = 0;
    let mut words = text.split(' ').enumerate().peekable();

    while let Some((index, word)) = words.next() {
        // Several spaces are as one, but those at an end have an empty word outside.
        if word.is_empty() && index > 0 && words.peek().is_some() {
            continue;
        }

        *numbers.get_mut(count)? = float(word);
        count += 1;
    }

    (count == COUNT).then_some(numbers)
}

/// The longest beginning of a text that is a number.
pub fn leading(text: &str) -> &str {
    let bytes = text.as_bytes();
    let digits = |from: usize| bytes[from.min(bytes.len())..].iter().take_while(|byte| byte.is_ascii_digit()).count();
    let sign = text.starts_with(['-', '+']) as usize;
    let rest = &text[sign..];

    for word in ["infinity", "inf", "nan"] {
        if rest.get(..word.len()).is_some_and(|start| start.eq_ignore_ascii_case(word)) {
            return &text[..sign + word.len()];
        }
    }

    let whole = digits(sign);
    let mut end = sign + whole;
    let mut has_digits = whole > 0;

    if bytes.get(end) == Some(&b'.') {
        let after = digits(end + 1);
        has_digits |= after > 0;
        end += 1 + after;
    }

    if !has_digits {
        return "";
    }

    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let sign = matches!(bytes.get(end + 1), Some(b'-' | b'+')) as usize;
        let power = digits(end + 1 + sign);

        if power > 0 {
            end += 1 + sign + power;
        }
    }

    &text[..end]
}

/// How many millimetres.
pub fn unit(name: &str) -> f32 {
    match name {
        "micron" => 0.001,
        "centimeter" => 10.0,
        "inch" => 25.4,
        "foot" => 304.8,
        "meter" => 1000.0,
        _ => 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(value: &str) -> Tag<'_> {
        Tag { name: "", attributes: vec![("a", value.into())] }
    }

    #[test]
    fn numbers_end_where_they_stop_making_sense() {
        let floats = ["1.5mm", "-2e1x", ".5", "3e", "+1", " 1", "x", ""].map(|text| tag(text).float("a"));

        assert_eq!(floats, [1.5, -20.0, 0.5, 3.0, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(["12a", "-3", "99999999999", ""].map(|text| tag(text).int("a")), [12, -3, i32::MAX, 0]);
        assert_eq!(float(" +2.5 "), 2.5);
        assert!(tag("nan").float("a").is_nan() && tag("1e99").float("a").is_infinite());
    }

    #[test]
    fn a_transform_needs_twelve_numbers() {
        let moved = tag("1 0 0  0 1 0 0 0 1 5 6 7").transform("a");

        assert_eq!(moved.0.map(|row| row[3]), [5.0, 6.0, 7.0]);
        assert_eq!(tag("1 2 3").transform("a"), Transform::IDENTITY);
        assert_eq!(tag(" 1 0 0 0 1 0 0 0 1 5 6 7").transform("a"), Transform::IDENTITY);
    }
}
