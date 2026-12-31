// SPDX-License-Identifier: AGPL-3.0-only

//! Runs a stage of the port and the original OrcaSlicer code on the same input, and says where they differ.
//!
//!     crabslicer-conformance compare <reference program> <model>...
//!     crabslicer-conformance print <model>...
//!     crabslicer-conformance clip <reference program> <rounds>

mod cases;
mod clip;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use crabslicer_geometry::{Point, Polygon, Region};
use crabslicer_mesh::{TriangleMesh, read_obj, read_stl};
use crabslicer_slicing::{SlicingMode, Surface, SurfaceKind, SurfaceParams, find_surfaces, slice_mesh, slice_regions};

use cases::{Case, Stage};

type Failure = Box<dyn std::error::Error>;
/// Contours, too, are regions here: ones without holes. The word is what the reference calls the region.
type Layers = Vec<Vec<(&'static str, Region)>>;

const PLAIN: &str = "contour";

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();

    let outcome = match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["compare", reference, ref models @ ..] if !models.is_empty() => compare(Path::new(reference), models),
        ["print", ref models @ ..] if !models.is_empty() => print(models),
        ["clip", reference, rounds] => clip::compare(Path::new(reference), rounds),
        _ => Err("usage: crabslicer-conformance compare <reference program> <model>... | print <model>... | \
                  clip <reference program> <rounds>"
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

fn run_port(case: &Case) -> Result<Layers, Failure> {
    if matches!(case.stage, Stage::Contours) {
        let layers = slice_mesh(&case.mesh, &case.heights, &case.params.slice, &|| false)?;
        let to_region = |contour| (PLAIN, Region::new(contour, Vec::new()));

        return Ok(layers.into_iter().map(|layer| layer.into_iter().map(to_region).collect()).collect());
    }

    let layers = slice_regions(&case.mesh, &case.heights, &case.params, &|| false)?;

    let Stage::Surfaces(params) = &case.stage else {
        return Ok(layers.into_iter().map(|layer| layer.into_iter().map(|region| (PLAIN, region)).collect()).collect());
    };

    let surfaces = find_surfaces(&layers, params, &|| false)?;

    Ok(surfaces.into_iter().map(|layer| layer.into_iter().map(named).collect()).collect())
}

fn named(surface: Surface) -> (&'static str, Region) {
    let name = match surface.kind {
        SurfaceKind::Top => "top",
        SurfaceKind::Bottom => "bottom",
        SurfaceKind::Bridge => "bridge",
        SurfaceKind::Internal => "internal",
    };

    (name, surface.region)
}

/// What the reference reads: the two widths, the walls, the support, the second bridge layer, and the vase's layers.
fn surface_numbers(params: &SurfaceParams) -> [f64; 6] {
    [
        params.outer_wall_width.into(),
        params.inner_wall_width.into(),
        params.walls.into(),
        f64::from(u8::from(params.is_fully_supported)),
        f64::from(u8::from(params.has_second_bridge_layer)),
        params.vase_bottom_layers.map_or(-1.0, |count| count as f64),
    ]
}

fn print_polygon(kind: &str, polygon: &Polygon) {
    let points: Vec<String> = polygon.points.iter().map(|point| format!("{},{}", point.x, point.y)).collect();
    println!("{kind} {}", points.join(" "));
}

/// Prints the port's own contours, in the reference program's format, so that two builds can be compared.
fn print(models: &[&str]) -> Result<bool, Failure> {
    for model in models {
        for case in cases::cases_for(&read_model(Path::new(model))?) {
            println!("case {}", case.name);

            for layer in run_port(&case)? {
                println!("layer");

                for (name, region) in layer {
                    print_polygon(name, &region.outline);
                    region.holes.iter().for_each(|hole| print_polygon("hole", hole));
                }
            }
        }
    }

    Ok(true)
}

#[derive(Default)]
struct Tally {
    cases: usize,
    layers: usize,
    contours: usize,
    identical: usize,
    same_contours: usize,
    different: usize,
}

fn compare(reference: &Path, models: &[&str]) -> Result<bool, Failure> {
    let folder = std::env::temp_dir().join(format!("crabslicer-conformance-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;

    let mut tally = Tally::default();

    for model in models {
        let name = Path::new(model).file_name().unwrap_or_default().to_string_lossy();
        let before = tally.different;

        for case in cases::cases_for(&read_model(Path::new(model))?) {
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

    Ok(tally.different == 0 && tally.contours > 0)
}

fn compare_case(reference: &Path, job: &PathBuf, model: &str, case: &Case, tally: &mut Tally) -> Result<(), Failure> {
    std::fs::write(job, encode(case))?;

    let output = Command::new(reference).arg(job).output()?;

    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        return Err(format!("{model}, {}: the reference failed ({}): {message}", case.name, output.status).into());
    }

    let expected = decode(std::str::from_utf8(&output.stdout)?)?;
    let actual = run_port(case)?;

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

        if canonical(expected) == canonical(actual) {
            tally.same_contours += 1;
            continue;
        }

        tally.different += 1;

        if tally.different <= 40 {
            let height = case.heights[index];
            println!(
                "  {model}, {}: layer {index} at {height} mm: {actual_count} areas, reference {expected_count}",
                case.name
            );
        }
    }

    Ok(())
}

/// A region's name, outline and holes.
type Canonical = (&'static str, Vec<Point>, Vec<Vec<Point>>);

/// The same contours always give the same list, whatever their order and wherever each starts.
fn canonical(regions: Vec<(&'static str, Region)>) -> Vec<Canonical> {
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
    };
    let surfaces = match &case.stage {
        Stage::Surfaces(params) => surface_numbers(params),
        _ => [0.0; 6],
    };
    let [vertices, triangles, heights] =
        [case.mesh.vertices.len(), case.mesh.triangles.len(), case.heights.len()].map(|count| count as u32);
    let lengths = [case.params.closing_radius.into(), case.params.extra_offset.into(), case.params.resolution];

    let mut bytes = Vec::new();
    [vertices, triangles, heights, mode, stage].iter().for_each(|value: &u32| bytes.extend(value.to_ne_bytes()));
    lengths.iter().chain(&surfaces).for_each(|value: &f64| bytes.extend(value.to_ne_bytes()));
    case.params.slice.transform.0.iter().flatten().for_each(|value| bytes.extend(value.to_ne_bytes()));
    case.mesh.vertices.iter().flatten().for_each(|value| bytes.extend(value.to_ne_bytes()));
    case.mesh.triangles.iter().flatten().for_each(|value| bytes.extend(value.to_ne_bytes()));
    case.heights.iter().for_each(|value| bytes.extend(value.to_ne_bytes()));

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
            kind => {
                let names = [PLAIN, "top", "bottom", "bridge", "internal"];
                let name =
                    names.into_iter().find(|&name| name == kind).ok_or("unexpected output from the reference")?;
                layer.push((name, Region::new(polygon, Vec::new())));
            }
        }
    }

    Ok(layers)
}
