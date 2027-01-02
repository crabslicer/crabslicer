// SPDX-License-Identifier: AGPL-3.0-only

//! Every setting that OrcaSlicer has: its type, its usual value, and what kind of preset it belongs to. They come from
//! `settings.tsv`, which `reference/build/profiles definitions` writes.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use crate::value::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Float,
    Int,
    Text,
    Percent,

    /// A number, or a percentage of another setting.
    FloatOrPercent,
    Point,
    Point3,
    Bool,

    /// One of a few names.
    Choice,
    PointGroup,
    IntGroup,
}

#[derive(Debug)]
pub struct Definition {
    pub key: &'static str,
    pub kind: Kind,

    /// Has a value for each extruder, filament or such, not just one.
    pub is_list: bool,

    /// The setting that a percentage is of.
    pub percent_of: Option<&'static str>,

    /// Of a choice, in alphabetical order, with their numbers.
    pub names: Vec<(&'static str, i32)>,

    /// What it is unless a profile says otherwise.
    pub usual: Value,
    flags: &'static str,
}

impl Definition {
    fn has(&self, flag: char) -> bool {
        self.flags.contains(flag)
    }

    pub fn is_of_process(&self) -> bool {
        self.has('p')
    }

    pub fn is_of_filament(&self) -> bool {
        self.has('f')
    }

    pub fn is_of_printer(&self) -> bool {
        self.has('m')
    }

    /// Belongs to what is printed, not to a preset.
    pub fn is_of_project(&self) -> bool {
        self.has('j')
    }

    /// Is among what a print is sliced with.
    pub fn is_for_slicing(&self) -> bool {
        self.has('a')
    }

    /// One object can have another value than the rest of the print.
    pub fn may_differ_per_object(&self) -> bool {
        self.has('i')
    }

    /// The same for one part of an object.
    pub fn may_differ_per_part(&self) -> bool {
        self.has('r')
    }

    /// May have no value, which leaves the choice to another setting.
    pub fn may_be_nil(&self) -> bool {
        self.has('n')
    }

    /// One value for each variant of the process.
    pub(crate) fn is_per_process_variant(&self) -> bool {
        self.has('P')
    }

    pub(crate) fn is_per_filament_variant(&self) -> bool {
        self.has('F')
    }

    pub(crate) fn is_per_printer_variant(&self) -> bool {
        self.has('M')
    }

    /// Two values for each variant of the printer: as fast as it goes, and when it should be silent.
    pub(crate) fn is_twice_per_printer_variant(&self) -> bool {
        self.has('D')
    }

    pub(crate) fn is_per_extruder(&self) -> bool {
        self.has('x')
    }

    pub(crate) fn is_per_filament(&self) -> bool {
        self.has('l')
    }

    /// Replaces a setting of the printer when the filament has it.
    pub(crate) fn overrides_printer(&self) -> bool {
        self.has('o')
    }
}

static DEFINITIONS: LazyLock<BTreeMap<&'static str, Definition>> = LazyLock::new(|| {
    let lines = include_str!("settings.tsv").lines().filter(|line| !line.starts_with('#'));

    lines.filter_map(parse).map(|definition| (definition.key, definition)).collect()
});

fn parse(line: &'static str) -> Option<Definition> {
    let columns: Vec<&'static str> = line.split('\t').collect();
    let &[key, kind, flags, percent_of, names, usual] = &columns[..] else { return None };

    let (kind, is_list) = match kind {
        "float" => (Kind::Float, false),
        "floats" => (Kind::Float, true),
        "int" => (Kind::Int, false),
        "ints" => (Kind::Int, true),
        "string" => (Kind::Text, false),
        "strings" => (Kind::Text, true),
        "percent" => (Kind::Percent, false),
        "percents" => (Kind::Percent, true),
        "float_or_percent" => (Kind::FloatOrPercent, false),
        "floats_or_percents" => (Kind::FloatOrPercent, true),
        "point" => (Kind::Point, false),
        "points" => (Kind::Point, true),
        "point3" => (Kind::Point3, false),
        "bool" => (Kind::Bool, false),
        "bools" => (Kind::Bool, true),
        "enum" => (Kind::Choice, false),
        "enums" => (Kind::Choice, true),
        "points_groups" => (Kind::PointGroup, true),
        "ints_groups" => (Kind::IntGroup, true),
        _ => return None,
    };

    let names = names.split('|').filter_map(|name| {
        let (name, number) = name.rsplit_once('=')?;

        Some((name, number.parse().ok()?))
    });

    let mut definition = Definition {
        key,
        kind,
        is_list,
        percent_of: Some(percent_of).filter(|key| !key.is_empty()),
        names: names.collect(),
        usual: Value::default(),
        flags,
    };

    if !definition.has('e') {
        let usual = crate::text::unescape(usual)?;
        definition.usual = Value::parse(&usual, &definition).unwrap_or_default();
    }

    Some(definition)
}

/// Every setting, by name.
pub fn definitions() -> impl Iterator<Item = &'static Definition> {
    DEFINITIONS.values()
}

pub fn definition(key: &str) -> Option<&'static Definition> {
    DEFINITIONS.get(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_of_the_table_is_read() {
        assert_eq!(definitions().count(), include_str!("settings.tsv").lines().count() - 1);

        for definition in definitions().filter(|definition| !definition.is_list) {
            assert_eq!(definition.usual.items().len(), 1, "{}", definition.key);
        }

        let choices = definitions().filter(|definition| definition.kind == Kind::Choice);

        assert!(choices.into_iter().all(|definition| !definition.names.is_empty()));
    }
}
