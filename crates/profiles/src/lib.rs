// SPDX-License-Identifier: AGPL-3.0-only

//! Reads OrcaSlicer's profiles: of printers, of filaments, and of how fine and how fast to print.
//!
//! A [`Brand`] holds the presets of one maker of printers. It is read from files that the caller gives, so that it
//! does not matter whether they are on a disk or on a web page. A [`Plan`] is made of three presets, and has the settings
//! for each step of slicing.

mod combine;
mod definitions;
mod legacy;
mod library;
mod placeholders;
mod plan;
mod start;
mod supported;
mod text;
mod value;

use std::fmt;

pub use combine::Values;
pub use definitions::{Definition, Kind, definition, definitions};
pub use library::{Brand, Preset, PrinterModel};
pub use placeholders::{Memory, PlaceholderError, Placeholders, Variable};
pub use plan::Plan;
pub use start::{LocalTime, PlateName, PrintFacts};
pub use text::escape;
pub use value::{Item, Settings, Value};

/// What is wrong with a profile, and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileError {
    /// The file, or the setting.
    pub place: String,
    pub problem: String,
}

impl ProfileError {
    pub(crate) fn new(place: &str, problem: impl Into<String>) -> Self {
        Self { place: place.to_owned(), problem: problem.into() }
    }
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}: {}", self.place, self.problem)
    }
}

impl std::error::Error for ProfileError {}
