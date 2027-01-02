// SPDX-License-Identifier: AGPL-3.0-only

//! Puts random objects together from parts, with pieces that are cut out and modifiers all over each other, and compares
//! which region of each layer is printed with which settings.

use std::collections::BTreeMap;
use std::f64::consts::TAU;
use std::fmt::Write;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use crabslicer_geometry::Region;
use crabslicer_mesh::{Transform, TriangleMesh};
use crabslicer_slicing::{Arrangement, Part, PartKind, RegionParams};

use crate::walls::NUMBERS;
use crate::{Failure, canonical, decode, read_model};

/// By the names that OrcaSlicer has for them.
pub type Own = BTreeMap<&'static str, String>;

const LAYER_HEIGHT: f32 = 0.7;

pub struct Random(u64);

impl Random {
    pub fn new(round: usize) -> Self {
        Self(0x9e37_79b9_7f4a_7c15_u64.wrapping_mul(2 * round as u64 + 1))
    }

    /// Below `limit`.
    pub fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;

        (self.0 >> 20) as usize % limit
    }

    pub fn between(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * self.below(1 << 20) as f64 / f64::from(1 << 20)
    }
}

pub struct OwnedPart {
    pub kind: PartKind,
    pub mesh: TriangleMesh,
    pub transform: Transform,
    pub own: Own,
}

impl OwnedPart {
    pub fn part(&self) -> Part<'_> {
        Part { kind: self.kind, mesh: &self.mesh, transform: self.transform }
    }

    /// As reference/parts.cpp reads it.
    pub fn line(&self) -> String {
        let kind = match self.kind {
            PartKind::Solid => "solid",
            PartKind::Negative => "negative",
            PartKind::Modifier => "modifier",
        };

        let TriangleMesh { vertices, triangles } = &self.mesh;
        let mut line = format!("text\tpart\t{kind} {} {} {}", self.own.len(), vertices.len(), triangles.len());

        self.transform.0.iter().flatten().for_each(|number| _ = write!(line, " {number:?}"));
        self.own.iter().for_each(|(key, text)| _ = write!(line, " {key} {}", text.replace(' ', "~")));
        vertices.iter().flatten().for_each(|number| _ = write!(line, " {number:?}"));
        triangles.iter().flatten().for_each(|corner| _ = write!(line, " {corner}"));

        line + "\n"
    }
}

/// With `sides` around, 2 mm wide and high, around the origin.
fn prism(sides: u32) -> TriangleMesh {
    let ring = |height: f32| {
        (0..sides).map(move |side| {
            let angle = (f64::from(side) + 0.5) / f64::from(sides) * TAU;

            [angle.cos() as f32, angle.sin() as f32, height]
        })
    };

    let vertices = ring(-1.0).chain(ring(1.0)).collect();

    let triangles = (0..sides).flat_map(|side| {
        let next = (side + 1) % sides;
        let walls = [[side, next, next + sides], [side, next + sides, side + sides]];
        let caps = (side > 0 && next > 0).then_some([[0, next, side], [sides, side + sides, next + sides]]);

        walls.into_iter().chain(caps.into_iter().flatten())
    });

    TriangleMesh::new(vertices, triangles.collect())
}

/// How far a mesh reaches from the middle, and where that is.
fn size_of(mesh: &TriangleMesh) -> ([f64; 3], f64) {
    let ends = |axis: usize| {
        let values = mesh.vertices.iter().map(|vertex| f64::from(vertex[axis]));

        (values.clone().fold(f64::MAX, f64::min), values.fold(f64::MIN, f64::max))
    };

    let ends = [ends(0), ends(1), ends(2)];

    (
        ends.map(|(low, high)| (low + high) / 2.0),
        ends.map(|(low, high)| (high - low) / 2.0).into_iter().fold(0.0, f64::max),
    )
}

/// `own` gives the settings of a part that is a modifier, or not.
pub fn random_parts(
    random: &mut Random,
    models: &[TriangleMesh],
    mut own: impl FnMut(&mut Random, bool) -> Own,
) -> Vec<OwnedPart> {
    let count = 1 + random.below(6);

    (0..count)
        .map(|index| {
            let kind = match random.below(8) {
                _ if index == 0 => PartKind::Solid,
                0..3 => PartKind::Solid,
                3..7 => PartKind::Modifier,
                _ => PartKind::Negative,
            };

            let mesh = match random.below(4) {
                0 => models[random.below(models.len())].clone(),
                1 => prism(24),
                _ => prism(4),
            };

            // Many sides of parts are in the same place, as they are when people put them together.
            let is_even = random.below(3) > 0;
            let (middle, reach) = size_of(&mesh);
            let round = |value: f64| if is_even { (value / 5.0).round() * 5.0 } else { value };
            let scale: [f64; 3] = std::array::from_fn(|_| round(random.between(2.0, 16.0)).max(2.0) / reach);
            let turn = if is_even { 0.0 } else { random.between(0.0, TAU) };
            let (sin, cos) = turn.sin_cos();

            let at = [0, 1, 2].map(|axis| {
                let to = round(random.between(-12.0, 12.0));

                if axis == 2 { to.abs() } else { to }
            });

            let rows =
                [[cos * scale[0], -sin * scale[1], 0.0], [sin * scale[0], cos * scale[1], 0.0], [0.0, 0.0, scale[2]]];

            let transform = Transform(std::array::from_fn(|axis| {
                let row = rows[axis];
                let moved: f64 = (0..3).map(|other| row[other] * middle[other]).sum();

                [row[0], row[1], row[2], at[axis] - moved]
            }));

            OwnedPart { kind, mesh, transform, own: own(random, kind == PartKind::Modifier) }
        })
        .collect()
}

pub fn arrange(parts: &[OwnedPart]) -> Arrangement<Own> {
    let bare: Vec<Part> = parts.iter().map(OwnedPart::part).collect();

    let settings_of = |index: usize, parent: Option<&Own>| {
        let mut all = parent.cloned().unwrap_or_default();
        all.extend(parts[index].own.clone());

        Ok::<_, std::convert::Infallible>(all)
    };

    let arrangement = Arrangement::new(&bare, settings_of, |own, other| own == other);

    match arrangement {
        Ok(arrangement) => arrangement,
        Err(never) => match never {},
    }
}

pub fn compare(reference: &Path, rounds: &str, models: &[&str]) -> Result<bool, Failure> {
    let models: Vec<TriangleMesh> = models.iter().map(|path| read_model(Path::new(path))).collect::<Result<_, _>>()?;

    compare_rounds(rounds.parse()?, |job, round| compare_round(reference, job, &models, round))
}

/// Compares many random objects, and tells how many are the same. `compare` is given a file to write to and the number of
/// the object, and gives how many layers that has, or what is different. With `ONLY=n`, it is just one of them.
pub fn compare_rounds(
    rounds: usize,
    compare: impl Fn(&Path, usize) -> Result<Result<usize, String>, Failure> + Sync,
) -> Result<bool, Failure> {
    let alone: Option<usize> = std::env::var("ONLY").ok().and_then(|round| round.parse().ok());
    let next = AtomicUsize::new(0);

    let work = || {
        let mut outcomes = Vec::new();
        let job = std::env::temp_dir().join(format!(
            "crabslicer-parts-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));

        loop {
            let round = next.fetch_add(1, Ordering::Relaxed);

            if round >= rounds {
                break;
            }

            if alone.is_none_or(|alone| alone == round) {
                let outcome = compare(&job, round).unwrap_or_else(|failure| Err(failure.to_string()));
                outcomes.push((round, outcome));
            }
        }

        let _ = std::fs::remove_file(&job);

        outcomes
    };

    let workers = std::thread::available_parallelism().map_or(1, |count| count.get().div_ceil(2));

    let outcomes: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..workers).map(|_| scope.spawn(work)).collect();

        threads.into_iter().flat_map(|thread| thread.join().unwrap_or_default()).collect()
    });

    let layers: usize = outcomes.iter().filter_map(|(_, outcome)| outcome.as_ref().ok()).sum();
    let mut different: Vec<_> =
        outcomes.iter().filter_map(|(round, outcome)| Some((round, outcome.as_ref().err()?))).collect();
    different.sort();

    for (round, failure) in different.iter().take(10) {
        println!("DIFFER object {round}: {failure}");
    }

    println!("{} objects, {layers} layers identical, {} objects differ", outcomes.len(), different.len());

    Ok(different.is_empty())
}

/// Gives how many layers there are, or what is different.
fn compare_round(
    reference: &Path,
    job: &Path,
    models: &[TriangleMesh],
    round: usize,
) -> Result<Result<usize, String>, Failure> {
    let mut random = Random::new(round);

    let parts = random_parts(&mut random, models, |random, _| {
        let mut own = Own::new();

        if random.below(2) == 0 {
            own.insert("wall_loops", (3 + random.below(2)).to_string());
        }

        if random.below(3) == 0 {
            own.insert("sparse_infill_density", format!("{}%", 30 + 10 * random.below(2)));
        }

        own
    });

    let heights: Vec<f32> = (0..45).map(|layer| (layer as f32 + 0.5) * LAYER_HEIGHT).collect();
    let params = RegionParams { closing_radius: 0.049, resolution: 0.0025, ..RegionParams::default() };
    let bare: Vec<Part> = parts.iter().map(OwnedPart::part).collect();
    let regions = arrange(&parts).slice(&bare, &heights, &params, &|| false)?;

    let mut bytes: Vec<u8> = Vec::new();
    [0, 0, heights.len() as u32, 0, 8].iter().for_each(|value: &u32| bytes.extend(value.to_ne_bytes()));
    let lengths = [params.closing_radius.into(), params.extra_offset.into(), params.resolution];
    let numbers = lengths.into_iter().chain([0.0; NUMBERS]).chain([0.0; 12]);
    numbers.for_each(|value: f64| bytes.extend(value.to_ne_bytes()));
    heights.iter().for_each(|value| bytes.extend(value.to_ne_bytes()));
    parts.iter().for_each(|part| bytes.extend(part.line().into_bytes()));
    std::fs::write(job, bytes)?;

    let output = Command::new(reference).arg(job).output()?;

    if !output.status.success() {
        return Err(format!("the reference failed: {}", String::from_utf8_lossy(&output.stderr)).into());
    }

    let expected = decode(std::str::from_utf8(&output.stdout)?)?;

    if expected.len() != heights.len() {
        return Err("the reference has other layers".into());
    }

    for (layer, expected) in expected.into_iter().enumerate() {
        let named = |(number, region): (usize, &Vec<Vec<Region>>)| {
            region[layer].iter().map(move |area| (format!("region/{number}"), area.clone())).collect::<Vec<_>>()
        };

        let actual: Vec<_> = regions.iter().enumerate().flat_map(named).collect();

        if actual != expected {
            let kinds: Vec<PartKind> = parts.iter().map(|part| part.kind).collect();
            let is_same = canonical(actual.clone()) == canonical(expected.clone());
            let order = if is_same { ", only in another order or starting elsewhere" } else { "" };

            return Ok(Err(format!(
                "layer {layer} of {kinds:?}{order}\n    original {}\n    port     {}",
                brief(&expected),
                brief(&actual)
            )));
        }
    }

    Ok(Ok(heights.len()))
}

fn brief(regions: &[(String, Region)]) -> String {
    regions
        .iter()
        .map(|(name, area)| {
            format!("{name}: {:?}", area.outline.points.iter().map(|point| (point.x, point.y)).collect::<Vec<_>>())
        })
        .collect::<Vec<_>>()
        .join("; ")
        .chars()
        .take(600)
        .collect()
}
