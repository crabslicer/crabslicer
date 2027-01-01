// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: BridgeDetector.hpp and PrincipalComponents2D.cpp.

//! Which way to lay the threads of a bridge.

use crabslicer_geometry::{Point, Polygon, Scale, math};

type Vector = (f32, f32);

/// Below this two directions of an area do not depend on each other. In mm².
const NO_COVARIANCE: f64 = 1e-4;

/// The direction in which to print a bridge over `area`, whose sides `floating` lie on nothing. It has length one.
///
/// Threads run along the floating sides as far as that goes, so that few end in the air. Without any, they run across
/// the area's narrow way.
pub(crate) fn bridge_direction(floating: &[(Point, Point)], area: &[&Polygon], scale: Scale) -> (f64, f64) {
    if floating.is_empty() {
        let (x, y) = shorter_axis(area, scale);

        if (x, y) == (0.0, 0.0) {
            return (1.0, 0.0);
        }

        let length = (x * x + y * y).sqrt();

        return ((x / length).into(), (y / length).into());
    }

    // The directions square to the sides, those within a thousandth of a radian taken as one.
    let mut directions: Vec<(f64, (f64, f64))> = Vec::new();

    for &(a, b) in floating {
        // Subtracted as integers: a negative zero would turn the angle of an upright side around.
        let (x, y) = ((b.y - a.y) as f64, (a.x - b.x) as f64);
        let squared = x * x + y * y;
        let (x, y) = if squared > 0.0 { (x / squared.sqrt(), y / squared.sqrt()) } else { (x, y) };
        let rounded = (math::atan2(y, x) * 1000.0).ceil();

        if !directions.iter().any(|&(known, _)| known == rounded) {
            directions.push((rounded, (x, y)));
        }
    }

    let mut best = (f64::MAX, (1.0, 1.0));

    for (_, (x, y)) in directions {
        let mut cost = 0.0;

        for &(a, b) in floating {
            cost += ((b.x - a.x) as f64 * x + (b.y - a.y) as f64 * y).abs();
        }

        if cost < best.0 {
            best = (cost, (y, -x));
        }
    }

    best.1
}

/// The direction in which `area` extends least, by the spread of its points around the middle. Of any length.
fn shorter_axis(area: &[&Polygon], scale: Scale) -> Vector {
    let mut total = 0.0f32;
    let mut first: Vector = (0.0, 0.0);
    let mut second: Vector = (0.0, 0.0);
    let mut mixed = 0.0f32;

    let to_mm = |point: Point| {
        let mm = |units: i64| (units as f64 * scale.mm_per_unit()) as f32;

        (mm(point.x), mm(point.y))
    };

    for polygon in area {
        let points: Vec<Vector> = polygon.points.iter().map(|&point| to_mm(point)).collect();

        let Some(&a) = points.first() else {
            continue;
        };

        for pair in points[1..].windows(2) {
            let (b, c) = (pair[0], pair[1]);
            let turn = (b.0 - a.0) * (c.1 - b.1) - (b.1 - a.1) * (c.0 - b.0);
            let sign = if turn > 0.0 { 1.0 } else { -1.0 };
            let doubled = ((b.0 - a.0) * (c.1 - a.1) - (c.0 - a.0) * (b.1 - a.1)).abs();

            let square = |a: f32, b: f32, c: f32| doubled * (a * a + b * b + b * c + c * c + a * (b + c)) / 12.0;
            let mean = |a: f32, b: f32, c: f32| doubled * (a + b + c) / 6.0;

            let both = doubled
                * (1.0 / 24.0)
                * (a.1 * (b.0 + c.0)
                    + a.0 * (2.0 * a.1 + b.1 + c.1)
                    + b.1 * c.0
                    + b.0 * c.1
                    + 2.0 * b.0 * b.1
                    + 2.0 * c.0 * c.1);

            total += sign * (doubled * 0.5);
            first.0 += sign * mean(a.0, b.0, c.0);
            first.1 += sign * mean(a.1, b.1, c.1);
            second.0 += sign * square(a.0, b.0, c.0);
            second.1 += sign * square(a.1, b.1, c.1);
            mixed += sign * both;
        }
    }

    if total <= 0.0 {
        return (0.0, 0.0);
    }

    let middle = (first.0 / total, first.1 / total);
    let spread = (second.0 / total - middle.0 * middle.0, second.1 / total - middle.1 * middle.1);
    let covariance = f64::from(mixed / total - middle.0 * middle.1);

    if covariance.abs() < NO_COVARIANCE {
        return if spread.1 > spread.0 { (spread.0, 0.0) } else { (0.0, spread.1) };
    }

    // The eigenvector of the smaller eigenvalue of the covariance matrix.
    let sum = f64::from(spread.0 + spread.1);
    let apart = f64::from((spread.0 - spread.1) * (spread.0 - spread.1));
    let root = (apart + 4.0 * covariance * covariance).sqrt();
    let values = ((0.5 * (sum + root)) as f32, (0.5 * (sum - root)) as f32);
    let smaller = if values.0 > values.1 { values.1 } else { values.0 };

    ((f64::from(smaller - spread.1) / covariance) as f32, 1.0)
}
