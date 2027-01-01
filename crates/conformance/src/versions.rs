// SPDX-License-Identifier: AGPL-3.0-only

//! Compares two versions of OrcaSlicer with each other, to see which stages a new one changes, and how.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crabslicer_geometry::{Point, Polygon, Region};

use crate::cases::{Case, Stage, cases_for};
use crate::{Failure, Layers, canonical, decode, encode, gcode, read_model};

/// How far apart points may be that only differ by rounding: a hundred-thousandth of a millimeter.
const ROUNDING: i64 = 10;

/// From alike to not.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Likeness {
    Identical,

    /// In another order, or starting elsewhere.
    Reordered,

    /// But for points in the middle of a straight line.
    SameShape,
    Rounded,
    Different,
}

/// For each case, the layers by likeness, and the models that one of the programs could not do.
#[derive(Default)]
struct Row {
    layers: [usize; 5],
    failed: usize,
}

pub fn compare(old: &Path, new: &Path, models: &[&str]) -> Result<bool, Failure> {
    let only = std::env::var("ONLY").unwrap_or_default();
    let folder = std::env::temp_dir().join(format!("crabslicer-versions-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;

    let mut jobs = Vec::new();

    for model in models {
        let cases = cases_for(&read_model(Path::new(model))?).into_iter().enumerate();
        jobs.extend(cases.filter(|(_, case)| case.name.contains(&only)));
    }

    let rows = Mutex::new(BTreeMap::<(usize, &str), Row>::new());
    let next = AtomicUsize::new(0);

    // Each program takes several processors itself.
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some((number, case)) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let job = folder.join(format!("{:?}.bin", std::thread::current().id()));
                    let both = run(old, &job, case).and_then(|before| Ok((before, run(new, &job, case)?)));

                    let mut rows = rows.lock().unwrap();
                    let row = rows.entry((*number, case.name)).or_default();

                    match both {
                        Ok((before, after)) if before.len() == after.len() => {
                            for (before, after) in before.into_iter().zip(after) {
                                row.layers[likeness(before, after) as usize] += 1;
                            }
                        }
                        _ => row.failed += 1,
                    }
                }
            });
        }
    });

    std::fs::remove_dir_all(&folder)?;

    println!("| Case | Identical | Reordered | Same shape | Rounded | Different | Models that failed |");
    println!("|---|---|---|---|---|---|---|");
    let rows = rows.into_inner()?;

    for ((_, name), Row { layers, failed }) in &rows {
        let counts: Vec<String> = layers.iter().map(usize::to_string).collect();
        println!("| {name} | {} | {failed} |", counts.join(" | "));
    }

    Ok(rows.values().all(|row| row.failed == 0))
}

fn run(program: &Path, job: &Path, case: &Case) -> Result<Layers, Failure> {
    std::fs::write(job, encode(case))?;
    let output = Command::new(program).arg(job).output()?;

    if !output.status.success() {
        return Err(format!("{}", output.status).into());
    }

    let text = std::str::from_utf8(&output.stdout)?;

    if matches!(case.stage, Stage::Gcode(_)) {
        return Ok(gcode::decode(text));
    }

    let mut layers = decode(text)?;

    if matches!(&case.stage, Stage::Walls(params) if params.variable_width.is_some()) {
        layers.iter_mut().flatten().for_each(|(name, _)| *name = without_depth(name));
    }

    Ok(layers)
}

/// Up to 2.4.2, OrcaSlicer does not say how deep a wall of varying width is, and from 2.5 on it does.
fn without_depth(name: &str) -> String {
    let parts = name.split('/').enumerate().filter(|(index, _)| *index != 3);

    parts.map(|(_, part)| part).collect::<Vec<_>>().join("/")
}

fn likeness(before: Vec<(String, Region)>, after: Vec<(String, Region)>) -> Likeness {
    if before == after {
        return Likeness::Identical;
    }

    let (before, after) = (canonical(before), canonical(after));

    if before == after {
        return Likeness::Reordered;
    }

    let straightened = |layer: Vec<(String, Vec<Point>, Vec<Vec<Point>>)>| {
        let region = |outline: Vec<Point>, holes: Vec<Vec<Point>>| {
            Region::new(without_straight(outline), holes.into_iter().map(without_straight).collect())
        };

        canonical(layer.into_iter().map(|(name, outline, holes)| (name, region(outline, holes))).collect())
    };

    let (before, after) = (straightened(before), straightened(after));

    if before == after {
        return Likeness::SameShape;
    }

    let near = |before: &[Point], after: &[Point]| {
        before.len() == after.len()
            && before.iter().zip(after).all(|(a, b)| (a.x - b.x).abs() <= ROUNDING && (a.y - b.y).abs() <= ROUNDING)
    };

    let are_near = before.len() == after.len()
        && before.iter().zip(&after).all(|(before, after)| {
            before.0 == after.0
                && near(&before.1, &after.1)
                && before.2.len() == after.2.len()
                && before.2.iter().zip(&after.2).all(|(before, after)| near(before, after))
        });

    if are_near { Likeness::Rounded } else { Likeness::Different }
}

/// A closed line without the points that are straight between their neighbors, give or take a rounding.
fn without_straight(points: Vec<Point>) -> Polygon {
    let mut kept: Vec<Point> = Vec::new();

    for (index, &point) in points.iter().enumerate() {
        let before = kept.last().copied().unwrap_or(points[points.len() - 1]);
        let after = points[(index + 1) % points.len()];
        let (x, y) = ((after.x - before.x) as f64, (after.y - before.y) as f64);
        let (px, py) = ((point.x - before.x) as f64, (point.y - before.y) as f64);
        let is_between = (0.0..=x * x + y * y).contains(&(px * x + py * y));

        if !is_between || (px * y - py * x).abs() > 1.5 * x.hypot(y) {
            kept.push(point);
        }
    }

    Polygon { points: kept }
}
