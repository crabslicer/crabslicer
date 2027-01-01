// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: tests/libslic3r/test_clipper_utils.cpp and test_clipper_offset.cpp.

use crabslicer_clipper::{
    ClipError, Clipper, Corner, End, FillRule, Operation, Role, clip, clip_by_piece, clip_to_regions, cut_paths,
    offset, offset_polygon, offset_polygons, offset_to_regions, offset_twice, simplify, trace_inside, unite,
    widen_path,
};
use crabslicer_geometry::{Point, Polygon, Region, path_length};

fn polygon<const N: usize>(points: [(i64, i64); N]) -> Polygon {
    Polygon::new(path(points))
}

fn path<const N: usize>(points: [(i64, i64); N]) -> Vec<Point> {
    points.map(|(x, y)| Point::new(x, y)).to_vec()
}

fn assert_close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() <= expected.abs() * 1.2e-5, "{actual} is not {expected}");
}

fn square() -> Polygon {
    polygon([(200, 100), (200, 200), (100, 200), (100, 100)])
}

fn hole_in_square() -> Polygon {
    polygon([(160, 140), (140, 140), (140, 160), (160, 160)])
}

fn square_with_hole() -> Region {
    Region::new(square(), vec![hole_in_square()])
}

const DEFAULT: Corner = Corner::Miter(3.0);

/// Clipper may begin a contour at any of its points.
fn from_least(mut polygon: Polygon) -> Polygon {
    let least = (0..polygon.points.len()).min_by_key(|&index| (polygon.points[index].x, polygon.points[index].y));
    polygon.points.rotate_left(least.unwrap_or(0));

    polygon
}

fn regions_from_least(regions: Result<Vec<Region>, ClipError>) -> Vec<Region> {
    let begin =
        |Region { outline, holes }| Region::new(from_least(outline), holes.into_iter().map(from_least).collect());

    regions.unwrap().into_iter().map(begin).collect()
}

#[test]
fn offsets_a_square_with_a_hole() {
    assert_eq!(
        offset(&[square_with_hole()], 5.0, DEFAULT).unwrap().into_iter().map(from_least).collect::<Vec<_>>(),
        [
            polygon([(95, 95), (205, 95), (205, 205), (95, 205)]),
            polygon([(145, 145), (145, 155), (155, 155), (155, 145)]),
        ]
    );

    assert_eq!(
        regions_from_least(offset_to_regions(&[square_with_hole()], 5.0, DEFAULT)),
        [Region::new(
            polygon([(95, 95), (205, 95), (205, 205), (95, 205)]),
            vec![polygon([(145, 145), (145, 155), (155, 155), (155, 145)])]
        )]
    );

    assert_eq!(
        regions_from_least(offset_twice(&[square_with_hole()], 5.0, -2.0, DEFAULT)),
        [Region::new(
            polygon([(97, 97), (203, 97), (203, 203), (97, 203)]),
            vec![polygon([(143, 143), (143, 157), (157, 157), (157, 143)])]
        )]
    );
}

#[test]
fn offsetting_in_and_out_restores_a_large_square() {
    let region = Region::new(
        polygon([(20000000, 20000000), (0, 20000000), (0, 0), (20000000, 0)]),
        vec![polygon([(5000000, 15000000), (15000000, 15000000), (15000000, 5000000), (5000000, 5000000)])],
    );

    let result = offset_twice(std::slice::from_ref(&region), -1.0, 1.0, DEFAULT).unwrap();

    assert_eq!(result.len(), 1);
    assert_eq!(result[0].area(), region.area());
}

#[test]
fn subtracting_makes_a_hole() {
    let result = clip_to_regions(Operation::Difference, [&square()], [&hole_in_square()], FillRule::NonZero).unwrap();

    assert_eq!(result.len(), 1);
    assert_eq!(result[0].area(), square_with_hole().area());
}

#[test]
fn cuts_a_path_by_polygons() {
    let line = path([(50, 150), (300, 150)]);
    let clip = [square(), hole_in_square()];

    let lengths = |operation| {
        let parts = cut_paths(operation, [&line[..]], &clip).unwrap();
        let mut lengths: Vec<f64> = parts.iter().map(|part| path_length(part)).collect();
        lengths.sort_by(f64::total_cmp);

        lengths
    };

    assert_eq!(lengths(Operation::Intersection), [40.0, 40.0]);
    assert_eq!(lengths(Operation::Difference), [20.0, 50.0, 100.0]);
}

/// Clipper bug #96, Slic3r issue #2028.
#[test]
fn cuts_a_path_that_crosses_a_square_once() {
    let subject = path([
        (44735000, 31936670),
        (55270000, 31936670),
        (55270000, 25270000),
        (74730000, 25270000),
        (74730000, 44730000),
        (68063296, 44730000),
        (68063296, 55270000),
        (74730000, 55270000),
        (74730000, 74730000),
        (55270000, 74730000),
        (55270000, 68063296),
        (44730000, 68063296),
        (44730000, 74730000),
        (25270000, 74730000),
        (25270000, 55270000),
        (31936670, 55270000),
        (31936670, 44730000),
        (25270000, 44730000),
        (25270000, 25270000),
        (44730000, 25270000),
        (44730000, 31936670),
    ]);

    let clip = polygon([(75200000, 45200000), (54800000, 45200000), (54800000, 24800000), (75200000, 24800000)]);

    assert_eq!(cut_paths(Operation::Intersection, [&subject[..]], [&clip]).unwrap().len(), 1);
}

/// Clipper bug #122.
#[test]
fn keeps_a_closed_path_between_two_squares_whole() {
    let subject = path([(1975, 1975), (25, 1975), (25, 25), (1975, 25), (1975, 1975)]);

    let clip = [
        polygon([(2025, 2025), (-25, 2025), (-25, -25), (2025, -25)]),
        polygon([(525, 525), (525, 1475), (1475, 1475), (1475, 525)]),
    ];

    let result = cut_paths(Operation::Intersection, [&subject[..]], &clip).unwrap();

    assert_eq!(result.len(), 1);
    assert_eq!(result[0].len(), 5);
}

/// Clipper bug #126.
#[test]
fn keeps_the_length_of_a_path_that_is_all_inside() {
    let subject = path([
        (200000, 19799999),
        (200000, 200000),
        (24304692, 200000),
        (15102879, 17506106),
        (13883200, 19799999),
        (200000, 19799999),
    ]);

    let clip = polygon([
        (15257205, 18493894),
        (14350057, 20200000),
        (-200000, 20200000),
        (-200000, -200000),
        (25196917, -200000),
    ]);

    let result = cut_paths(Operation::Intersection, [&subject[..]], [&clip]).unwrap();

    assert_eq!(result.len(), 1);

    assert_close(path_length(&result[0]), path_length(&subject));
}

#[test]
fn intersecting_keeps_the_hole() {
    let square = polygon([(10, 10), (20, 10), (20, 20), (10, 20)]);
    let band = polygon([(5, 12), (25, 12), (25, 18), (5, 18)]);
    let hole = polygon([(14, 14), (14, 16), (16, 16), (16, 14)]);
    let result = clip_to_regions(Operation::Intersection, [&square, &hole], [&band], FillRule::NonZero).unwrap();

    assert_eq!(result.len(), 1);

    assert_close(result[0].area(), 60.0 - 4.0);
}

#[test]
fn a_hole_in_two_squares_needs_two_holes_to_go_through() {
    let square = polygon([(0, 0), (40, 0), (40, 40), (0, 40)]);
    let inner = polygon([(10, 10), (30, 10), (30, 30), (10, 30)]);
    let hole = polygon([(15, 15), (15, 25), (25, 25), (25, 15)]);

    assert_eq!(
        unite([&square, &inner, &hole], FillRule::NonZero).unwrap(),
        [Region::new(polygon([(40, 40), (0, 40), (0, 0), (40, 0)]), vec![])]
    );

    let result = clip_to_regions(Operation::Difference, [&square, &inner], [&hole], FillRule::NonZero).unwrap();

    assert_eq!(result.len(), 1);

    assert_close(result[0].area(), 1600.0 - 100.0);
}

#[test]
fn cutting_a_path_by_nothing_changes_nothing() {
    let subject = path([(10, 10), (20, 10), (20, 20), (10, 20), (10, 10)]);
    let result = cut_paths(Operation::Difference, [&subject[..]], []).unwrap();

    assert_eq!(result.len(), 1);
    assert_eq!(result[0].len(), subject.len());
}

/// "Traversing Clipper PolyTree", without the orderings by distance.
#[test]
fn nested_contours_become_regions_with_the_same_area() {
    const UNIT: i64 = 1_000_000;

    let rectangle = |x: i64, y: i64, width: i64, height: i64| {
        polygon([(x, y), (x + width, y), (x + width, y + height), (x, y + height)].map(|(x, y)| (x * UNIT, y * UNIT)))
    };

    let reversed = |mut polygon: Polygon| {
        polygon.points.reverse();

        polygon
    };

    let contours = [
        rectangle(0, 0, 20, 10),
        reversed(rectangle(1, 1, 8, 8)),
        reversed(rectangle(11, 1, 8, 8)),
        rectangle(3, 3, 4, 4),
        rectangle(13, 3, 4, 4),
    ];

    let area: f64 = contours.iter().map(Polygon::area).sum();
    let polygons = clip(Operation::Union, &contours, [], FillRule::NonZero).unwrap();
    let regions = unite(&polygons, FillRule::NonZero).unwrap();

    assert!(area > 0.0);

    assert_close(polygons.iter().map(Polygon::area).sum(), area);
    assert_close(regions.iter().map(Region::area).sum(), area);

    assert_eq!(regions.iter().map(|region| region.polygons().count()).sum::<usize>(), polygons.len());
}

/// An outline with a small clockwise hole well inside it, cut along its edge by three polygons that never reach the hole.
/// Clipper puts the hole beside the outline, not in it.
fn misplaced_hole() -> [Vec<Polygon>; 2] {
    [
        vec![
            polygon([
                (23000000, 31000000),
                (7500000, 25900000),
                (200000, 26450004),
                (0, 26450004),
                (0, 26550004),
                (-100000, 26550004),
                (-300000, 26600000),
                (13000000, 0),
            ]),
            polygon([(10200000, 24250000), (10500000, 24250000), (9800000, 24000000)]),
            polygon([(4500000, 22500000), (5000000, 22000000), (4000000, 22000000)]),
        ],
        vec![
            polygon([(0, 26550004), (-200000, 26550004), (-200000, 26000000)]),
            polygon([(0, 26450004), (100000, 26450004), (0, 26000000)]),
            polygon([(10000000, 24000000), (10199999, 24250000), (10500000, 24250000), (8000000, 26500000)]),
        ],
    ]
}

/// Subtracts, and counts the regions each of the points is in.
fn assert_subtracts<const N: usize>([subject, clip]: [Vec<Polygon>; 2], points: [(i64, i64, usize); N]) {
    let result = clip_to_regions(Operation::Difference, &subject, &clip, FillRule::NonZero).unwrap();
    let polygons = crabslicer_clipper::clip(Operation::Difference, &subject, &clip, FillRule::NonZero).unwrap();

    for region in &result {
        assert!(region.outline.area() > 0.0);
        assert!(region.holes.iter().all(|hole| hole.area() < 0.0));
    }

    for (x, y, expected) in points {
        let count = result.iter().filter(|region| region.contains(Point::new(x, y))).count();
        assert_eq!(count, expected, "at {x}, {y}");
    }

    let area: f64 = result.iter().map(Region::area).sum();
    let expected: f64 = polygons.iter().map(Polygon::area).sum();
    assert!((area - expected).abs() <= 1e-9 * expected);
}

#[test]
fn a_misplaced_hole_goes_to_the_outline_around_it() {
    assert_subtracts(misplaced_hole(), [(4500000, 22166667, 0)]);
}

#[test]
fn a_misplaced_hole_goes_to_the_innermost_outline() {
    let [mut subject, clip] = misplaced_hole();

    subject.extend([
        // A frame around it all, and an island in the hole.
        polygon([(-2000000, -2000000), (25000000, -2000000), (25000000, 33000000), (-2000000, 33000000)]),
        polygon([(-1000000, -1000000), (-1000000, 32000000), (24000000, 32000000), (24000000, -1000000)]),
        polygon([(4400000, 22100000), (4600000, 22100000), (4500000, 22300000)]),
    ]);

    assert_subtracts([subject, clip], [(4500000, 22400000, 0), (4500000, 22150000, 1)]);
}

#[test]
fn a_misplaced_hole_may_touch_the_outline_around_it() {
    let subject = vec![
        polygon([(1000000, 5000000), (1000000, 4000000), (6000000, 0)]),
        polygon([(1024999, 4500000), (1100011, 4574998), (1100011, 4450000)]),
    ];

    let clip = vec![
        polygon([(1500000, 5000000), (1062508, 4612507), (1212486, 4462504)]),
        polygon([(1100000, 4430000), (1024998, 4500001), (2000000, 3000000)]),
    ];

    assert_subtracts([subject, clip], [(1075007, 4508333, 0)]);
}

#[test]
fn a_misplaced_island_is_a_region_of_its_own() {
    let subject = vec![
        polygon([(5200000, 700000), (0, 5000000), (0, 0)]),
        polygon([(3100000, 825000), (3250000, 900001), (3250000, 1000000), (4000000, 1500000), (3000000, 500000)]),
    ];

    let clip = vec![
        polygon([(4500000, 1200000), (4000000, 1000000), (5000000, 800000)]),
        polygon([
            (3250000, 900001),
            (3250000, 1000000),
            (3000000, 1000000),
            (3500000, 1100000),
            (3100000, 1000000),
            (3183343, 866672),
        ]),
        polygon([(4000000, 1000000), (4000000, 1000000), (4000000, 1000000)]),
    ];

    assert_subtracts([subject, clip], [(3230000, 1020000, 1)]);
}

#[test]
fn a_misplaced_hole_may_be_close_to_an_island_in_it() {
    let [mut subject, clip] = misplaced_hole();

    subject.push(polygon([
        (4000020, 22000010),
        (4500000, 22150000),
        (4999980, 22000010),
        (4650000, 22160000),
        (4500000, 22499980),
        (4350000, 22160000),
    ]));

    assert_subtracts([subject, clip], [(4500000, 22050000, 0), (4500000, 22300000, 1)]);
}

#[test]
fn a_misplaced_hole_may_touch_the_outline_at_every_point() {
    let [mut subject, clip] = misplaced_hole();
    subject[0].points.extend(path([(7000000, 20000000), (20000000, 22000000)]));

    subject[2] =
        polygon([(1500002, 22999999), (20333332, 22999999), (19999999, 22000001), (6999998, 20000001), (12999995, 13)]);

    assert_subtracts([subject, clip], [(10000000, 22500000, 0)]);
}

#[test]
fn regions_come_in_the_order_of_what_is_in_what() {
    // One square with a hole that has an island, and one with two holes and without a corner.
    let subject = [
        polygon([(0, 0), (10, 0), (10, 10), (0, 10)]),
        polygon([(2, 2), (2, 8), (8, 8), (8, 2)]),
        polygon([(4, 4), (6, 4), (6, 6), (4, 6)]),
        polygon([(20, 0), (32, 0), (32, 12), (20, 12)]),
        polygon([(21, 1), (21, 4), (24, 4), (24, 1)]),
        polygon([(26, 6), (26, 10), (30, 10), (30, 6)]),
    ];

    let clip = [polygon([(31, -1), (33, -1), (33, 1), (31, 1)])];

    let expected = [
        Region::new(
            polygon([(31, 1), (32, 1), (32, 12), (20, 12), (20, 0), (31, 0)]),
            vec![polygon([(26, 10), (30, 10), (30, 6), (26, 6)]), polygon([(21, 4), (24, 4), (24, 1), (21, 1)])],
        ),
        Region::new(polygon([(10, 10), (0, 10), (0, 0), (10, 0)]), vec![polygon([(2, 8), (8, 8), (8, 2), (2, 2)])]),
        Region::new(polygon([(6, 6), (4, 6), (4, 4), (6, 4)]), Vec::new()),
    ];

    assert_eq!(clip_to_regions(Operation::Difference, &subject, &clip, FillRule::NonZero).unwrap(), expected);
}

#[test]
fn a_contour_that_goes_back_over_its_own_sides_comes_to_an_end() {
    let contour = polygon([
        (3, 0),
        (3, 5),
        (0, 3),
        (5, 3),
        (0, 5),
        (5, 3),
        (0, 3),
        (0, 0),
        (0, 3),
        (5, 3),
        (0, 0),
        (3, 3),
        (2, 3),
    ]);

    let regions: f64 = unite([&contour], FillRule::EvenOdd).unwrap().iter().map(Region::area).sum();
    let polygons = clip(Operation::Union, [&contour], [], FillRule::EvenOdd).unwrap();
    let area: f64 = polygons.iter().map(Polygon::area).sum();

    assert!((regions - area).abs() <= 1e-9 * area, "{regions} {area}");
}

/// "Tiled diff and intersection return the same polygons as the plain calls".
#[test]
fn clipping_by_piece_gives_the_same() {
    const COUNT: i64 = 40;
    const CELL: i64 = 2_000_000;
    const SPAN: i64 = COUNT * CELL;

    let rectangle = |x: i64, y: i64, width: i64, height: i64| {
        polygon([(x, y), (x + width, y), (x + width, y + height), (x, y + height)])
    };

    let hole = |x, y, width, height| {
        let mut hole = rectangle(x, y, width, height);
        hole.points.reverse();

        hole
    };

    let subject: Vec<Region> = (0..COUNT * COUNT)
        .map(|index| (index % COUNT * CELL, index / COUNT * CELL))
        .map(|(x, y)| {
            Region::new(rectangle(x, y, 1_500_000, 1_500_000), vec![hole(x + 300_000, y + 300_000, 900_000, 900_000)])
        })
        .collect();

    // Bands across many of them, and a large square with holes.
    let mut clip: Vec<Polygon> = (0..8)
        .map(|index| index * SPAN / 8)
        .map(|y| {
            let end = y + 900_000;

            polygon([(-CELL, y), (SPAN, y + CELL * 3), (SPAN, end + CELL * 3), (-CELL, end)])
        })
        .collect();

    clip.push(rectangle(SPAN / 4, SPAN / 4, SPAN / 2, SPAN / 2));

    clip.extend(
        (0..4).map(|index| hole(SPAN / 4 + 3_100_000 + index * 9_700_000, SPAN / 4 + 5_300_000, 5_000_000, 20_000_000)),
    );

    let contours = |regions: Vec<Region>| {
        let mut contours: Vec<Vec<(i64, i64)>> = regions
            .iter()
            .flat_map(Region::polygons)
            .map(|contour| from_least(contour.clone()).points.iter().map(|point| (point.x, point.y)).collect())
            .collect();

        contours.sort();

        contours
    };

    for operation in [Operation::Difference, Operation::Intersection] {
        for (growth, tolerance) in [(0.0, 0), (10.0, 1)] {
            let grown = if growth == 0.0 { clip.clone() } else { offset_polygons(&clip, growth, DEFAULT).unwrap() };

            let whole =
                clip_to_regions(operation, subject.iter().flat_map(Region::polygons), &grown, FillRule::NonZero);

            let (whole, pieces) =
                (contours(whole.unwrap()), contours(clip_by_piece(operation, &subject, &clip, growth, 100).unwrap()));

            assert!(whole.len() > 100);
            assert_eq!(whole.len(), pieces.len());

            for (a, b) in whole.iter().zip(&pieces) {
                assert_eq!(a.len(), b.len());
                assert!(a.iter().zip(b).all(|(a, b)| (a.0 - b.0).abs().max((a.1 - b.1).abs()) <= tolerance));
            }
        }
    }
}

const S: i64 = 1_000_000;

fn box_20mm() -> Polygon {
    polygon([(0, 0), (20 * S, 0), (20 * S, 20 * S), (0, 20 * S)])
}

fn square_mm(area: f64) -> f64 {
    area * S as f64 * S as f64
}

#[test]
fn offsets_a_box_by_a_constant() {
    let solid = Region::new(box_20mm(), vec![]);
    let hole = polygon([(5 * S, 5 * S), (5 * S, 15 * S), (15 * S, 15 * S), (15 * S, 5 * S)]);
    let hollow = Region::new(box_20mm(), vec![hole]);

    for miter in [2.0, 1.5, 1.2] {
        for (delta, side, hole_side) in [(1.0, 22.0, 8.0), (-1.0, 18.0, 12.0)] {
            let delta = delta * S as f32;
            let corner = Corner::Miter(miter);

            let result = offset(std::slice::from_ref(&solid), delta, corner).unwrap();

            assert_eq!(result.len(), 1);

            assert_close(result[0].area(), square_mm(side * side));

            let result = offset_to_regions(std::slice::from_ref(&hollow), delta, corner).unwrap();

            assert_eq!(result.len(), 1);

            assert_close(result[0].area(), square_mm(side * side - hole_side * hole_side));
        }
    }
}

#[test]
fn cuts_off_the_sharp_corners_of_a_triangle() {
    let triangle = Region::new(polygon([(0, 0), (20 * S, 0), (0, 20 * S)]), vec![]);
    let bisector = std::f64::consts::PI / 8.0;
    let tapered = (1.0 / bisector.sin() - 1.0).powi(2) * bisector.tan();
    let side = 20.0 + 1.0 + 1.0 / bisector.tan();
    let result = offset(&[triangle], S as f32, Corner::Miter(2.0)).unwrap();

    assert_eq!(result.len(), 1);

    assert_close(result[0].area(), square_mm(0.5 * side * side - 2.0 * tapered));
}

// ---- The port's own ----

#[test]
fn rounds_corners() {
    let solid = Region::new(box_20mm(), vec![]);
    let result = offset(&[solid], S as f32, Corner::Round(100.0)).unwrap();

    assert_close(result[0].area(), square_mm(400.0 + 80.0 + std::f64::consts::PI));
}

#[test]
fn shrinking_to_nothing_leaves_nothing() {
    let solid = Region::new(box_20mm(), vec![]);

    assert_eq!(offset(std::slice::from_ref(&solid), -11.0 * S as f32, DEFAULT).unwrap(), []);
    assert_eq!(offset_twice(&[solid], -11.0 * S as f32, 11.0 * S as f32, DEFAULT).unwrap(), []);
    assert_eq!(offset(&[], 1.0, DEFAULT).unwrap(), []);
}

#[test]
fn simplifying_mends_a_contour_that_then_touches_itself() {
    let wobbly = polygon([(0, 0), (500, 3), (1000, 0), (1000, 1000), (0, 1000)]);

    assert_eq!(
        simplify(&Region::new(wobbly, vec![]), 5.0).unwrap(),
        [Region::new(polygon([(1000, 1000), (0, 1000), (0, 0), (1000, 0)]), vec![])]
    );
}

#[test]
fn refuses_coordinates_it_cannot_multiply() {
    let far = polygon([(0, 0), (i64::MAX, 0), (0, i64::MIN)]);

    assert_eq!(unite([&far], FillRule::NonZero), Err(ClipError::OutOfRange));
}

/// Random polygons that cross themselves and each other. Whatever they are, areas must add up.
#[test]
fn areas_of_random_polygons_add_up() {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;

    let mut random = |below: i64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;

        (state % below as u64) as i64
    };

    for round in 0..400 {
        // A small grid makes points and edges coincide; a large one does not.
        let grid = if round % 2 == 0 { 12 } else { 1_000_000 };
        let mut shape = || Polygon::new((0..12).map(|_| Point::new(random(grid), random(grid))).collect());
        let (a, b) = (shape(), shape());

        let area = |operation| {
            let mut clipper = Clipper::new();
            clipper.add([&a.points[..]], Role::Subject);
            clipper.add([&b.points[..]], Role::Clip);
            let paths = clipper.execute(operation, FillRule::EvenOdd).unwrap();

            paths.into_iter().map(|path| Polygon::new(path).area()).sum::<f64>()
        };

        let (both, either) = (area(Operation::Intersection), area(Operation::Union));
        let (only_a, one) = (area(Operation::Difference), area(Operation::Xor));

        // Crossings are rounded to whole numbers, so on the small grid only the large one can be held to this.
        if grid > 12 {
            let slack = 1e-4 * either;

            assert!((either - both - one).abs() < slack, "round {round}: {either} {both} {one}");
            assert!(only_a > -slack && only_a < one + slack, "round {round}: {only_a} {one}");
        }
    }
}

#[test]
fn traces_which_contours_a_path_crosses() {
    let far = |x| polygon([(x, 0), (x + 100, 0), (x + 100, 100), (x, 100)]);
    let (left, right) = (far(0), far(200));
    let line = path([(-50, 50), (350, 50)]);
    let traced = trace_inside([(&line[..], 7)], [(&left, 1), (&right, 2)]).unwrap();

    let mut parts: Vec<_> = traced
        .paths
        .iter()
        .map(|part| {
            let mut places = part.iter().map(|spot| (spot.x, traced.crossing(*spot))).collect::<Vec<_>>();
            places.sort();

            places
        })
        .collect();

    parts.sort();

    assert_eq!(parts, [[(0, Some((1, 7))), (100, Some((1, 7)))], [(200, Some((2, 7))), (300, Some((2, 7)))],]);
}

#[test]
fn gives_a_path_a_width() {
    let line = path([(0, 0), (1000, 0)]);

    let area = |end| -> f64 {
        widen_path(&line, 100.0, Corner::default(), end).unwrap().iter().map(|polygon| polygon.area()).sum()
    };

    assert_close(area(End::Flat), 200_000.0);

    // Half a circle at each end.
    assert!((area(End::Round) - 200_000.0 - 31_416.0).abs() < 500.0);
}

#[test]
fn a_path_that_ends_where_it_starts_becomes_a_ring() {
    let line = path([(0, 0), (1000, 0), (1000, 1000), (0, 1000), (0, 0)]);
    let ring = widen_path(&line, 100.0, Corner::Miter(3.0), End::Round).unwrap();
    let mut areas: Vec<f64> = ring.iter().map(|polygon| polygon.area() / 10_000.0).collect();
    areas.sort_by(f64::total_cmp);

    // No rounded end sticks out at the corner where it starts.
    assert_eq!(areas, [-64.0, 144.0]);
}

#[test]
fn a_contour_by_itself_is_a_hole_if_it_runs_clockwise() {
    let mut contour = square();
    let grown = offset_polygons([&contour], 10.0, Corner::default()).unwrap();

    assert_eq!(grown.iter().map(Polygon::area).collect::<Vec<_>>(), [14_400.0]);

    contour.points.reverse();
    let shrunk = offset_polygon(&contour, 10.0, Corner::default()).unwrap();

    assert_eq!(shrunk.iter().map(Polygon::area).collect::<Vec<_>>(), [-6_400.0]);
}
