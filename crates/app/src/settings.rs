// SPDX-License-Identifier: AGPL-3.0-only

//! The settings that can be changed, and where the panel shows them. Names and order are OrcaSlicer's.

use crabslicer_toolpaths::Pattern;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub layer_height: f64,
    pub walls: f64,
    pub top_layers: f64,
    pub bottom_layers: f64,
    pub top_pattern: Pattern,
    pub density: f64,
    pub sparse_pattern: Pattern,
    pub direction: f64,
    pub first_layer_speed: f64,
    pub outer_wall_speed: f64,
    pub inner_wall_speed: f64,
    pub sparse_speed: f64,
    pub solid_speed: f64,
    pub top_speed: f64,
    pub travel_speed: f64,
}

impl Default for Settings {
    /// OrcaSlicer's own.
    fn default() -> Self {
        Self {
            layer_height: 0.2,
            walls: 2.0,
            top_layers: 4.0,
            bottom_layers: 3.0,
            top_pattern: Pattern::MonotonicLine,
            density: 20.0,
            sparse_pattern: Pattern::CrossHatch,
            direction: 45.0,
            first_layer_speed: 30.0,
            outer_wall_speed: 60.0,
            inner_wall_speed: 60.0,
            sparse_speed: 100.0,
            solid_speed: 100.0,
            top_speed: 100.0,
            travel_speed: 120.0,
        }
    }
}

impl Settings {
    /// One number for each setting, in the order of the rows, for `from_numbers`.
    #[cfg(any(test, target_arch = "wasm32"))]
    pub fn to_numbers(&self) -> Vec<f64> {
        let mut settings = self.clone();

        ROWS.iter()
            .filter_map(|row| match row.field {
                Field::Number { of, .. } => Some(*of(&mut settings)),
                Field::Pattern { of, choices } => {
                    let pattern = *of(&mut settings);
                    choices.iter().position(|choice| choice.1 == pattern).map(|index| index as f64)
                }
                Field::NotYet => None,
            })
            .collect()
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    pub fn from_numbers(numbers: &[f64]) -> Self {
        let mut settings = Self::default();
        let fields = ROWS.iter().map(|row| &row.field).filter(|field| !matches!(field, Field::NotYet));

        for (field, &number) in fields.zip(numbers) {
            match field {
                Field::Number { of, .. } => *of(&mut settings) = number,
                Field::Pattern { of, choices } => *of(&mut settings) = choices[number as usize].1,
                Field::NotYet => {}
            }
        }

        settings
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Quality,
    Strength,
    Speed,
    Support,
    Others,
}

impl Tab {
    pub const ALL: [Tab; 5] = [Tab::Quality, Tab::Strength, Tab::Speed, Tab::Support, Tab::Others];

    pub fn name(self) -> &'static str {
        match self {
            Tab::Quality => "Quality",
            Tab::Strength => "Strength",
            Tab::Speed => "Speed",
            Tab::Support => "Support",
            Tab::Others => "Others",
        }
    }
}

type Choice = (&'static str, Pattern);

pub enum Field {
    Number {
        of: fn(&mut Settings) -> &mut f64,
        least: f64,
        most: f64,
        decimals: usize,
        unit: &'static str,
    },
    Pattern {
        of: fn(&mut Settings) -> &mut Pattern,
        choices: &'static [Choice],
    },
    /// The slicer cannot do it.
    NotYet,
}

pub struct Row {
    pub tab: Tab,
    pub group: &'static str,
    pub label: &'static str,
    pub field: Field,
}

impl Row {
    pub fn is_changed(&self, settings: &mut Settings, usual: &mut Settings) -> bool {
        match self.field {
            Field::Number { of, .. } => of(settings) != of(usual),
            Field::Pattern { of, .. } => of(settings) != of(usual),
            Field::NotYet => false,
        }
    }

    /// Whether the search finds it, which must be in lower case.
    pub fn matches(&self, search: &str) -> bool {
        self.label.to_lowercase().contains(search) || self.group.to_lowercase().contains(search)
    }
}

const SPARSE: &[Choice] = &[
    ("Cross hatch", Pattern::CrossHatch),
    ("Grid", Pattern::Grid),
    ("Rectilinear", Pattern::Rectilinear),
    ("Aligned rectilinear", Pattern::AlignedRectilinear),
    ("Triangles", Pattern::Triangles),
    ("Tri-hexagon", Pattern::Stars),
    ("Cubic", Pattern::Cubic),
];

const SOLID: &[Choice] = &[
    ("Monotonic line", Pattern::MonotonicLine),
    ("Monotonic", Pattern::Monotonic),
    ("Rectilinear", Pattern::Rectilinear),
    ("Aligned rectilinear", Pattern::AlignedRectilinear),
];

const fn count(of: fn(&mut Settings) -> &mut f64, least: f64) -> Field {
    Field::Number { of, least, most: 100.0, decimals: 0, unit: "" }
}

const fn speed(of: fn(&mut Settings) -> &mut f64) -> Field {
    Field::Number { of, least: 5.0, most: 1000.0, decimals: 0, unit: " mm/s" }
}

const fn row(tab: Tab, group: &'static str, label: &'static str, field: Field) -> Row {
    Row { tab, group, label, field }
}

#[rustfmt::skip]
pub const ROWS: &[Row] = &[
    row(Tab::Quality, "Layer height", "Layer height", Field::Number { of: |settings| &mut settings.layer_height, least: 0.05, most: 0.3, decimals: 2, unit: " mm" }),
    row(Tab::Quality, "Layer height", "First layer height", Field::NotYet),
    row(Tab::Quality, "Line width", "Line widths", Field::NotYet),
    row(Tab::Quality, "Seam", "Seam position", Field::NotYet),
    row(Tab::Quality, "Seam", "Scarf joint seam", Field::NotYet),
    row(Tab::Quality, "Ironing", "Ironing", Field::NotYet),
    row(Tab::Strength, "Walls", "Wall loops", count(|settings| &mut settings.walls, 1.0)),
    row(Tab::Strength, "Walls", "Arachne walls", Field::NotYet),
    row(Tab::Strength, "Top and bottom shells", "Top shell layers", count(|settings| &mut settings.top_layers, 0.0)),
    row(Tab::Strength, "Top and bottom shells", "Bottom shell layers", count(|settings| &mut settings.bottom_layers, 0.0)),
    row(Tab::Strength, "Top and bottom shells", "Top surface pattern", Field::Pattern { of: |settings| &mut settings.top_pattern, choices: SOLID }),
    row(Tab::Strength, "Infill", "Sparse infill density", Field::Number { of: |settings| &mut settings.density, least: 1.0, most: 100.0, decimals: 0, unit: " %" }),
    row(Tab::Strength, "Infill", "Sparse infill pattern", Field::Pattern { of: |settings| &mut settings.sparse_pattern, choices: SPARSE }),
    row(Tab::Strength, "Infill", "Infill direction", Field::Number { of: |settings| &mut settings.direction, least: 0.0, most: 360.0, decimals: 0, unit: "°" }),
    row(Tab::Speed, "First layer", "First layer", speed(|settings| &mut settings.first_layer_speed)),
    row(Tab::Speed, "Other layers", "Outer wall", speed(|settings| &mut settings.outer_wall_speed)),
    row(Tab::Speed, "Other layers", "Inner wall", speed(|settings| &mut settings.inner_wall_speed)),
    row(Tab::Speed, "Other layers", "Sparse infill", speed(|settings| &mut settings.sparse_speed)),
    row(Tab::Speed, "Other layers", "Internal solid infill", speed(|settings| &mut settings.solid_speed)),
    row(Tab::Speed, "Other layers", "Top surface", speed(|settings| &mut settings.top_speed)),
    row(Tab::Speed, "Travel", "Travel", speed(|settings| &mut settings.travel_speed)),
    row(Tab::Speed, "Overhangs", "Slow down for overhangs", Field::NotYet),
    row(Tab::Support, "Support", "Enable support", Field::NotYet),
    row(Tab::Support, "Raft", "Raft layers", Field::NotYet),
    row(Tab::Others, "Bed adhesion", "Skirt loops", Field::NotYet),
    row(Tab::Others, "Bed adhesion", "Brim", Field::NotYet),
    row(Tab::Others, "Special mode", "Spiral vase", Field::NotYet),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_usual_value_is_one_the_panel_allows() {
        let mut settings = Settings::default();

        for row in ROWS {
            match row.field {
                Field::Number { of, least, most, .. } => {
                    assert!((least..=most).contains(of(&mut settings)), "{}", row.label);
                }
                Field::Pattern { of, choices } => {
                    let value = *of(&mut settings);
                    assert!(choices.iter().any(|choice| choice.1 == value), "{}", row.label);
                }
                Field::NotYet => {}
            }
        }
    }

    #[test]
    fn settings_survive_as_numbers() {
        // All are named here, so that a new one without a row is noticed.
        let settings = Settings {
            layer_height: 0.12,
            walls: 3.0,
            top_layers: 5.0,
            bottom_layers: 6.0,
            top_pattern: Pattern::Rectilinear,
            density: 35.0,
            sparse_pattern: Pattern::Cubic,
            direction: 30.0,
            first_layer_speed: 21.0,
            outer_wall_speed: 22.0,
            inner_wall_speed: 23.0,
            sparse_speed: 24.0,
            solid_speed: 25.0,
            top_speed: 26.0,
            travel_speed: 27.0,
        };

        assert_eq!(Settings::from_numbers(&settings.to_numbers()), settings);
        assert_eq!(Settings::from_numbers(&Settings::default().to_numbers()), Settings::default());
    }

    #[test]
    fn rows_that_belong_together_are_together() {
        for tab in Tab::ALL {
            let mut groups: Vec<_> = ROWS.iter().filter(|row| row.tab == tab).map(|row| row.group).collect();
            groups.dedup();
            let count = groups.len();
            groups.sort();
            groups.dedup();
            assert!(count > 0 && count == groups.len(), "{}", tab.name());
        }
    }

    #[test]
    fn a_changed_setting_is_known_by_its_row() {
        let changed = ROWS.iter().filter(|row| {
            let mut settings = Settings { density: 35.0, ..Settings::default() };
            row.is_changed(&mut settings, &mut Settings::default())
        });

        assert_eq!(changed.map(|row| row.label).collect::<Vec<_>>(), ["Sparse infill density"]);
    }
}
