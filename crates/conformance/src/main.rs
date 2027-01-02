// SPDX-License-Identifier: AGPL-3.0-only

//! Runs a stage of the port and the original OrcaSlicer code on the same input, and says where they differ.
//!
//!     crabslicer-conformance compare <reference program> <model>...
//!     crabslicer-conformance print <model>...
//!     crabslicer-conformance versions <old reference program> <new reference program> <model>...
//!     crabslicer-conformance clip <reference program> <rounds> [<kind>...]
//!     crabslicer-conformance profiles <reference program> <folder of profiles>
//!     crabslicer-conformance projects <reference program> <3MF file>...
//!     crabslicer-conformance whole <reference program> <folder of profiles> <model>
//!     crabslicer-conformance parts <reference program> <rounds> <model>...
//!     crabslicer-conformance regions <reference program> <folder of profiles> <rounds> <model>...
//!     crabslicer-conformance prints <reference program> <folder of profiles> <rounds> <model>...
//!     crabslicer-conformance times <reference program> <folder of profiles> <model> <rounds>
//!
//! With `ONLY=infill` in the environment, only the cases with that in their names are compared. With
//! `DUMP=folder`, both sides of the first layer that differs are written there.

mod asked;
mod cases;
mod clip;
mod gcode;
mod infill;
mod parts;
mod profiles;
mod project;
mod regions;
mod supports;
mod times;
mod versions;
mod walls;
mod whole;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use crabslicer_gcode::{CustomGcode, Object, make_gcode};
use crabslicer_geometry::{Point, Polygon, Region};
use crabslicer_mesh::{TriangleMesh, read_obj, read_stl};
use crabslicer_slicing::{
    ExpansionDirection, ExpansionLines, LayerHeights, SlicingMode, Surface, SurfaceKind, SurfaceParams, find_surfaces,
    slice_mesh, slice_regions,
};
use crabslicer_supports::{Model, ModelRegion, SupportParams, draw_supports, find_support_areas};
use crabslicer_toolpaths::{InfillParams, find_fill_areas, make_infill, make_walls};

use cases::{Case, Job, Part, Stage};
use gcode::{MadePart, gcode_numbers, lines_with_supports, named_gcode, part_lines};
use infill::{infill_numbers, named_area, named_infill};
use supports::{Place, Supported, bed_line, named_lines, named_supports, size_around, size_line, support_lines};
use walls::{NUMBERS, named_walls, wall_numbers};

type Failure = Box<dyn std::error::Error>;
/// Contours, too, are regions here: ones without holes. The word is what the reference calls the region.
type Layers = Vec<Vec<(String, Region)>>;

const PLAIN: &str = "contour";

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();

    let outcome = match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["compare", reference, ref models @ ..] if !models.is_empty() => compare(Path::new(reference), models),
        ["print", ref models @ ..] if !models.is_empty() => print(models),
        ["versions", old, new, ref models @ ..] if !models.is_empty() => {
            versions::compare(Path::new(old), Path::new(new), models)
        }
        ["profiles", reference, folder] => {
            profiles::compare_all(Path::new(reference), Path::new(folder))
        }
        ["projects", reference, ref files @ ..] if !files.is_empty() => {
            project::compare(Path::new(reference), files)
        }
        ["whole", reference, folder, model] => {
            whole::compare(Path::new(reference), Path::new(folder), Path::new(model))
        }
        ["times", reference, folder, model, rounds] => {
            times::compare(Path::new(reference), Path::new(folder), Path::new(model), rounds)
        }
        ["parts", reference, rounds, ref models @ ..] if !models.is_empty() => {
            parts::compare(Path::new(reference), rounds, models)
        }
        ["regions", reference, folder, rounds, ref models @ ..] if !models.is_empty() => {
            regions::compare(Path::new(reference), Path::new(folder), rounds, models)
        }
        ["prints", reference, folder, rounds, ref models @ ..] if !models.is_empty() => {
            regions::compare_prints(Path::new(reference), Path::new(folder), rounds, models)
        }
        ["clip", reference, rounds, ref kinds @ ..] => clip::compare(Path::new(reference), rounds, kinds),
        _ => Err("usage: crabslicer-conformance compare <reference program> <model>... | print <model>... | \
                  versions <old reference program> <new reference program> <model>... | \
                  clip <reference program> <rounds> [<kind>...] | parts <reference program> <rounds> <model>... | regions|prints <reference program> <folder> <rounds> <model>... | \
                  projects <reference program> <3MF file>... | profiles <reference program> <folder> | whole <reference program> <folder> <model> | \
                  times <reference program> <folder> <model> <rounds>"
            .into()),
    };

    match outcome {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(failure) => {
            eprintln!("{failure}");

            ExitCode::from(2)
        }
    }
}

fn read_model(path: &Path) -> Result<TriangleMesh, Failure> {
    let bytes = std::fs::read(path)?;
    let is_obj = path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("obj"));

    Ok(if is_obj { read_obj(&String::from_utf8_lossy(&bytes))? } else { read_stl(&bytes)? })
}

/// However the model is cut, the lines are for layers of these heights.
fn even_heights(params: &InfillParams, supports: Option<&SupportParams>, count: usize) -> LayerHeights {
    match supports.filter(|supports| supports.raft.is_some()) {
        Some(supports) => {
            LayerHeights::even(params.layer_height, params.layer_height, count).raised(supports.model_bottom())
        }
        None => LayerHeights::even(params.first_layer_height, params.layer_height, count),
    }
}

fn run_port(case: &Case) -> Result<Layers, Failure> {
    if matches!(case.stage, Stage::Contours) {
        let layers = slice_mesh(&case.mesh, &case.heights, &case.params.slice, &|| false)?;
        let to_region = |contour| (PLAIN.to_owned(), Region::new(contour, Vec::new()));

        return Ok(layers.into_iter().map(|layer| layer.into_iter().map(to_region).collect()).collect());
    }

    let layers = slice_regions(&case.mesh, &case.heights, &case.params, &|| false)?;

    match &case.stage {
        Stage::Surfaces(params) => {
            let surfaces = find_surfaces(&layers, params, &|| false)?;

            Ok(surfaces.into_iter().map(|layer| layer.into_iter().map(named).collect()).collect())
        }
        Stage::Walls(params) => Ok(make_walls(&layers, params, &|| false)?.into_iter().map(named_walls).collect()),
        Stage::Areas(print) | Stage::Fills(print) => {
            let heights = even_heights(&print.infill, None, layers.len());
            let surfaces = find_surfaces(&layers, &print.surfaces, &|| false)?;
            let walls = make_walls(&layers, &print.walls, &|| false)?;
            let areas = find_fill_areas(&layers, &heights, &surfaces, &walls, &print.infill, &|| false)?;

            let fills = if matches!(case.stage, Stage::Fills(_)) {
                make_infill(&areas, &heights, &print.infill, &|| false)?
            } else {
                vec![Vec::new(); areas.len()]
            };

            let named = |(areas, fills): (Vec<_>, Vec<_>)| {
                areas.into_iter().map(named_area).chain(named_infill(fills)).collect()
            };

            Ok(areas.into_iter().zip(fills).map(named).collect())
        }
        Stage::Gcode(settings) => {
            let Job { print, gcode, supports, parts, seams } = &**settings;
            let heights = |part: &Part| even_heights(&print.infill, supports.as_ref(), part.layers.len());

            let surface = match gcode.seam_position.needs_surface() {
                true => Some(seams.surface(&case.mesh, &case.params.slice)?),
                false => None,
            };

            let parts: Vec<MadePart> = parts
                .iter()
                .map(|part| {
                    let (middle, copy) = (gcode.position, part.copies.first().copied().unwrap_or_default());
                    let place = Point::new(middle.x + copy.x, middle.y + copy.y);
                    let around = |corner: &Point| Point::new(corner.x - place.x, corner.y - place.y);
                    let bed = gcode.bed.iter().map(around).collect();
                    let place = Place { bed, size: size_around(&case.mesh, &case.params) };

                    MadePart::new(&layers, heights(part), None, part, print, supports.as_ref(), &place)?.with_seams(
                        seams,
                        &case.mesh,
                        &case.params.slice,
                        surface.as_ref(),
                    )
                })
                .collect::<Result<_, _>>()?;

            let regions: Vec<_> = parts.iter().map(MadePart::region).collect();
            let objects: Vec<Object> = parts.iter().zip(&regions).map(|(part, regions)| part.object(regions)).collect();

            Ok(named_gcode(make_gcode(&objects, &print.infill, gcode, &CustomGcode::default(), &|| false)?))
        }
        Stage::Supports(settings) => {
            let Supported { print, params, place, asked } = &**settings;
            let heights = even_heights(&print.infill, Some(params), layers.len());
            let surfaces = find_surfaces(&layers, &print.surfaces, &|| false)?;
            let walls = make_walls(&layers, &print.walls, &|| false)?;
            let areas = find_fill_areas(&layers, &heights, &surfaces, &walls, &print.infill, &|| false)?;
            let fills = make_infill(&areas, &heights, &print.infill, &|| false)?;

            let region = ModelRegion {
                layers: &layers,
                surfaces: &surfaces,
                walls: &walls,
                areas: &areas,
                fills: &fills,
                lines: print.lines(),
            };

            let model = Model {
                heights: &heights,
                layers: &layers,
                regions: &[region],
                bed: &place.bed,
                size: place.size,
                requests: &asked.requests(&case.mesh, &case.heights, &case.params.slice)?,
            };

            let supports = find_support_areas(&model, params, &|| false)?;
            let mut named = named_supports(supports.clone());
            named.append(&mut named_lines(draw_supports(&model, supports, params, &|| false)?));

            Ok(named)
        }
        _ => {
            let to_named = |layer: Vec<Region>| layer.into_iter().map(|region| (PLAIN.to_owned(), region)).collect();

            Ok(layers.into_iter().map(to_named).collect())
        }
    }
}

fn named(surface: Surface) -> (String, Region) {
    let name = match surface.kind {
        SurfaceKind::Top => "top",
        SurfaceKind::Bottom => "bottom",
        SurfaceKind::Bridge => "bridge",
        SurfaceKind::Internal => "internal",
    };

    (name.to_owned(), surface.region)
}

/// What the reference reads: the two widths, the walls, the support, the second bridge layer, the vase's layers, and how
/// tops grow.
fn surface_numbers(params: &SurfaceParams) -> Vec<f64> {
    let mut numbers = vec![
        params.outer_wall_width.into(),
        params.inner_wall_width.into(),
        params.walls.into(),
        f64::from(u8::from(params.is_fully_supported)),
        f64::from(u8::from(params.has_second_bridge_layer)),
        params.vase_bottom_layers.map_or(-1.0, |count| count as f64),
    ];

    numbers.extend(expansion_numbers(params));

    numbers
}

/// How far tops grow, how far from the walls they stay, where to, and then what only the surfaces by themselves need.
fn expansion_numbers(params: &SurfaceParams) -> [f64; 6] {
    params.top_expansion.map_or([0.0; 6], |expansion| {
        let direction = match expansion.direction {
            ExpansionDirection::Both => 0.0,
            ExpansionDirection::Inward => 1.0,
            ExpansionDirection::Outward => 2.0,
        };

        let has_one_wall = f64::from(u8::from(expansion.has_one_wall));
        let ExpansionLines { wall_spacing, top_width } = expansion.lines;

        [expansion.distance, expansion.margin, direction, has_one_wall, wall_spacing.into(), top_width.into()]
    })
}

/// In the reference program's format.
fn lines_of(layer: &[(String, Region)]) -> String {
    let line = |kind: &str, polygon: &Polygon| {
        let points: Vec<String> = polygon.points.iter().map(|point| format!("{},{}", point.x, point.y)).collect();

        format!("{kind} {}\n", points.join(" "))
    };

    layer
        .iter()
        .flat_map(|(name, region)| {
            std::iter::once(line(name, &region.outline)).chain(region.holes.iter().map(move |hole| line("hole", hole)))
        })
        .collect()
}

/// Prints the port's own contours, in the reference program's format, so that two builds can be compared.
fn print(models: &[&str]) -> Result<bool, Failure> {
    for model in models {
        for case in cases::cases_for(&read_model(Path::new(model))?) {
            println!("case {}", case.name);

            for layer in run_port(&case)? {
                println!("layer");

                print!("{}", lines_of(&layer));
            }
        }
    }

    Ok(true)
}

/// What the original says of trees for a model that is about a metre from the origin.
pub const TOO_FAR: &str = "Coordinate outside allowed range";

#[derive(Default)]
struct Tally {
    cases: usize,
    layers: usize,
    contours: usize,
    identical: usize,
    same_contours: usize,
    different: usize,

    /// Cases that the original cannot do, since the model is too far from the origin for it.
    given_up: usize,

    /// By the name of the case.
    different_in: BTreeMap<String, usize>,
}

fn compare(reference: &Path, models: &[&str]) -> Result<bool, Failure> {
    let folder = std::env::temp_dir().join(format!("crabslicer-conformance-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;

    let mut tally = Tally::default();
    let only = std::env::var("ONLY").unwrap_or_default();

    for model in models {
        let name = Path::new(model).file_name().unwrap_or_default().to_string_lossy();
        let before = tally.different;

        for case in cases::cases_for(&read_model(Path::new(model))?) {
            if !case.name.contains(&only) {
                continue;
            }

            compare_case(reference, &folder.join("job.bin"), &name, &case, &mut tally)?;
        }

        println!("{} {name}", if tally.different == before { "same  " } else { "DIFFER" });
    }

    std::fs::remove_dir_all(&folder)?;

    println!(
        "\n{} models, {} cases, {} layers, {} contours\n{} layers identical, {} with the same contours in another \
         order or starting elsewhere, {} different",
        models.len(),
        tally.cases,
        tally.layers,
        tally.contours,
        tally.identical,
        tally.same_contours,
        tally.different
    );

    if tally.given_up > 0 {
        println!("{} more cases are too far from the origin for OrcaSlicer", tally.given_up);
    }

    for (case, different) in &tally.different_in {
        println!("  {different} different in {case}");
    }

    Ok(tally.different == 0 && tally.contours > 0)
}

fn compare_case(reference: &Path, job: &PathBuf, model: &str, case: &Case, tally: &mut Tally) -> Result<(), Failure> {
    std::fs::write(job, encode(case))?;

    let output = Command::new(reference).arg(job).output()?;

    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);

        if message.contains(TOO_FAR) {
            tally.given_up += 1;

            return Ok(());
        }

        return Err(format!("{model}, {}: the reference failed ({}): {message}", case.name, output.status).into());
    }

    let text = std::str::from_utf8(&output.stdout)?;
    let mut expected = if matches!(case.stage, Stage::Gcode(_)) { gcode::decode(text) } else { decode(text)? };
    let mut actual = run_port(case)?;

    // Supports have layers of their own, and more or fewer of them are a difference like any other.
    if matches!(case.stage, Stage::Supports(_) | Stage::Gcode(_)) {
        let count = expected.len().max(actual.len());
        expected.resize(count, Vec::new());
        actual.resize(count, Vec::new());
    }

    if expected.len() != actual.len() {
        return Err(format!("{model}, {}: {} layers, not {}", case.name, actual.len(), expected.len()).into());
    }

    tally.cases += 1;

    for (index, (expected, actual)) in expected.into_iter().zip(actual).enumerate() {
        tally.layers += 1;
        tally.contours += expected.iter().map(|(_, region)| 1 + region.holes.len()).sum::<usize>();

        if expected == actual {
            tally.identical += 1;
            continue;
        }

        let (expected_count, actual_count) = (expected.len(), actual.len());

        // Of walls and what comes after them, the order and the starts matter.
        if matches!(case.stage, Stage::Contours | Stage::Regions | Stage::Surfaces(_))
            && canonical(expected.clone()) == canonical(actual.clone())
        {
            tally.same_contours += 1;
            continue;
        }

        tally.different += 1;

        if let Some(folder) = std::env::var_os("DUMP").filter(|_| tally.different == 1) {
            let folder = PathBuf::from(folder);
            std::fs::write(folder.join("job.bin"), encode(case))?;
            std::fs::write(folder.join("expected.txt"), lines_of(&expected))?;
            std::fs::write(folder.join("actual.txt"), lines_of(&actual))?;
        }

        let in_case = tally.different_in.entry(case.name.to_string()).or_default();
        *in_case += 1;

        if *in_case <= 2 {
            // G-code has a part before the first layer and one after the last.
            println!(
                "  {model}, {}: part {index} of {}: {actual_count} entries, reference {expected_count}",
                case.name,
                case.heights.len()
            );
        }
    }

    Ok(())
}

/// A region's name, outline and holes.
type Canonical = (String, Vec<Point>, Vec<Vec<Point>>);

/// The same contours always give the same list, whatever their order and wherever each starts.
fn canonical(regions: Vec<(String, Region)>) -> Vec<Canonical> {
    let mut regions: Vec<_> = regions
        .into_iter()
        .map(|(name, region)| {
            let mut holes: Vec<_> = region.holes.into_iter().map(from_smallest).collect();
            holes.sort();

            (name, from_smallest(region.outline), holes)
        })
        .collect();

    regions.sort();

    regions
}

fn from_smallest(polygon: Polygon) -> Vec<Point> {
    let points = polygon.points;
    let smallest = points.iter().min().copied();

    // A point may occur twice, so every start at the smallest one is tried.
    (0..points.len())
        .filter(|&start| Some(points[start]) == smallest)
        .map(|start| [&points[start..], &points[..start]].concat())
        .min()
        .unwrap_or_default()
}

/// What reference/slice_mesh.cpp reads.
fn encode(case: &Case) -> Vec<u8> {
    let mode = match case.params.slice.mode {
        SlicingMode::Regular => 0,
        SlicingMode::EvenOdd => 1,
        SlicingMode::Positive => 2,
        SlicingMode::PositiveLargestContour => 3,
    };

    let stage = match case.stage {
        Stage::Contours => 0,
        Stage::Regions => 1,
        Stage::Surfaces(_) => 2,
        Stage::Walls(_) => 3,
        Stage::Areas(_) => 4,
        Stage::Fills(_) => 5,
        Stage::Gcode(_) => 6,
        Stage::Supports(_) => 7,
    };

    let mut settings = match &case.stage {
        Stage::Surfaces(params) => surface_numbers(params),
        Stage::Walls(params) => wall_numbers(params),
        Stage::Areas(print) | Stage::Fills(print) => infill_numbers(print),
        Stage::Gcode(settings) => gcode_numbers(&settings.print, &settings.gcode),
        Stage::Supports(settings) => infill_numbers(&settings.print),
        _ => Vec::new(),
    };

    assert!(settings.len() <= NUMBERS, "the reference reads fewer numbers than {}", settings.len());
    settings.resize(NUMBERS, 0.0);

    let [vertices, triangles, heights] =
        [case.mesh.vertices.len(), case.mesh.triangles.len(), case.heights.len()].map(|count| count as u32);

    let lengths = [case.params.closing_radius.into(), case.params.extra_offset.into(), case.params.resolution];

    let mut bytes = Vec::new();
    [vertices, triangles, heights, mode, stage].iter().for_each(|value: &u32| bytes.extend(value.to_ne_bytes()));
    lengths.iter().chain(&settings).for_each(|value: &f64| bytes.extend(value.to_ne_bytes()));
    case.params.slice.transform.0.iter().flatten().for_each(|value| bytes.extend(value.to_ne_bytes()));
    case.mesh.vertices.iter().flatten().for_each(|value| bytes.extend(value.to_ne_bytes()));
    case.mesh.triangles.iter().flatten().for_each(|value| bytes.extend(value.to_ne_bytes()));
    case.heights.iter().for_each(|value| bytes.extend(value.to_ne_bytes()));

    match &case.stage {
        Stage::Gcode(job) => {
            let size = size_line(size_around(&case.mesh, &case.params));
            bytes.extend((part_lines(&job.parts) + &size.repeat(job.parts.len())).into_bytes());

            bytes.extend(job.seams.lines().into_bytes());

            if let Some(supports) = &job.supports {
                bytes.extend(lines_with_supports(&job.print, &job.gcode, supports).into_bytes());
            }
        }
        Stage::Supports(settings) => {
            let Supported { print, params, place, asked } = &**settings;
            let lines =
                [support_lines(print, params), bed_line(&place.bed), size_line(place.size), asked.lines()].concat();
            bytes.extend(lines.into_bytes());
        }
        _ => {}
    }

    bytes
}

fn decode(text: &str) -> Result<Layers, Failure> {
    let mut layers = Layers::new();

    for line in text.lines() {
        if line == "layer" {
            layers.push(Vec::new());
            continue;
        }

        let (kind, points) = line.split_once(' ').unwrap_or((line, ""));
        let mut polygon = Polygon::default();

        for pair in points.split_ascii_whitespace() {
            let (x, y) = pair.split_once(',').ok_or("unexpected point from the reference")?;
            polygon.points.push(Point::new(x.parse()?, y.parse()?));
        }

        let layer = layers.last_mut().ok_or("a contour outside any layer")?;

        match kind {
            "hole" => layer.last_mut().ok_or("a hole outside any contour")?.1.holes.push(polygon),
            kind => layer.push((kind.to_owned(), Region::new(polygon, Vec::new()))),
        }
    }

    Ok(layers)
}
