// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: MaterialType.cpp, Model.cpp (setPrintSpeedTable), PrintRegion.cpp (flow), LayerRegion.cpp (bridging_flow), Flow.cpp,
// GCodeWriter.cpp (apply_print_config), Slicing.cpp (min_layer_height_from_nozzle), GCode.cpp

//! From the settings of a profile to what each step of slicing wants to know.

use std::collections::BTreeMap;

use crabslicer_clipper::{FillRule, Operation, clip};
use crabslicer_gcode::{
    Accelerations, AutoBrim, Brim, BrimEars, BrimKind, Cooling, CustomGcode, Ear, Filament, Flavor, FlowRatios,
    GcodeParams, Jerks, LiftKind, MachineLimits, OtherFlowRatios, Retraction, SeamPosition, Skirt, Solid, SpeedShare,
    Speeds, Temperatures, measure_first_layer, plan_layers,
};
use crabslicer_geometry::{Bounds, Point, Polygon, Region, Scale};
use crabslicer_mesh::Transform;
use crabslicer_simulation::{FilamentChanger, FirmwareRetraction, Printer};
use crabslicer_slicing::{
    Arrangement, ExpansionDirection, ExpansionLines, LayerHeights, Part, RegionParams, SliceParams, SlicingMode,
    SurfaceParams, TopExpansion,
};
use crabslicer_supports::{
    BrimRoom, InterfacePattern, ModelLines, RaftParams, ShapeStyle, SupportParams, Threshold, TreeKind, TreeParams,
};
use crabslicer_toolpaths::{
    BridgeLines, Flow, Flows, InfillParams, Length, LineSpeeds, LineWidths, OverhangReversal, Pattern, ToolpathError,
    VariableWidth, WallDirection, WallParams, WallSequence,
};

use crate::combine::Values;
use crate::definitions::{Definition, definition};
use crate::placeholders::{Placeholders, Variable};
use crate::start::{LocalTime, PlateName, PrintFacts};
use crate::value::{Item, Settings, Value};
use crate::{Preset, ProfileError};

/// How to print a model with a printer, a process and a filament.
#[derive(Clone, Debug)]
pub struct Plan {
    /// Changed where this slicer does not do what the profile asks for.
    pub settings: Settings,

    /// What those changes mean for the print, in plain words.
    pub changes: Vec<&'static str>,

    /// The transform of the slices is that of the model, for the caller to set.
    pub regions: RegionParams,
    pub surfaces: SurfaceParams,
    pub walls: WallParams,
    pub infill: InfillParams,

    /// `None` prints the models without.
    pub supports: Option<SupportParams>,

    /// With the origin of the models in the middle of the bed.
    pub gcode: GcodeParams,

    /// The first one, unless the caller says otherwise.
    pub plate: PlateName,

    /// The outline of what of the bed can be printed on, as the printer counts.
    bed: Vec<Point>,
}

/// How fast an object with settings of its own is printed, as far as its automatic brim knows, in millimetres a second.
fn fastest_of_object(usual: &Settings, all: &Settings, is_own: &dyn Fn(&str) -> bool) -> f64 {
    /// Where nothing is said of any speed.
    const UNKNOWN: f64 = 250.0;

    let of = |key: &str| if is_own(key) { all.number(key, 0) } else { usual.number(key, 0) };
    let inner_wall = of("inner_wall_speed");

    // Another speed of inner walls changes that of outer ones too, unless they have their own.
    let outer_wall = if is_own("inner_wall_speed") && !is_own("outer_wall_speed") {
        usual.number("outer_wall_speed", 0) / usual.number("inner_wall_speed", 0) * inner_wall
    } else {
        of("outer_wall_speed")
    };

    let small = |key: &str, whole: f64| if is_own(key) { all.speed(key).of(whole) } else { 0.0 };

    let fastest = [
        inner_wall,
        outer_wall,
        of("sparse_infill_speed"),
        of("internal_solid_infill_speed"),
        of("top_surface_speed"),
        of("support_speed"),
        small("small_perimeter_speed", outer_wall),
        small("small_support_perimeter_speed", of("support_speed")),
    ]
    .into_iter()
    .fold(0.0, f64::max);

    if fastest > 0.0 { fastest } else { UNKNOWN }
}

/// Parts whose walls have the same of all these get them together. OrcaSlicer looks at no others, though some of those
/// make a difference to walls too.
const OF_WALLS: [&str; 34] = [
    "outer_wall_filament_id",
    "inner_wall_filament_id",
    "wall_loops",
    "wall_sequence",
    "is_infill_first",
    "inner_wall_speed",
    "outer_wall_speed",
    "small_perimeter_speed",
    "gap_infill_speed",
    "filter_out_gap_fill",
    "detect_overhang_wall",
    "unsupported_wall_last",
    "overhang_reverse",
    "overhang_reverse_threshold",
    "wall_direction",
    "inner_wall_line_width",
    "outer_wall_line_width",
    "detect_thin_wall",
    "infill_wall_overlap",
    "top_bottom_infill_wall_overlap",
    "only_one_wall_first_layer",
    "only_one_wall_top",
    "min_width_top_surface",
    "seam_slope_type",
    "seam_slope_conditional",
    "scarf_angle_threshold",
    "scarf_overhang_threshold",
    "scarf_joint_speed",
    "scarf_joint_flow_ratio",
    "seam_slope_start_height",
    "seam_slope_entire_loop",
    "seam_slope_min_length",
    "seam_slope_steps",
    "seam_slope_inner_walls",
];

/// What a line is for, which decides how wide it is.
#[derive(Clone, Copy)]
enum Line {
    Wall(&'static str),
    Top(&'static str),
}

impl Plan {
    pub fn new(printer: &Preset, process: &Preset, filament: &Preset) -> Result<Self, ProfileError> {
        Self::from_settings(Settings::combine(printer, process, filament))
    }

    pub fn from_settings(mut settings: Settings) -> Result<Self, ProfileError> {
        if settings.text("printer_model").starts_with("Bambu Lab") {
            let problem = "Bambu Lab printers take their own kind of file, which is not made here";

            return Err(ProfileError::new("printer_model", problem));
        }

        if settings.is("belt_printer") {
            let problem = "printers with a belt print at an angle, which is not done here";

            return Err(ProfileError::new("belt_printer", problem));
        }

        for key in ["initial_layer_print_height", "layer_height"] {
            if settings.number(key, 0) > settings.number("nozzle_diameter", 0) {
                return Err(ProfileError::new(key, "a layer cannot be higher than the nozzle is wide"));
            }
        }

        let changes = settings.keep_to_supported();
        let toolpaths = |error: ToolpathError| ProfileError::new("line_width", error.to_string());
        let infill = settings.infill()?;
        let walls = settings.walls(&infill).map_err(toolpaths)?;
        infill.check().map_err(toolpaths)?;
        let supports = settings.supports(&infill).map_err(toolpaths)?;

        if let Some(SupportParams { tree: Some(tree), flow, .. }) = &supports
            && tree.kind == TreeKind::Organic
        {
            check_branches(tree, flow.width().into())?;
        }

        let bed = settings.free_bed().map_err(toolpaths)?;

        Ok(Self {
            regions: settings.regions(),
            surfaces: settings.surfaces(&infill, &walls),
            supports,
            gcode: settings.gcode()?,
            walls,
            infill,
            changes,
            plate: PlateName::default(),
            bed,
            settings,
        })
    }

    /// For another plate of a project than the first.
    pub fn on_plate(self, plate: PlateName) -> Self {
        Self { plate, ..self }
    }

    /// For one object that is printed with others, but not with quite the same settings: those of `own`, each with its
    /// value after it. What a print only has once is left out of them.
    pub fn for_object<'a>(&self, own: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<Self, ProfileError> {
        let may_differ = |key: &str| definition(key).is_some_and(Definition::may_differ_per_object);
        let own: BTreeMap<&str, &str> = own.into_iter().filter(|(key, _)| may_differ(key)).collect();
        let mut settings = self.settings.clone();

        for (key, text) in &own {
            settings.set(key, text)?;
        }

        let mut plan = Self::from_settings(settings)?;

        if let BrimKind::Auto(auto) = &mut plan.gcode.brim.kind {
            auto.speed = fastest_of_object(&self.settings, &plan.settings, &|key| own.contains_key(key));
        }

        Ok(plan)
    }

    /// For a part of an object that has this plan, or for a modifier of a part that has it: with the settings of `own`,
    /// each with its value after it. What is the same in all of an object is left out of them.
    pub fn for_part<'a>(&self, own: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<Self, ProfileError> {
        let mut settings = self.settings.clone();

        for (key, text) in own {
            if definition(key).is_some_and(Definition::may_differ_per_part) {
                settings.set(key, text)?;
            }
        }

        let mut plan = Self::from_settings(settings)?;
        plan.gcode.brim = self.gcode.brim.clone();

        Ok(plan)
    }

    /// Sorts the parts of an object that has this plan by how they are printed. `own` gives the settings of a part by its
    /// index, as for [`Plan::for_part`].
    pub fn arrange(
        &self,
        parts: &[Part],
        own: impl Fn(usize) -> Vec<(String, String)>,
    ) -> Result<Arrangement<Self>, ProfileError> {
        let settings_of = |index: usize, parent: Option<&Self>| {
            let own = own(index);

            parent.unwrap_or(self).for_part(own.iter().map(|(key, text)| (key.as_str(), text.as_str())))
        };

        let mut arrangement = Arrangement::new(parts, settings_of, Self::prints_like)?;

        // What nobody has printed.
        if arrangement.settings.is_empty() {
            arrangement.settings.push(self.clone());
        }

        Ok(arrangement)
    }

    /// Whether two parts of an object are printed alike.
    pub fn prints_like(&self, other: &Self) -> bool {
        let of_parts = |plan: &Self| -> Vec<(&'static str, Value)> {
            let settings = plan.settings.iter().filter(|(own, _)| own.may_differ_per_part());

            settings.map(|(own, value)| (own.key, value.clone())).collect()
        };

        of_parts(self) == of_parts(other)
    }

    /// Whether the walls of two parts of an object go around them together, as OrcaSlicer has it.
    pub fn has_walls_like(&self, other: &Self) -> bool {
        OF_WALLS.iter().all(|key| self.settings.get(key) == other.settings.get(key))
    }

    /// For each of these, the first of them that its walls go together with.
    pub fn wall_groups(plans: &[Self]) -> Vec<usize> {
        plans.iter().map(|plan| plans.iter().position(|first| first.has_walls_like(plan)).unwrap_or_default()).collect()
    }

    /// For each of these, how many others come up before it. Those that print alike have the same number.
    pub fn numbers<'a>(plans: impl IntoIterator<Item = &'a Self>) -> Vec<usize> {
        let mut known: Vec<&Self> = Vec::new();

        plans
            .into_iter()
            .map(|plan| {
                known.iter().position(|other| other.prints_like(plan)).unwrap_or_else(|| {
                    known.push(plan);

                    known.len() - 1
                })
            })
            .collect()
    }

    /// How a part of an object is printed, as far as its supports depend on it.
    pub fn model_lines(&self) -> ModelLines {
        ModelLines {
            outer_wall: self.walls.flows.outer,
            inner_wall: self.walls.flows.inner,
            bridges: self.infill.bridges,
            has_overhang_walls: self.walls.finds_overhangs,
        }
    }

    /// How infill is printed, which keeps areas apart that are filled alike.
    pub fn line_speeds(&self) -> LineSpeeds {
        let GcodeParams { speeds, flow, .. } = &self.gcode;

        LineSpeeds {
            top: speeds.top as f32,
            bridge: speeds.bridge as f32,
            internal_bridge: speeds.internal_bridge as f32,
            sparse: speeds.sparse as f32,
            solid: speeds.solid as f32,
            sparse_flow: if flow.uses_others { flow.others.sparse } else { 1.0 },
        }
    }

    /// The layers of a model of this height, in millimetres. They begin above the raft.
    pub fn layer_heights(&self, model: f64) -> LayerHeights {
        let least = match self.settings.number("min_layer_height", 0) {
            0.0 => 0.07,
            least => least.max(0.01),
        };

        match self.supports.filter(|supports| supports.raft.is_some()) {
            Some(supports) => LayerHeights::on_raft(self.infill.layer_height, least, model, supports.model_bottom()),
            None => LayerHeights::new(self.infill.first_layer_height, self.infill.layer_height, least, model),
        }
    }

    /// How a solid with these ears gets its supports, which are not where its brim begins.
    pub fn supports_beside(&self, ears: &[Ear]) -> Option<SupportParams> {
        let mut supports = self.supports?;

        // A painted brim needs no width in the settings.
        if matches!(self.gcode.brim.kind, BrimKind::Painted { .. }) && self.gcode.brim.is_wanted(ears) {
            let room = BrimRoom { is_outside: false, is_inside: false, gap: self.gcode.brim.gap };
            supports.brim.get_or_insert(room);
        }

        Some(supports)
    }

    /// The bed as an object sees it that is printed in these places. All copies get the supports of the first one.
    pub fn bed_around(&self, copies: &[Point]) -> Vec<Point> {
        let (middle, copy) = (self.gcode.position, copies.first().copied().unwrap_or_default());
        let place = Point::new(middle.x + copy.x, middle.y + copy.y);

        self.bed.iter().map(|corner| Point::new(corner.x - place.x, corner.y - place.y)).collect()
    }

    /// What it takes to follow the G-code, and to tell how long the print takes.
    pub fn printer(&self) -> Printer {
        self.settings.printer(self.gcode.flavor)
    }

    /// In grams a cubic centimetre, or zero where the profile does not say.
    pub fn filament_density(&self) -> f64 {
        self.settings.number("filament_density", 0)
    }

    /// `transform` puts the model on the bed.
    pub fn regions_of(&self, transform: Transform) -> RegionParams {
        RegionParams { slice: SliceParams { transform, ..self.regions.slice }, ..self.regions }
    }

    /// What the profile's G-code may ask about a print. `name` is that of the first model.
    pub fn facts(&self, name: &str, time: LocalTime, solids: &[Solid]) -> Result<PrintFacts, ProfileError> {
        let first_layer = measure_first_layer(solids, &self.infill, &self.gcode)
            .map_err(|error| ProfileError::new("skirt_loops", error.to_string()))?;

        let mm = self.infill.scale.mm_per_unit();
        let on_bed = |point: Point| [point.x as f64 * mm, point.y as f64 * mm];
        let Bounds { min, max } = first_layer.bounds.unwrap_or_default();
        let ([left, front], [right, back]) = (on_bed(min), on_bed(max));

        let highest = self.infill.first_layer_height + LAYER_TOLERANCE;

        let area = |solid: &Solid| {
            let on_bed = solid.supports.iter().take(1).filter(|support| support.top < highest);
            let layers = solid.layers.iter().zip(solid.heights.tops()).take(1).filter(|(_, top)| **top < highest);
            let first = layers.flat_map(|(layer, _)| layer).chain(on_bed.flat_map(|support| &support.areas));

            first.map(Region::area).sum::<f64>() * solid.copies.len() as f64
        };

        let layers = plan_layers(solids);
        let empty = layers.iter().enumerate().filter(|(_, layer)| !layer.is_printed);

        Ok(PrintFacts {
            name: name.to_owned(),
            plate: self.plate.clone(),
            count: solids.iter().map(|solid| solid.copies.len()).sum(),
            layer_tops: layers.iter().map(|layer| layer.top).collect(),
            empty_layers: empty.map(|(number, _)| number).collect(),
            height: solids.iter().filter_map(|solid| solid.heights.tops().last().copied()).fold(0.0, f64::max),
            first_layer_outline: first_layer.outline.into_iter().map(on_bed).collect(),
            center: [(left + right) / 2.0, (front + back) / 2.0],
            first_layer_area: solids.iter().map(area).sum::<f64>() * mm * mm,
            time,
        })
    }

    /// Whether all of the print, with its skirt and its brim, is where the printer can print.
    pub fn check_place(&self, facts: &PrintFacts, solids: &[Solid]) -> Result<(), ProfileError> {
        /// In units. A brim is cut off at the edge of the bed, and lies on it but for rounding.
        const SLACK: i64 = 10_000;

        let scale = Scale::default();
        let area = |key: &str| Polygon::new(self.settings.corners(key));
        let (bed, excluded) = (area("printable_area"), area("bed_exclude_area"));
        let most = self.settings.number("printable_height", 0);

        if most > 0.0 && facts.height > most {
            let problem = format!("the print is {:.1} mm high, and the printer reaches {most} mm", facts.height);

            return Err(ProfileError::new("printable_height", problem));
        }

        let of_layers = solids.iter().flat_map(|solid| solid.corners(usize::MAX, self.gcode.position));
        let of_supports = solids.iter().flat_map(|solid| solid.support_corners(f64::MAX, self.gcode.position));
        let of_first = facts.first_layer_outline.iter();
        let of_first = of_first.map(|&[x, y]| Point::new(scale.scaled(x) as i64, scale.scaled(y) as i64));

        let around = |point: Point| {
            let sides = [-SLACK, 0, SLACK];

            sides.into_iter().flat_map(move |x| sides.map(|y| Point::new(point.x + x, point.y + y)))
        };

        for point in of_layers.chain(of_supports).chain(of_first) {
            if !around(point).any(|point| bed.contains(point)) {
                return Err(ProfileError::new("printable_area", "the print does not fit on the bed"));
            }

            if around(point).all(|point| excluded.contains(point)) {
                let problem = "the print would be on a part of the bed that the printer needs for itself";

                return Err(ProfileError::new("bed_exclude_area", problem));
            }
        }

        Ok(())
    }

    /// Fills in the profile's own G-code.
    pub fn custom_gcode(&self, facts: &PrintFacts) -> Result<CustomGcode, ProfileError> {
        let (placeholders, mut memory) = Placeholders::for_print(self.settings.clone(), facts);

        let mut fill = |key: &str, values: &[(&str, Variable)]| {
            let template = self.settings.text(key);

            if template.is_empty() {
                return Ok(String::new());
            }

            let here: Values = values.iter().map(|(name, value)| ((*name).to_owned(), value.clone())).collect();
            let filled = placeholders.fill(template, 0, &here, &mut memory);

            filled.map_err(|error| ProfileError::new(key, error.to_string()))
        };

        // Before the first layer they count from minus one.
        let at = |layer: i32, height: f64| -> [(&'static str, Variable); 4] {
            [
                ("layer_num", layer.into()),
                ("layer_z", height.into()),
                ("max_layer_z", f64::from(height as f32).into()),
                ("filament_extruder_id", 0.into()),
            ]
        };

        let mut custom = CustomGcode {
            start: fill("machine_start_gcode", &[])?,
            filament_start: fill("filament_start_gcode", &at(-1, 0.0))?,
            ..CustomGcode::default()
        };

        let mut last = (-1, 0.0);

        for (layer, &top) in facts.layer_tops.iter().enumerate() {
            let is_empty = facts.empty_layers.contains(&layer);

            if !is_empty {
                last = (last.0 + 1, top);
            }

            let [number, height, highest, extruder] = at(last.0, top);

            for (key, texts, values) in [
                (
                    "before_layer_change_gcode",
                    &mut custom.before_layer,
                    vec![number.clone(), height.clone(), highest.clone()],
                ),
                ("time_lapse_gcode", &mut custom.timelapse, vec![number.clone(), height.clone(), highest]),
                ("layer_change_gcode", &mut custom.after_layer, vec![number, height, (MOST_USED, extruder.1)]),
            ] {
                if !self.settings.text(key).is_empty() {
                    texts.push(if is_empty { String::new() } else { fill(key, &values)? });
                }
            }
        }

        let values = at(last.0, last.1);
        custom.filament_end = fill("filament_end_gcode", &values)?;
        custom.end = fill("machine_end_gcode", &values)?;

        Ok(custom)
    }
}

fn corners_in_units(corners: &[[f64; 2]]) -> Vec<Point> {
    let scale = Scale::default();

    corners.iter().map(|&[x, y]| Point::new(scale.scaled(x) as i64, scale.scaled(y) as i64)).collect()
}

fn check_branches(tree: &TreeParams, line_width: f64) -> Result<(), ProfileError> {
    /// In millimetres.
    const SLACK: f64 = 1e-4;

    let [branch, tip] = ["tree_support_branch_diameter_organic", "tree_support_tip_diameter"];

    let (key, problem) = if tree.tip_diameter < line_width - SLACK {
        (tip, "the tip of a branch cannot be thinner than a line")
    } else if tree.branch_diameter < 2.0 * line_width - SLACK {
        (branch, "a branch cannot be thinner than two lines")
    } else if tree.branch_diameter < tree.tip_diameter {
        (branch, "a branch cannot be thinner than its tip")
    } else {
        return Ok(());
    };

    Err(ProfileError::new(key, problem))
}

/// In millimetres. Layers that end closer to each other than this are the same.
const LAYER_TOLERANCE: f64 = 1e-4;

const MOST_USED: &str = "most_used_physical_extruder_id";

impl Settings {
    /// A number, or a percentage of what the setting says it is of.
    fn amount(&self, key: &str) -> f64 {
        let whole = definition(key).and_then(|definition| definition.percent_of);

        self.amount_of(key, whole.map_or(0.0, |whole| self.amount(whole)))
    }

    fn amount_of(&self, key: &str, whole: f64) -> f64 {
        match self.item(key, 0) {
            Some(Item::Percent(percent)) => whole * percent / 100.0,
            _ => self.number(key, 0),
        }
    }

    fn length(&self, key: &str) -> Length {
        match self.item(key, 0) {
            Some(Item::Percent(percent)) => Length::Percent(*percent),
            _ => Length::Millimetres(self.number(key, 0)),
        }
    }

    /// The corners of a part of the bed, in units.
    fn corners(&self, key: &str) -> Vec<Point> {
        corners_in_units(&self.points(key))
    }

    fn count_of(&self, key: &str) -> u32 {
        self.number(key, 0).max(0.0) as u32
    }

    /// OrcaSlicer calculates with it as a number of single precision.
    fn nozzle(&self) -> f32 {
        self.number("nozzle_diameter", 0) as f32
    }

    /// Of a line, in millimetres. Those that are zero are as wide as lines usually are.
    fn width(&self, line: Line) -> f64 {
        let (Line::Wall(key) | Line::Top(key)) = line;
        let of_nozzle = |key: &str| self.amount_of(key, self.nozzle().into());

        match (self.number(key, 0), self.number("line_width", 0), line) {
            (own, ..) if own != 0.0 => of_nozzle(key),
            (_, usual, _) if usual != 0.0 => of_nozzle("line_width"),
            (_, _, Line::Wall(_)) => Flow::usual_width(self.nozzle()).into(),
            (_, _, Line::Top(_)) => self.nozzle().into(),
        }
    }

    fn pattern(&self, key: &str) -> Result<Pattern, ProfileError> {
        Ok(match self.choice(key) {
            "rectilinear" => Pattern::Rectilinear,
            "alignedrectilinear" => Pattern::AlignedRectilinear,
            "monotonic" => Pattern::Monotonic,
            "monotonicline" => Pattern::MonotonicLine,
            "grid" => Pattern::Grid,
            "triangles" => Pattern::Triangles,
            "tri-hexagon" => Pattern::Stars,
            "cubic" => Pattern::Cubic,
            "crosshatch" => Pattern::CrossHatch,
            other => return Err(ProfileError::new(key, format!("the pattern “{other}” is not made here"))),
        })
    }

    fn regions(&self) -> RegionParams {
        let mode = match self.choice("slicing_mode") {
            "even_odd" => SlicingMode::EvenOdd,
            "close_holes" => SlicingMode::Positive,
            _ => SlicingMode::Regular,
        };

        RegionParams {
            slice: SliceParams { mode, mode_below: mode, ..SliceParams::default() },
            closing_radius: self.number("slice_closing_radius", 0) as f32,
            extra_offset: 0.0,
            resolution: if self.number("resolution", 0) <= 0.001 { 0.0 } else { 0.0025 },
        }
    }

    fn infill(&self) -> Result<InfillParams, ProfileError> {
        let first_layer = "initial_layer_line_width";
        let nozzle = self.nozzle();
        let bridge_width = self.amount_of("bridge_line_width", nozzle.into());

        Ok(InfillParams {
            scale: Scale::default(),
            nozzle_diameter: nozzle,
            first_layer_height: self.number("initial_layer_print_height", 0),
            layer_height: self.number("layer_height", 0),
            widths: LineWidths {
                outer_wall: self.width(Line::Wall("outer_wall_line_width")),
                inner_wall: self.width(Line::Wall("inner_wall_line_width")),
                sparse: self.width(Line::Wall("sparse_infill_line_width")),
                solid: self.width(Line::Wall("internal_solid_infill_line_width")),
                top: self.width(Line::Top("top_surface_line_width")),
                first_layer: (self.number(first_layer, 0) > 0.0).then(|| self.width(Line::Wall(first_layer))),
            },
            walls: self.count_of("wall_loops"),
            top_layers: self.count_of("top_shell_layers"),
            top_thickness: self.number("top_shell_thickness", 0),
            bottom_layers: self.count_of("bottom_shell_layers"),
            bottom_thickness: self.number("bottom_shell_thickness", 0),
            sparse_pattern: self.pattern("sparse_infill_pattern")?,
            top_pattern: self.pattern("top_surface_pattern")?,
            bottom_pattern: self.pattern("bottom_surface_pattern")?,
            solid_pattern: self.pattern("internal_solid_infill_pattern")?,
            sparse_density: self.number("sparse_infill_density", 0),
            top_density: self.number("top_surface_density", 0),
            bottom_density: self.number("bottom_surface_density", 0),
            sparse_direction: self.number("infill_direction", 0),
            solid_direction: self.number("solid_infill_direction", 0),
            anchor: self.length("infill_anchor"),
            longest_anchor: self.length("infill_anchor_max"),
            has_thick_bridges: self.is("thick_bridges"),
            has_thick_internal_bridges: self.is("thick_internal_bridges"),
            bridges: BridgeLines {
                width: (bridge_width > 0.0).then_some(bridge_width),
                ratio: self.number("bridge_flow", 0),
            },
            least_sparse_area: self.number("minimum_sparse_infill_area", 0),
            bridge_density: self.number("bridge_density", 0),
            internal_bridge_density: self.number("internal_bridge_density", 0),
            is_vase: false,
            raft_layers: self.raft_layers(),
        })
    }

    /// How far tops grow, if they have infill that can.
    fn expansion(&self) -> Option<f64> {
        let distance = self.number("top_surface_expansion", 0);
        let has_infill = self.count_of("top_shell_layers") > 0 && self.number("top_surface_density", 0) > 0.0;

        (distance > 0.0 && has_infill).then_some(distance)
    }

    fn surfaces(&self, infill: &InfillParams, walls: &WallParams) -> SurfaceParams {
        let lines = |flows: &Flows, first: Option<f64>| ExpansionLines {
            wall_spacing: flows.inner.spacing(),
            top_width: first.unwrap_or(infill.widths.top) as f32,
        };

        // On a raft, no layer of the model is the first one.
        let has_raft = infill.raft_layers > 0;
        let first_layer_width = infill.widths.first_layer.filter(|_| !has_raft);
        let first_layer_flows = if has_raft { &walls.flows } else { &walls.first_layer_flows };

        SurfaceParams {
            scale: infill.scale,
            outer_wall_width: infill.widths.outer_wall as f32,
            inner_wall_width: infill.widths.inner_wall as f32,
            first_layer_width: first_layer_width.map(|width| width as f32),
            walls: infill.walls,
            is_fully_supported: self.has_supports()
                && self.number("support_top_z_distance", 0) == 0.0
                && match self.choice("support_type") {
                    "normal(auto)" => !self.is("bridge_no_support"),
                    "tree(auto)" => {
                        self.count_of("support_interface_top_layers") > 0
                            && self.number("max_bridge_length", 0) == 0.0
                            && !self.is("support_critical_regions_only")
                    }
                    _ => false,
                },
            has_second_bridge_layer: self.choice("enable_extra_bridge_layer") == "external_bridge_only",
            vase_bottom_layers: None,
            top_expansion: self.expansion().map(|distance| TopExpansion {
                distance,
                margin: self.number("top_surface_expansion_margin", 0),
                direction: match self.choice("top_surface_expansion_direction") {
                    "inward" => ExpansionDirection::Inward,
                    "outward" => ExpansionDirection::Outward,
                    _ => ExpansionDirection::Both,
                },
                has_one_wall: self.is("only_one_wall_top"),
                lines: lines(&walls.flows, None),
                first_layer_lines: lines(first_layer_flows, first_layer_width),
            }),
        }
    }

    fn walls(&self, infill: &InfillParams) -> Result<WallParams, ToolpathError> {
        let widths = &infill.widths;

        let flows = |height: f64, first: Option<f64>| -> Result<Flows, ToolpathError> {
            let line = |width: f64| Flow::new(first.unwrap_or(width) as f32, height as f32);
            let inner = line(widths.inner_wall)?;

            Ok(Flows {
                outer: line(widths.outer_wall)?,
                inner,
                overhang: infill.bridges.flow(infill.nozzle_diameter, inner, infill.has_thick_bridges)?,
                solid_infill: line(widths.solid)?,
            })
        };

        Ok(WallParams {
            scale: infill.scale,
            flows: flows(infill.layer_height, None)?,
            first_layer_flows: flows(infill.first_layer_height, widths.first_layer)?,
            nozzle_diameter: self.number("nozzle_diameter", 0),
            walls: infill.walls,
            sequence: match self.choice("wall_sequence") {
                "outer wall/inner wall" => WallSequence::OuterInner,
                "inner-outer-inner wall" => WallSequence::InnerOuterInner,
                _ => WallSequence::InnerOuter,
            },
            direction: match self.choice("wall_direction") {
                "cw" => WallDirection::Clockwise,
                _ => WallDirection::CounterClockwise,
            },
            is_outer_wall_precise: self.is("precise_outer_wall"),
            finds_overhangs: self.is("detect_overhang_wall"),
            overhang_reversal: self.is("overhang_reverse").then(|| OverhangReversal {
                threshold: self.length("overhang_reverse_threshold"),
                is_only_inside: self.is("overhang_reverse_internal_only"),
            }),
            has_alternate_extra_wall: self.is("alternate_extra_wall"),
            has_one_wall_on_first_layer: self.is("only_one_wall_first_layer") && infill.bottom_layers > 0,
            one_wall_on_top: (self.is("only_one_wall_top") && infill.top_layers > 0)
                .then(|| self.length("min_width_top_surface")),
            has_expanded_top: self.expansion().is_some(),
            finds_gaps: self.number("gap_infill_speed", 0) > 0.0,
            infill_width: self.amount("sparse_infill_line_width"),
            infill_density: infill.sparse_density,
            infill_overlap: self.number("infill_wall_overlap", 0),
            top_bottom_infill_overlap: self.number("top_bottom_infill_wall_overlap", 0),
            resolution: self.number("resolution", 0),
            keeps_arcs: self.choice("enable_arc_fitting") != "disabled",
            // A brim holds on to the outer wall.
            starts_outside_on_first_layer: self.number("brim_width", 0) > 0.0
                && matches!(self.choice("brim_type"), "outer_only" | "outer_and_inner" | "leading_edge_only"),
            variable_width: (self.choice("wall_generator") == "arachne").then(|| VariableWidth {
                transition_length: self.number("wall_transition_length", 0),
                transition_margin: self.number("wall_transition_filter_deviation", 0),
                transition_angle: self.number("wall_transition_angle", 0),
                least_width: self.number("min_bead_width", 0),
                first_layer_least_width: self.number("initial_layer_min_bead_width", 0),
                least_feature: self.number("min_feature_size", 0),
                least_length: self.number("min_length_factor", 0),
                resolution: self.number("wall_maximum_resolution", 0),
                deviation: self.number("wall_maximum_deviation", 0),
                spread: self.number("wall_distribution_count", 0) as i32,
            }),
            vase_bottom_layers: None,
            raft_layers: infill.raft_layers,
        })
    }

    pub(crate) fn has_supports(&self) -> bool {
        self.is("enable_support") || self.count_of("enforce_support_layers") > 0
    }

    pub(crate) fn raft_layers(&self) -> usize {
        self.count_of("raft_layers") as usize
    }

    pub(crate) fn has_supports_or_raft(&self) -> bool {
        self.has_supports() || self.raft_layers() > 0
    }

    pub(crate) fn has_trees(&self) -> bool {
        self.choice("support_type").starts_with("tree")
    }

    /// The bed without what the printer needs of it for itself. If that divides it, the first part counts.
    fn free_bed(&self) -> Result<Vec<Point>, ToolpathError> {
        let mut bed = Polygon::new(self.corners("printable_area"));
        bed.make_counter_clockwise();

        // All of it is one outline here. A frame around the bed is one that touches itself.
        let mut excluded = Polygon::new(self.corners("bed_exclude_area"));
        excluded.make_counter_clockwise();

        let parts = clip(Operation::Difference, std::slice::from_ref(&bed), &[excluded], FillRule::NonZero)?;

        Ok(parts.into_iter().next().unwrap_or(bed).points)
    }

    /// Rectangles of the bed that the printer needs for itself.
    fn excluded(&self) -> Vec<Polygon> {
        let corners = self.corners("bed_exclude_area");

        corners.as_chunks::<4>().0.iter().map(|corners| Polygon::new(corners.to_vec())).collect()
    }

    /// The most that a layer may be high, as far as the printer tells.
    fn most_height(&self) -> f64 {
        match self.number("max_layer_height", 0) {
            0.0 => 0.75 * self.number("nozzle_diameter", 0),
            height => height,
        }
    }

    fn supports(&self, infill: &InfillParams) -> Result<Option<SupportParams>, ToolpathError> {
        let raft_layers = self.count_of("raft_layers");

        if !self.has_supports_or_raft() {
            return Ok(None);
        }

        let number = |key: &str| self.number(key, 0);
        let of_nozzle = |key: &str| self.amount_of(key, self.nozzle().into());
        let line = |width: f64, height: f64| Flow::new(width as f32, height as f32);
        let width = self.width(Line::Top("support_line_width"));
        let first_layer = "initial_layer_line_width";
        let first_layer_width = if number(first_layer) > 0.0 { of_nozzle(first_layer) } else { width };
        let top_layers = self.count_of("support_interface_top_layers");
        let bottom_layers = number("support_interface_bottom_layers");
        let least_height = number("min_layer_height");

        let widths = [first_layer, "inner_wall_line_width", "line_width"];
        let brim_width = widths.into_iter().map(of_nozzle).find(|&width| width > 0.0).unwrap_or(width);

        let tree = self.has_trees().then(|| self.trees());

        Ok(Some(SupportParams {
            tree,
            raft: (raft_layers > 0).then(|| RaftParams {
                layers: raft_layers,
                first_layer_height: infill.first_layer_height,
                gap: number("raft_contact_distance"),
                expansion: number("raft_expansion"),
                is_alone: !self.has_supports(),
            }),
            scale: infill.scale,
            // Trees have styles of their own, and go without this one.
            style: match self.choice("support_style") {
                "snug" if tree.is_none() => ShapeStyle::Snug,
                _ => ShapeStyle::Grid,
            },
            line_gap: number("support_base_pattern_spacing"),
            angle: number("support_angle"),
            flow: line(width, infill.layer_height)?,
            first_layer_flow: line(first_layer_width, infill.first_layer_height)?,
            brim_flow: line(brim_width, infill.first_layer_height)?,
            is_crossed: self.choice("support_base_pattern") == "rectilinear-grid",
            has_wall: self.count_of("tree_support_wall_count") > 0,
            first_layer_density: number("raft_first_layer_density"),
            first_layer_expansion: number("raft_first_layer_expansion"),
            first_layer_gap: number("support_object_first_layer_gap"),
            brim: self.brim_room(),
            finds_overhangs: self.choice("support_type").ends_with("(auto)"),
            threshold: match number("support_threshold_angle") {
                angle if angle > 0.0 => Threshold::Angle(angle),
                _ => Threshold::Overlap(self.length("support_threshold_overlap")),
            },
            enforced_layers: self.count_of("enforce_support_layers") as usize,
            is_on_bed_only: self.is("support_on_build_plate_only"),
            leaves_out_bridges: self.is("bridge_no_support"),
            leaves_out_small: self.is("support_remove_small_overhang"),
            expansion: number("support_expansion"),
            top_gap: number("support_top_z_distance"),
            bottom_gap: number("support_bottom_z_distance"),
            side_gap: number("support_object_xy_distance"),
            top_interface_layers: top_layers,
            // Less than none is as many as at the top.
            bottom_interface_layers: if bottom_layers < 0.0 { top_layers } else { bottom_layers as u32 },
            interface_pattern: match self.choice("support_interface_pattern") {
                "rectilinear" => InterfacePattern::Rectilinear,
                "rectilinear_interlaced" => InterfacePattern::Interlaced,
                "grid" => InterfacePattern::Grid,
                "concentric" => InterfacePattern::Concentric,
                _ => InterfacePattern::Auto,
            },
            top_interface_gap: number("support_interface_spacing"),
            bottom_interface_gap: number("support_bottom_interface_spacing"),
            has_own_heights: self.is("independent_support_layer_height"),
            least_height,
            most_height: self.most_height().max(if least_height == 0.0 { 0.07 } else { least_height.max(0.01) }),
            layer_height: infill.layer_height,
            nozzle_diameter: number("nozzle_diameter"),
            line_width: self.amount_of("line_width", number("nozzle_diameter")),
            has_thick_bridges: infill.has_thick_bridges,
        }))
    }

    fn trees(&self) -> TreeParams {
        let number = |key: &str| self.number(key, 0);

        let kind = match self.choice("support_style") {
            "tree_slim" => TreeKind::Slim,
            "tree_strong" => TreeKind::Strong,
            "tree_hybrid" => TreeKind::Hybrid,
            _ => TreeKind::Organic,
        };

        let of_branch = |key: &str| match kind {
            TreeKind::Organic => number(&format!("tree_support_branch_{key}_organic")),
            _ => number(&format!("tree_support_branch_{key}")),
        };

        // OrcaSlicer takes a percentage for millimetres in one of the places.
        let line = match self.item("support_line_width", 0) {
            Some(Item::Percent(percent)) => *percent,
            _ => number("support_line_width"),
        };

        let base_pattern = self.choice("support_base_pattern");

        TreeParams {
            kind,
            angle: of_branch("angle"),
            slow_angle: number("tree_support_angle_slow"),
            branch_distance: of_branch("distance"),
            branch_diameter: of_branch("diameter"),
            diameter_angle: number("tree_support_branch_diameter_angle"),
            tip_diameter: number("tree_support_tip_diameter"),
            tip_density: number("tree_support_top_rate"),
            walls: self.count_of("tree_support_wall_count"),
            is_filled: !matches!(base_pattern, "default" | "hollow"),
            fills_wide_parts: base_pattern == "default",
            brim_width: (!self.is("tree_support_auto_brim")).then(|| number("tree_support_brim_width")),
            extra_wall_step: line / 2.0,
            // Not the same as with a nozzle in single precision, which the other lines are worked out with.
            line_width: self.amount_of("support_line_width", number("nozzle_diameter")),
            longest_bridge: number("max_bridge_length"),
            is_only_far: self.is("support_critical_regions_only"),
            resolution: number("resolution"),
            least_feature: number("min_feature_size"),
        }
    }

    /// What the supports leave free for the brim.
    fn brim_room(&self) -> Option<BrimRoom> {
        let kind = self.choice("brim_type");
        let has_brim = kind == "auto_brim" || kind != "no_brim" && self.number("brim_width", 0) > 0.0;
        let has_brim = has_brim && self.raft_layers() == 0;

        has_brim.then(|| BrimRoom {
            is_outside: matches!(kind, "outer_only" | "outer_and_inner" | "leading_edge_only"),
            is_inside: matches!(kind, "inner_only" | "outer_and_inner"),
            gap: self.number("brim_object_gap", 0),
        })
    }

    /// A speed that may be a share of another one.
    fn speed(&self, key: &str) -> SpeedShare {
        match self.item(key, 0) {
            Some(Item::Percent(percent)) => SpeedShare::Percent(*percent),
            _ => SpeedShare::Absolute(self.number(key, 0)),
        }
    }

    fn flavor(&self) -> Result<Flavor, ProfileError> {
        let key = "gcode_flavor";

        Ok(match self.choice(key) {
            "marlin" => Flavor::MarlinLegacy,
            "marlin2" => Flavor::Marlin,
            "klipper" => Flavor::Klipper,
            "reprapfirmware" => Flavor::RepRapFirmware,
            "repetier" => Flavor::Repetier,
            other => return Err(ProfileError::new(key, format!("G-code for “{other}” is not made here"))),
        })
    }

    fn gcode(&self) -> Result<GcodeParams, ProfileError> {
        let flavor = self.flavor()?;
        let number = |key: &str| self.number(key, 0);
        let least = self.nozzle();
        let bed = self.bed();
        let line_width = number("line_width");

        let survives = match self.choice("enable_power_loss_recovery") {
            "enable" => Some(true),
            "disable" => Some(false),
            _ => None,
        };

        let deviations = [number("default_junction_deviation"), number("machine_max_junction_deviation")];
        let middle = |axis: usize| Scale::default().scaled((bed.0[axis] + bed.1[axis]) / 2.0).round() as i64;

        Ok(GcodeParams {
            flavor,
            speeds: self.speeds(),
            accelerations: self.accelerations(flavor),
            jerks: Jerks {
                junction_deviation: if deviations[0] > 0.0 && deviations[1] > 0.0 {
                    deviations[0].min(deviations[1])
                } else {
                    0.0
                },
                ..self.jerks(flavor)
            },
            limits: self.is("emit_machine_limits_to_gcode").then(|| self.limits()),
            flow: self.flow_ratios(),
            filament: Filament {
                diameter: number("filament_diameter"),
                flow_ratio: number("filament_flow_ratio"),
                max_volume: number("filament_max_volumetric_speed"),
                pressure_advance: Some(number("pressure_advance"))
                    .filter(|seconds| self.is("enable_pressure_advance") && *seconds >= 0.0),
            },
            retraction: self.retraction(),
            cooling: self.cooling(),
            skirt: Skirt {
                loops: self.count_of("skirt_loops"),
                distance: number("skirt_distance"),
                height: self.count_of("skirt_height"),
                most_layer_height: self.most_height().max(number("layer_height")),
                start_angle: number("skirt_start_angle"),
                least_filament: number("min_skirt_length"),
                width: (line_width > 0.0).then(|| self.amount_of("line_width", least.into())),
            },
            brim: self.brim(),
            temperatures: Temperatures {
                first_layer_nozzle: self.count_of("nozzle_temperature_initial_layer"),
                nozzle: self.count_of("nozzle_temperature"),
                first_layer_bed: self.count_of(self.bed_temperature_key(true)),
                bed: self.count_of(self.bed_temperature_key(false)),
                chamber: if self.is("activate_chamber_temp_control") {
                    self.count_of("chamber_temperature")
                } else {
                    0
                },
            },
            seam_position: match self.choice("seam_position") {
                "nearest" => SeamPosition::Nearest,
                "aligned_back" => SeamPosition::AlignedBack,
                "back" => SeamPosition::Back,
                "random" => SeamPosition::Random,
                _ => SeamPosition::Aligned,
            },
            seam_gap: self.amount_of("seam_gap", number("nozzle_diameter")),
            widest_nozzle: self.numbers("nozzle_diameter").into_iter().fold(0.0, f64::max),
            height_offset: number("z_offset"),
            position: Point::new(middle(0), middle(1)),
            resolution: number("resolution"),
            bed: self.corners("printable_area"),
            has_tree_supports: self.has_supports_or_raft() && self.has_trees(),
            is_precise: self.is("high_precision_gcode"),
            is_filament_absolute: !self.is("use_relative_e_distances"),
            survives_power_loss: survives,
        })
    }

    fn brim(&self) -> Brim {
        let number = |key: &str| self.number(key, 0);
        let width = number("brim_width");

        let kind = match self.choice("brim_type") {
            "auto_brim" => BrimKind::Auto(self.auto_brim()),

            // Each ear has a width of its own.
            "painted" => BrimKind::Painted { is_only_outside: self.is("brim_ears_outer_only") },

            // Only a belt has a leading edge.
            "outer_only" | "leading_edge_only" => BrimKind::Outside,
            "inner_only" => BrimKind::Inside,
            "outer_and_inner" => BrimKind::Both,
            "brim_ears" => BrimKind::Ears(BrimEars {
                widest_corner: number("brim_ears_max_angle"),
                detail: number("brim_ears_detection_length"),
                is_only_outside: self.is("brim_ears_outer_only"),
            }),
            _ => BrimKind::None,
        };

        let of_nozzle = |key: &str| (number(key) > 0.0).then(|| self.amount_of(key, self.nozzle().into()));

        // Of a printer with more than one nozzle, where the first one can print.
        let (bed, left_out) = match self.item("extruder_printable_area", 0) {
            Some(Item::Points(corners)) if !corners.is_empty() => (corners_in_units(corners), Vec::new()),
            _ => {
                let mut bed = Polygon::new(self.corners("printable_area"));
                bed.make_counter_clockwise();

                (bed.points, self.excluded())
            }
        };

        Brim {
            kind,
            is_on_raft: self.raft_layers() > 0,
            width,
            gap: number("brim_object_gap"),
            is_combined: self.is("combine_brims"),
            flow_ratio: number("brim_flow_ratio"),
            line_width: of_nozzle("inner_wall_line_width").or_else(|| of_nozzle("line_width")),
            resolution: number("resolution"),
            bed: Polygon::new(bed),
            left_out,
        }
    }

    fn auto_brim(&self) -> AutoBrim {
        let speeds = [
            "inner_wall_speed",
            "outer_wall_speed",
            "sparse_infill_speed",
            "internal_solid_infill_speed",
            "top_surface_speed",
            "support_speed",
        ];

        let (adhesion, thermal_length) = match self.text("filament_type") {
            "FLEX" | "TPS" | "TPU" => (0.5, 1000.0),
            "PCTG" => (2.0, 200.0),
            "PET" | "PET-CF" | "PET-GF" | "PETG" => (2.0, 100.0),
            "ABS" | "ABS-CF" | "ABS-GF" | "ASA" | "ASA-CF" | "ASA-GF" | "ASA-AERO" | "PA" | "PA-CF" | "PA-GF"
            | "PA6" | "PA6-CF" | "PA6-GF" | "PA11" | "PA11-CF" | "PA11-GF" | "PA12" | "PA12-CF" | "PA12-GF"
            | "PETG-CF" | "PETG-GF" => (1.0, 100.0),
            "PC" | "PC-PBT" => (1.0, 40.0),
            "PC-ABS" | "PC-CF" => (1.0, 80.0),
            _ => (1.0, 200.0),
        };

        let speed = speeds.into_iter().map(|key| self.number(key, 0)).fold(0.0, f64::max);

        AutoBrim { adhesion, thermal_length, speed }
    }

    fn speeds(&self) -> Speeds {
        let number = |key: &str| self.number(key, 0);

        Speeds {
            outer_wall: number("outer_wall_speed"),
            inner_wall: number("inner_wall_speed"),
            bridge: number("bridge_speed"),
            internal_bridge: self.amount("internal_bridge_speed"),
            sparse: number("sparse_infill_speed"),
            solid: number("internal_solid_infill_speed"),
            top: number("top_surface_speed"),
            support: number("support_speed"),
            support_interface: number("support_interface_speed"),
            first_layer: number("initial_layer_speed"),
            first_layer_infill: number("initial_layer_infill_speed"),
            travel: number("travel_speed"),
            first_layer_travel: self.amount("initial_layer_travel_speed"),
            vertical: number("travel_speed_z"),
            skirt: number("skirt_speed"),
            small_walls: self.amount("small_perimeter_speed"),
            small_wall_radius: number("small_perimeter_threshold"),
            small_supports: self.speed("small_support_perimeter_speed"),
            small_support_radius: number("small_support_perimeter_threshold"),
            slow_layers: self.count_of("slow_down_layers"),
            overhangs: ["overhang_1_4_speed", "overhang_2_4_speed", "overhang_3_4_speed", "overhang_4_4_speed"]
                .map(|key| self.speed(key)),
        }
    }

    fn accelerations(&self, flavor: Flavor) -> Accelerations {
        let number = |key: &str| self.number(key, 0);
        // To the nearest whole number, and to an even one when two are as near.
        let whole = |key: &str| number(key).round_ties_even();
        let extruding = whole("machine_max_acceleration_extruding");

        let limit = match flavor {
            Flavor::Repetier => 0.0,
            // Klipper has one for all moves.
            Flavor::Klipper => [whole("machine_max_acceleration_x"), whole("machine_max_acceleration_y")]
                .into_iter()
                .filter(|limit| *limit > 0.0)
                .fold(extruding, f64::min),
            _ => extruding,
        };

        Accelerations {
            usual: number("default_acceleration"),
            outer_wall: number("outer_wall_acceleration"),
            inner_wall: number("inner_wall_acceleration"),
            first_layer: number("initial_layer_acceleration"),
            travel: number("travel_acceleration"),
            first_layer_travel: self.amount("initial_layer_travel_acceleration"),
            bridge: self.amount("bridge_acceleration"),
            sparse: self.amount("sparse_infill_acceleration"),
            solid: self.amount("internal_solid_infill_acceleration"),
            top: number("top_surface_acceleration"),
            limit,
            travel_limit: match flavor {
                Flavor::Marlin | Flavor::RepRapFirmware => number("machine_max_acceleration_travel").round(),
                _ => 0.0,
            },
            in_short_moves: self.is("accel_to_decel_enable").then(|| number("accel_to_decel_factor")),
        }
    }

    fn jerks(&self, flavor: Flavor) -> Jerks {
        let number = |key: &str| self.number(key, 0);
        let has_limits = flavor != Flavor::Repetier;
        let limit = |key: &str| if has_limits { number(key).round_ties_even() } else { 0.0 };

        Jerks {
            usual: number("default_jerk"),
            outer_wall: number("outer_wall_jerk"),
            inner_wall: number("inner_wall_jerk"),
            top: number("top_surface_jerk"),
            infill: number("infill_jerk"),
            first_layer: number("initial_layer_jerk"),
            travel: number("travel_jerk"),
            first_layer_travel: self.amount("initial_layer_travel_jerk"),
            limits: [limit("machine_max_jerk_x"), limit("machine_max_jerk_y")],
            junction_deviation: 0.0,
        }
    }

    fn limits(&self) -> MachineLimits {
        let number = |key: &str| self.number(key, 0);
        let axes = |name: &str| ["x", "y", "z", "e"].map(|axis| number(&format!("machine_max_{name}_{axis}")));

        MachineLimits {
            accelerations: axes("acceleration"),
            speeds: axes("speed"),
            jerks: axes("jerk"),
            printing: number("machine_max_acceleration_extruding"),
            retracting: number("machine_max_acceleration_retracting"),
            travel: number("machine_max_acceleration_travel"),
            junction_deviation: number("machine_max_junction_deviation"),
        }
    }

    fn printer(&self, flavor: Flavor) -> Printer {
        let number = |key: &str| self.number(key, 0);

        Printer {
            flavor,
            limits: self.limits(),
            least_speeds: [number("machine_min_extruding_rate"), number("machine_min_travel_rate")],
            filament_diameter: number("filament_diameter"),
            load_time: number("machine_load_filament_time"),
            changer: FilamentChanger::of_model(self.text("printer_model")),
            retraction: FirmwareRetraction {
                length: number("retraction_length"),
                speed: number("retraction_speed"),
                return_extra: number("retract_restart_extra"),
                return_speed: number("deretraction_speed"),
            },
            height_offset: number("z_offset"),
        }
    }

    fn flow_ratios(&self) -> FlowRatios {
        let number = |key: &str| self.number(key, 0);

        FlowRatios {
            all: number("print_flow_ratio"),
            top: number("top_solid_infill_flow_ratio"),
            bottom: number("bottom_solid_infill_flow_ratio"),
            internal_bridge: number("internal_bridge_flow"),
            uses_others: self.is("set_other_flow_ratios"),
            others: OtherFlowRatios {
                outer_wall: number("outer_wall_flow_ratio"),
                inner_wall: number("inner_wall_flow_ratio"),
                overhang: number("overhang_flow_ratio"),
                sparse: number("sparse_infill_flow_ratio"),
                solid: number("internal_solid_infill_flow_ratio"),
                support: number("support_flow_ratio"),
                support_interface: number("support_interface_flow_ratio"),
                first_layer: number("first_layer_flow_ratio"),
            },
        }
    }

    fn retraction(&self) -> Retraction {
        let number = |key: &str| self.number(key, 0);

        Retraction {
            length: number("retraction_length"),
            speed: number("retraction_speed"),
            return_speed: number("deretraction_speed"),
            least_travel: number("retraction_minimum_travel"),
            on_layer_change: self.is("retract_when_changing_layer"),
            before_wipe: number("retract_before_wipe"),
            after_wipe: number("retract_after_wipe"),
            wipes: self.is("wipe"),
            wipe_length: number("wipe_distance"),
            wipe_speed: (!self.is("role_based_wipe_speed")).then(|| self.amount("wipe_speed")),
            lift: number("z_hop"),
            lift_kind: match self.choice("z_hop_types") {
                "Normal Lift" => LiftKind::Straight,
                "Spiral Lift" => LiftKind::Spiral,
                _ => LiftKind::Slope,
            },
            lift_slope: number("travel_slope"),
            lift_above: number("retract_lift_above"),
            lift_below: number("retract_lift_below"),
            return_extra: number("retract_restart_extra"),
            is_by_firmware: self.is("use_firmware_retraction"),
        }
    }

    fn cooling(&self) -> Cooling {
        let number = |key: &str| self.number(key, 0);
        let filters_air = self.is("support_air_filtration") && self.is("activate_air_filtration");
        let exhaust = |is_on: &str, speed: &str| (filters_air && self.is(is_on)).then(|| self.count_of(speed));
        let if_set = |key: &str| Some(number(key)).filter(|speed| *speed >= 0.0).map(|speed| speed as u32);

        Cooling {
            fan_min: number("fan_min_speed"),
            fan_max: number("fan_max_speed"),
            layers_without_fan: self.count_of("close_fan_the_first_x_layers"),
            first_layer_fan: if_set("initial_layer_fan_speed"),
            full_fan_layer: self.count_of("full_fan_speed_layer"),
            fan_layer_time: number("fan_cooling_layer_time"),
            overhang_fan: self.count_of("overhang_fan_speed"),
            internal_bridge_fan: if_set("internal_bridge_fan_speed"),
            support_interface_fan: if_set("support_material_interface_fan_speed"),
            slows_down: self.is("slow_down_for_layer_cooling"),
            least_layer_time: number("slow_down_layer_time"),
            least_speed: number("slow_down_min_speed"),
            keeps_outer_wall_speed: self.is("dont_slow_down_outer_wall"),
            keeps_fan_on: self.is("reduce_fan_stop_start_freq"),
            weakest_fan: self.count_of("part_cooling_fan_min_pwm"),
            knows_overhangs: self.is("enable_overhang_bridge_fan"),
            overhang_overlap: match self.choice("overhang_fan_threshold") {
                "0%" => None,
                "10%" => Some(0.9),
                "25%" => Some(0.75),
                "50%" => Some(0.5),
                "75%" => Some(0.25),
                _ => Some(0.05),
            },
            additional_fan: self.is("auxiliary_fan").then(|| self.count_of("additional_cooling_fan_speed")),
            exhaust_fan: exhaust("activate_air_filtration_during_print", "during_print_exhaust_fan_speed"),
            exhaust_fan_after: exhaust("activate_air_filtration_on_completion", "complete_print_exhaust_fan_speed"),
        }
    }
}
