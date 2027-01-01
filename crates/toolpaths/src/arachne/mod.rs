// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Arachne/WallToolPaths.cpp.

//! Walls whose lines are wider or narrower where that makes them fit: Arachne, from Cura and the paper "A framework
//! for adaptive width control of dense contour-parallel toolpaths in fused deposition modeling".

mod beading;
mod beads;
mod diagram;
mod graph;
mod line;
mod outline;
mod over_top;
mod plane;
mod skeleton;
mod touch;
mod walls;

use std::collections::HashSet;
use std::f32::consts::PI as HALF_TURN;
use std::f64::consts::PI;

use crabslicer_clipper::{ClipError, Corner, FillRule, Operation, clip, offset_polygons};
use crabslicer_geometry::{Point, Polygon, Scale, signed_area};

use beading::Strategy;
use outline::{Grid, Limits};
use plane::{is_within, minus};
use skeleton::Settings;

/// Lines are closer together than this many times their width if they touch.
const TOUCHING: f32 = 1.9;

/// A point of a line, with how wide the line is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Junction {
    pub point: Point,
    pub width: i64,

    /// How many lines lie between this and the closest outline.
    pub inset: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub junctions: Vec<Junction>,
    pub inset: usize,

    /// Whether it is the one in the middle between two sides, and belongs to both.
    pub is_odd: bool,

    /// Whether it ends where it starts.
    pub is_closed: bool,
}

/// How walls become wider and narrower. Percents are of the nozzle's diameter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VariableWidth {
    /// Over what length one line becomes two, in percent.
    pub transition_length: f64,

    /// A change of the number of lines is left out if they become no more than this wider or narrower, in percent.
    pub transition_margin: f64,

    /// Corners sharper than this, in degrees, get no lines of their own in the middle.
    pub transition_angle: f64,

    /// In percent.
    pub least_width: f64,
    pub first_layer_least_width: f64,

    /// Parts thinner than this, in percent, are not printed.
    pub least_feature: f64,

    /// Lines in the middle shorter than this many times their width are left out. Zero is half their width, too.
    pub least_length: f64,

    /// In millimetres: pieces shorter than this may go,
    pub resolution: f64,

    /// if the line moves by no more than this.
    pub deviation: f64,

    /// Over how many lines in the middle a change of width is spread.
    pub spread: i32,
}

impl Default for VariableWidth {
    /// OrcaSlicer's own settings.
    fn default() -> Self {
        Self {
            transition_length: 100.0,
            transition_margin: 25.0,
            transition_angle: 10.0,
            least_width: 85.0,
            first_layer_least_width: 85.0,
            least_feature: 25.0,
            least_length: 0.5,
            resolution: 0.5,
            deviation: 0.025,
            spread: 1,
        }
    }
}

impl VariableWidth {
    pub(crate) fn is_usable(&self) -> bool {
        let percents = [
            self.transition_length,
            self.transition_margin,
            self.least_width,
            self.first_layer_least_width,
            self.least_feature,
        ];

        percents.iter().all(|percent| (0.0..=1e4).contains(percent))
            && (1.0..=59.0).contains(&self.transition_angle)
            && (0.0..=25.0).contains(&self.least_length)
            && (0.005..=0.5).contains(&self.resolution)
            && (0.005..=0.05).contains(&self.deviation)
            && (1..=1000).contains(&self.spread)
    }
}

/// What the lines of a layer have in common.
#[derive(Clone, Copy)]
pub struct Widths {
    pub scale: Scale,
    pub nozzle_diameter: f64,
    pub layer_height: f64,
    pub is_first_layer: bool,

    /// Keeps lines in the middle only if they are longer than half their width.
    pub is_outside: bool,
}

/// The lines along the walls of outlines.
#[derive(Default)]
pub struct Lines {
    /// By how many lie between them and the closest outline. None of them is empty.
    pub insets: Vec<Vec<Line>>,

    /// What lies inside the lines.
    pub inside: Vec<Polygon>,
}

/// Lays up to `count` lines beside each other along all outlines, `outer` and then `inner` units apart. The first is
/// moved `offset` units further in.
pub fn lines_in(
    outlines: &[Polygon],
    (outer, inner): (i64, i64),
    count: usize,
    offset: i64,
    settings: &VariableWidth,
    widths: &Widths,
) -> Result<Lines, ClipError> {
    if count == 0 {
        return Ok(Lines { insets: Vec::new(), inside: outlines.to_vec() });
    }

    let units = |length: f64| widths.scale.scaled(length) as i64;
    let (resolution, deviation) = (units(settings.resolution), units(settings.deviation));

    let limits = Limits {
        shortest: resolution * resolution,
        deviation: deviation * deviation,
        half_hundredth: units(0.005),
        straight: units(1e-4),
    };

    let margin = deviation / 2 - 1;

    let corner = Corner::default();
    let mut prepared = offset_polygons(outlines, -margin as f32, corner)?;
    prepared = offset_polygons(&prepared, (margin * 2) as f32, corner)?;
    prepared = offset_polygons(&prepared, -margin as f32, corner)?;

    outline::simplify(&mut prepared, limits);
    outline::keep_apart(&mut prepared, margin, units(2.0));
    outline::remove_spikes(&mut prepared);
    outline::remove_straight(&mut prepared, 0.005);
    outline::keep_apart(&mut prepared, margin, units(2.0));
    outline::remove_spikes(&mut prepared);

    let small = outer as f64 / 2.0;
    outline::remove_small(&mut prepared, small * small);
    let prepared = clip(Operation::Union, &prepared, [], FillRule::NonZero)?;

    if prepared.iter().map(|polygon| signed_area(&polygon.points)).sum::<f64>() <= 0.0 {
        return Ok(Lines::default());
    }

    let strategy = strategy((outer, inner), count, offset, settings, widths);
    let unit = widths.scale.mm_per_unit() as f32;
    let of_nozzle = |percent: f64| ((percent * 0.01 * widths.nozzle_diameter) as f32 / unit) as i64;

    let settings_of_skeleton = Settings {
        strategy: &strategy,
        step_size: units(0.8),
        filter_distance: (100.0 / unit) as i64,
        filter_deviation: of_nozzle(settings.transition_margin),
    };

    let skeleton = skeleton::skeleton_of(&prepared, &settings_of_skeleton);
    let mut insets = beads::lines_of(skeleton, &settings_of_skeleton);
    let least_length = if settings.least_length == 0.0 { 0.5 } else { settings.least_length as f32 };
    let least_length = (!widths.is_outside).then_some(least_length);

    for lines in &mut insets {
        *lines = line::stitch(lines, inner - 1, strategy.hundredth);
        line::remove_short(lines, least_length);
    }

    let inside = line::take_inner_outlines(&mut insets);
    let inside = clip(Operation::Union, &inside, [], FillRule::EvenOdd)?;

    for line in insets.iter_mut().flatten() {
        line.simplify(limits, units(2.0));
    }

    Ok(Lines { insets, inside })
}

fn strategy(
    (outer, inner): (i64, i64),
    count: usize,
    offset: i64,
    settings: &VariableWidth,
    widths: &Widths,
) -> Strategy {
    let (mm, unit) = (widths.scale.mm_per_unit(), widths.scale.mm_per_unit() as f32);
    let of_nozzle = |percent: f64| ((percent * 0.01 * widths.nozzle_diameter) as f32 / unit) as i64;

    let width_of = |spacing: i64| {
        let (spacing, height) = (spacing as f32 * unit, widths.layer_height as f32);

        f64::from((f64::from(spacing) + f64::from(height) * (1.0 - 0.25 * PI)) as f32)
    };

    let least = if widths.is_first_layer { settings.first_layer_least_width } else { settings.least_width };
    let least_width = of_nozzle(least);
    let least_mm = least_width as f64 * mm;

    Strategy {
        outer_width: outer,
        inner_width: inner,
        transition_length: of_nozzle(settings.transition_length),
        angle: HALF_TURN * settings.transition_angle as f32 / 180.0,
        least_feature: of_nozzle(settings.least_feature),
        least_width,
        split_threshold: (2.0 * least_mm / width_of(outer) - 1.0).clamp(0.01, 0.99),
        add_threshold: (least_mm / width_of(inner)).clamp(0.01, 0.99),
        most_lines: 2 * count as i64,
        outer_offset: offset,
        spread: settings.spread,
        hundredth: widths.scale.scaled(0.01) as i64,
    }
}

/// Which lines touch and lie next to each other, so that one is to be printed before the other: as numbers of `lines`,
/// the one that comes first before the one that comes after it.
pub fn order_of_touching(lines: &[Line], is_outer_first: bool) -> HashSet<(usize, usize)> {
    let mut pairs = HashSet::new();

    let junctions = || {
        let of_line = |(number, line): (usize, &'_ Line)| (number, line.junctions.len());

        lines.iter().enumerate().map(of_line).flat_map(|(number, count)| (0..count).map(move |index| (number, index)))
    };

    let widest = lines.iter().flat_map(|line| &line.junctions).map(|junction| junction.width).max().unwrap_or(0);

    if widest == 0 {
        return pairs;
    }

    let radius = (widest as f32 * TOUCHING) as i64;
    let mut grid = Grid::new(radius);

    for (number, index) in junctions() {
        grid.insert(lines[number].junctions[index].point, (number, index));
    }

    for (number, index) in junctions() {
        let (line, junction) = (&lines[number], lines[number].junctions[index]);

        for (other_number, other_index) in grid.near(junction.point, radius) {
            let other = &lines[other_number];

            // Every pair is found from both sides. Here it is only from the inner one.
            if other.inset + 1 != line.inset {
                continue;
            }

            let other_junction = other.junctions[other_index];
            let most = (((junction.width + other_junction.width) / 2) as f32 * TOUCHING) as i64;

            if !is_within(minus(junction.point, other_junction.point), most) {
                continue;
            }

            pairs.insert(if is_outer_first { (other_number, number) } else { (number, other_number) });
        }
    }

    pairs
}

#[cfg(test)]
mod tests {
    use crabslicer_geometry::Region;

    use super::*;

    /// From OrcaSlicer's test_arachne_walls.cpp: a frame half a millimetre wide.
    #[test]
    fn no_line_is_printed_twice() {
        const LAYER_HEIGHT: f64 = 0.28;

        let square = |from: i64, to: i64| {
            let corners = [(from, from), (to, from), (to, to), (from, to)];

            Polygon::new(corners.map(|(x, y)| Point::new(x * 100_000, y * 100_000)).to_vec())
        };

        let mut hole = square(5, 195);
        hole.points.reverse();

        let spacing = |width: f64| ((width - LAYER_HEIGHT * (1.0 - 0.25 * PI)) * 1e6) as i64;
        let (outer, inner) = (spacing(0.42), spacing(0.45));
        let frame = Region::new(square(0, 200), vec![hole]);
        let outlines = crabslicer_clipper::offset(&[frame], -((420_000 - outer) as f32), Corner::default()).unwrap();

        for least_width in [50.0, 60.0] {
            let settings = VariableWidth { least_width, ..VariableWidth::default() };

            let widths = Widths {
                scale: Scale::STANDARD,
                nozzle_diameter: 0.4,
                layer_height: LAYER_HEIGHT,
                is_first_layer: false,
                is_outside: false,
            };

            let lines = lines_in(&outlines, (outer, inner), 2, outer / 2 - 210_000, &settings, &widths).unwrap();

            let pieces: Vec<[Point; 2]> = lines
                .insets
                .iter()
                .flatten()
                .flat_map(|line| line.junctions.windows(2).map(|pair| [pair[0].point, pair[1].point]))
                .collect();

            let is_near = |a: Point, b: Point| (a.x - b.x).abs() <= 100_000 && (a.y - b.y).abs() <= 100_000;

            assert!(!pieces.is_empty());

            for (index, &[a, b]) in pieces.iter().enumerate() {
                let is_same = |&[c, d]: &[Point; 2]| is_near(a, c) && is_near(b, d) || is_near(a, d) && is_near(b, c);

                assert!(!pieces[index + 1..].iter().any(is_same), "{least_width}: {a:?} {b:?}");
            }
        }
    }

    /// A long strip with shallow dents, from OrcaSlicer's test_arachne_walls.cpp as the two tests that follow.
    /// Simplifying its sides finds lines that are almost parallel and cross metres away.
    const STRIP: [(i64, i64); 112] = [
        (7087503, -23391709),
        (7087132, -20561941),
        (7086747, -20553248),
        (7073628, -20405423),
        (7073626, -20392159),
        (7086708, -20244320),
        (7087091, -20235627),
        (7086662, -16961945),
        (7086277, -16953252),
        (7073158, -16805426),
        (7073156, -16792162),
        (7086238, -16644323),
        (7086621, -16635629),
        (7086192, -13361943),
        (7085807, -13353250),
        (7072688, -13205426),
        (7072686, -13192162),
        (7085768, -13044324),
        (7086151, -13035631),
        (7085722, -9761944),
        (7085337, -9753253),
        (7072218, -9605425),
        (7072216, -9592161),
        (7085298, -9444322),
        (7085681, -9435629),
        (7085253, -6161945),
        (7084868, -6153252),
        (7071749, -6005424),
        (7071747, -5992161),
        (7084828, -5844323),
        (7085211, -5835630),
        (7084783, -2561944),
        (7084398, -2553251),
        (7071279, -2405423),
        (7071277, -2392160),
        (7084358, -2244322),
        (7084741, -2235629),
        (7084313, 1038057),
        (7083928, 1046751),
        (7070809, 1194575),
        (7070807, 1207839),
        (7083888, 1355677),
        (7084271, 1364370),
        (7083843, 4638057),
        (7083458, 4646751),
        (7070339, 4794575),
        (7070337, 4807839),
        (7083418, 4955677),
        (7083801, 4964370),
        (7083372, 8238057),
        (7082987, 8246750),
        (7069868, 8394573),
        (7069866, 8407837),
        (7082948, 8555676),
        (7083331, 8564369),
        (7082902, 11838056),
        (7082517, 11846749),
        (7069398, 11994573),
        (7069396, 12007837),
        (7082478, 12155676),
        (7082861, 12164370),
        (7082432, 15438057),
        (7082047, 15446750),
        (7068928, 15594573),
        (7068926, 15607837),
        (7082008, 15755676),
        (7082391, 15764369),
        (7081962, 19038059),
        (7081577, 19046752),
        (7068458, 19194574),
        (7068456, 19207839),
        (7081538, 19355678),
        (7081921, 19364372),
        (7081495, 22594134),
        (6593891, 22594071),
        (6594318, 19358230),
        (6581172, 19201141),
        (6594355, 19044073),
        (6594788, 15758227),
        (6581642, 15601139),
        (6594825, 15444071),
        (6595258, 12158228),
        (6582111, 12001139),
        (6595295, 11844070),
        (6595728, 8558227),
        (6582582, 8401139),
        (6595765, 8244072),
        (6596197, 4958229),
        (6583052, 4801135),
        (6596236, 4644072),
        (6596667, 1358228),
        (6583522, 1201135),
        (6596706, 1044072),
        (6597137, -2241771),
        (6583992, -2398865),
        (6597176, -2555929),
        (6597607, -5841771),
        (6584462, -5998865),
        (6597646, -6155929),
        (6598078, -9441771),
        (6584931, -9598860),
        (6598115, -9755930),
        (6598548, -13041773),
        (6585402, -13198861),
        (6598585, -13355929),
        (6599018, -16641771),
        (6585871, -16798860),
        (6599055, -16955931),
        (6599488, -20241769),
        (6586342, -20398858),
        (6599525, -20555927),
        (6599898, -23391773),
    ];

    const SPACING_OF_ROUNDED_SIDES: f64 = 1.0 - 0.25 * PI;

    /// In units, for layers of 0.2 mm.
    fn spacing(width: f64) -> i64 {
        ((width - 0.2 * SPACING_OF_ROUNDED_SIDES) * 1e6) as i64
    }

    fn usual_widths() -> Widths {
        Widths {
            scale: Scale::STANDARD,
            nozzle_diameter: 0.4,
            layer_height: 0.2,
            is_first_layer: false,
            is_outside: false,
        }
    }

    #[test]
    fn lines_stay_inside_a_strip_that_is_almost_straight() {
        let outline = Polygon::new(STRIP.map(|(x, y)| Point::new(x, y)).to_vec());

        let bounds = |points: &[Point]| {
            let range =
                |of: fn(&Point) -> i64| (points.iter().map(of).min().unwrap(), points.iter().map(of).max().unwrap());

            [range(|point| point.x), range(|point| point.y)]
        };

        let [(left, right), (front, back)] = bounds(&outline.points);
        let spacing = spacing(0.4);
        let count = (right - left).max(back - front) / spacing + 1;
        let settings = VariableWidth::default();
        let lines = lines_in(&[outline], (spacing, spacing), count as usize, 0, &settings, &usual_widths()).unwrap();

        let points: Vec<Point> = lines.insets.iter().flatten().flat_map(Line::points).collect();

        assert!(!points.is_empty());

        let [(least_x, most_x), (least_y, most_y)] = bounds(&points);

        assert!(least_x >= left - 100_000 && most_x <= right + 100_000, "{least_x} to {most_x}");
        assert!(least_y >= front - 100_000 && most_y <= back + 100_000, "{least_y} to {most_y}");
    }

    /// Between the holes there is room for nothing but walls. Where those of two holes meet, joining them must not make
    /// a path that runs around the holes.
    #[test]
    fn what_is_inside_the_lines_is_not_in_a_hole() {
        let polygon = |points: [(f64, f64); 4]| {
            Polygon::new(points.map(|(x, y)| Point::new((x * 1e6) as i64, (y * 1e6) as i64)).to_vec())
        };

        let outlines = [
            polygon([(19.55, 0.0), (19.55, 19.5), (0.0, 19.55), (0.0, 0.0)]),
            polygon([(10.2, 10.65), (10.15, 17.65), (17.75, 17.75), (17.7, 10.65)]),
            polygon([(1.85, 10.15), (1.8, 17.7), (9.4, 17.7), (9.45, 10.15)]),
            polygon([(10.15, 1.85), (10.1, 8.85), (17.75, 8.85), (17.7, 1.8)]),
        ];

        let spacings = (spacing(0.42), spacing(0.45));
        let lines = lines_in(&outlines, spacings, 2, 0, &VariableWidth::default(), &usual_widths()).unwrap();
        let inside = crabslicer_clipper::unite(&lines.inside, FillRule::EvenOdd).unwrap();

        let is_inside =
            |x: i64, y: i64| inside.iter().any(|region| region.contains(Point::new(x * 1_000_000, y * 1_000_000)));

        assert!(is_inside(5, 5));
        assert_eq!([(14, 14), (5, 14), (14, 5)].map(|(x, y)| is_inside(x, y)), [false; 3]);
    }

    /// Their tips are metres away, which the skeleton cannot be made of.
    #[test]
    fn a_sliver_without_end_gets_no_lines() {
        for points in [
            [(7_085_722, -9_761_944), (7_086_662, -16_961_944), (8_169_022, -8_295_690_726)],
            [(8_805_310, -23_391_484), (8_008_853, 6_064_690_973), (8_534_015, -23_391_518)],
        ] {
            let sliver = Polygon::new(points.map(|(x, y)| Point::new(x, y)).to_vec());
            let spacing = spacing(0.4);
            let strategy = strategy((spacing, spacing), 130, 0, &VariableWidth::default(), &usual_widths());

            let settings = Settings {
                strategy: &strategy,
                step_size: 800_000,
                filter_distance: 100_000_000,
                filter_deviation: 100_000,
            };

            let insets = beads::lines_of(skeleton::skeleton_of(&[sliver], &settings), &settings);

            assert_eq!(insets.iter().flatten().map(|line| line.junctions.len()).sum::<usize>(), 0);
        }
    }
}
