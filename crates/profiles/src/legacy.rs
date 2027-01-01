// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: PrintConfig.cpp (PrintConfigDef::handle_legacy)

//! Settings of older versions, under the names and with the values that they have now.

use crate::definitions::{Definition, definition};

/// Where one was all that a filament could be, it now stands for no choice of its own.
fn of_filament(text: &str) -> &str {
    if text == "1" { "0" } else { text }
}

/// `None` for a setting that is gone.
pub fn renamed(key: &str, text: &str) -> Option<(&'static Definition, String)> {
    let is_percentage = text.contains('%');

    let (key, text) = match (key, text) {
        ("curr_bed_type", "SuperTack Plate") => (key, "Supertack Plate"),
        ("enable_wipe_tower", _) => ("enable_prime_tower", text),
        ("wipe_tower_width", _) => ("prime_tower_width", text),
        ("wiping_volume", _) => ("prime_volume", text),
        ("wipe_tower_brim_width", _) => ("prime_tower_brim_width", text),
        ("tool_change_gcode", _) => ("change_filament_gcode", text),
        ("bridge_fan_speed", _) => ("overhang_fan_speed", text),
        ("tpms_adaptive", _) => ("adaptive_infill_mode", text),
        ("tpms_interior_density", _) => ("adaptive_infill_interior_density", text),
        ("tpms_adaptive_gradient", _) => ("adaptive_infill_gradient", text),
        ("infill_extruder" | "sparse_infill_filament", _) => ("sparse_infill_filament_id", of_filament(text)),
        ("solid_infill_extruder" | "solid_infill_filament", _) => ("internal_solid_filament_id", of_filament(text)),
        ("top_solid_infill_filament", _) => ("top_surface_filament_id", of_filament(text)),
        ("bottom_solid_infill_filament", _) => ("bottom_surface_filament_id", of_filament(text)),
        ("perimeter_extruder" | "wall_filament" | "wall_filament_id" | "outer_wall_filament", _) => {
            ("outer_wall_filament_id", of_filament(text))
        }
        ("inner_wall_filament", _) => ("inner_wall_filament_id", of_filament(text)),
        ("wipe_tower_extruder", _) => ("wipe_tower_filament", text),
        ("support_material_extruder", _) => ("support_filament", text),
        ("support_material_interface_extruder", _) => ("support_interface_filament", text),
        ("support_material_angle", _) => ("support_angle", text),
        ("support_material_enforce_layers", _) => ("enforce_support_layers", text),
        // These were once percentages, and what they were of is not known any more.
        (
            "initial_layer_print_height"
            | "initial_layer_speed"
            | "internal_solid_infill_speed"
            | "top_surface_speed"
            | "support_interface_speed"
            | "outer_wall_speed"
            | "support_object_xy_distance",
            _,
        ) if is_percentage => return None,
        ("inherits_cummulative", _) => ("inherits_group", text),
        ("compatible_printers_condition_cummulative", _) => ("compatible_machine_expression_group", text),
        ("compatible_prints_condition_cummulative", _) => ("compatible_process_expression_group", text),
        ("cooling", _) => ("slow_down_for_layer_cooling", text),
        ("timelapse_no_toolhead", _) => ("timelapse_type", text),
        ("timelapse_type", "2") => (key, "0"),
        ("support_type", "normal") => (key, "normal(manual)"),
        ("support_type", "tree") => (key, "tree(manual)"),
        ("support_type", "hybrid(auto)") => (key, "tree(auto)"),
        ("support_base_pattern", "none") => (key, "hollow"),
        ("tree_support_wall_count", "-1") => (key, "0"),
        ("overhang_fan_threshold", "5%") => (key, "10%"),
        ("wall_infill_order", _) => (
            "wall_sequence",
            match text {
                "inner wall/outer wall/infill" | "infill/inner wall/outer wall" => "inner wall/outer wall",
                "outer wall/inner wall/infill" | "infill/outer wall/inner wall" => "outer wall/inner wall",
                "inner-outer-inner wall/infill" => "inner-outer-inner wall",
                _ => text,
            },
        ),
        (
            "nozzle_volume_type"
            | "default_nozzle_volume_type"
            | "printer_extruder_variant"
            | "print_extruder_variant"
            | "filament_extruder_variant"
            | "extruder_variant_list",
            _,
        ) => {
            let text = text.replace("Normal", "Standard").replace("Big Traffic", "High Flow");

            return Some((definition(key)?, text));
        }
        ("extruder_type", _) => return Some((definition(key)?, text.replace("DirectDrive", "Direct Drive"))),
        ("enable_power_loss_recovery", _) if text == "1" || text.eq_ignore_ascii_case("true") => (key, "enable"),
        ("enable_power_loss_recovery", _) if text == "0" || text.eq_ignore_ascii_case("false") => (key, "disable"),
        ("enable_arc_fitting", _) if text == "1" || text.eq_ignore_ascii_case("true") => (key, "enabled"),
        ("enable_arc_fitting", _) if text == "0" || text.eq_ignore_ascii_case("false") => (key, "disabled"),
        ("ensure_vertical_shell_thickness", "1") => (key, "ensure_all"),
        ("ensure_vertical_shell_thickness", "0") => (key, "ensure_moderate"),
        ("rotate_solid_infill_direction", "1") => ("solid_infill_rotate_template", "0,90"),
        ("rotate_solid_infill_direction", _) => ("solid_infill_rotate_template", text),
        ("sparse_infill_anchor", _) => ("infill_anchor", text),
        ("sparse_infill_anchor_max", _) => ("infill_anchor_max", text),
        ("chamber_temperatures", _) => ("chamber_temperature", text),
        ("thumbnail_size", _) => ("thumbnails", text),
        ("top_one_wall_type", _) if text != "none" => ("only_one_wall_top", "1"),
        ("initial_layer_flow_ratio", _) => ("bottom_solid_infill_flow_ratio", text),
        ("ironing_direction", _) => ("ironing_angle", text),
        ("ironing_angle", _) if text.starts_with('-') => (key, "0"),
        ("counterbole_hole_bridging", _) => ("counterbore_hole_bridging", text),
        ("draft_shield", "limited") => (key, "disabled"),
        (
            "sparse_infill_pattern"
            | "top_surface_pattern"
            | "bottom_surface_pattern"
            | "internal_solid_infill_pattern"
            | "ironing_pattern"
            | "support_ironing_pattern",
            "zig-zag",
        ) => (key, "rectilinear"),
        ("filament_map_mode", "Auto") => (key, "Auto For Flush"),
        ("filament_type", _) => return Some((definition(key)?, of_material(text))),
        ("prime_tower_rib_wall", "1") => ("wipe_tower_wall_type", "rib"),
        ("prime_tower_rib_wall", _) => return None,
        ("prime_tower_extra_rib_length", _) => ("wipe_tower_extra_rib_length", text),
        ("prime_tower_rib_width", _) => ("wipe_tower_rib_width", text),
        ("prime_tower_fillet_wall", _) => ("wipe_tower_fillet_wall", text),
        ("extruder_clearance_max_radius", _) => ("extruder_clearance_radius", text),
        ("machine_switch_extruder_time", _) => ("machine_tool_change_time", text),
        ("wall_direction", "auto") => (key, "ccw"),
        // Printing the same thing several times at once had another name.
        ("is_ixex", _) => ("is_imex", text),
        ("ixex_carriage_width_x", _) => ("imex_nozzle_clearance_x", text),
        ("ixex_carriage_width_y", _) => ("imex_nozzle_clearance_y", text),
        (_, _) if key.starts_with("ixex_") => {
            return Some((definition(&key.replacen("ixex", "imex", 1))?, text.to_owned()));
        }
        _ => (key, text),
    };

    // Everything else that is gone has no definition.
    let is_gone = matches!(key, "tree_support_with_infill" | "anisotropic_surfaces");

    definition(key).filter(|_| !is_gone).map(|definition| (definition, text.to_owned()))
}

/// The one material whose name is spelled otherwise now.
fn of_material(text: &str) -> String {
    let unquoted = |name: &str| {
        let inner = name.strip_prefix('"').and_then(|name| name.strip_suffix('"'));

        inner.unwrap_or(name).to_owned()
    };

    let names: Vec<String> = text.split(';').map(unquoted).collect();

    if !names.iter().any(|name| name == "ASA-Aero") {
        return text.to_owned();
    }

    let spelled = |name: &String| format!("\"{}\"", if name == "ASA-Aero" { "ASA-AERO" } else { name });

    names.iter().map(spelled).collect::<Vec<_>>().join(";")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_names_and_values_become_new_ones() {
        let new = |key, text| renamed(key, text).map(|(definition, text)| (definition.key, text));

        assert_eq!(new("infill_extruder", "1"), Some(("sparse_infill_filament_id", "0".to_owned())));
        assert_eq!(new("infill_extruder", "2"), Some(("sparse_infill_filament_id", "2".to_owned())));
        assert_eq!(new("top_surface_pattern", "zig-zag"), Some(("top_surface_pattern", "rectilinear".to_owned())));
        assert_eq!(new("filament_type", "\"PLA\";ASA-Aero"), Some(("filament_type", "\"PLA\";\"ASA-AERO\"".into())));
        assert_eq!(new("outer_wall_speed", "50%"), None);
        assert_eq!(new("bed_size", "200"), None);

        // These are new in 2.5.
        assert_eq!(new("tpms_interior_density", "10%"), Some(("adaptive_infill_interior_density", "10%".to_owned())));
        assert_eq!(new("tree_support_wall_count", "-1"), Some(("tree_support_wall_count", "0".to_owned())));
        assert_eq!(new("enable_arc_fitting", "1"), Some(("enable_arc_fitting", "enabled".to_owned())));
        assert_eq!(new("enable_arc_fitting", "0"), Some(("enable_arc_fitting", "disabled".to_owned())));
        assert_eq!(new("enable_arc_fitting", "sparse_infill"), Some(("enable_arc_fitting", "sparse_infill".into())));
    }

    #[test]
    fn what_exists_keeps_its_name() {
        for definition in crate::definitions() {
            if let Some((new, _)) = renamed(definition.key, "7") {
                assert_eq!(new.key, definition.key);
            }
        }
    }
}
