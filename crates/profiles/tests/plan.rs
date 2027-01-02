// SPDX-License-Identifier: AGPL-3.0-only

//! From the files of a brand to what a print needs.

use crabslicer_gcode::{BrimKind, Ear, Flavor, Solid};
use crabslicer_geometry::{Point, Polygon, Region};
use crabslicer_profiles::{Brand, LocalTime, Plan, PlateName, Settings};
use crabslicer_slicing::ExpansionDirection;
use crabslicer_slicing::LayerHeights;
use crabslicer_supports::{PrintedSupport, ShapeStyle, SupportLine, SupportPart, SupportPiece, TreeKind};
use crabslicer_toolpaths::Flow;

fn example() -> Brand {
    Brand::read_packed("Example", None, include_bytes!("../../../tests/data/profiles.json")).unwrap()
}

fn settings(process: &str) -> Settings {
    let brand = example();
    let printer = &brand.printers[0];
    let process = brand.processes_for(printer).find(|preset| preset.short_name() == process).unwrap();
    let filament = brand.filaments_for(printer, None).next().unwrap();

    Settings::combine(printer, process, filament)
}

fn plan() -> Plan {
    Plan::from_settings(settings("0.20mm Standard")).unwrap()
}

/// `count` layers of a square of this many millimetres around the origin.
fn blocks(size: f64, count: usize) -> Vec<Vec<Region>> {
    let half = (size * 500_000.0) as i64;
    let corners = [(-half, -half), (half, -half), (half, half), (-half, half)];
    let outline = Polygon::new(corners.map(|(x, y)| Point::new(x, y)).to_vec());

    vec![vec![Region { outline, holes: Vec::new() }]; count]
}

fn heights(layers: &[Vec<Region>]) -> LayerHeights {
    LayerHeights::even(0.25, 0.2, layers.len())
}

fn alone<'a>(layers: &'a [Vec<Region>], heights: &'a LayerHeights) -> Solid<'a> {
    Solid {
        layers,
        heights,
        model_height: heights.tops().last().copied().unwrap_or(0.0),
        has_lines_on_bed: true,
        copies: &[Point { x: 0, y: 0 }],
        supports: &[],
        ears: &[],
        seams: None,
        surface: None,
        own: None,
    }
}

#[test]
fn a_brand_has_what_can_be_chosen() {
    let brand = example();

    // Not what others only go on from.
    assert_eq!(brand.printers.iter().map(|preset| &preset.name[..]).collect::<Vec<_>>(), ["Example 0.4 nozzle"]);
    assert_eq!(brand.printers[0].settings.choice("gcode_flavor"), "klipper");
    assert_eq!(brand.processes_for(&brand.printers[0]).count(), 2);
    assert_eq!(brand.filaments_for(&brand.printers[0], None).count(), 1);
}

#[test]
fn a_plan_has_the_settings_of_all_three() {
    let plan = plan();
    let bed_middle = Point::new(110_000_000, 100_000_000);

    assert_eq!(plan.gcode.flavor, Flavor::Klipper);
    assert_eq!((plan.infill.first_layer_height, plan.infill.layer_height), (0.25, 0.2));
    assert_eq!((plan.gcode.temperatures.first_layer_nozzle, plan.gcode.temperatures.nozzle), (220, 215));
    assert_eq!((plan.gcode.temperatures.first_layer_bed, plan.gcode.temperatures.bed), (60, 55));
    assert_eq!(plan.gcode.filament.pressure_advance, Some(0.04));
    assert_eq!(plan.gcode.speeds.outer_wall, 120.0);
    assert_eq!(plan.gcode.position, bed_middle);
}

#[test]
fn says_what_it_does_not_do() {
    let plan = with_settings(&[("support_base_pattern", "honeycomb")]);

    assert!(plan.changes.iter().any(|change| change.contains("straight lines")));
    assert_eq!(plan.settings.choice("support_base_pattern"), "rectilinear");
    // Arachne's walls are what is usual.
    assert!(plan.walls.variable_width.is_some());
    assert!(!plan.changes.iter().any(|change| change.contains("Arachne")));
}

#[test]
fn supports_are_made_where_the_profile_asks_for_them() {
    let standard = plan();
    let fine = Plan::from_settings(settings("0.12mm Fine")).unwrap();
    let enforced = with_settings(&[("enable_support", "0"), ("enforce_support_layers", "5")]);

    assert!(standard.settings.is("enable_support") && standard.supports.is_some());
    assert!(!standard.changes.iter().any(|change| change.contains("upports")));
    assert!(fine.supports.is_none());
    assert!(enforced.supports.is_some());
}

#[test]
fn a_raft_lifts_the_model_with_and_without_supports() {
    let raft = ("raft_layers", "3");

    for (is_enabled, is_alone) in [("0", true), ("1", false)] {
        let plan = with_settings(&[raft, ("enable_support", is_enabled), ("brim_type", "outer_only")]);
        let supports = plan.supports.unwrap();
        let heights = plan.layer_heights(10.0);

        assert_eq!(supports.raft.map(|raft| (raft.layers, raft.is_alone)), Some((3, is_alone)));
        assert_eq!((plan.infill.raft_layers, plan.walls.raft_layers), (3, 3));
        assert_eq!(heights.bottom(0), supports.model_bottom());

        // What is not on the bed needs no other first layer, and no brim.
        assert!((heights.height(0) - 0.2).abs() < 1e-9);
        assert!(!plan.gcode.brim.is_wanted(&[]));
        assert!(!plan.changes.iter().any(|change| change.contains("raft")));
    }

    assert_eq!(with_settings(&[("enable_support", "0")]).layer_heights(10.0).bottom(0), 0.0);
}

#[test]
fn trees_are_made_where_the_profile_asks_for_them() {
    let trees = [("enable_support", "1"), ("support_type", "tree(auto)"), ("support_base_pattern", "default")];
    let tree = |plan: &Plan| plan.supports.unwrap().tree;
    let hollow = with_settings(&trees);
    let filled = with_settings(&[&trees[..], &[("support_base_pattern", "rectilinear")]].concat());
    let straight = with_settings(&[&trees[..], &[("support_type", "normal(auto)")]].concat());

    assert!(tree(&hollow).is_some_and(|tree| !tree.is_filled) && hollow.gcode.has_tree_supports);
    assert!(tree(&filled).is_some_and(|tree| tree.is_filled));
    assert!(tree(&straight).is_none() && !straight.gcode.has_tree_supports);
}

/// Otherwise, the lines of their interfaces would be turned as those of snug supports are.
#[test]
fn trees_are_never_snug() {
    let style = |kind| {
        let changes = [("enable_support", "1"), ("support_type", kind), ("support_style", "snug")];

        with_settings(&changes).supports.unwrap().style
    };

    assert_eq!(style("normal(auto)"), ShapeStyle::Snug);
    assert_eq!(style("tree(auto)"), ShapeStyle::Grid);
}

#[test]
fn each_style_of_trees_has_its_own_branches() {
    let tree = |more: &[(&str, &str)]| {
        let trees = [
            ("enable_support", "1"),
            ("support_type", "tree(auto)"),
            ("tree_support_branch_diameter", "5"),
            ("tree_support_branch_diameter_organic", "3"),
            ("support_line_width", "0.5"),
        ];

        with_settings(&[&trees[..], more].concat()).supports.unwrap().tree.unwrap()
    };

    let styles = ["default", "tree_slim", "tree_strong", "tree_hybrid"].map(|style| {
        let tree = tree(&[("support_style", style)]);

        (tree.kind, tree.branch_diameter)
    });

    assert_eq!(styles[0], (TreeKind::Organic, 3.0));
    assert_eq!(styles[1..], [(TreeKind::Slim, 5.0), (TreeKind::Strong, 5.0), (TreeKind::Hybrid, 5.0)]);

    let slim = ("support_style", "tree_slim");
    let told = tree(&[slim, ("tree_support_auto_brim", "0"), ("tree_support_brim_width", "4")]);

    assert_eq!(tree(&[slim, ("tree_support_auto_brim", "1")]).brim_width, None);
    assert_eq!(told.brim_width, Some(4.0));
    assert_eq!((told.line_width, told.extra_wall_step), (0.5, 0.25));

    // The nozzle is not rounded to single precision for these, as it is for other lines.
    assert_eq!(
        tree(&[slim, ("nozzle_diameter", "0.4"), ("support_line_width", "120%")]).line_width,
        0.4 * 120.0 / 100.0
    );
}

#[test]
fn branches_have_to_be_as_thick_as_a_line() {
    let key = |more: (&str, &str)| {
        let mut settings = settings("0.20mm Standard");

        for (key, text) in [("enable_support", "1"), ("support_type", "tree(auto)"), more] {
            settings.set(key, text).unwrap();
        }

        Plan::from_settings(settings).map(|_| ()).map_err(|error| error.place)
    };

    assert_eq!(key(("tree_support_tip_diameter", "0.8")), Ok(()));
    assert_eq!(key(("tree_support_tip_diameter", "0.1")), Err("tree_support_tip_diameter".into()));

    for thin in ["0.5", "0.79"] {
        let key = key(("tree_support_branch_diameter_organic", thin));

        assert_eq!(key, Err("tree_support_branch_diameter_organic".into()), "{thin}");
    }
}

#[test]
fn an_object_sees_the_bed_from_its_own_place() {
    let plan =
        with_settings(&[("printable_area", "0x0,200x0,200x100,0x100"), ("bed_exclude_area", "0x0,20x0,20x100,0x100")]);

    let corners = |copies: &[Point]| {
        let mut corners: Vec<[i64; 2]> =
            plan.bed_around(copies).iter().map(|corner| [corner.x, corner.y].map(|at| at / 1_000_000)).collect();

        corners.sort();

        corners
    };

    assert_eq!(corners(&[]), [[-80, -50], [-80, 50], [100, -50], [100, 50]]);

    // A frame around the bed is one outline, which touches itself.
    let framed = with_settings(&[
        ("printable_area", "0x0,200x0,200x100,0x100"),
        ("bed_exclude_area", "0x0,200x0,200x100,0x100,0x0,2x2,2x98,198x98,198x2,2x2"),
    ]);

    let bed = framed.bed_around(&[]);

    assert_eq!(bed.len(), 4);
    assert!(bed.iter().all(|corner| corner.x.abs() == 98_000_000 && corner.y.abs() == 48_000_000), "{bed:?}");

    // The first copy counts.
    let copies = [Point::new(10_000_000, 5_000_000), Point::new(-10_000_000, 0)];

    assert_eq!(corners(&copies), [[-90, -55], [-90, 45], [90, -55], [90, 45]]);
}

#[test]
fn supports_have_to_be_on_the_bed_too() {
    let plan = plan();
    let layers = blocks(20.0, 1);
    let heights = heights(&layers);

    let check = |x: i64| {
        let path = [0, 10].map(|y| Point::new(x * 1_000_000, y * 1_000_000)).to_vec();
        let piece = SupportPiece { path, flow: Flow::new(0.4, 0.2).unwrap() };
        let line = SupportLine { is_dense: false, is_loop: false, pieces: vec![piece] };
        let parts = vec![SupportPart { lines: vec![line], is_reversible: true, keeps_order: false }];
        let supports = [PrintedSupport { top: 0.25, height: 0.25, parts, areas: Vec::new(), outline: None }];
        let solid = Solid { supports: &supports, ..alone(&layers, &heights) };
        let facts = plan.facts("block", LocalTime::default(), &[alone(&layers, &heights)]).unwrap();

        plan.check_place(&facts, &[solid]).map_err(|error| error.place)
    };

    assert_eq!(check(100), Ok(()));
    assert_eq!(check(120).unwrap_err(), "printable_area");
}

#[test]
fn layers_are_cut_in_their_middles() {
    let middles: Vec<f32> = plan().layer_heights(1.0).middles();

    assert_eq!(middles.len(), 5);

    assert!(
        middles.iter().zip([0.125, 0.35, 0.55, 0.75, 0.95]).all(|(middle, expected)| (middle - expected).abs() < 1e-6)
    );

    // Something flat still has a layer.
    assert_eq!(plan().layer_heights(0.01).count(), 1);
}

#[test]
fn fills_in_the_printers_own_commands() {
    let plan = plan();
    let layers = blocks(20.0, 3);
    let facts = plan.facts("block", LocalTime::default(), &[alone(&layers, &heights(&layers))]).unwrap();
    let custom = plan.custom_gcode(&facts).unwrap();

    assert!(custom.start.starts_with("G28\nM190 S60\nM109 S220\n; "));
    assert_eq!(custom.after_layer, ["; layer 0 at 0.25", "; layer 1 at 0.45", "; layer 2 at 0.65"]);
    assert_eq!(custom.before_layer, ["G92 E0"; 3]);
    assert!(custom.timelapse.is_empty());
    assert_eq!(custom.end, "; 0.65 mm high\nTURN_OFF_HEATERS");
    assert!((facts.first_layer_area - 400.0).abs() < 1e-6);
}

#[test]
fn commands_know_their_plate() {
    let layers = blocks(20.0, 3);

    let start = |plan: Plan| {
        let facts = plan.facts("block", LocalTime::default(), &[alone(&layers, &heights(&layers))]).unwrap();

        plan.custom_gcode(&facts).unwrap().start.lines().last().unwrap_or_default().to_owned()
    };

    let commands = "; plate [plate_number] {if plate_name =~/.*Copy.*/}twice{else}once{endif} [plate_name]";
    let plan = with_settings(&[("machine_start_gcode", commands)]);
    let other = PlateName { index: 11, name: "Copy of it".into() };

    assert_eq!(start(plan.clone()), "; plate 01 once ");
    assert_eq!(start(plan.on_plate(other)), "; plate 12 twice Copy of it");
}

#[test]
fn a_print_has_to_fit_the_printer() {
    let check = |plan: &Plan, size: f64, count: usize| {
        let layers = blocks(size, count);
        let facts = plan.facts("block", LocalTime::default(), &[alone(&layers, &heights(&layers))]).unwrap();

        plan.check_place(&facts, &[alone(&layers, &heights(&layers))]).map_err(|error| error.place)
    };

    let mut plan = plan();

    assert_eq!(check(&plan, 190.0, 1), Ok(()));
    // It fits, but not its skirt.
    assert_eq!(check(&plan, 198.0, 1).unwrap_err(), "printable_area");
    // 180 mm is the most.
    assert_eq!(check(&plan, 20.0, 899), Ok(()));
    assert_eq!(check(&plan, 20.0, 901).unwrap_err(), "printable_height");

    plan.settings.set("bed_exclude_area", "0x0,30x0,30x30,0x30").unwrap();

    assert_eq!(check(&plan, 100.0, 1), Ok(()));
    assert_eq!(check(&plan, 180.0, 1).unwrap_err(), "bed_exclude_area");
}

fn with_settings(changes: &[(&str, &str)]) -> Plan {
    let mut settings = settings("0.20mm Standard");

    for (key, text) in changes {
        settings.set(key, text).unwrap();
    }

    Plan::from_settings(settings).unwrap()
}

#[test]
fn a_brim_is_what_the_profile_asks_for() {
    let brim = |kind, width| with_settings(&[("brim_type", kind), ("brim_width", width)]).gcode.brim;
    let kind = |kind, width| brim(kind, width).kind;

    assert!(brim("outer_only", "5").is_wanted(&[]));
    assert!(!brim("outer_only", "0").is_wanted(&[]));
    assert!(!brim("no_brim", "5").is_wanted(&[]));

    assert_eq!(kind("no_brim", "5"), BrimKind::None);
    assert_eq!(kind("outer_only", "5"), BrimKind::Outside);
    assert_eq!(kind("leading_edge_only", "5"), BrimKind::Outside);
    assert_eq!(kind("inner_only", "5"), BrimKind::Inside);
    assert_eq!(kind("outer_and_inner", "5"), BrimKind::Both);
    assert!(matches!(kind("brim_ears", "5"), BrimKind::Ears(ears) if ears.widest_corner == 125.0));
    assert!(matches!(kind("auto_brim", "0"), BrimKind::Auto(_)));

    // Ears that are painted have a width of their own.
    let painted = with_settings(&[("brim_type", "painted"), ("brim_width", "0"), ("enable_support", "1")]);

    assert_eq!(painted.gcode.brim.kind, BrimKind::Painted { is_only_outside: false });

    let has_brim = |ears: &[Ear]| painted.supports_beside(ears).unwrap().brim.is_some();

    assert!(!has_brim(&[]));
    assert!(has_brim(&[Ear { at: [0.0; 2], radius: 5.0 }]));
}

#[test]
fn an_automatic_brim_knows_the_filament_and_the_speed() {
    let auto = |filament| {
        let changes = [("brim_type", "auto_brim"), ("filament_type", filament), ("sparse_infill_speed", "432")];

        match with_settings(&changes).gcode.brim.kind {
            BrimKind::Auto(auto) => (auto.adhesion, auto.thermal_length, auto.speed),
            other => panic!("{other:?}"),
        }
    };

    assert_eq!(auto("PLA"), (1.0, 200.0, 432.0));
    assert_eq!(auto("PETG"), (2.0, 100.0, 432.0));
    assert_eq!(auto("TPU"), (0.5, 1000.0, 432.0));
    assert_eq!(auto("something new"), (1.0, 200.0, 432.0));
}

#[test]
fn an_object_has_settings_of_its_own() {
    let plan = with_settings(&[("brim_type", "auto_brim"), ("wall_loops", "2"), ("travel_speed", "300")]);

    // A print has only one speed of travel, and one first layer.
    let own = [
        ("wall_loops", "5"),
        ("layer_height", "0.1"),
        ("raft_layers", "2"),
        ("travel_speed", "50"),
        ("initial_layer_print_height", "0.33"),
    ];

    let of_object = plan.for_object(own).unwrap();

    assert_eq!((of_object.walls.walls, of_object.infill.raft_layers), (5, 2));
    assert_eq!(of_object.infill.layer_height, 0.1);
    assert_eq!(of_object.infill.first_layer_height, plan.infill.first_layer_height);
    assert_eq!(of_object.gcode.speeds.travel, 300.0);
    assert!(plan.gcode.brim.is_wanted(&[]) && !of_object.gcode.brim.is_wanted(&[]));
    assert_eq!(plan.for_object([]).unwrap().walls.walls, 2);
    assert_eq!(plan.for_object([("wall_loops", "many")]).unwrap_err().place, "wall_loops");
}

#[test]
fn a_print_knows_the_widest_nozzle_of_the_printer() {
    let plan = with_settings(&[("nozzle_diameter", "0.4,0.6")]);

    assert_eq!((plan.infill.nozzle_diameter, plan.gcode.widest_nozzle), (0.4, 0.6));
}

#[test]
fn a_part_can_have_settings_of_its_own() {
    let plan = plan();

    // The layers are those of the object.
    let more = plan.for_part([("wall_loops", "5"), ("layer_height", "0.1"), ("raft_layers", "2")]).unwrap();
    let dense = plan.for_part([("sparse_infill_density", "80%")]).unwrap();

    assert_eq!((more.walls.walls, more.infill.raft_layers), (5, plan.infill.raft_layers));
    assert_eq!(more.infill.layer_height, plan.infill.layer_height);
    assert_eq!(more.gcode.brim, plan.gcode.brim);
    assert_eq!(plan.for_part([("wall_loops", "many")]).unwrap_err().place, "wall_loops");

    // Infill does not change the walls.
    let plans = [plan.clone(), more, dense, plan];

    assert_eq!(Plan::wall_groups(&plans), [0, 1, 0, 0]);
    assert_eq!(Plan::numbers(&plans), [0, 1, 2, 0]);
}

/// As OrcaSlicer's findMaxSpeed() has it.
#[test]
fn an_automatic_brim_knows_the_speed_of_its_object() {
    let usual = [
        ("brim_type", "auto_brim"),
        ("inner_wall_speed", "100"),
        ("outer_wall_speed", "50"),
        ("sparse_infill_speed", "90"),
        ("internal_solid_infill_speed", "90"),
        ("top_surface_speed", "90"),
        ("support_speed", "90"),
        ("small_perimeter_speed", "500"),
    ];

    let plan = with_settings(&usual);

    let speed =
        |own: &[(&'static str, &'static str)]| match plan.for_object(own.iter().copied()).unwrap().gcode.brim.kind {
            BrimKind::Auto(auto) => auto.speed,
            other => panic!("{other:?}"),
        };

    assert_eq!(speed(&[]), 100.0);
    assert_eq!(speed(&[("support_speed", "120")]), 120.0);
    assert_eq!(speed(&[("inner_wall_speed", "10")]), 90.0);

    // Outer walls become as much faster, and a share for small ones is of that.
    assert_eq!(speed(&[("inner_wall_speed", "200"), ("small_perimeter_speed", "300%")]), 300.0);
}

/// From test_perimeters.cpp. What it does to the walls is in the tests of those.
#[test]
fn a_brim_against_the_outer_walls_has_them_printed_first() {
    for (kind, width, expected) in [
        ("no_brim", "5", false),
        ("inner_only", "5", false),
        ("auto_brim", "5", false),
        ("outer_only", "0", false),
        ("outer_only", "5", true),
        ("outer_and_inner", "5", true),
        ("leading_edge_only", "5", true),
    ] {
        let plan = with_settings(&[("brim_type", kind), ("brim_width", width)]);

        assert_eq!(plan.walls.starts_outside_on_first_layer, expected, "{kind} {width}");
    }
}

#[test]
fn a_brim_is_cut_off_at_the_edge_of_the_bed() {
    let check = |size: f64, changes: &[(&str, &str)]| {
        let brim = [("brim_type", "outer_only"), ("brim_width", "8"), ("skirt_loops", "0")];
        let plan = with_settings(&[&brim[..], changes].concat());
        let layers = blocks(size, 1);
        let heights = heights(&layers);
        let solids = [alone(&layers, &heights)];
        let facts = plan.facts("block", LocalTime::default(), &solids).unwrap();
        let least = facts.first_layer_outline.iter().map(|corner| corner[1]).fold(f64::MAX, f64::min);

        (plan.check_place(&facts, &solids).map_err(|error| error.place), least)
    };

    let (result, least) = check(100.0, &[]);

    assert_eq!(result, Ok(()));
    assert!((42.0..43.0).contains(&least), "{least}");

    let (result, least) = check(194.0, &[]);

    assert_eq!(result, Ok(()));
    assert!(least.abs() < 1e-4, "{least}");

    // Beside a part of the bed that the printer needs for itself.
    assert_eq!(check(180.0, &[("bed_exclude_area", "0x0,220x0,220x8,0x8")]).0, Ok(()));

    // The skirt goes around the brim, and is not cut off.
    assert_eq!(check(180.0, &[("skirt_loops", "1")]).0.unwrap_err(), "printable_area");
}

#[test]
fn refuses_what_it_cannot_make() {
    let refused = |key: &str, value: &str| {
        let mut settings = settings("0.20mm Standard");
        settings.set(key, value).unwrap();

        Plan::from_settings(settings).unwrap_err().place
    };

    assert_eq!(refused("layer_height", "0.5"), "layer_height");
    assert_eq!(refused("gcode_flavor", "mach3"), "gcode_flavor");
    assert_eq!(refused("printer_model", "Bambu Lab X1 Carbon"), "printer_model");
}

#[test]
fn knows_all_models_of_a_print() {
    let plan = plan();
    let (high, low) = (blocks(20.0, 30), blocks(10.0, 3));
    let at = |x: i64| Point::new(x * 1_000_000, 0);
    let (two, one) = ([at(-40), at(20)], [at(50)]);
    let (of_high, of_low) = (heights(&high), heights(&low));

    let solids = [
        Solid {
            layers: &high,
            heights: &of_high,
            model_height: of_high.top(of_high.count() - 1),
            has_lines_on_bed: true,
            copies: &two,
            supports: &[],
            ears: &[],
            seams: None,
            surface: None,
            own: None,
        },
        Solid {
            layers: &low,
            heights: &of_low,
            model_height: of_low.top(of_low.count() - 1),
            has_lines_on_bed: true,
            copies: &one,
            supports: &[],
            ears: &[],
            seams: None,
            surface: None,
            own: None,
        },
    ];

    let facts = plan.facts("block", LocalTime::default(), &solids).unwrap();

    assert_eq!((facts.count, facts.layer_count()), (3, 30));
    assert!((facts.first_layer_area - 900.0).abs() < 1e-6);
    // From -50 to 55, on a bed with its middle at 110 and 100.
    assert!((facts.center[0] - 112.5).abs() < 1e-9 && (facts.center[1] - 100.0).abs() < 1e-9);
    assert_eq!(plan.check_place(&facts, &solids), Ok(()));

    // One copy beside the bed is too much.
    let beside = [Solid {
        layers: &high,
        heights: &of_high,
        model_height: of_high.top(of_high.count() - 1),
        has_lines_on_bed: true,
        copies: &[at(0), at(105)],
        supports: &[],
        ears: &[],
        seams: None,
        surface: None,
        own: None,
    }];
    let facts = plan.facts("block", LocalTime::default(), &beside).unwrap();

    assert_eq!(plan.check_place(&facts, &beside).unwrap_err().place, "printable_area");
}

#[test]
fn reads_the_settings_that_are_new() {
    let with = |changes: &[(&str, &str)]| {
        let mut settings = settings("0.20mm Standard");
        changes.iter().for_each(|(key, value)| settings.set(key, value).unwrap());

        Plan::from_settings(settings).unwrap()
    };

    let (usual, own) = (
        plan(),
        with(&[
            ("initial_layer_fan_speed", "20"),
            ("high_precision_gcode", "1"),
            ("retract_after_wipe", "30%"),
            ("top_surface_expansion", "2"),
            ("top_surface_expansion_margin", "0.5"),
            ("top_surface_expansion_direction", "inward"),
        ]),
    );

    assert_eq!((usual.gcode.cooling.first_layer_fan, own.gcode.cooling.first_layer_fan), (None, Some(20)));
    assert_eq!((usual.gcode.is_precise, own.gcode.is_precise), (false, true));
    assert_eq!((usual.gcode.retraction.after_wipe, own.gcode.retraction.after_wipe), (0.0, 30.0));
    assert!(usual.surfaces.top_expansion.is_none() && !usual.walls.has_expanded_top);

    let expansion = own.surfaces.top_expansion.unwrap();

    assert_eq!((expansion.distance, expansion.margin), (2.0, 0.5));
    assert_eq!(expansion.direction, ExpansionDirection::Inward);
    assert!(own.walls.has_expanded_top);

    // What the filament asks for goes first.
    let brand = example();
    let printer = &brand.printers[0];
    let mut filament = brand.filaments_for(printer, None).next().unwrap().clone();
    filament.settings.set("filament_retract_after_wipe", "40%").unwrap();
    let combined = Settings::combine(printer, brand.processes_for(printer).next().unwrap(), &filament);

    assert_eq!(Plan::from_settings(combined).unwrap().gcode.retraction.after_wipe, 40.0);
}

/// From OrcaSlicer's tests/fff_print/test_perimeters.cpp.
#[test]
fn tops_and_bottoms_change_walls_only_where_they_are() {
    let with = |changes: &[(&str, &str)]| {
        let mut settings = settings("0.20mm Standard");
        let usual = [("only_one_wall_top", "1"), ("only_one_wall_first_layer", "1"), ("top_surface_expansion", "2")];
        usual.iter().chain(changes).for_each(|(key, value)| settings.set(key, value).unwrap());

        Plan::from_settings(settings).unwrap()
    };

    let asks = |plan: Plan| {
        (plan.surfaces.top_expansion.is_some(), plan.walls.has_expanded_top, plan.walls.one_wall_on_top.is_some())
    };

    assert_eq!(asks(with(&[])), (true, true, true));
    assert_eq!(asks(with(&[("top_shell_layers", "0")])), (false, false, false));
    // Infill that is not printed cannot take the place of walls.
    assert_eq!(asks(with(&[("top_surface_density", "0%")])), (false, false, true));

    assert!(with(&[]).walls.has_one_wall_on_first_layer);
    assert!(!with(&[("bottom_shell_layers", "0")]).walls.has_one_wall_on_first_layer);
}

/// From OrcaSlicer's tests/fff_print/test_gcodewriter.cpp.
#[test]
fn accelerations_are_percentages_of_the_right_ones() {
    let mut settings = settings("0.20mm Standard");

    for (key, value) in [
        ("default_acceleration", "4000"),
        ("initial_layer_acceleration", "0"),
        ("outer_wall_acceleration", "3000"),
        ("bridge_acceleration", "50%"),
        ("sparse_infill_acceleration", "25%"),
        ("internal_solid_infill_acceleration", "60%"),
    ] {
        settings.set(key, value).unwrap();
    }

    let accelerations = Plan::from_settings(settings).unwrap().gcode.accelerations;

    assert_eq!((accelerations.bridge, accelerations.sparse, accelerations.solid), (1500.0, 1000.0, 2400.0));
}

#[test]
fn a_preset_takes_what_the_ones_it_includes_say() {
    let file = |name: &str, more: &str| format!(r#"{{"type": "machine", "name": "{name}", {more}}}"#);

    let read = |path: &str| {
        let listed = |name: &str| format!(r#"{{"name": "{name}", "sub_path": "{name}.json"}}"#);

        let text = match path {
            "Brand.json" => {
                let list = ["base", "first", "second", "Printer"].map(listed).join(",");
                let models = listed("Model");

                format!(r#"{{"name": "Brand", "machine_model_list": [{models}], "machine_list": [{list}]}}"#)
            }
            "Brand/Model.json" => r#"{"type": "machine_model", "name": "Model", "nozzle_diameter": "0.4"}"#.to_owned(),
            "Brand/base.json" => file(
                "base",
                r#""instantiation": "false", "nozzle_diameter": ["0.4"], "printable_height": "100",
                   "machine_start_gcode": "base", "layer_change_gcode": "base", "machine_end_gcode": "base""#,
            ),
            "Brand/first.json" => {
                file("first", r#""instantiation": "false", "machine_start_gcode": "1", "machine_end_gcode": "1""#)
            }
            "Brand/second.json" => {
                file("second", r#""instantiation": "false", "machine_end_gcode": "2", "printable_height": "150""#)
            }
            "Brand/Printer.json" => file(
                "Printer",
                r#""instantiation": "true", "inherits": "base", "include": ["first", "second"], "printable_height": "200",
                   "printer_model": "Model", "printer_variant": "0.4""#,
            ),
            _ => return None,
        };

        // Some files start with a mark of how their letters are written.
        Some(format!("\u{feff}{text}").into_bytes())
    };

    let brand = Brand::read("Brand", None, &mut |path| read(path)).unwrap();
    let [printer] = &brand.printers[..] else { panic!("{} printers", brand.printers.len()) };
    let text = |key: &str| printer.settings.text(key).to_owned();

    assert_eq!(text("layer_change_gcode"), "base");
    assert_eq!(text("machine_start_gcode"), "1");
    assert_eq!(text("machine_end_gcode"), "2");
    assert_eq!(printer.settings.number("printable_height", 0), 200.0);
}
