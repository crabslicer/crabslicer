// SPDX-License-Identifier: AGPL-3.0-only

//! What this slicer does not do yet. Profiles ask for it all the same, so here is what they get instead.

use crate::definitions::definition;
use crate::value::{Settings, Value};

/// A setting, what it may be, what it becomes when it is something else, and what that means for the print. Nothing is
/// said of what nobody would notice.
struct Rule {
    key: &'static str,
    supported: &'static [&'static str],
    instead: &'static str,
    meaning: &'static str,
}

const fn rule(
    key: &'static str,
    supported: &'static [&'static str],
    instead: &'static str,
    meaning: &'static str,
) -> Rule {
    Rule { key, supported, instead, meaning }
}

const PATTERNS: &[&str] = &[
    "rectilinear",
    "alignedrectilinear",
    "monotonic",
    "monotonicline",
    "grid",
    "triangles",
    "tri-hexagon",
    "cubic",
    "crosshatch",
];
const SOLID_PATTERNS: &[&str] = &["rectilinear", "alignedrectilinear", "monotonic", "monotonicline"];

const BRIMS: &[&str] =
    &["no_brim", "auto_brim", "outer_only", "inner_only", "outer_and_inner", "leading_edge_only", "brim_ears"];

/// Of the same words, only one gets through.
const HOLES: &str = "Holes, corners and shrinking material are not corrected for";
const SOLID: &str = "Solid areas are filled with straight lines, not with the pattern of the profile";
const TURNED: &str = "Infill keeps the same direction, without the turns of the profile";
const FANS: &str = "The fan is not started early";
const WIPES: &str = "The nozzle does not wipe inwards at the end of a wall";
const LIFTS: &str = "The nozzle is lifted everywhere, along a slope";
const THIN: &str = "Parts thinner than a line are left out";
const ROOM: &str = "Space above the bed that the printer needs for itself is not kept free";
const PARTS: &str = "The outside is neither roughened, ironed nor interlocked";
const STRAIGHT: &str = "Supports are filled with straight lines";
const OVERHANGS: &str = "Walls that partly hang over are not slowed down or made stronger";

#[rustfmt::skip]
const RULES: &[Rule] = &[
    rule("detect_thin_wall", &["0"], "0", THIN),
    rule("gap_infill_speed", &["0"], "0", "Gaps narrower than a line stay open, in solid areas and between classic walls"),
    rule("gap_fill_target", &["nowhere"], "nowhere", ""),
    rule("brim_type", BRIMS, "no_brim", "Brim ears are not made where they were painted"),
    rule("draft_shield", &["disabled"], "disabled", "No draft shield is made"),
    rule("skirt_type", &["combined"], "combined", ""),
    rule("seam_position", &["back"], "back", "Seams are at the back"),
    rule("seam_slope_type", &["none"], "none", "Seams are plain, not scarfed"),
    rule("unsupported_wall_last", &["0"], "0", ""),
    rule("staggered_inner_seams", &["0"], "0", ""),
    rule("enable_overhang_speed", &["0"], "0", OVERHANGS),
    rule("slowdown_for_curled_perimeters", &["0"], "0", ""),
    rule("extra_perimeters_on_overhangs", &["0"], "0", OVERHANGS),
    rule("make_overhang_printable", &["0"], "0", OVERHANGS),
    rule("counterbore_hole_bridging", &["none"], "none", OVERHANGS),
    rule("sparse_infill_pattern", PATTERNS, "crosshatch", "Sparse infill is cross hatch, not the pattern of the profile"),
    rule("sparse_infill_smooth_factor", &["0%"], "0%", "Sparse infill keeps its sharp corners"),
    rule("adaptive_infill_mode", &["disabled"], "disabled", "Sparse infill is as dense everywhere"),
    rule("separated_infills", &["0"], "0", ""),
    rule("top_surface_fill_order", &["default"], "default", ""),
    rule("bottom_surface_fill_order", &["default"], "default", ""),
    rule("center_of_surface_pattern", &["each_surface"], "each_surface", ""),
    rule("infill_complete_top", &["0"], "0", ""),
    rule("top_surface_pattern", SOLID_PATTERNS, "monotonicline", SOLID),
    rule("bottom_surface_pattern", SOLID_PATTERNS, "monotonic", SOLID),
    rule("internal_solid_infill_pattern", SOLID_PATTERNS, "monotonic", SOLID),
    rule("sparse_infill_rotate_template", &[""], "", TURNED),
    rule("solid_infill_rotate_template", &[""], "", TURNED),
    rule("top_layer_direction", &["-1"], "-1", TURNED),
    rule("bottom_layer_direction", &["-1"], "-1", TURNED),
    rule("align_infill_direction_to_model", &["0"], "0", ""),
    rule("bridge_angle", &["0"], "0", TURNED),
    rule("internal_bridge_angle", &["0"], "0", TURNED),
    rule("fill_multiline", &["1"], "1", "Sparse infill is made of single lines"),
    rule("infill_combination", &["0"], "0", "Sparse infill is printed in every layer"),
    rule("is_infill_first", &["0"], "0", "Walls are printed before infill"),
    rule("detect_narrow_internal_solid_infill", &["0"], "0", ""),
    rule("ensure_vertical_shell_thickness", &["ensure_all"], "ensure_all", ""),
    rule("extra_solid_infills", &[""], "", "No extra solid layers are made"),
    rule("enable_extra_bridge_layer", &["disabled", "external_bridge_only", "apply_to_all"], "disabled", ""),
    rule("enable_extra_bridge_layer", &["disabled", "external_bridge_only"], "external_bridge_only", ""),
    rule("dont_filter_internal_bridges", &["disabled"], "disabled", ""),
    rule("elefant_foot_compensation", &["0"], "0", HOLES),
    rule("elefant_foot_layers_density", &["100%"], "100%", "The layers above the first are as dense as the others"),
    rule("xy_hole_compensation", &["0"], "0", HOLES),
    rule("xy_contour_compensation", &["0"], "0", HOLES),
    rule("hole_to_polyhole", &["0"], "0", HOLES),
    rule("filament_shrink", &["100%"], "100%", HOLES),
    rule("filament_shrinkage_compensation_z", &["100%"], "100%", HOLES),
    rule("precise_z_height", &["0"], "0", ""),
    rule("zaa_enabled", &["0"], "0", "Layers are flat, also at the top"),
    rule("spiral_mode", &["0"], "0", "A vase is printed layer by layer, with a seam"),
    rule("print_sequence", &["by layer"], "by layer", ""),
    rule("print_order", &["default"], "default", ""),
    rule("ironing_type", &["no ironing"], "no ironing", PARTS),
    rule("fuzzy_skin", &["none", "disabled_fuzzy"], "none", PARTS),
    rule("interlocking_beam", &["0"], "0", PARTS),
    rule("reduce_crossing_wall", &["0"], "0", "Travel goes straight to where it is going, also across walls"),
    rule("reduce_infill_retraction", &["0"], "0", ""),
    rule("wipe_on_loops", &["0"], "0", WIPES),
    rule("wipe_inward", &["0"], "0", WIPES),
    rule("wipe_before_external_loop", &["0"], "0", WIPES),
    rule("z_hop_types", &["Normal Lift", "Slope Lift", "Spiral Lift"], "Slope Lift", LIFTS),
    rule("retract_lift_enforce", &["All Surfaces"], "All Surfaces", LIFTS),
    rule("enable_arc_fitting", &["disabled"], "disabled", "Curves are short straight lines, not arcs"),
    rule("max_volumetric_extrusion_rate_slope", &["0"], "0", ""),
    rule("small_area_infill_flow_compensation", &["0"], "0", ""),
    rule("filament_adaptive_volumetric_speed", &["0"], "0", ""),
    rule("resonance_avoidance", &["0"], "0", "Speeds at which the printer resonates are not avoided"),
    rule("adaptive_pressure_advance", &["0"], "0", "Pressure advance is the same at every speed"),
    rule("input_shaping_emit", &["0"], "0", "Input shaping stays as the printer has it"),
    rule("fan_speedup_time", &["0"], "0", FANS),
    rule("fan_kickstart", &["0"], "0", FANS),
    rule("change_extrusion_role_gcode", &[""], "", "The profile's G-code between kinds of lines is left out"),
    rule("filament_change_extrusion_role_gcode", &[""], "", "The profile's G-code between kinds of lines is left out"),
    rule("process_change_extrusion_role_gcode", &[""], "", "The profile's G-code between kinds of lines is left out"),
    rule("slicing_pipeline_plugin", &[""], "", "Plugins are not run"),
    rule("imex_parallel_mode", &["primary", ""], "primary", "Only one thing is printed at a time, not copies side by side"),
    rule("bed_exclude_volumes", &[""], "", ROOM),
    rule("extruder_bed_exclude_volumes", &[""], "", ROOM),
    rule("exclude_object", &["0"], "0", ""),
    rule("gcode_label_objects", &["0"], "0", ""),
    rule("extruder_offset", &["0x0"], "0x0", ""),
];

/// Only for prints with supports or a raft.
#[rustfmt::skip]
const SUPPORT_RULES: &[Rule] = &[
    rule("support_base_pattern", &["default", "rectilinear", "rectilinear-grid", "hollow", "lightning"], "rectilinear", STRAIGHT),
    rule("support_interface_pattern", &["auto", "rectilinear", "rectilinear_interlaced", "grid", "concentric"], "auto", STRAIGHT),
    rule("support_interface_loop_pattern", &["0"], "0", "Supports have no loops where they touch the model"),
    rule("support_ironing", &["0"], "0", "Supports are not ironed"),
    rule("support_filament", &["0"], "0", ""),
    rule("support_interface_filament", &["0"], "0", ""),
];

/// Styles of trees mean nothing for supports that stand straight up, and the other way round.
const STRAIGHT_RULES: &[Rule] = &[rule("support_style", &["default", "grid", "snug"], "default", "")];

/// Only slim, strong and hybrid trees could have it. OrcaSlicer itself draws straight lines in all others.
const DROPPED_TREE_RULES: &[Rule] =
    &[rule("support_base_pattern", &["default", "rectilinear", "rectilinear-grid", "hollow"], "rectilinear", STRAIGHT)];

impl Settings {
    /// Changes what this slicer does not do to what it does, and says in plain words what that means for the print.
    pub fn keep_to_supported(&mut self) -> Vec<&'static str> {
        let mut meanings = Vec::new();
        let has_arachne_walls = self.choice("wall_generator") == "arachne";

        let has_dropped_trees = matches!(self.choice("support_style"), "tree_slim" | "tree_strong" | "tree_hybrid");

        let (of_supports, of_kind) = match (self.has_supports_or_raft(), self.has_trees()) {
            (false, _) => (&[][..], &[][..]),
            (true, false) => (SUPPORT_RULES, STRAIGHT_RULES),
            (true, true) if has_dropped_trees => (SUPPORT_RULES, DROPPED_TREE_RULES),
            (true, true) => (SUPPORT_RULES, &[][..]),
        };

        for Rule { key, supported, instead, meaning } in RULES.iter().chain(of_supports).chain(of_kind) {
            let Some(definition) = definition(key) else { continue };
            let Some(value) = self.get(key) else { continue };

            // Some are a list, with one for each extruder.
            if value.items().iter().all(|item| supported.contains(&&item.to_text(definition)[..])) {
                continue;
            }

            let count = value.items().len();
            let Some(mut value) = Value::parse(instead, definition) else { continue };
            value.resize(count, &definition.usual);

            self.put(definition, value);

            // Arachne's walls are as wide as what they are in.
            let is_said = !meaning.is_empty() && !(*meaning == THIN && has_arachne_walls);

            if is_said && !meanings.contains(meaning) {
                meanings.push(*meaning);
            }
        }

        meanings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_rule_is_about_a_setting_and_ends_with_something_supported() {
        for Rule { key, supported, instead, .. } in
            [RULES, SUPPORT_RULES, STRAIGHT_RULES, DROPPED_TREE_RULES].into_iter().flatten()
        {
            let definition = definition(key).unwrap_or_else(|| panic!("there is no {key}"));
            let value = Value::parse(instead, definition).unwrap();

            assert!(supported.contains(instead), "{key}");

            for item in value.items() {
                assert_eq!(item.to_text(definition), *instead, "{key}");
            }
        }
    }

    #[test]
    fn says_what_changes_once() {
        let mut settings = Settings::default();

        for (key, text) in [
            ("spiral_mode", "1"),
            ("xy_hole_compensation", "0.1"),
            ("xy_contour_compensation", "0.1"),
            ("z_hop_types", "Auto Lift,Spiral Lift"),
            ("enable_extra_bridge_layer", "apply_to_all"),
            ("sparse_infill_pattern", "gyroid"),
        ] {
            settings.set(key, text).unwrap();
        }

        let meanings = settings.keep_to_supported();

        assert_eq!(meanings.len(), 4, "{meanings:?}");
        assert_eq!(settings.choice("enable_extra_bridge_layer"), "external_bridge_only");
        assert_eq!(settings.choice("sparse_infill_pattern"), "crosshatch");
        assert_eq!(settings.get("z_hop_types").unwrap().items().len(), 2);
        assert!(settings.keep_to_supported().is_empty());
    }

    #[test]
    fn supports_that_stand_straight_up_have_no_style_of_trees() {
        let kept = |is_enabled, kind, style| {
            let mut settings = Settings::default();

            for (key, text) in [("enable_support", is_enabled), ("support_type", kind), ("support_style", style)] {
                settings.set(key, text).unwrap();
            }

            let meanings = settings.keep_to_supported();

            assert_eq!(settings.choice("support_type"), kind);

            (settings.choice("support_style").to_owned(), meanings)
        };

        assert_eq!(kept("0", "tree(auto)", "tree_slim"), ("tree_slim".into(), vec![]));
        assert_eq!(kept("1", "tree(auto)", "tree_slim"), ("tree_slim".into(), vec![]));
        assert_eq!(kept("1", "tree(manual)", "tree_hybrid"), ("tree_hybrid".into(), vec![]));
        assert_eq!(kept("1", "tree(auto)", "default"), ("default".into(), vec![]));
        assert_eq!(kept("1", "tree(auto)", "organic"), ("organic".into(), vec![]));
        assert_eq!(kept("1", "normal(auto)", "organic"), ("default".into(), vec![]));
        assert_eq!(kept("1", "normal(auto)", "tree_slim"), ("default".into(), vec![]));
    }

    #[test]
    fn slim_trees_are_not_filled_with_lightning() {
        let kept = |style| {
            let mut settings = Settings::default();

            for (key, text) in [
                ("enable_support", "1"),
                ("support_type", "tree(auto)"),
                ("support_style", style),
                ("support_base_pattern", "lightning"),
            ] {
                settings.set(key, text).unwrap();
            }

            let meanings = settings.keep_to_supported();

            (settings.choice("support_base_pattern").to_owned(), meanings)
        };

        assert_eq!(kept("tree_slim"), ("rectilinear".into(), vec![STRAIGHT]));
        assert_eq!(kept("organic"), ("lightning".into(), vec![]));
    }

    #[test]
    fn only_classic_walls_leave_thin_parts_out() {
        let meanings = |generator| {
            let mut settings = Settings::default();

            for (key, text) in [("wall_generator", generator), ("detect_thin_wall", "1")] {
                settings.set(key, text).unwrap();
            }

            settings.keep_to_supported()
        };

        assert_eq!(meanings("classic"), [THIN]);
        assert!(meanings("arachne").is_empty());
    }
}
