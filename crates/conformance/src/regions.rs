// SPDX-License-Identifier: AGPL-3.0-only

//! Prints random objects whose parts have settings of their own, and compares what each of their regions gets.

use std::path::Path;
use std::process::Command;

use crabslicer_gcode::{
    ModelSurface, Object, OwnSettings, PrintedRegion, Solid, SurfacePart, make_gcode, starts_with_lines,
};
use crabslicer_geometry::{Point, Region};
use crabslicer_mesh::{Transform, TriangleMesh};
use crabslicer_profiles::{LocalTime, Plan};
use crabslicer_slicing::{Arrangement, LayerHeights, Part, PartKind, Surface, SurfaceKind, find_surfaces_among};
use crabslicer_supports::{Model, ModelRegion, PrintedSupport, Requests, draw_supports, find_support_areas};
use crabslicer_toolpaths::{
    FillArea, FillRegion, FillStyle, Infill, LayerWalls, ToolpathError, WallRegion, anchor_bridges,
    find_region_fill_areas, make_region_infill, make_region_walls, unite_regions,
};

use crate::infill::{Print, infill_numbers, named_area, named_infill};
use crate::parts::{Own, OwnedPart, Random, compare_rounds, random_parts};
use crate::supports::{Place, size_around};
use crate::walls::{NUMBERS, named_walls};
use crate::whole::{
    OWN as OF_OBJECTS, Outcome, Own as OfObject, Task, difference, own_lines, own_texts, settings_and_texts, tasks,
    texts_of, with_places,
};
use crate::{Failure, Layers, cases, decode, encode, gcode, read_model};

/// What a part may have otherwise, and how.
const OWN: [(&str, &[&str]); 34] = [
    ("wall_loops", &["0", "1", "2", "4"]),
    ("sparse_infill_density", &["0%", "9%", "35%", "60%", "100%"]),
    ("sparse_infill_pattern", &["grid", "cubic", "rectilinear", "crosshatch"]),
    ("top_shell_layers", &["0", "1", "5"]),
    ("bottom_shell_layers", &["0", "1", "4"]),
    ("top_shell_thickness", &["0", "1.5"]),
    ("bottom_shell_thickness", &["0", "1.2"]),
    ("sparse_infill_speed", &["41", "72"]),
    ("internal_solid_infill_speed", &["43", "74"]),
    ("top_surface_speed", &["45"]),
    ("bridge_speed", &["17"]),
    ("internal_bridge_speed", &["150%", "19"]),
    ("inner_wall_speed", &["71"]),
    ("outer_wall_speed", &["33"]),
    ("small_perimeter_speed", &["70%"]),
    ("outer_wall_line_width", &["0.5", "0.4"]),
    ("inner_wall_line_width", &["0.52"]),
    ("sparse_infill_line_width", &["0.55"]),
    ("internal_solid_infill_line_width", &["0.38"]),
    ("top_surface_line_width", &["0.37"]),
    ("only_one_wall_top", &["0", "1"]),
    ("only_one_wall_first_layer", &["1"]),
    ("infill_wall_overlap", &["5%", "40%"]),
    ("top_surface_density", &["80%"]),
    ("bridge_flow", &["0.9"]),
    ("infill_direction", &["20", "90"]),
    ("solid_infill_direction", &["70"]),
    ("wall_sequence", &["inner wall/outer wall", "outer wall/inner wall"]),
    ("alternate_extra_wall", &["1"]),
    ("precise_outer_wall", &["0", "1"]),
    ("print_flow_ratio", &["0.93"]),
    ("bottom_solid_infill_flow_ratio", &["1.05"]),
    ("top_solid_infill_flow_ratio", &["0.96"]),
    ("minimum_sparse_infill_area", &["0", "40"]),
];

/// Up to four of them.
pub fn random_own(random: &mut Random) -> Own {
    (0..random.below(5))
        .map(|_| {
            let (key, values) = OWN[random.below(OWN.len())];

            (key, values[random.below(values.len())].to_owned())
        })
        .collect()
}

/// An object with its lines.
pub struct MadeObject {
    pub plans: Vec<Plan>,
    pub heights: LayerHeights,

    /// In millimetres.
    pub model_height: f64,

    /// If its seams should be where nobody sees them.
    surface: Option<ModelSurface>,
    pub whole: Vec<Vec<Region>>,
    pub original: Vec<Vec<Vec<Region>>>,
    pub surfaces: Vec<Vec<Vec<Surface>>>,
    pub walls: Vec<Vec<LayerWalls>>,
    pub areas: Vec<Vec<Vec<FillArea>>>,
    pub fills: Vec<Vec<Vec<Infill>>>,

    /// None before they are asked for.
    pub supports: Vec<PrintedSupport>,
}

impl MadeObject {
    pub fn new(plan: &Plan, parts: &[OwnedPart]) -> Result<Self, Failure> {
        let never = || false;
        let bare: Vec<Part> = parts.iter().map(OwnedPart::part).collect();

        let own = |index: usize| {
            parts[index].own.iter().map(|(key, text)| ((*key).to_owned(), text.clone())).collect::<Vec<_>>()
        };

        let arrangement: Arrangement<Plan> = plan.arrange(&bare, own)?;
        let heights = plan.layer_heights(height_of(parts));
        let original = arrangement.slice(&bare, &heights.middles(), &plan.regions, &never)?;
        let plans = arrangement.settings;
        let whole = unite_regions(&original)?;
        let of_walls: Vec<_> = plans.iter().map(|plan| &plan.walls).collect();
        let layers = anchor_bridges(&original, &whole, &of_walls)?;

        let surfaces = plans
            .iter()
            .zip(&layers)
            .map(|(plan, layers)| find_surfaces_among(layers, &whole, &plan.surfaces, &never))
            .collect::<Result<Vec<_>, _>>()?;

        let groups = Plan::wall_groups(&plans);

        let of_walls: Vec<WallRegion> = (0..plans.len())
            .map(|region| WallRegion {
                layers: &layers[region],
                original: &original[region],
                params: &plans[region].walls,
                group: groups[region],
            })
            .collect();

        let walls = make_region_walls(&of_walls, &whole, &never)?;

        let of_fills: Vec<FillRegion> = (0..plans.len())
            .map(|region| FillRegion {
                layers: &layers[region],
                surfaces: &surfaces[region],
                walls: &walls[region],
                params: &plans[region].infill,
                speeds: plans[region].line_speeds(),
            })
            .collect();

        let areas = find_region_fill_areas(&of_fills, &whole, &heights, &never)?;
        let styles: Vec<FillStyle> =
            plans.iter().map(|plan| FillStyle { params: &plan.infill, speeds: plan.line_speeds() }).collect();
        let of_areas: Vec<&[Vec<FillArea>]> = areas.iter().map(Vec::as_slice).collect();
        let fills = make_region_infill(&of_areas, &heights, &styles, &never)?;

        let model_height = height_of(parts);

        let of_surface: Vec<SurfacePart> = parts
            .iter()
            .filter(|part| part.kind != PartKind::Modifier)
            .map(|part| SurfacePart {
                mesh: &part.mesh,
                transform: part.transform,
                is_cut_out: part.kind == PartKind::Negative,
            })
            .collect();

        let surface = match plan.gcode.seam_position.needs_surface() {
            true => Some(ModelSurface::new(&of_surface, &Transform::IDENTITY, &never)?),
            false => None,
        };

        let supports = Vec::new();

        Ok(Self { plans, heights, model_height, surface, whole, original, surfaces, walls, areas, fills, supports })
    }

    /// How large it is makes a difference to some trees, but not whether that is so.
    fn add_supports(&mut self, plan: &Plan, place: &Place) -> Result<(), Failure> {
        let Some(params) = &plan.supports else { return Ok(()) };

        let regions: Vec<ModelRegion> = (0..self.plans.len())
            .map(|region| ModelRegion {
                layers: &self.original[region],
                surfaces: &self.surfaces[region],
                walls: &self.walls[region],
                areas: &self.areas[region],
                fills: &self.fills[region],
                lines: self.plans[region].model_lines(),
            })
            .collect();

        let model = Model {
            heights: &self.heights,
            layers: &self.whole,
            regions: &regions,
            bed: &place.bed,
            size: place.size,
            requests: &Requests::default(),
        };

        let never = || false;
        self.supports = draw_supports(&model, find_support_areas(&model, params, &never)?, params, &never)?;

        Ok(())
    }

    /// `numbers` are those of the whole print.
    pub fn regions(&self, numbers: Vec<usize>) -> Vec<PrintedRegion<'_>> {
        let region = |(region, number): (usize, usize)| PrintedRegion {
            walls: &self.walls[region],
            infill: &self.fills[region],
            own: Some(self.own(region)),
            number,
        };

        numbers.into_iter().enumerate().map(region).collect()
    }

    fn own(&self, region: usize) -> OwnSettings<'_> {
        OwnSettings { print: &self.plans[region].infill, gcode: &self.plans[region].gcode }
    }

    pub fn solid<'a>(&'a self, copies: &'a [Point]) -> Solid<'a> {
        Solid {
            layers: &self.whole,
            heights: &self.heights,
            model_height: self.model_height,
            has_lines_on_bed: self.walls.iter().zip(&self.fills).any(|(walls, fills)| starts_with_lines(walls, fills)),
            copies,
            supports: &self.supports,
            ears: &[],
            seams: None,
            surface: self.surface.as_ref(),
            own: Some(self.own(0)),
        }
    }
}

/// How high the solid parts reach.
pub fn height_of(parts: &[OwnedPart]) -> f64 {
    let solid = parts.iter().filter(|part| part.kind == crabslicer_slicing::PartKind::Solid);

    let heights = solid.flat_map(|part| {
        let [_, _, row] = part.transform.0;

        part.mesh
            .vertices
            .iter()
            .map(move |vertex| (0..3).map(|axis| row[axis] * f64::from(vertex[axis])).sum::<f64>() + row[3])
    });

    heights.fold(0.0, f64::max)
}

fn surface_name(kind: SurfaceKind) -> &'static str {
    match kind {
        SurfaceKind::Top => "surface/top",
        SurfaceKind::Bottom => "surface/bottom",
        SurfaceKind::Bridge => "surface/bridge",
        SurfaceKind::Internal => "surface/sparse",
    }
}

fn named(made: MadeObject) -> Layers {
    let MadeObject { whole, original, surfaces, walls, areas, fills, .. } = made;
    let mut layers: Layers = whole.iter().map(|_| Vec::new()).collect();

    for (region, original) in original.into_iter().enumerate() {
        for (layer, slices) in original.into_iter().enumerate() {
            let all = &mut layers[layer];
            all.push(("=region".to_owned(), Region::default()));
            all.extend(slices.into_iter().map(|area| ("slice".to_owned(), area)));
            let mut walls = walls[region][layer].clone();
            walls.infill.clear();
            walls.infill_without_overlap.clear();
            walls.gaps.clear();
            all.extend(named_walls(walls));
            let surfaces = surfaces[region][layer].iter();
            all.extend(surfaces.map(|surface| (surface_name(surface.kind).to_owned(), surface.region.clone())));
            all.extend(areas[region][layer].iter().cloned().map(named_area));
            all.extend(named_infill(fills[region][layer].clone()));
        }
    }

    for (layer, whole) in whole.into_iter().enumerate() {
        layers[layer].push(("=whole".to_owned(), Region::default()));
        layers[layer].extend(whole.into_iter().map(|area| ("whole".to_owned(), area)));
    }

    layers
}

pub fn compare(reference: &Path, folder: &Path, rounds: &str, models: &[&str]) -> Result<bool, Failure> {
    let models: Vec<TriangleMesh> = models.iter().map(|path| read_model(Path::new(path))).collect::<Result<_, _>>()?;
    let tasks = tasks(folder)?;

    // Those that this slicer can print for.
    let plans: Vec<(&Task, Plan)> = tasks
        .iter()
        .filter_map(|task| Some((task, Plan::from_settings(task.settings.clone()).ok()?)))
        .filter(|(_, plan)| plan.infill.raft_layers == 0 && !plan.infill.is_vase)
        // Shells between regions, which are not ported.
        .filter(|(task, _)| !texts_of(&task.settings).any(|(key, text)| key == "interface_shells" && text == "1"))
        .collect();

    compare_rounds(rounds.parse()?, |job, round| {
        let (_, plan) = &plans[round * 7 % plans.len()];

        compare_round(reference, job, &models, plan, round)
    })
}

/// An object of several in a print.
struct PlacedObject {
    made: MadeObject,
    parts: Vec<OwnedPart>,
    plan: Plan,
    own: OfObject,
    copies: Vec<Point>,
}

/// Compares the G-code of prints of several objects, each of them made of parts.
pub fn compare_prints(reference: &Path, folder: &Path, rounds: &str, models: &[&str]) -> Result<bool, Failure> {
    let models: Vec<TriangleMesh> = models.iter().map(|path| read_model(Path::new(path))).collect::<Result<_, _>>()?;
    let tasks = tasks(folder)?;

    compare_rounds(rounds.parse()?, |job, round| compare_print(reference, job, &models, &tasks, round))
}

/// Those with what the port does not have are skipped.
fn plan_of(task: &Task) -> Option<Plan> {
    let mut settings = task.settings.clone();
    settings.set("interface_shells", "0").ok()?;

    Plan::from_settings(settings).ok()
}

fn compare_print(
    reference: &Path,
    job: &Path,
    models: &[TriangleMesh],
    tasks: &[Task],
    round: usize,
) -> Result<Result<usize, String>, Failure> {
    let mut random = Random::new(round);
    let task = &tasks[round * 7 % tasks.len()];
    let Some(plan) = plan_of(task) else { return Ok(Ok(0)) };
    let mut objects: Vec<PlacedObject> = Vec::new();

    for place in cases::Part::several(0).into_iter().take(1 + random.below(3)) {
        let chosen = OF_OBJECTS[random.below(OF_OBJECTS.len())];
        let own = if random.below(2) == 0 { chosen } else { &[] };
        let Ok(of_object) = plan.for_object(own.iter().copied()) else { return Ok(Ok(0)) };
        let parts = random_parts(&mut random, models, |random, _| random_own(random));

        let mut made = match MadeObject::new(&of_object, &parts) {
            // OrcaSlicer refuses these too.
            Err(error) if error.to_string().ends_with(&ToolpathError::LineTooNarrow.to_string()) => return Ok(Ok(0)),
            made => made?,
        };

        let room =
            Place { bed: of_object.bed_around(&place.copies), size: size_around(&models[0], &of_object.regions) };
        made.add_supports(&of_object, &room)?;
        objects.push(PlacedObject { made, parts, plan: of_object, own, copies: place.copies });
    }

    let numbers = Plan::numbers(objects.iter().flat_map(|object| &object.made.plans));
    let mut numbers = numbers.into_iter();

    let regions: Vec<Vec<PrintedRegion>> = objects
        .iter()
        .map(|object| object.made.regions(numbers.by_ref().take(object.made.plans.len()).collect()))
        .collect();

    let printed: Vec<Object> = objects
        .iter()
        .zip(&regions)
        .map(|(object, regions)| Object { solid: object.made.solid(&object.copies), regions })
        .collect();

    let solids: Vec<Solid> = printed.iter().map(|object| object.solid).collect();
    let time = LocalTime { year: 2026, month: 3, day: 14, hour: 15, minute: 9, second: 26 };
    let facts = plan.facts("model", time, &solids)?;

    let Ok(custom) = plan.custom_gcode(&facts) else { return Ok(Ok(0)) };
    let custom = if task.asks_for_places { with_places(&plan)?.custom_gcode(&facts)? } else { custom };
    let actual = make_gcode(&printed, &plan.infill, &plan.gcode, &custom, &|| false)?;
    let layers = custom.before_layer.len().max(custom.timelapse.len()).max(custom.after_layer.len());

    let mut heights = Vec::new();
    let mut parts = Vec::new();
    let mut lines = String::new();
    let mut count = 0;

    for object in &objects {
        let first = heights.len();
        heights.extend(object.made.heights.middles());
        parts.push(cases::Part { layers: first..heights.len(), copies: object.copies.clone(), ears: Vec::new() });
        lines += &format!("text\tparts\t{count} {}\n", count + object.parts.len());
        lines += &format!("text\theight\t{:?}\n", object.made.model_height);
        object.parts.iter().for_each(|part| lines += &part.line());
        count += object.parts.len();
    }

    let own: Vec<_> = objects.iter().map(|object| own_texts(&plan, &object.plan, object.own)).collect();
    let print = Print { surfaces: plan.surfaces, walls: plan.walls, infill: plan.infill };
    let seams = Default::default();
    let stage =
        cases::Stage::Gcode(Box::new(cases::Job { print, gcode: plan.gcode.clone(), supports: None, parts, seams }));
    let case = cases::Case { name: "parts", mesh: models[0].clone(), stage, params: plan.regions, heights };
    let mut bytes = encode(&case);
    bytes.extend(settings_and_texts(&plan.settings, &custom, layers, task.asks_for_places).into_bytes());
    bytes.extend((own_lines(&own) + &lines).into_bytes());
    std::fs::write(job, bytes)?;

    let output = Command::new(reference).arg(job).output()?;

    if !output.status.success() {
        return Err(format!("the reference failed: {}", String::from_utf8_lossy(&output.stderr)).into());
    }

    if let Some(folder) = std::env::var_os("DUMP") {
        std::fs::write(Path::new(&folder).join("original.gcode"), &output.stdout)?;
        let text = [&actual.start[..], &actual.layers.join("=== part ===\n"), &actual.end].join("=== part ===\n");
        std::fs::write(Path::new(&folder).join("port.gcode"), text)?;
    }

    let expected = gcode::decode(std::str::from_utf8(&output.stdout)?);

    Ok(match difference(&expected, &gcode::named_gcode(actual)) {
        Outcome::Same(_) => Ok(objects.iter().map(|object| object.made.heights.count()).sum()),
        Outcome::NotMade(why) | Outcome::Different(why) => {
            let own: Vec<Vec<_>> =
                objects.iter().map(|object| object.parts.iter().map(|part| (part.kind, &part.own)).collect()).collect();

            Err(format!("{}: {why}\n    of {own:?}", task.name))
        }
    })
}

/// Gives how many layers there are, or what is different.
fn compare_round(
    reference: &Path,
    job: &Path,
    models: &[TriangleMesh],
    plan: &Plan,
    round: usize,
) -> Result<Result<usize, String>, Failure> {
    let mut random = Random::new(round);
    let parts = random_parts(&mut random, models, |random, _| random_own(random));

    let made = match MadeObject::new(plan, &parts) {
        // OrcaSlicer refuses these too.
        Err(error) if error.to_string().ends_with(&ToolpathError::LineTooNarrow.to_string()) => return Ok(Ok(0)),
        made => made?,
    };

    let heights = made.heights.middles();
    let params = &plan.regions;

    let mut bytes: Vec<u8> = Vec::new();
    [0, 0, heights.len() as u32, 0, 9].iter().for_each(|value: &u32| bytes.extend(value.to_ne_bytes()));
    let lengths = [params.closing_radius.into(), params.extra_offset.into(), params.resolution];
    let mut numbers = infill_numbers(&Print { surfaces: plan.surfaces, walls: plan.walls, infill: plan.infill });
    numbers.resize(NUMBERS, 0.0);
    let numbers = lengths.into_iter().chain(numbers).chain([0.0; 12]);
    numbers.for_each(|value: f64| bytes.extend(value.to_ne_bytes()));
    heights.iter().for_each(|value| bytes.extend(value.to_ne_bytes()));
    let settings = texts_of(&plan.settings).map(|(key, text)| format!("setting\t{key}\t{text}\n"));
    settings.for_each(|line| bytes.extend(line.into_bytes()));
    bytes.extend(format!("text\theight\t{:?}\n", height_of(&parts)).into_bytes());
    parts.iter().for_each(|part| bytes.extend(part.line().into_bytes()));
    std::fs::write(job, bytes)?;

    let output = Command::new(reference).arg(job).output()?;

    if !output.status.success() {
        return Err(format!("the reference failed: {}", String::from_utf8_lossy(&output.stderr)).into());
    }

    let expected = decode(std::str::from_utf8(&output.stdout)?)?;
    let own: Vec<_> = parts.iter().map(|part| (part.kind, &part.own)).collect();
    let actual = named(made);

    if expected.len() != actual.len() {
        return Err("the reference has other layers".into());
    }

    if let Some(folder) = std::env::var_os("DUMP") {
        dump(&Path::new(&folder).join("original"), &expected)?;
        dump(&Path::new(&folder).join("port"), &actual)?;
    }

    for (layer, (expected, actual)) in expected.iter().zip(&actual).enumerate() {
        let same = expected.iter().zip(actual).take_while(|(expected, actual)| expected == actual).count();

        if same < expected.len().max(actual.len()) {
            let region = actual[..same].iter().filter(|(name, _)| name == "=region").count();

            let near = |lines: &[(String, Region)]| -> String {
                let lines = lines.iter().skip(same.saturating_sub(1)).take(3);

                lines
                    .map(|(name, area)| format!("\n      {name} {:?}", area.outline.points))
                    .map(|line| line.chars().take(200).collect::<String>())
                    .collect()
            };

            return Ok(Err(format!(
                "layer {layer}, region {region}, line {same} of {own:?}\n    original{}\n    port{}",
                near(expected),
                near(actual)
            )));
        }
    }

    Ok(Ok(heights.len()))
}

/// Writes all layers, to look at them.
fn dump(path: &Path, layers: &Layers) -> std::io::Result<()> {
    let mut text = String::new();

    for (layer, lines) in layers.iter().enumerate() {
        text += &format!("== layer {layer}\n");

        for (name, area) in lines {
            text += name;
            area.polygons()
                .flat_map(|ring| &ring.points)
                .for_each(|point| text += &format!(" {},{}", point.x, point.y));
            text.push('\n');
        }
    }

    std::fs::write(path, text)
}
