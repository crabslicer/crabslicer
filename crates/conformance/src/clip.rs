// SPDX-License-Identifier: AGPL-3.0-only

//! Clips and offsets random polygons that cross themselves and each other, with every setting, and finds the tops and
//! bottoms of layers made of them.
//!
//! Without the `system-math` feature a few in a million differ, by a point rounded the other way.

use std::fmt::Write;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use crabslicer_clipper::{
    ClipError, Clipper, Corner, FillRule, Node, Operation, Role, Tree, offset, offset_to_regions, offset_twice,
    simplify, unite,
};
use crabslicer_geometry::{Point, Polygon, Region};
use crabslicer_slicing::{SliceError, SurfaceParams, find_surfaces};

use crate::{Failure, PLAIN, canonical, decode, named};

/// Few enough for one run of the reference to be quick to repeat.
const CASES_PER_ROUND: usize = 5000;

const KINDS: [&str; 9] = [
    "paths",
    "strictly simple",
    "tree",
    "open paths",
    "offset",
    "offset to regions",
    "offset twice",
    "simplify",
    "surfaces",
];
const OPERATIONS: [Operation; 4] = [Operation::Intersection, Operation::Union, Operation::Difference, Operation::Xor];
const RULES: [FillRule; 4] = [FillRule::EvenOdd, FillRule::NonZero, FillRule::Positive, FillRule::Negative];

struct Case {
    kind: usize,
    operation: usize,
    rule: usize,
    corner: usize,
    /// The miter limit, the arc tolerance, or how far to simplify.
    limit: f64,
    deltas: [f32; 2],
    subject: Vec<Polygon>,
    clip: Vec<Polygon>,
}

struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 8) % limit
    }

    fn polygons(&mut self, count: u64, grid: u64) -> Vec<Polygon> {
        (0..count).map(|_| self.polygon(grid)).collect()
    }

    fn polygon(&mut self, grid: u64) -> Polygon {
        let mut coordinate = || self.below(grid + 1) as i64 - grid as i64 / 2;
        let mut point = Point::new(coordinate(), coordinate());
        let mut points = vec![point];
        // Sides along the axes meet and overlap far more often than others do.
        let is_stepped = self.below(3) == 0;

        for index in 0..self.below(14) + 2 {
            let next = self.below(grid + 1) as i64 - grid as i64 / 2;

            match is_stepped {
                true if index % 2 == 0 => point.x = next,
                true => point.y = next,
                false => point = Point::new(next, self.below(grid + 1) as i64 - grid as i64 / 2),
            }

            points.push(point);
        }

        Polygon::new(points)
    }

    fn case(&mut self) -> Case {
        // Small grids make points and edges coincide; the largest is a kilometre.
        let grid = [6, 16, 1000, 100_000_000, 1_000_000_000_000][self.below(5) as usize];
        let (kind, corner) = (self.below(KINDS.len() as u64) as usize, self.below(3) as usize);
        let mut delta = || (self.below(2001) as f32 / 1000.0 - 1.0) * (grid as f32 / 4.0).max(6.0);
        let deltas = [delta(), delta()];
        let size = f64::from(deltas[0].abs().max(deltas[1].abs()));

        let limit = match (kind, corner) {
            (7, _) => grid as f64 * self.below(100) as f64 / 1000.0,
            (_, 1) => size * (self.below(100) + 1) as f64 / 1000.0,
            _ => 1.0 + self.below(40) as f64 / 10.0,
        };
        let (subject_count, clip_count) = (self.below(4) + 1, if kind < 4 || kind == 8 { self.below(4) } else { 0 });

        Case {
            kind,
            operation: self.below(4) as usize,
            rule: self.below(4) as usize,
            corner,
            limit,
            deltas,
            subject: self.polygons(subject_count, grid),
            clip: self.polygons(clip_count, grid),
        }
    }
}

/// What reference/clip.cpp reads.
fn encode(cases: &[Case]) -> String {
    let mut text = format!("{}\n", cases.len());

    for case in cases {
        let Case { kind, operation, rule, corner, limit, deltas: [first, second], .. } = case;
        let _ = write!(text, "{kind} {operation} {rule} {corner} {limit} {first} {second}");

        for polygons in [&case.subject, &case.clip] {
            let _ = write!(text, " {}", polygons.len());

            for polygon in polygons {
                let _ = write!(text, " {}", polygon.points.len());
                polygon.points.iter().for_each(|point| {
                    let _ = write!(text, " {} {}", point.x, point.y);
                });
            }
        }

        text.push('\n');
    }

    text
}

fn without_holes(polygons: Vec<Polygon>) -> Vec<Region> {
    polygons.into_iter().map(|polygon| Region::new(polygon, Vec::new())).collect()
}

fn regions_of(tree: &Tree, node: &Node, regions: &mut Vec<Region>) {
    let polygon = |node: &Node| Polygon::new(node.points.clone());
    let holes: Vec<&Node> = node.children.iter().map(|&hole| &tree.nodes[hole]).collect();
    regions.push(Region::new(polygon(node), holes.iter().map(|hole| polygon(hole)).collect()));

    for island in holes.iter().flat_map(|hole| &hole.children) {
        regions_of(tree, &tree.nodes[*island], regions);
    }
}

fn run_port(case: &Case) -> Result<Vec<(&'static str, Region)>, SliceError> {
    if case.kind < 8 {
        return Ok(clip(case)?.into_iter().map(|region| (PLAIN, region)).collect());
    }

    // The same layer below and above another one.
    let rule = RULES[case.rule];
    let (outer, middle) = (unite(&case.subject, rule)?, unite(&case.clip, rule)?);
    let [outer_wall_width, inner_wall_width] = case.deltas.map(|units| ((f64::from(units.abs()) + 1.0) * 1e-6) as f32);

    let params = SurfaceParams {
        outer_wall_width,
        inner_wall_width,
        walls: case.operation as u32,
        has_second_bridge_layer: case.corner > 0,
        is_fully_supported: case.corner == 2,
        ..SurfaceParams::default()
    };
    let layers = find_surfaces(&[outer.clone(), middle, outer], &params, &|| false)?;

    Ok(layers.into_iter().flatten().map(named).collect())
}

fn clip(case: &Case) -> Result<Vec<Region>, ClipError> {
    let (operation, rule) = (OPERATIONS[case.operation], RULES[case.rule]);

    if case.kind < 4 {
        let mut clipper = Clipper::new();
        let subject = case.subject.iter().map(|polygon| &polygon.points[..]);

        if case.kind == 1 {
            clipper = clipper.strictly_simple();
        }

        if case.kind == 3 {
            clipper.add_open(subject);
        } else {
            clipper.add(subject, Role::Subject);
        }

        clipper.add(case.clip.iter().map(|polygon| &polygon.points[..]), Role::Clip);

        if case.kind < 2 {
            return Ok(without_holes(clipper.execute(operation, rule)?.into_iter().map(Polygon::new).collect()));
        }

        let tree = clipper.execute_tree(operation, rule)?;
        let mut regions = Vec::new();
        tree.roots.iter().for_each(|&root| regions_of(&tree, &tree.nodes[root], &mut regions));

        return Ok(regions);
    }

    let corner = [Corner::Square, Corner::Round(case.limit), Corner::Miter(case.limit)][case.corner];
    let regions = unite(&case.subject, rule)?;
    let [first, second] = case.deltas;

    match case.kind {
        4 => Ok(without_holes(offset(&regions, first, corner)?)),
        5 => offset_to_regions(&regions, first, corner),
        6 => offset_twice(&regions, first, second, corner),
        _ => {
            let simplified: Result<Vec<_>, _> = regions.iter().map(|region| simplify(region, case.limit)).collect();
            Ok(simplified?.concat())
        }
    }
}

#[derive(Default)]
struct Tally {
    areas: usize,
    identical: usize,
    reordered: usize,
    both_failed: usize,
    different: [usize; KINDS.len()],
}

fn compare_round(reference: &Path, round: usize) -> Result<Tally, Failure> {
    let mut random = Random(0x9e37_79b9_7f4a_7c15_u64.wrapping_mul(2 * round as u64 + 1));
    let mut tally = Tally::default();

    let cases: Vec<Case> = (0..CASES_PER_ROUND).map(|_| random.case()).collect();
    let job = std::env::temp_dir().join(format!("crabslicer-conformance-clip-{}-{round}", std::process::id()));
    std::fs::write(&job, encode(&cases))?;

    let output = Command::new(reference).stdin(std::fs::File::open(&job)?).output()?;

    if !output.status.success() {
        return Err(format!("the reference failed ({}); its input is {}", output.status, job.display()).into());
    }

    std::fs::remove_file(&job)?;

    let text = String::from_utf8(output.stdout)?;
    let results: Vec<&str> = text.split("layer\n").skip(1).collect();

    if results.len() != cases.len() {
        return Err("the reference left cases out".into());
    }

    for (case, result) in cases.iter().zip(results) {
        let is_failed = result.starts_with("failed");
        let expected = if is_failed { Vec::new() } else { decode(&format!("layer\n{result}"))?.remove(0) };
        tally.areas += expected.len();

        match run_port(case) {
            Err(_) if is_failed => tally.both_failed += 1,
            Ok(actual) if !is_failed && actual == expected => tally.identical += 1,
            Ok(actual) if !is_failed && canonical(actual.clone()) == canonical(expected.clone()) => {
                tally.reordered += 1;
            }
            actual => {
                tally.different[case.kind] += 1;
                println!("{}: {}", KINDS[case.kind], encode(std::slice::from_ref(case)).lines().last().unwrap_or(""));
                println!("  port {actual:?}\n  reference {result:?}");
            }
        }
    }

    Ok(tally)
}

pub fn compare(reference: &Path, rounds: &str) -> Result<bool, Failure> {
    let rounds: usize = rounds.parse()?;
    let next = AtomicUsize::new(0);
    let work = || {
        std::iter::from_fn(|| Some(next.fetch_add(1, Ordering::Relaxed)).filter(|&round| round < rounds))
            .map(|round| compare_round(reference, round).map_err(|failure| failure.to_string()))
            .collect::<Result<Vec<Tally>, String>>()
    };

    // The reference runs beside each thread, and half the processors are left for other work.
    let threads = std::thread::available_parallelism().map_or(1, |count| count.get().div_ceil(2));
    let tallies: Result<Vec<Vec<Tally>>, String> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
        threads.into_iter().map(|thread| thread.join().unwrap_or_else(|_| Err("the port crashed".into()))).collect()
    });
    let tallies: Vec<Tally> = tallies?.into_iter().flatten().collect();

    let sum = |count: fn(&Tally) -> usize| tallies.iter().map(count).sum::<usize>();
    let areas = sum(|tally| tally.areas);
    let different = sum(|tally| tally.different.iter().sum());

    println!(
        "{} cases, {areas} areas\n{} identical, {} the same but in another order, \
         {} that neither can resolve, {different} different",
        rounds * CASES_PER_ROUND,
        sum(|tally| tally.identical),
        sum(|tally| tally.reordered),
        sum(|tally| tally.both_failed),
    );

    for (kind, name) in KINDS.iter().enumerate() {
        let count: usize = tallies.iter().map(|tally| tally.different[kind]).sum();

        if count > 0 {
            println!("  {name}: {count} different");
        }
    }

    Ok(different == 0 && areas > 0)
}
