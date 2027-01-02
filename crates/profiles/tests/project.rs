// SPDX-License-Identifier: AGPL-3.0-only

//! The settings that are saved in a project.

use crabslicer_profiles::{Brand, Plan, Settings};
use serde_json::{Map, Value, json};

fn example() -> Plan {
    let brand = Brand::read_packed("Example", None, include_bytes!("../../../tests/data/profiles.json")).unwrap();

    Plan::new(&brand.printers[0], &brand.processes[0], &brand.filaments[0]).unwrap()
}

/// As OrcaSlicer saves them.
fn saved(settings: &Settings) -> Map<String, Value> {
    settings.iter().map(|(definition, value)| (definition.key.to_owned(), value.to_text(definition).into())).collect()
}

fn read(json: &Map<String, Value>) -> (Settings, Vec<String>) {
    Settings::of_project(&serde_json::to_vec(json).unwrap()).unwrap()
}

#[test]
fn a_project_has_all_settings_of_a_print() {
    let expected = saved(&example().settings);
    let (settings, unknown) = read(&expected);
    let different: Vec<_> =
        saved(&settings).into_iter().filter(|(key, value)| expected.get(key) != Some(value)).collect();

    assert!(unknown.is_empty(), "{unknown:?}");
    assert_eq!(settings.iter().count(), expected.len());
    // Only the spaces between.
    assert!(different.iter().all(|(key, _)| key == "thumbnails"), "{different:?}");
}

#[test]
fn what_cannot_be_understood_is_as_usual() {
    let mut json = saved(&example().settings);
    json.insert("layer_height".into(), json!("high"));
    json.insert("wall_loops".into(), json!([1, 2]));
    json.insert("what_is_this".into(), json!("1"));
    json.insert("version".into(), json!({"a": 1}));
    json.insert("top_shell_layers".into(), json!("7"));
    let (settings, unknown) = read(&json);

    assert_eq!(unknown, ["layer_height", "wall_loops"]);
    assert_eq!((settings.number("layer_height", 0), settings.number("top_shell_layers", 0)), (0.2, 7.0));
    assert!(Settings::of_project(b"[]").is_err() && Settings::of_project(b"{").is_err());
}

/// Settings of strangers may be anything.
#[test]
fn odd_settings_are_no_crash() {
    let json = saved(&example().settings);
    let values = ["0", "-1", "1e300", "nan", "nil", "", "99999999999", "-5%", "0x0,0x0", "a;b"].map(|text| json!(text));
    let values: Vec<Value> = values.into_iter().chain([json!([])]).collect();

    // All of them with all values take half a minute.
    for (index, key) in json.keys().enumerate() {
        for value in [&values[index % values.len()], &values[(index + 4) % values.len()]] {
            let mut json = json.clone();
            json.insert(key.clone(), value.clone());
            let _ = Plan::from_settings(read(&json).0);
        }
    }
}
