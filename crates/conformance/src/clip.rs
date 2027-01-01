// SPDX-License-Identifier: AGPL-3.0-only

//! Clips and offsets random polygons that cross themselves and each other, with every setting, and finds the tops,
//! bottoms and walls of layers made of them, and the shapes of supports.
//!
//! All kinds of cases are compared, or only the kinds with the numbers given: see `KINDS`.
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
use crabslicer_geometry::{Point, Polygon, Region, Scale};
use crabslicer_slicing::{ExpansionDirection, ExpansionLines, SurfaceParams, TopExpansion, find_surfaces};
use crabslicer_supports::{ShapeParams, ShapeStyle, SupportShapes};
use crabslicer_toolpaths::{
    Flow, Flows, Length, OverhangReversal, VariableWidth, WallDirection, WallParams, WallSequence, make_walls,
};

use crate::walls::{named_walls, wall_numbers};
use crate::{Failure, PLAIN, canonical, decode, expansion_numbers, named};

/// Few enough for one run of the reference to be quick to repeat.
const CASES_PER_ROUND: usize = 5000;

const KINDS: [&str; 12] = [
    "paths",
    "with points on straight sides",
    "tree",
    "open paths",
    "offset",
    "offset to regions",
    "offset twice",
    "simplify",
    "surfaces",
    "walls",
    "walls of varying width",
    "shapes of supports",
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
    walls: Option<WallParams>,
    expansion: Option<TopExpansion>,
    support: Option<Support>,
    subject: Vec<Polygon>,
    clip: Vec<Polygon>,
}

struct Support {
    shape: ShapeParams,
    growth: i64,
    fills_holes: bool,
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

    /// Any settings at all, with lines that fit a few times to many times in `size` millimetres.
    fn walls(&mut self, size: f64) -> WallParams {
        let share = 1.0 / (self.below(60) + 2) as f64;
        let height = ((size * share + 0.0003) * (self.below(50) + 5) as f64 / 100.0) as f32;
        let mut width = || ((size * share + 0.0003) * (self.below(100) + 100) as f64 / 100.0) as f32;
        let widths = [width(), width(), width(), width(), width(), width()];
        let mut is = || self.below(2) == 0;
        let (is_thread, is_same_first) = (is(), is());

        let line = |width| Flow::new(width, height).expect("wider than it is high");
        let overhang = if is_thread { Flow::bridge(widths[2]) } else { Flow::new(widths[2], height) };

        let flows = Flows {
            outer: line(widths[0]),
            inner: line(widths[1]),
            overhang: overhang.expect("wider than it is high"),
            solid_infill: line(widths[3]),
        };

        let first = Flows { outer: line(widths[4]), inner: line(widths[5]), ..flows };
        let nozzle_diameter = f64::from(widths[2]);

        let mut length = || match self.below(6) {
            0 | 1 => Some(Length::Percent(self.below(400) as f64)),
            2 => Some(Length::Millimetres(
                nozzle_diameter * self.below(200) as f64 / [100.0, 5000.0][self.below(2) as usize],
            )),
            _ => None,
        };

        let (threshold, one_wall_on_top) = (length(), length());

        WallParams {
            flows,
            first_layer_flows: if is_same_first { flows } else { first },
            nozzle_diameter,
            walls: self.below(7) as u32,
            sequence: [WallSequence::InnerOuter, WallSequence::OuterInner, WallSequence::InnerOuterInner]
                [self.below(3) as usize],
            direction: [WallDirection::CounterClockwise, WallDirection::Clockwise][self.below(2) as usize],
            is_outer_wall_precise: self.below(2) == 0,
            finds_overhangs: self.below(4) > 0,
            overhang_reversal: threshold
                .map(|threshold| OverhangReversal { threshold, is_only_inside: self.below(2) == 0 }),
            has_alternate_extra_wall: self.below(3) == 0,
            has_one_wall_on_first_layer: self.below(4) == 0,
            one_wall_on_top,
            has_expanded_top: self.below(2) == 0,
            finds_gaps: self.below(4) > 0,
            infill_width: nozzle_diameter,
            infill_density: (self.below(5) * 25) as f64,
            infill_overlap: self.below(101) as f64,
            top_bottom_infill_overlap: self.below(101) as f64,
            resolution: nozzle_diameter * self.below(20) as f64 / 100.0,
            keeps_arcs: self.below(2) == 0,
            starts_outside_on_first_layer: self.below(4) == 0,
            vase_bottom_layers: (self.below(6) == 0).then_some(1),
            variable_width: None,
            ..WallParams::usual(0.4, 0.2).expect("OrcaSlicer's own settings")
        }
    }

    fn expansion(&mut self, size: f64) -> TopExpansion {
        let mut length = |most: u64| size * self.below(most) as f64 / 100.0;
        let lines = ExpansionLines { wall_spacing: (length(30) + 1e-6) as f32, top_width: (length(20) + 1e-6) as f32 };
        let (distance, margin) = (length(200), length(20));
        let direction = [ExpansionDirection::Both, ExpansionDirection::Inward, ExpansionDirection::Outward];

        TopExpansion {
            distance,
            margin,
            direction: direction[self.below(3) as usize],
            has_one_wall: self.below(2) == 0,
            lines,
            first_layer_lines: lines,
        }
    }

    fn variable_width(&mut self) -> VariableWidth {
        let mut percent = |least: u64, most: u64| (least + self.below(most - least + 1)) as f64;

        // OrcaSlicer leaves percents of zero to chance.
        VariableWidth {
            transition_length: percent(1, 200),
            transition_margin: percent(1, 60),
            transition_angle: percent(1, 59),
            least_width: percent(1, 110),
            first_layer_least_width: percent(1, 110),
            least_feature: percent(1, 100),
            least_length: percent(0, 50) / 20.0,
            resolution: percent(5, 500) / 1000.0,
            deviation: percent(5, 50) / 1000.0,
            spread: percent(1, 4) as i32,
        }
    }

    /// As the settings make them: the sides of a grid grow by almost nothing, or by half a line.
    fn support(&mut self) -> Support {
        let line_width = (self.below(900) + 100) as f64 / 1000.0;
        let gap = [0.0, 0.2, self.below(5000) as f64 / 1000.0][self.below(3) as usize];
        let angle = [0.0, 45.0, 90.0, self.below(360) as f64][self.below(4) as usize];

        Support {
            shape: ShapeParams {
                style: [ShapeStyle::Grid, ShapeStyle::Grid, ShapeStyle::Snug][self.below(3) as usize],
                spacing: line_width + gap,
                angle: f64::to_radians(angle),
                line_width,
            },
            growth: [-3, (line_width * 500_000.0) as i64 + 5][self.below(2) as usize],
            fills_holes: self.below(2) == 0,
        }
    }

    fn case(&mut self) -> Case {
        // Small grids make points and edges coincide; the largest is a kilometre.
        let grid = [6, 16, 1000, 100_000_000, 1_000_000_000_000][self.below(5) as usize];
        let (kind, corner) = (self.below(KINDS.len() as u64) as usize, self.below(3) as usize);

        // Thinner walls do not count as any, and thicker ones are refused.
        let grid = match kind {
            // Further out, OrcaSlicer's numbers overflow when it looks for what lies in what.
            8 => grid.min(1_000_000_000),
            9 => grid.clamp(1000, 1_000_000_000),
            // Of a size that can be printed.
            10 => [2_000_000, 10_000_000, 50_000_000][self.below(3) as usize],
            11 => [1000, 3_000_000, 10_000_000, 30_000_000][self.below(4) as usize],
            _ => grid,
        };

        let mut delta = || (self.below(2001) as f32 / 1000.0 - 1.0) * (grid as f32 / 4.0).max(6.0);
        let deltas = [delta(), delta()];
        let size = f64::from(deltas[0].abs().max(deltas[1].abs()));

        let limit = match (kind, corner) {
            (7, _) => grid as f64 * self.below(100) as f64 / 1000.0,
            (_, 1) => size * (self.below(100) + 1) as f64 / 1000.0,
            _ => 1.0 + self.below(40) as f64 / 10.0,
        };

        let (subject_count, clip_count) = (self.below(4) + 1, if !(4..8).contains(&kind) { self.below(4) } else { 0 });

        let mut walls = (kind == 9 || kind == 10).then(|| self.walls(grid as f64 * 1e-6));

        if let Some(walls) = walls.as_mut().filter(|_| kind == 10) {
            walls.variable_width = Some(self.variable_width());
        }

        Case {
            kind,
            operation: self.below(4) as usize,
            rule: self.below(4) as usize,
            corner,
            limit,
            deltas,
            walls,
            expansion: (kind == 8 && self.below(2) == 0).then(|| self.expansion(size * 1e-6)),
            support: (kind == 11).then(|| self.support()),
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

        if *kind == 8 {
            for number in expansion_numbers(&surface_params(case)) {
                let _ = write!(text, " {number}");
            }
        }

        if let Some(Support { shape, growth, fills_holes }) = &case.support {
            let ShapeParams { style, spacing, angle, line_width } = shape;
            let (is_snug, fills_holes) = (i32::from(*style == ShapeStyle::Snug), i32::from(*fills_holes));
            let _ = write!(text, " {is_snug} {spacing} {angle} {line_width} {growth} {fills_holes}");
        }

        for number in case.walls.iter().flat_map(wall_numbers) {
            let _ = write!(text, " {number}");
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

fn surface_params(case: &Case) -> SurfaceParams {
    let [outer_wall_width, inner_wall_width] = case.deltas.map(|units| ((f64::from(units.abs()) + 1.0) * 1e-6) as f32);

    SurfaceParams {
        outer_wall_width,
        inner_wall_width,
        walls: case.operation as u32,
        has_second_bridge_layer: case.corner > 0,
        is_fully_supported: case.corner == 2,
        top_expansion: case.expansion,
        ..SurfaceParams::default()
    }
}

fn run_port(case: &Case) -> Result<Vec<(String, Region)>, Failure> {
    if case.kind < 4 {
        return clip_directly(case);
    }

    if case.kind < 8 {
        return Ok(plain(offset_regions(case)?).collect());
    }

    let rule = RULES[case.rule];
    let (outer, middle) = (unite(&case.subject, rule)?, unite(&case.clip, rule)?);

    if let Some(Support { shape, growth, fills_holes }) = &case.support {
        let [support, left_out] =
            [outer, middle].map(|regions| regions.iter().flat_map(Region::polygons).cloned().collect::<Vec<_>>());

        let shapes = SupportShapes::new(&support, &left_out, *shape, Scale::default())?;

        return Ok(plain(without_holes(shapes.stretched(*growth, *fills_holes)?)).collect());
    }

    // The same layer below and above another one.
    if let Some(params) = &case.walls {
        let layers = make_walls(&[outer.clone(), middle, outer], params, &|| false)?;

        return Ok(layers.into_iter().flat_map(named_walls).collect());
    }

    let layers = find_surfaces(&[outer.clone(), middle, outer], &surface_params(case), &|| false)?;

    Ok(layers.into_iter().flatten().map(named).collect())
}

fn plain(regions: Vec<Region>) -> impl Iterator<Item = (String, Region)> {
    regions.into_iter().map(|region| (PLAIN.to_owned(), region))
}

fn clip_directly(case: &Case) -> Result<Vec<(String, Region)>, Failure> {
    let (operation, rule) = (OPERATIONS[case.operation], RULES[case.rule]);
    let mut clipper = Clipper::new();
    let subject = case.subject.iter().map(|polygon| &polygon.points[..]);

    if case.kind == 1 {
        clipper = clipper.keeping_collinear();
    }

    if case.kind == 3 {
        clipper.add_open(subject);
    } else {
        clipper.add(subject, Role::Subject);
    }

    clipper.add(case.clip.iter().map(|polygon| &polygon.points[..]), Role::Clip);

    let to_polygons = |paths: Vec<Vec<Point>>| without_holes(paths.into_iter().map(Polygon::new).collect());

    if case.kind < 2 {
        return Ok(plain(to_polygons(clipper.execute(operation, rule)?)).collect());
    }

    let tree = clipper.execute_tree(operation, rule)?;
    let mut regions = Vec::new();
    tree.roots.iter().for_each(|&root| regions_of(&tree, &tree.nodes[root], &mut regions));
    let lines = to_polygons(tree.open).into_iter().map(|line| ("line".to_owned(), line));

    Ok(plain(regions).chain(lines).collect())
}

fn offset_regions(case: &Case) -> Result<Vec<Region>, ClipError> {
    let rule = RULES[case.rule];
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
    cases: usize,
    areas: usize,
    identical: usize,
    reordered: usize,
    both_failed: usize,
    different: [usize; KINDS.len()],
}

fn compare_round(reference: &Path, round: usize, kinds: &[usize]) -> Result<Tally, Failure> {
    let mut random = Random(0x9e37_79b9_7f4a_7c15_u64.wrapping_mul(2 * round as u64 + 1));
    let mut tally = Tally::default();

    let cases: Vec<Case> = (0..CASES_PER_ROUND)
        .map(|_| random.case())
        .filter(|case| kinds.is_empty() || kinds.contains(&case.kind))
        .collect();

    tally.cases = cases.len();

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
        let is_failed = result.ends_with("failed\n");
        let expected = if is_failed { Vec::new() } else { decode(&format!("layer\n{result}"))?.remove(0) };
        tally.areas += expected.len();

        match run_port(case) {
            // Where OrcaSlicer gives up on walls, the port may go on.
            outcome if is_failed && (outcome.is_err() || case.kind == 10) => tally.both_failed += 1,
            Ok(actual) if !is_failed && actual == expected => tally.identical += 1,
            Ok(actual)
                if !is_failed && case.walls.is_none() && canonical(actual.clone()) == canonical(expected.clone()) =>
            {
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

pub fn compare(reference: &Path, rounds: &str, kinds: &[&str]) -> Result<bool, Failure> {
    let kinds: Vec<usize> = kinds.iter().map(|kind| kind.parse()).collect::<Result<_, _>>()?;
    let rounds: usize = rounds.parse()?;
    let next = AtomicUsize::new(0);

    let work = || {
        std::iter::from_fn(|| Some(next.fetch_add(1, Ordering::Relaxed)).filter(|&round| round < rounds))
            .map(|round| compare_round(reference, round, &kinds).map_err(|failure| failure.to_string()))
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
        sum(|tally| tally.cases),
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
