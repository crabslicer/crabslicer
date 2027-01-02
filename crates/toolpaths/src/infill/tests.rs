// SPDX-License-Identifier: AGPL-3.0-only
// The first part is ported from OrcaSlicer 2.5.5: tests/fff_print/test_fill.cpp.

use std::f32::consts::PI;

use crabslicer_clipper::{Corner, End, Operation, cut_paths, offset, offset_polygons, widen_path};
use crabslicer_geometry::{Point, Polygon, Region, Scale, path_length};

use super::Pattern;
use super::chain::order_paths;
use super::close_ends::join_close_ends;
use super::line_tree::LineTree;
use super::lines::Path;
use super::patterns::Filling;
use crate::{Flow, SAFETY_OFFSET, subtract};

const MM: f64 = 1e6;

const ALL_PATTERNS: [Pattern; 9] = [
    Pattern::Rectilinear,
    Pattern::AlignedRectilinear,
    Pattern::Monotonic,
    Pattern::MonotonicLine,
    Pattern::Grid,
    Pattern::Triangles,
    Pattern::Stars,
    Pattern::Cubic,
    Pattern::CrossHatch,
];

fn polygon(points: &[(f64, f64)]) -> Polygon {
    Polygon::new(points.iter().map(|(x, y)| Point::new((x * MM).round() as i64, (y * MM).round() as i64)).collect())
}

fn solid(points: &[(f64, f64)]) -> Region {
    Region::new(polygon(points), Vec::new())
}

fn rectangle(width: f64, height: f64) -> Region {
    solid(&[(0.0, 0.0), (width, 0.0), (width, height), (0.0, height)])
}

/// Joined wherever possible, as in OrcaSlicer's tests.
fn rectilinear(spacing: f64, density: f64, angle: f32) -> Filling {
    Filling {
        scale: Scale::default(),
        pattern: Pattern::Rectilinear,
        spacing,
        density: density as f32,
        angle,
        bridge_angle: None,
        anchor: 1000.0,
        longest_anchor: 1000.0,
        keeps_order: false,
        is_adjusted: true,
        layer: 0,
        middle: Point::default(),
        z: 0.2,
    }
}

fn fill(filling: Filling, region: &Region) -> Vec<Path> {
    filling.fill(region).unwrap().paths
}

#[test]
fn a_square_is_filled_with_one_line_wherever_its_outline_starts() {
    let filling = Filling { is_adjusted: false, ..rectilinear(5.0, 5.0 / 50.0, -PI / 2.0) };
    let mut square = rectangle(100.0, 100.0);

    for _ in 0..4 {
        assert_eq!(fill(filling, &square).len(), 1);

        square.outline.points.rotate_left(1);
    }
}

#[test]
fn a_diamond_with_corners_on_lines_is_filled_with_one_line() {
    let filling = Filling { is_adjusted: false, ..rectilinear(5.0, 5.0 / 50.0, -PI / 2.0) };
    let diamond = solid(&[(0.0, 0.0), (100.0, 0.0), (150.0, 50.0), (100.0, 100.0), (0.0, 100.0), (-50.0, 50.0)]);

    assert_eq!(fill(filling, &diamond).len(), 1);
}

#[test]
fn lines_do_not_cross_a_hole() {
    let hole = polygon(&[(25.0, 75.0), (75.0, 75.0), (75.0, 25.0), (25.0, 25.0)]);
    let region = Region::new(rectangle(100.0, 100.0).outline, vec![hole]);
    let limit = offset(std::slice::from_ref(&region), 1000.0, Corner::default()).unwrap();

    for angle in [-PI / 2.0, -PI / 4.0, -PI, PI / 2.0, PI] {
        for distance in [25.0, 5.0, 7.5, 8.5] {
            let filling = Filling { is_adjusted: false, ..rectilinear(5.0, 5.0 / distance, angle) };
            let paths = fill(filling, &region);

            assert!((1..=3).contains(&paths.len()), "{angle} {distance}: {}", paths.len());

            let outside = cut_paths(Operation::Difference, paths.iter().map(Vec::as_slice), &limit).unwrap();

            assert!(outside.is_empty(), "{angle} {distance}");
        }
    }
}

#[test]
fn a_turned_square_keeps_all_its_lines() {
    let square = [(25771516, 14142125), (14142138, 25771515), (2512749, 14142131), (14142125, 2512749)];
    let region = Region::new(Polygon::new(square.map(|(x, y)| Point::new(x, y)).to_vec()), Vec::new());
    let filling = Filling { layer: 66, z: 20.15, ..rectilinear(0.654498, 1.0, PI / 4.0) };

    let paths = fill(filling, &region);

    assert_eq!(paths.len(), 1);
    assert!(path_length(&paths[0]) > 400.0 * MM);
}

/// Whether lines as wide as `spacing` leave nothing open.
fn is_filled_up(region: &Region, spacing: f64, angle: f32, density: f64) -> bool {
    let filled = rectilinear(spacing, density, angle).fill(region).unwrap();
    let width = ((filled.spacing / 2.0 + 1e-4) * MM) as f32;

    let lines: Vec<Polygon> =
        filled.paths.iter().flat_map(|path| widen_path(path, width, Corner::Square, End::Flat).unwrap()).collect();

    let lines = offset_polygons(&lines, SAFETY_OFFSET, Corner::default()).unwrap();
    // The walls cover a little of it.
    let inside = offset(std::slice::from_ref(region), -(0.2 * spacing * MM) as f32, Corner::default()).unwrap();

    subtract(&inside, &lines).unwrap().iter().all(|open| open.area() < (spacing * MM).powi(2))
}

#[test]
fn full_infill_leaves_nothing_open() {
    #[rustfmt::skip]
    let points = [
        (59515297, 5422499), (59531249, 5578697), (59695801, 6123186), (59965713, 6630228), (60328214, 7070685),
        (60773285, 7434379), (61274561, 7702115), (61819378, 7866770), (62390306, 7924789), (62958700, 7866744),
        (63503012, 7702244), (64007365, 7434357), (64449960, 7070398), (64809327, 6634999), (65082143, 6123325),
        (65245005, 5584454), (65266967, 5422499), (66267307, 5422499), (66269190, 8310081), (66275379, 17810072),
        (66277259, 20697500), (65267237, 20697500), (65245004, 20533538), (65082082, 19994444), (64811462, 19488579),
        (64450624, 19048208), (64012101, 18686514), (63503122, 18415781), (62959151, 18251378), (62453416, 18198442),
        (62390147, 18197355), (62200087, 18200576), (61813519, 18252990), (61274433, 18415918), (60768598, 18686517),
        (60327567, 19047892), (59963609, 19493297), (59695865, 19994587), (59531222, 20539379), (59515153, 20697500),
        (58502480, 20697500), (58502480, 5422499),
    ];

    let region = Region::new(Polygon::new(points.map(|(x, y)| Point::new(x, y)).to_vec()), Vec::new());

    assert!(is_filled_up(&region, 0.55, 0.0, 1.0));
    assert!(is_filled_up(&region, 0.55, PI / 2.0, 1.0));
    assert!(is_filled_up(&rectangle(98.0, 10.0), 0.5, 45.0, 0.99));

    // Not from OrcaSlicer: the check itself sees what is left open.
    assert!(!is_filled_up(&region, 0.55, 0.0, 0.3));
}

fn line(from: (f64, f64), to: (f64, f64)) -> Path {
    polygon(&[from, to]).points
}

fn join(lines: Vec<Path>, is_reversible: bool) -> Vec<Path> {
    join_close_ends(lines, 1.5 * MM, is_reversible, Scale::default())
}

#[test]
fn lines_that_end_next_to_each_other_become_one() {
    // A pair 1 mm apart, and a line far from both.
    let lines = [0.0, 1.0, 20.0].map(|y| line((0.0, y), (10.0, y))).to_vec();
    let joined = join(lines, true);

    assert_eq!(joined.len(), 2);

    // Both, and the 1 mm between them. Joined at both ends it would be a ring.
    let pair = joined.iter().find(|path| path.len() == 4).unwrap();

    assert!((path_length(pair) / 1e6 - 21.0).abs() < 1e-6);
    assert_ne!(pair.first(), pair.last());
}

#[test]
fn every_line_joined_to_others_is_printed_once() {
    // The one in the middle comes first, and is joined at both ends.
    let lines = vec![line((0.0, 0.0), (10.0, 0.0)), line((0.0, 1.0), (10.0, 1.0)), line((10.0, -1.0), (0.0, -1.0))];
    let joined = join(lines, true);

    assert_eq!(joined.len(), 1);
    assert_eq!(joined[0].len(), 6);
    assert!((path_length(&joined[0]) - 32.0 * MM).abs() < 1.0);
}

#[test]
fn lines_are_not_joined_across_another() {
    let lines = vec![line((0.0, 0.0), (10.0, 0.0)), line((0.0, 1.0), (10.0, 1.0)), line((-5.0, 0.5), (5.0, 0.5))];
    let joined = join(lines, true);

    assert_eq!(joined.len(), 2);

    let pair = joined.iter().find(|path| path.len() == 4).unwrap();

    assert_eq!((pair[0].x, pair[3].x), (0, 0));
}

#[test]
fn lines_with_a_direction_are_joined_from_end_to_start() {
    let (a, b, c, d) = ((0.0, 0.0), (10.0, 0.0), (10.0, 1.0), (0.0, 1.0));

    assert_eq!(join(vec![line(a, b), line(d, c)], false).len(), 2);

    let joined = join(vec![line(c, d), line(a, b)], false);

    assert_eq!(joined.len(), 1);

    let place = |point: (f64, f64)| {
        let point = polygon(&[point]).points[0];

        joined[0].iter().position(|&other| other == point).unwrap()
    };

    assert_eq!(joined[0].len(), 4);
    assert!(place(a) < place(b) && place(c) < place(d));
}

// From here on not from OrcaSlicer.

#[test]
fn lines_far_from_each_other_stay_as_they_are() {
    let lines = vec![line((0.0, 0.0), (10.0, 0.0)), line((0.0, 2.0), (10.0, 2.0))];

    assert_eq!(join(lines.clone(), true), lines);
    assert!(join(Vec::new(), true).is_empty());
}

/// The same numbers every time, below `limit`.
fn random_numbers(mut state: u64) -> impl FnMut(i64) -> i64 {
    move |limit| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;

        (state % limit as u64) as i64
    }
}

#[test]
fn every_pattern_uses_as_much_as_its_density_says() {
    let region = rectangle(40.0, 40.0);

    for pattern in ALL_PATTERNS {
        for density in [0.15, 0.4] {
            // Over the height the lines of some patterns move, so this is taken over several layers.
            let length: f64 = (0..12)
                .flat_map(|layer| {
                    let filling = Filling {
                        pattern,
                        anchor: 0.0,
                        longest_anchor: 0.0,
                        layer,
                        z: 0.2 * (layer + 1) as f64,
                        ..rectilinear(0.45, density, PI / 4.0)
                    };

                    fill(filling, &region)
                })
                .map(|path| path_length(&path) / MM)
                .sum();

            let actual = length / 12.0 * 0.45 / (40.0 * 40.0);

            assert!((actual / density - 1.0).abs() < 0.08, "{pattern:?} at {density}: {actual}");
        }
    }
}

#[test]
fn long_anchors_join_lines() {
    let region = rectangle(40.0, 40.0);

    for pattern in ALL_PATTERNS {
        let filling = Filling { pattern, ..rectilinear(0.45, 0.2, PI / 4.0) };
        let loose = fill(Filling { anchor: 0.0, longest_anchor: 0.0, ..filling }, &region).len();
        let joined = fill(filling, &region).len();

        if pattern == Pattern::MonotonicLine {
            // Its lines are never joined.
            assert_eq!(joined, loose);
        } else {
            assert!(joined * 3 < loose, "{pattern:?}: {joined} of {loose}");
        }
    }
}

#[test]
fn a_bridge_runs_in_its_own_direction() {
    let filling =
        Filling { bridge_angle: Some(0.3), longest_anchor: 0.0, layer: 7, ..rectilinear(0.45, 1.0, PI / 4.0) };

    for path in fill(filling, &rectangle(20.0, 20.0)) {
        let (start, end) = (path[0], path[path.len() - 1]);

        if start.distance_squared(end) > MM * MM {
            let angle = ((end.y - start.y) as f64).atan2((end.x - start.x) as f64);

            assert!(((angle - 0.3) / std::f64::consts::PI).rem_euclid(1.0).min(0.5) < 1e-4, "{angle}");
        }
    }
}

#[test]
fn full_lines_move_apart_to_fit() {
    let region = rectangle(10.0, 10.0);
    let spacing = |is_adjusted| Filling { is_adjusted, ..rectilinear(0.47, 1.0, 0.0) }.fill(&region).unwrap().spacing;

    // Of 0.47 mm, 21 fit in 10 mm, and a bit is left.
    assert!((spacing(true) - 10.0 / 21.0).abs() < 1e-5);
    assert_eq!(spacing(false), 0.47);
}

/// Where nothing has to move, rounding to whole units must not change how much is fed.
#[test]
fn lines_that_fit_keep_their_distance() {
    let usual = f64::from(Flow::new(0.4, 0.4).unwrap().spacing());

    for pattern in [Pattern::Rectilinear, Pattern::Monotonic] {
        let filled =
            |width: f64| Filling { pattern, ..rectilinear(usual, 1.0, 0.0) }.fill(&rectangle(20.0, width)).unwrap();

        // Just enough for two lines, in whole units, and a little more.
        let (narrow, wide) = (filled(((2.0 * usual * 1e6).floor() + 1.0) / 1e6), filled(0.7));

        assert!(!narrow.paths.is_empty() && !wide.paths.is_empty());
        assert_eq!(narrow.spacing, usual);
        assert!(wide.spacing > usual);
    }
}

#[test]
fn regions_of_any_shape_are_filled_inside() {
    let mut random = random_numbers(0x2545_F491_4F6C_DD1D);

    for round in 0..600 {
        // Every other one on a grid, where corners lie on lines and sides on each other.
        let step = if round % 2 == 0 { 500_000 } else { 1 };
        let count = 3 + random(9);
        let points = (0..count).map(|_| Point::new(random(20_000_000 / step) * step, random(20_000_000 / step) * step));
        let shape = Polygon::new(points.collect());
        let regions = crabslicer_clipper::unite([&shape], crabslicer_clipper::FillRule::EvenOdd).unwrap();
        let limit = offset(&regions, 2000.0, Corner::default()).unwrap();

        let pattern = ALL_PATTERNS[round % ALL_PATTERNS.len()];
        let density = [0.05, 0.2, 0.6, 1.0][random(4) as usize];
        let longest_anchor: f32 = [0.0, 2.0, 1000.0][random(3) as usize];

        let filling = Filling {
            pattern,
            anchor: longest_anchor.min(random(3) as f32),
            longest_anchor,
            layer: random(4) as usize,
            middle: Point::default(),
            z: random(100) as f64 * 0.2,
            ..rectilinear(0.45, density, random(7) as f32)
        };

        for region in &regions {
            let paths = fill(filling, region);

            for path in &paths {
                assert!(path.windows(2).all(|pair| pair[0] != pair[1]), "round {round}: a step without a length");
            }

            let outside = cut_paths(Operation::Difference, paths.iter().map(Vec::as_slice), &limit).unwrap();

            assert!(outside.is_empty(), "round {round}, {pattern:?}: {outside:?}");
        }
    }
}

#[test]
fn loose_lines_are_ordered_to_save_travel() {
    let mut random = random_numbers(88_172_645_463_325_252);

    let paths: Vec<Path> = (0..80)
        .map(|_| {
            let (x, y) = (random(100_000_000), random(100_000_000));

            vec![Point::new(x, y), Point::new(x + random(5_000_000), y + random(5_000_000))]
        })
        .collect();

    let travel =
        |paths: &[Path]| -> f64 { paths.windows(2).map(|pair| pair[0][1].distance_squared(pair[1][0]).sqrt()).sum() };

    let ordered = order_paths(paths.clone(), Scale::default());

    assert!(travel(&ordered) < 0.3 * travel(&paths));

    // The same lines, some of them the other way.
    let sorted = |paths: &[Path]| {
        let mut paths: Vec<Path> = paths
            .iter()
            .map(|path| {
                let mut path = path.clone();
                path.sort();

                path
            })
            .collect();

        paths.sort();

        paths
    };

    assert_eq!(sorted(&ordered), sorted(&paths));

    assert!(order_paths(Vec::new(), Scale::default()).is_empty());
}

#[test]
fn the_tree_finds_what_looking_at_every_line_finds() {
    let mut random = random_numbers(0x9E37_79B9_7F4A_7C15);

    for count in 1..60 {
        let outline: Vec<Point> = (0..count).map(|_| Point::new(random(1000), random(1000))).collect();
        let lines: Vec<_> = (0..outline.len()).map(|start| (outline[start], outline[(start + 1) % count])).collect();
        let tree = LineTree::new(lines.clone());

        for _ in 0..20 {
            let point = Point::new(random(1200) - 100, random(1200) - 100);
            let distance = |(a, b): (Point, Point)| distance_to_line(a, b, point);
            let least = lines.iter().map(|&line| distance(line)).fold(f64::MAX, f64::min);

            assert!((distance(tree.closest(point).unwrap()) - least).abs() < 1e-6);

            // Through no corner, for there the two sides would count twice.
            let upright = (Point::new(point.x, -10), Point::new(point.x, 1010));

            if outline.iter().all(|corner| corner.x != point.x) {
                let crossed = lines.iter().filter(|(a, b)| (a.x < point.x) != (b.x < point.x)).count();
                let crossings = tree.crossings(upright);

                assert_eq!(crossings.len(), crossed);
                assert!(crossings.is_sorted_by_key(|crossing| crossing.y));

                if outline.iter().all(|corner| corner.y != point.y) && least > 1.0 {
                    let above = crossings.iter().filter(|crossing| crossing.y > point.y).count();

                    assert_eq!(tree.is_inside(point), above % 2 == 1);
                }
            }
        }
    }

    let empty = LineTree::new(Vec::new());

    assert_eq!(empty.closest(Point::new(0, 0)), None);
    assert!(!empty.is_inside(Point::new(0, 0)));
}

fn distance_to_line(a: Point, b: Point, point: Point) -> f64 {
    let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
    let (x, y) = ((point.x - a.x) as f64, (point.y - a.y) as f64);
    let length_squared = dx * dx + dy * dy;
    let part = if length_squared > 0.0 { ((x * dx + y * dy) / length_squared).clamp(0.0, 1.0) } else { 0.0 };

    (x - part * dx).hypot(y - part * dy)
}

#[test]
fn lines_go_on_in_the_region_beside_it() {
    let filling = Filling { longest_anchor: 0.0, anchor: 0.0, ..rectilinear(0.45, 0.2, 0.0) };
    let half = |x: f64| solid(&[(x, 0.0), (x + 10.0, 0.0), (x + 10.0, 10.0), (x, 10.0)]);

    let heights = |region: &Region| -> Vec<i64> {
        let mut heights: Vec<i64> = fill(filling, region).iter().map(|path| path[0].y).collect();
        heights.sort();

        heights
    };

    let left = heights(&half(0.0));

    assert!(left.len() > 3);

    // To the last digit but one, for the two are turned from different places.
    for (left, right) in left.into_iter().zip(heights(&half(10.0))) {
        assert!((left - right).abs() <= 2, "{left} {right}");
    }
}
