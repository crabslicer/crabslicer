// SPDX-License-Identifier: AGPL-3.0-only

//! The settings that can be changed, and where the panel shows them. Names and order are OrcaSlicer's.

use std::collections::BTreeMap;

use crabslicer_profiles::{Definition, Item, Plan, Settings, definition};

/// What is changed from the profiles: values, as profiles write them, by their keys.
pub type Changes = BTreeMap<&'static str, String>;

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

/// What the panel calls it, and what profiles do.
type Name = (&'static str, &'static str);

pub enum Field {
    Number {
        key: &'static str,
        least: f64,
        most: f64,
        decimals: usize,
        unit: &'static str,
    },
    Choice {
        key: &'static str,
        names: &'static [Name],
    },

    /// On or off.
    Switch {
        key: &'static str,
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
    /// None for what the slicer cannot do.
    pub fn key(&self) -> Option<&'static str> {
        match self.field {
            Field::Number { key, .. } | Field::Choice { key, .. } | Field::Switch { key } => Some(key),
            Field::NotYet => None,
        }
    }

    pub fn is_changed(&self, changes: &Changes) -> bool {
        self.key().is_some_and(|key| changes.contains_key(key))
    }

    /// Whether the search finds it, which must be in lower case.
    pub fn matches(&self, search: &str) -> bool {
        self.label.to_lowercase().contains(search) || self.group.to_lowercase().contains(search)
    }
}

/// The value with the changes, or else that of the profiles.
pub fn number(key: &str, profile: &Settings, changes: &Changes) -> f64 {
    let changed = changes.get(key).and_then(|text| text.trim_end_matches('%').parse().ok());
    changed.unwrap_or_else(|| profile.number(key, 0))
}

pub fn set_number(key: &'static str, value: f64, profile: &Settings, changes: &mut Changes) {
    // Without what is left from adding and multiplying.
    let value = (value * 1e6).round() / 1e6;
    let unit = if matches!(profile.item(key, 0), Some(Item::Percent(_))) { "%" } else { "" };

    if value == profile.number(key, 0) {
        changes.remove(key);
    } else {
        changes.insert(key, format!("{value}{unit}"));
    }
}

pub fn choice<'a>(key: &str, profile: &'a Settings, changes: &'a Changes) -> &'a str {
    changes.get(key).map_or_else(|| profile.choice(key), |text| text)
}

pub fn choose(key: &'static str, name: &str, profile: &Settings, changes: &mut Changes) {
    if name == profile.choice(key) {
        changes.remove(key);
    } else {
        changes.insert(key, name.to_owned());
    }
}

pub fn is_on(key: &str, profile: &Settings, changes: &Changes) -> bool {
    changes.get(key).map_or_else(|| profile.is(key), |text| text == "1")
}

pub fn switch(key: &'static str, is_on: bool, profile: &Settings, changes: &mut Changes) {
    if is_on == profile.is(key) {
        changes.remove(key);
    } else {
        changes.insert(key, if is_on { "1" } else { "0" }.to_owned());
    }
}

/// Whether one object can have another value than the others.
pub fn may_differ(key: &str) -> bool {
    definition(key).is_some_and(Definition::may_differ_per_object)
}

/// Whether a part of an object can have another value than the rest of it.
pub fn may_differ_in_part(key: &str) -> bool {
    definition(key).is_some_and(Definition::may_differ_per_part)
}

/// The settings with the changes, which is what those of one object go over. What cannot be set is left out.
pub fn changed(plan: &Plan, changes: &Changes) -> Settings {
    let mut settings = plan.settings.clone();

    for (key, text) in changes {
        let _ = settings.set(key, text);
    }

    settings
}

/// How to print an object that has other settings than the rest.
pub fn own_plan(plan: &Plan, own: &Changes) -> Result<Plan, String> {
    plan.for_object(own.iter().map(|(key, text)| (*key, &text[..]))).map_err(crate::choice::in_words)
}

/// How to print with the changes.
pub fn change(plan: &Plan, changes: &Changes) -> Result<Plan, String> {
    let mut settings = plan.settings.clone();

    for (key, text) in changes {
        settings.set(key, text).map_err(crate::choice::in_words)?;
    }

    Plan::from_settings(settings).map_err(crate::choice::in_words)
}

const SPARSE: &[Name] = &[
    ("Cross hatch", "crosshatch"),
    ("Grid", "grid"),
    ("Rectilinear", "rectilinear"),
    ("Aligned rectilinear", "alignedrectilinear"),
    ("Monotonic", "monotonic"),
    ("Monotonic line", "monotonicline"),
    ("Triangles", "triangles"),
    ("Tri-hexagon", "tri-hexagon"),
    ("Cubic", "cubic"),
];

const SOLID: &[Name] = &[
    ("Monotonic line", "monotonicline"),
    ("Monotonic", "monotonic"),
    ("Rectilinear", "rectilinear"),
    ("Aligned rectilinear", "alignedrectilinear"),
];

const SEAMS: &[Name] = &[
    ("Nearest", "nearest"),
    ("Aligned", "aligned"),
    ("Aligned at the back", "aligned_back"),
    ("Back", "back"),
    ("Random", "random"),
];

const WALLS: &[Name] = &[("Arachne", "arachne"), ("Classic", "classic")];

const BRIMS: &[Name] = &[
    ("Automatic", "auto_brim"),
    ("None", "no_brim"),
    ("Outside", "outer_only"),
    ("Inside holes", "inner_only"),
    ("Outside and inside holes", "outer_and_inner"),
    ("At corners", "brim_ears"),
    ("Painted ears", "painted"),
    ("At the leading edge", "leading_edge_only"),
];

const SUPPORTS: &[Name] = &[
    ("Normal (auto)", "normal(auto)"),
    ("Tree (auto)", "tree(auto)"),
    ("Normal (manual)", "normal(manual)"),
    ("Tree (manual)", "tree(manual)"),
];

const STYLES: &[Name] = &[
    ("Default", "default"),
    ("Grid", "grid"),
    ("Snug", "snug"),
    ("Organic trees", "organic"),
    ("Slim trees", "tree_slim"),
    ("Strong trees", "tree_strong"),
    ("Hybrid trees", "tree_hybrid"),
];

const fn height(key: &'static str) -> Field {
    Field::Number { key, least: 0.04, most: 1.0, decimals: 2, unit: " mm" }
}

const fn count(key: &'static str, least: f64) -> Field {
    Field::Number { key, least, most: 100.0, decimals: 0, unit: "" }
}

const fn speed(key: &'static str) -> Field {
    Field::Number { key, least: 5.0, most: 1000.0, decimals: 0, unit: " mm/s" }
}

const fn row(tab: Tab, group: &'static str, label: &'static str, field: Field) -> Row {
    Row { tab, group, label, field }
}

#[rustfmt::skip]
pub const ROWS: &[Row] = &[
    row(Tab::Quality, "Layer height", "Layer height", height("layer_height")),
    row(Tab::Quality, "Layer height", "First layer height", height("initial_layer_print_height")),
    row(Tab::Quality, "Line width", "Line widths", Field::NotYet),
    row(Tab::Quality, "Seam", "Seam position", Field::Choice { key: "seam_position", names: SEAMS }),
    row(Tab::Quality, "Seam", "Scarf joint seam", Field::NotYet),
    row(Tab::Quality, "Ironing", "Ironing", Field::NotYet),
    row(Tab::Strength, "Walls", "Wall loops", count("wall_loops", 1.0)),
    row(Tab::Strength, "Walls", "Wall generator", Field::Choice { key: "wall_generator", names: WALLS }),
    row(Tab::Strength, "Top and bottom shells", "Top shell layers", count("top_shell_layers", 0.0)),
    row(Tab::Strength, "Top and bottom shells", "Bottom shell layers", count("bottom_shell_layers", 0.0)),
    row(Tab::Strength, "Top and bottom shells", "Top surface pattern", Field::Choice { key: "top_surface_pattern", names: SOLID }),
    row(Tab::Strength, "Infill", "Sparse infill density", Field::Number { key: "sparse_infill_density", least: 0.0, most: 100.0, decimals: 0, unit: " %" }),
    row(Tab::Strength, "Infill", "Sparse infill pattern", Field::Choice { key: "sparse_infill_pattern", names: SPARSE }),
    row(Tab::Strength, "Infill", "Infill direction", Field::Number { key: "infill_direction", least: 0.0, most: 360.0, decimals: 0, unit: "°" }),
    row(Tab::Speed, "First layer", "First layer", speed("initial_layer_speed")),
    row(Tab::Speed, "First layer", "First layer infill", speed("initial_layer_infill_speed")),
    row(Tab::Speed, "Other layers", "Outer wall", speed("outer_wall_speed")),
    row(Tab::Speed, "Other layers", "Inner wall", speed("inner_wall_speed")),
    row(Tab::Speed, "Other layers", "Sparse infill", speed("sparse_infill_speed")),
    row(Tab::Speed, "Other layers", "Internal solid infill", speed("internal_solid_infill_speed")),
    row(Tab::Speed, "Other layers", "Top surface", speed("top_surface_speed")),
    row(Tab::Speed, "Other layers", "Bridge", speed("bridge_speed")),
    row(Tab::Speed, "Travel", "Travel", speed("travel_speed")),
    row(Tab::Speed, "Overhangs", "Slow down for overhangs", Field::NotYet),
    row(Tab::Support, "Support", "Enable support", Field::Switch { key: "enable_support" }),
    row(Tab::Support, "Support", "Type", Field::Choice { key: "support_type", names: SUPPORTS }),
    row(Tab::Support, "Support", "Style", Field::Choice { key: "support_style", names: STYLES }),
    row(Tab::Support, "Support", "On build plate only", Field::Switch { key: "support_on_build_plate_only" }),
    row(Tab::Support, "Support", "Threshold angle", Field::Number { key: "support_threshold_angle", least: 0.0, most: 90.0, decimals: 0, unit: "°" }),
    row(Tab::Support, "Support", "Top Z distance", Field::Number { key: "support_top_z_distance", least: 0.0, most: 2.0, decimals: 2, unit: " mm" }),
    row(Tab::Support, "Organic trees", "Branch diameter", Field::Number { key: "tree_support_branch_diameter_organic", least: 1.0, most: 10.0, decimals: 1, unit: " mm" }),
    row(Tab::Support, "Organic trees", "Branch angle", Field::Number { key: "tree_support_branch_angle_organic", least: 0.0, most: 60.0, decimals: 0, unit: "°" }),
    row(Tab::Support, "Slim, strong and hybrid trees", "Branch diameter", Field::Number { key: "tree_support_branch_diameter", least: 1.0, most: 10.0, decimals: 1, unit: " mm" }),
    row(Tab::Support, "Slim, strong and hybrid trees", "Branch angle", Field::Number { key: "tree_support_branch_angle", least: 0.0, most: 60.0, decimals: 0, unit: "°" }),
    row(Tab::Support, "Raft", "Raft layers", count("raft_layers", 0.0)),
    row(Tab::Support, "Raft", "Gap below the model", Field::Number { key: "raft_contact_distance", least: 0.0, most: 2.0, decimals: 2, unit: " mm" }),
    row(Tab::Support, "Raft", "Raft expansion", Field::Number { key: "raft_expansion", least: 0.0, most: 20.0, decimals: 1, unit: " mm" }),
    row(Tab::Support, "Raft", "First layer density", Field::Number { key: "raft_first_layer_density", least: 10.0, most: 100.0, decimals: 0, unit: " %" }),
    row(Tab::Support, "Raft", "First layer expansion", Field::Number { key: "raft_first_layer_expansion", least: 0.0, most: 20.0, decimals: 1, unit: " mm" }),
    row(Tab::Others, "Bed adhesion", "Skirt loops", count("skirt_loops", 0.0)),
    row(Tab::Others, "Bed adhesion", "Brim", Field::Choice { key: "brim_type", names: BRIMS }),
    row(Tab::Others, "Bed adhesion", "Brim width", Field::Number { key: "brim_width", least: 0.0, most: 100.0, decimals: 1, unit: " mm" }),
    row(Tab::Others, "Bed adhesion", "Gap between brim and model", Field::Number { key: "brim_object_gap", least: 0.0, most: 2.0, decimals: 2, unit: " mm" }),
    row(Tab::Others, "Special mode", "Spiral vase", Field::NotYet),
];

#[cfg(test)]
mod tests {
    use crate::choice::tests::example;

    use super::*;

    #[test]
    fn every_key_is_a_setting_that_can_be_changed() {
        let plan = example().plan.unwrap();

        for row in ROWS {
            let mut changes = Changes::new();

            match row.field {
                Field::Number { key, least, most, .. } => {
                    let usual = number(key, &plan.settings, &changes);

                    assert!((least..=most).contains(&usual), "{key} {usual}");

                    let other = if key.contains("height") { 0.16 } else { usual + 1.0 };
                    set_number(key, other, &plan.settings, &mut changes);

                    assert!(row.is_changed(&changes));
                    assert_eq!(number(key, &plan.settings, &changes), other);
                    assert_eq!(super::change(&plan, &changes).unwrap().settings.number(key, 0), other, "{key}");

                    set_number(key, usual, &plan.settings, &mut changes);

                    assert!(!row.is_changed(&changes));
                }
                Field::Choice { key, names } => {
                    let usual = choice(key, &plan.settings, &changes).to_owned();

                    assert!(names.iter().any(|name| name.1 == usual), "{key} {usual}");

                    // Some styles are only for trees.
                    if key == "support_style" {
                        changes.insert("support_type", "tree(auto)".to_owned());
                    }

                    for (_, name) in names {
                        choose(key, name, &plan.settings, &mut changes);

                        assert_eq!(row.is_changed(&changes), *name != usual);
                        assert_eq!(super::change(&plan, &changes).unwrap().settings.choice(key), *name);
                    }
                }
                Field::Switch { key } => {
                    let usual = is_on(key, &plan.settings, &changes);
                    switch(key, !usual, &plan.settings, &mut changes);

                    assert!(row.is_changed(&changes));
                    assert_eq!(is_on(key, &plan.settings, &changes), !usual);
                    assert_eq!(super::change(&plan, &changes).unwrap().settings.is(key), !usual);

                    switch(key, usual, &plan.settings, &mut changes);

                    assert!(!row.is_changed(&changes));
                }
                Field::NotYet => assert!(!row.is_changed(&changes)),
            }
        }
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
    fn says_what_cannot_be_printed() {
        let changes = Changes::from([("layer_height", "0.9".to_owned())]);

        assert!(super::change(&example().plan.unwrap(), &changes).unwrap_err().contains("nozzle"));
    }
}
