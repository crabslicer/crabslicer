// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Config.hpp, Config.cpp

//! The values of settings, read from text and written as it.

use std::collections::BTreeMap;
use std::sync::Arc;

use crabslicer_gcode::general;

use crate::ProfileError;
use crate::definitions::{Definition, Kind, definition};
use crate::legacy::renamed;
use crate::text::{escape, escape_list, leading_integer, leading_number, unescape, unescape_list};

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// Left to another setting.
    Nil,
    Number(f64),
    Percent(f64),
    Int(i32),
    Bool(bool),
    Text(String),

    /// The number of a name in [`Definition::names`].
    Choice(i32),
    Point([f64; 2]),
    Point3([f64; 3]),
    Points(Vec<[f64; 2]>),
    Ints(Vec<i32>),
}

/// One item, or for a list any number of them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Value(Vec<Item>);

impl From<Vec<Item>> for Value {
    fn from(items: Vec<Item>) -> Self {
        Self(items)
    }
}

impl From<Item> for Value {
    fn from(item: Item) -> Self {
        Self(vec![item])
    }
}

/// A pair or triple between commas or `x`, and nothing after it.
fn coordinates<const N: usize>(text: &str, separator: char) -> Option<[f64; N]> {
    let mut parts = text.split(separator);
    let mut numbers = [0.0; N];

    for number in &mut numbers {
        let (value, rest) = leading_number(parts.next()?)?;
        *number = value;

        if !rest.trim().is_empty() {
            return None;
        }
    }

    parts.next().is_none().then_some(numbers)
}

fn point(text: &str) -> [f64; 2] {
    let mut parts = text.split('x').map(|part| leading_number(part).map_or(0.0, |(value, _)| value));

    [parts.next().unwrap_or(0.0), parts.next().unwrap_or(0.0)]
}

/// As lines of a file: nothing after the last separator is no part, but nothing between two is.
fn parts(text: &str, separator: char) -> impl Iterator<Item = &str> {
    let is_empty = text.is_empty();
    let text = text.strip_suffix(separator).unwrap_or(text);

    text.split(separator).filter(move |_| !is_empty)
}

/// Names that another version may have for "yes".
fn looks_true(text: &str) -> bool {
    ["enabled", "on"].iter().any(|name| text.trim().eq_ignore_ascii_case(name))
}

fn looks_like_a_name(text: &str) -> bool {
    text.len() <= 64
        && text.starts_with(|letter: char| letter.is_ascii_alphabetic())
        && text.chars().all(|letter| letter.is_ascii_alphanumeric() || letter == '_' || letter == '-')
}

impl Value {
    pub fn items(&self) -> &[Item] {
        &self.0
    }

    pub(crate) fn items_mut(&mut self) -> &mut Vec<Item> {
        &mut self.0
    }

    pub(crate) fn is_nil(&self) -> bool {
        self.0.iter().all(|item| *item == Item::Nil)
    }

    /// Shorter, or longer with more of the first. Something empty takes the first of `usual`.
    pub(crate) fn resize(&mut self, count: usize, usual: &Self) {
        if let Some(first) = self.0.first().or(usual.0.first()).cloned() {
            self.0.resize(count, first);
        }
    }

    /// Reads a value as it is in a profile. `None` when it makes no sense.
    pub fn parse(text: &str, definition: &Definition) -> Option<Self> {
        let number = |text: &str| leading_number(text).map(|(value, _)| value);
        let choice = |text: &str| definition.names.iter().find(|(name, _)| *name == text).map(|(_, value)| *value);

        if definition.is_list {
            let one = |text: &str| {
                let text = text.trim();

                // Whatever is no number is zero, as in C++.
                Some(match definition.kind {
                    _ if text == "nil" => return definition.may_be_nil().then_some(Item::Nil),
                    Kind::Percent => Item::Percent(number(text).unwrap_or(0.0)),
                    Kind::FloatOrPercent if text.contains('%') => Item::Percent(number(text).unwrap_or(0.0)),
                    Kind::Int => Item::Int(leading_integer(text).unwrap_or(0)),
                    Kind::Bool if text == "1" || text == "0" => Item::Bool(text == "1"),
                    Kind::Bool if looks_like_a_name(text) => {
                        Item::Bool(looks_true(text) || definition.usual.0 == [Item::Bool(true)])
                    }
                    Kind::Bool => return None,
                    Kind::Choice => Item::Choice(choice(text)?),
                    _ => Item::Number(number(text).unwrap_or(0.0)),
                })
            };

            let items: Option<Vec<Item>> = match definition.kind {
                Kind::Text => Some(unescape_list(text)?.into_iter().map(Item::Text).collect()),
                // That is how another setting writes spaces above the bed.
                Kind::Point if ["|", ";", ".."].iter().any(|sign| text.contains(sign)) => None,
                Kind::Point => Some(parts(text, ',').map(|part| Item::Point(point(part))).collect()),
                Kind::PointGroup => {
                    let group = |group| Item::Points(parts(group, ',').map(point).collect());

                    Some(parts(text, '#').map(group).collect())
                }
                Kind::IntGroup => {
                    let ints = |group| parts(group, ',').map(|part| leading_integer(part).unwrap_or(0)).collect();

                    Some(parts(text, '#').map(|group| Item::Ints(ints(group))).collect())
                }
                Kind::Float if text.is_empty() => Some(vec![Item::Number(0.0)]),
                Kind::Percent if text.is_empty() => Some(vec![Item::Percent(0.0)]),
                _ => parts(text, ',').map(one).collect(),
            };

            // Of names that this version does not know, none are kept.
            return match items {
                None if definition.kind == Kind::Choice => Some(definition.usual.clone()),
                _ => items.map(Self),
            };
        }

        Some(Self::from(match definition.kind {
            Kind::Float => Item::Number(number(text)?),
            Kind::Percent => Item::Percent(number(text)?),
            Kind::FloatOrPercent if text.contains('%') => Item::Percent(number(text)?),
            Kind::FloatOrPercent => Item::Number(number(text)?),
            Kind::Int => Item::Int(leading_integer(text)?),
            Kind::Text => Item::Text(unescape(text)?),
            Kind::Point => Item::Point(coordinates(text, ',').or_else(|| coordinates(text, 'x'))?),
            Kind::Point3 => Item::Point3(coordinates(text, ',').or_else(|| coordinates(text, 'x'))?),
            Kind::Bool => match text.split(',').next().unwrap_or_default().trim() {
                "1" => Item::Bool(true),
                "0" => Item::Bool(false),
                _ => Item::Bool(looks_true(text)),
            },
            Kind::Choice => match choice(text) {
                Some(value) => Item::Choice(value),
                None => return Some(definition.usual.clone()),
            },
            Kind::PointGroup | Kind::IntGroup => return None,
        }))
    }

    /// As [`parse`](Self::parse) reads it.
    pub fn to_text(&self, definition: &Definition) -> String {
        self.to_text_as(definition.kind, definition.is_list, &definition.names)
    }

    pub(crate) fn to_text_as(&self, kind: Kind, is_list: bool, names: &[(&str, i32)]) -> String {
        if kind == Kind::Text {
            let texts: Vec<&str> =
                self.0.iter().map(|item| if let Item::Text(text) = item { text } else { "" }).collect();

            return match &texts[..] {
                [text] if !is_list => escape(text),
                _ => escape_list(texts.into_iter()),
            };
        }

        let separator = if matches!(kind, Kind::PointGroup | Kind::IntGroup) { "#" } else { "," };

        self.0.iter().map(|item| item.to_text_with(names, is_list)).collect::<Vec<_>>().join(separator)
    }
}

impl Item {
    /// Without quotes, which only a list needs.
    pub fn to_text(&self, definition: &Definition) -> String {
        self.to_text_with(&definition.names, definition.is_list)
    }

    pub(crate) fn to_text_with(&self, names: &[(&str, i32)], is_in_list: bool) -> String {
        let pair = |[x, y]: &[f64; 2], separator: &str| format!("{}{separator}{}", general(*x), general(*y));

        match self {
            Self::Nil => "nil".to_owned(),
            Self::Number(value) => general(*value),
            Self::Percent(value) => general(*value) + "%",
            Self::Int(value) => value.to_string(),
            Self::Bool(value) => u8::from(*value).to_string(),
            Self::Text(text) => text.clone(),
            Self::Choice(value) => {
                let name = names.iter().find(|(_, number)| number == value);

                name.map(|(name, _)| (*name).to_owned()).unwrap_or_default()
            }
            Self::Point(point) => pair(point, if is_in_list { "x" } else { "," }),
            Self::Point3(point) => point.map(general).join(","),
            Self::Points(points) => points.iter().map(|point| pair(point, "x")).collect::<Vec<_>>().join(","),
            Self::Ints(ints) => ints.iter().map(i32::to_string).collect::<Vec<_>>().join(","),
        }
    }
}

/// Values by the names of their settings. Copies share the values that are the same.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings(pub(crate) BTreeMap<&'static str, Arc<Value>>);

impl Settings {
    pub fn iter(&self) -> impl Iterator<Item = (&'static Definition, &Value)> {
        self.0.iter().filter_map(|(key, value)| Some((definition(key)?, &**value)))
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(key).map(|value| &**value)
    }

    pub fn contains(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    /// Reads a value as text, which may be of an older version. Settings that no longer exist are left out.
    pub fn set(&mut self, key: &str, text: &str) -> Result<(), ProfileError> {
        let Some((definition, text)) = renamed(key, text) else { return Ok(()) };

        let value = Value::parse(&text, definition)
            .ok_or_else(|| ProfileError::new(key, format!("“{text}” is not a value of this setting")))?;

        self.put(definition, value);

        Ok(())
    }

    /// Each key with its value after it, for [`Settings::from_texts`] in another part of the same program.
    pub fn to_texts(&self) -> Vec<String> {
        self.iter().flat_map(|(definition, value)| [definition.key.to_owned(), value.to_text(definition)]).collect()
    }

    pub fn from_texts(texts: &[String]) -> Self {
        let mut settings = Self::default();

        for [key, text] in texts.as_chunks().0 {
            if let Some(definition) = definition(key)
                && let Some(value) = Value::parse(text, definition)
            {
                settings.put(definition, value);
            }
        }

        settings
    }

    pub(crate) fn put(&mut self, definition: &'static Definition, value: Value) {
        self.0.insert(definition.key, Arc::new(value));
    }

    /// Puts all of another on top.
    pub fn apply(&mut self, other: &Self) {
        self.0.extend(other.0.iter().map(|(key, value)| (*key, Arc::clone(value))));
    }

    pub(crate) fn resize(&mut self, key: &str, count: usize) {
        let Some(definition) = definition(key) else { return };

        if let Some(value) = self.0.get_mut(key)
            && value.0.len() != count
        {
            Arc::make_mut(value).resize(count, &definition.usual);
        }
    }

    /// How many values a list has, or 0 without it.
    pub(crate) fn count(&self, key: &str) -> usize {
        self.get(key).map_or(0, |value| value.0.len())
    }

    /// A value of a list for this extruder, filament or such, or its first when it has fewer.
    pub fn item(&self, key: &str, index: usize) -> Option<&Item> {
        let items = self.get(key)?.items();

        items.get(index).or(items.first())
    }

    pub fn text(&self, key: &str) -> &str {
        if let Some(Item::Text(text)) = self.item(key, 0) { text } else { "" }
    }

    /// Those of a list, or the one.
    pub fn texts(&self, key: &str) -> impl Iterator<Item = &str> {
        let items = self.get(key).map_or(&[][..], Value::items);

        items.iter().filter_map(|item| if let Item::Text(text) = item { Some(&text[..]) } else { None })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(key: &str, text: &str) -> String {
        let mut settings = Settings::default();
        settings.set(key, text).unwrap();

        settings.iter().map(|(definition, value)| value.to_text(definition)).collect()
    }

    #[test]
    fn usual_values_are_written_as_they_were_read() {
        for definition in crate::definitions() {
            let text = definition.usual.to_text(definition);

            assert_eq!(Value::parse(&text, definition).unwrap().to_text(definition), text, "{}", definition.key);
        }
    }

    #[test]
    fn values_are_read_as_orca_reads_them() {
        assert_eq!(round_trip("line_width", "110%"), "110%");
        assert_eq!(round_trip("wall_loops", "3.7"), "3");
        assert_eq!(round_trip("printable_area", "0x0,220x0,220x220,0x220"), "0x0,220x0,220x220,0x220");
        assert_eq!(round_trip("filament_retraction_length", "nil,0.5"), "nil,0.5");
        assert_eq!(round_trip("spiral_mode", "0,1"), "0");
        assert_eq!(round_trip("gcode_flavor", "from the future"), "marlin");
        assert!(Settings::default().set("layer_height", "thin").is_err());
        assert!(Settings::default().set("nozzle_diameter", "nil").is_err());
        assert!(Settings::default().set("bed_exclude_area", "0x0..10x10|0..5").is_err());
    }

    #[test]
    fn a_setting_that_is_gone_is_left_out() {
        let mut settings = Settings::default();
        settings.set("bed_size", "200").unwrap();
        settings.set("no such setting", "1").unwrap();

        assert_eq!(settings, Settings::default());
    }
}
