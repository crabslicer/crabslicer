// SPDX-License-Identifier: AGPL-3.0-only

use crabslicer_voronoi::{Diagram, NONE, Source};

type Spot = [i32; 2];

fn outline(points: &[Spot]) -> Vec<(Spot, Spot)> {
    (0..points.len()).map(|index| (points[index], points[(index + 1) % points.len()])).collect()
}

fn distance(segment: (Spot, Spot), source: Source, x: f64, y: f64) -> f64 {
    let ([ax, ay], [bx, by]) = (segment.0.map(f64::from), segment.1.map(f64::from));

    let along = match source {
        Source::Start => 0.0,
        Source::End => 1.0,
        Source::Segment => {
            let (dx, dy) = (bx - ax, by - ay);

            (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0)
        }
    };

    (x - ax - along * (bx - ax)).hypot(y - ay - along * (by - ay))
}

fn star() -> Vec<(Spot, Spot)> {
    let points: Vec<Spot> = (0..40)
        .map(|index| {
            let angle = f64::from(index) * std::f64::consts::TAU / 40.0;
            let radius = if index % 2 == 0 { 5_000_000.0 } else { 2_100_000.0 + 50_000.0 * f64::from(index) };

            [(angle.cos() * radius) as i32, (angle.sin() * radius) as i32]
        })
        .collect();

    outline(&points)
}

#[test]
fn a_rectangle_has_a_ridge_in_the_middle() {
    let diagram = Diagram::new(outline(&[[0, 0], [300, 0], [300, 100], [0, 100]]));
    let mut places: Vec<_> = diagram.vertices.iter().map(|vertex| (vertex.x, vertex.y)).collect();
    places.sort_by(|a, b| a.partial_cmp(b).unwrap());

    let corners = [(0.0, 0.0), (0.0, 100.0), (300.0, 0.0), (300.0, 100.0)];

    assert_eq!(places, [corners[0], corners[1], (50.0, 50.0), (250.0, 50.0), corners[2], corners[3]]);
    // Four sides, and four corners.
    assert_eq!(diagram.cells.len(), 8);
}

#[test]
fn each_vertex_is_as_far_from_all_cells_round_it_and_no_cell_is_nearer() {
    let segments = star();
    let diagram = Diagram::new(segments.iter().copied());

    for vertex in &diagram.vertices {
        let nearest = segments.iter().map(|&segment| distance(segment, Source::Segment, vertex.x, vertex.y));
        let nearest = nearest.fold(f64::MAX, f64::min);
        let (mut edge, mut count) = (vertex.edge, 0);

        loop {
            let cell = diagram.cells[diagram.edges[edge].cell];
            let found = distance(segments[cell.segment], cell.source, vertex.x, vertex.y);

            assert!((found - nearest).abs() < 0.01, "{found} {nearest}");

            edge = diagram.around(edge);
            count += 1;

            if edge == vertex.edge {
                break;
            }
        }

        assert!(count >= 3 || nearest < 0.01);
    }
}

#[test]
fn edges_run_round_their_cell() {
    let diagram = Diagram::new(star());

    for (index, edge) in diagram.edges.iter().enumerate() {
        assert_eq!(diagram.edges[edge.twin].twin, index);
        assert_eq!(diagram.edges[edge.next].previous, index);
        assert_eq!(diagram.edges[edge.next].cell, edge.cell);

        if diagram.end(index) != NONE {
            assert_eq!(diagram.edges[edge.next].start, diagram.end(index));
        }
    }
}

#[test]
fn nothing_and_a_single_segment_have_no_vertices() {
    assert!(Diagram::new([]).cells.is_empty());

    let diagram = Diagram::new([([0, 0], [10, 0])]);

    assert_eq!((diagram.cells.len(), diagram.vertices.len()), (3, 0));
}

/// Outlines from OrcaSlicer's test_voronoi.cpp, which other versions of this left edges or vertices out of, or looped
/// for ever on. OrcaSlicer only asks that they come to an end. In the first, three vertices are far off, as in Boost:
/// what uses a diagram has to check it.
#[test]
fn outlines_that_were_trouble_have_whole_diagrams() {
    let outlines: &[&[&[Spot]]] = &[
        &[&[
            [0, 10_000_000],
            [700_000, 1],
            [700_000, 9_000_000],
            [9_100_000, 9_000_000],
            [9_100_000, 0],
            [10_000_000, 10_000_000],
        ]],
        &[&[[0, 0], [70_000_000, 0], [70_000_000, 1_300_000], [70_700_000, 14_000_000]]],
        &[&[
            [35_058_884, -25_732_145],
            [35_058_884, -19_586_070],
            [32_753_739, -20_246_796],
            [28_756_244, -21_010_725],
            [24_657_532, -21_657_939],
            [20_836_260, -21_960_233],
            [16_115_145, -22_070_742],
            [11_850_152, -21_839_761],
            [7_646_240, -21_470_177],
            [3_607_605, -20_786_940],
            [1_280_947, -20_329_742],
            [-292_823, -19_963_790],
            [-3_844_469, -18_809_741],
            [-7_237_277, -17_593_723],
            [-10_225_900, -16_143_761],
            [-13_030_266, -14_643_721],
            [-15_404_294, -12_977_561],
            [-17_601_713, -11_280_712],
            [-19_241_930, -9_435_607],
            [-20_714_420, -7_583_739],
            [-21_726_144, -5_664_355],
            [-22_579_294, -3_741_947],
            [-22_966_684, -1_786_321],
            [-23_200_322, 170_140],
            [-22_966_684, 2_126_602],
            [-22_579_296, 4_082_227],
            [-21_726_148, 6_004_637],
            [-20_714_424, 7_924_020],
            [-19_241_932, 9_775_888],
            [-17_601_717, 11_620_994],
            [-15_404_423, 13_317_749],
            [-13_030_276, 14_984_003],
            [-10_225_910, 16_484_042],
            [-7_237_288, 17_934_005],
            [-3_844_482, 19_150_025],
            [-292_841, 20_304_074],
            [1_280_949, 20_670_031],
            [3_607_587, 21_127_226],
            [7_646_218, 21_810_465],
            [11_850_128, 22_180_055],
            [16_115_122, 22_411_036],
            [20_836_263, 22_300_531],
            [24_657_513, 21_998_239],
            [28_756_227, 21_351_025],
            [32_753_725, 20_587_092],
            [35_058_893, 19_926_309],
            [35_058_893, 35_000_000],
            [-31_657_232, 35_000_000],
            [-31_657_202, -35_000_000],
            [35_058_881, -35_000_000],
        ]],
        &[&[
            [35_058_884, -25_732_145],
            [35_058_884, -19_586_070],
            [-31_657_202, -35_000_000],
            [35_058_881, -35_000_000],
        ]],
        &[&[
            [25_000_000, 25_000_000],
            [-25_000_000, 25_000_000],
            [-25_000_000, -25_000_000],
            [-12_412_500, -25_000_000],
            [25_000_000, -25_000_000],
        ]],
        &[&[
            [25_000_000, 25_000_000],
            [-25_000_000, 25_000_000],
            [-25_000_000, -25_000_000],
            [146_872, -25_000_000],
            [9_912_498, -25_000_000],
            [25_000_000, -25_000_000],
            [25_000_000, -8_056_252],
            [25_000_000, -146_873],
            [25_000_000, 10_790_627],
        ]],
        &[&[
            [25_000_000, 25_000_000],
            [-25_000_000, 25_000_000],
            [-25_000_000, -25_000_000],
            [146_872, -25_000_000],
            [25_000_000, -25_000_000],
            [25_000_000, -146_873],
        ]],
        &[
            &[
                [50_000_000, 50_000_000],
                [-50_000_000, 50_000_000],
                [-50_000_000, -50_000_000],
                [50_000_000, -50_000_000],
            ],
            &[
                [-45_000_000, -45_000_000],
                [-45_000_000, 45_000_000],
                [45_000_000, 45_000_000],
                [45_000_000, 8_280_000],
                [45_000_000, -45_000_000],
            ],
        ],
        &[
            &[
                [-29_715_088, -29_310_899],
                [-29_022_573, -28_618_384],
                [-27_771_147, -27_366_958],
                [-28_539_221, -26_519_393],
                [-30_619_013, -28_586_348],
                [-29_812_018, -29_407_830],
            ],
            &[
                [-27_035_112, -28_071_875],
                [-27_367_482, -27_770_679],
                [-28_387_008, -28_790_205],
                [-29_309_438, -29_712_635],
                [-29_406_319, -29_809_515],
                [-29_032_985, -30_179_156],
            ],
        ],
    ];

    for &polygons in outlines {
        let segments: Vec<_> = polygons.iter().flat_map(|points| outline(points)).collect();
        let diagram = Diagram::new(segments.iter().copied());

        // Each segment and each end of one.
        assert_eq!(diagram.cells.len(), 2 * segments.len());

        for (index, edge) in diagram.edges.iter().enumerate() {
            assert_eq!(diagram.edges[edge.twin].twin, index);
            assert_eq!(diagram.edges[edge.next].previous, index);
            assert_eq!(diagram.edges[edge.next].cell, edge.cell);
        }
    }
}
