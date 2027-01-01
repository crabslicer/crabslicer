// SPDX-License-Identifier: AGPL-3.0-only
// Ported from Boost.Polygon 1.90: detail/voronoi_predicates.hpp and detail/voronoi_structures.hpp, by Andrii Sydorchuk
// (Boost Software License 1.0).

//! What the sweep asks: which site is nearer, and where the circle is that touches three sites.

use std::cmp::Ordering;

use crate::Source;
use crate::numbers::{Balance, Big, Robust, Wide, compare, cross, sum_of_roots};

/// A rounded result is taken if at most this many of its smallest steps may be wrong.
const TOLERANCE: u64 = 64;

pub type Spot = [i32; 2];

/// A point or a segment.
#[derive(Clone, Copy, Debug)]
pub struct Site {
    pub start: Spot,
    pub end: Spot,

    /// Its place in the order of the sweep.
    pub order: u32,

    /// The number of the segment that it is from.
    pub segment: u32,
    pub source: Source,

    /// Whether its ends are swapped: the side that the sweep sees is the other one.
    pub is_swapped: bool,
}

impl Site {
    pub fn is_segment(&self) -> bool {
        self.start != self.end
    }

    pub fn is_vertical(&self) -> bool {
        self.start[0] == self.end[0]
    }

    pub fn swapped(self) -> Self {
        Self { start: self.end, end: self.start, is_swapped: !self.is_swapped, ..self }
    }

    /// From the start to the end.
    fn direction(&self) -> (i64, i64) {
        between(self.start, self.end)
    }
}

/// A point where a vertex may be, and how far the sweep has to come for it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Circle {
    pub x: f64,
    pub y: f64,
    pub right: f64,
}

/// Which parts of a circle need exact numbers.
#[derive(Clone, Copy)]
struct Unsure {
    x: bool,
    y: bool,
    right: bool,
}

impl Unsure {
    fn of(x: Robust, y: Robust, right: Robust) -> Option<Self> {
        let is_unsure = |number: Robust| number.error > TOLERANCE as f64;
        let result = Self { x: is_unsure(x), y: is_unsure(y), right: is_unsure(right) };

        (result.x || result.y || result.right).then_some(result)
    }
}

fn between(from: Spot, to: Spot) -> (i64, i64) {
    (i64::from(to[0]) - i64::from(from[0]), i64::from(to[1]) - i64::from(from[1]))
}

fn sum(a: Spot, b: Spot) -> (i64, i64) {
    (i64::from(a[0]) + i64::from(b[0]), i64::from(a[1]) + i64::from(b[1]))
}

/// Above zero for a turn to the left.
fn turn(a: Spot, b: Spot, c: Spot) -> f64 {
    let (first, second) = (between(b, a), between(c, b));
    cross(first.0, first.1, second.0, second.1)
}

fn cross_of(a: (i64, i64), b: (i64, i64)) -> f64 {
    cross(a.0, a.1, b.0, b.1)
}

/// The order in which the sweep comes to sites.
pub fn is_site_before(a: &Site, b: &Site) -> bool {
    if a.start[0] != b.start[0] {
        return a.start[0] < b.start[0];
    }

    let (ay, by) = (a.start[1], b.start[1]);

    match (a.is_segment(), b.is_segment()) {
        (false, false) => ay < by,
        (false, true) => !b.is_vertical() || ay <= by,
        (true, _) if b.is_vertical() => a.is_vertical() && ay < by,
        (true, _) if a.is_vertical() => true,
        (true, _) if ay != by => ay < by,
        _ => turn(a.end, a.start, b.end) > 0.0,
    }
}

pub fn is_site_before_circle(site: &Site, circle: &Circle) -> bool {
    compare(site.start[0].into(), circle.right, TOLERANCE) == Ordering::Less
}

/// Between two arcs of the beach line: the sites of the arc below and of the one above.
#[derive(Clone, Copy, Debug)]
pub struct Border {
    pub below: Site,
    pub above: Site,
}

/// The order of borders along the beach line, as far to the right as the sweep is for the later one.
pub fn is_border_before(a: &Border, b: &Border) -> bool {
    let newest = |border: &Border| if border.below.order > border.above.order { border.below } else { border.above };
    let (site_a, site_b) = (newest(a), newest(b));
    let (point_a, point_b) = (site_a.start.min(site_a.end), site_b.start.min(site_b.end));

    match point_a[0].cmp(&point_b[0]) {
        Ordering::Less => return is_nearer(&a.below, &a.above, point_b),
        Ordering::Greater => return !is_nearer(&b.below, &b.above, point_a),
        Ordering::Equal => {}
    }

    match site_a.order.cmp(&site_b.order) {
        Ordering::Equal => height(a, true) < height(b, true),
        Ordering::Less => {
            let (y_a, y_b) = (height(a, false), height(b, true));

            if y_a.0 != y_b.0 { y_a.0 < y_b.0 } else { !site_a.is_segment() && y_a.1 < 0 }
        }
        Ordering::Greater => {
            let (y_a, y_b) = (height(a, true), height(b, false));

            if y_a.0 != y_b.0 { y_a.0 < y_b.0 } else { site_b.is_segment() || y_b.1 > 0 }
        }
    }
}

fn height(border: &Border, is_new: bool) -> (i32, i32) {
    let Border { below, above } = border;

    match below.order.cmp(&above.order) {
        Ordering::Equal => (below.start[1], 0),
        Ordering::Greater if !is_new && below.is_segment() && below.is_vertical() => (below.start[1], 1),
        Ordering::Greater => (below.end[1], 1),
        Ordering::Less => (above.start[1], -1),
    }
}

/// Whether the sweep at `point` sees the arc of `below` there, not that of `above`.
fn is_nearer(below: &Site, above: &Site, point: Spot) -> bool {
    match (below.is_segment(), above.is_segment()) {
        (false, false) => {
            let (b, a) = (below.start, above.start);

            match b[0].cmp(&a[0]) {
                Ordering::Greater if point[1] <= b[1] => return false,
                Ordering::Less if point[1] >= a[1] => return true,
                Ordering::Equal => return sum(b, a).1 < i64::from(point[1]) * 2,
                _ => {}
            }

            distance_to_point(below, point) < distance_to_point(above, point)
        }
        (false, true) => is_point_nearer(below, above, point, false),
        (true, false) => is_point_nearer(above, below, point, true),
        (true, true) if below.order == above.order => turn(below.start, below.end, point) > 0.0,
        (true, true) => distance_to_segment(below, point) < distance_to_segment(above, point),
    }
}

fn is_point_nearer(site: &Site, segment: &Site, point: Spot, is_turned: bool) -> bool {
    surely_nearer(site, segment, point, is_turned)
        .unwrap_or_else(|| is_turned ^ (distance_to_point(site, point) < distance_to_segment(segment, point)))
}

/// What can be told without distances.
fn surely_nearer(site: &Site, segment: &Site, point: Spot, is_turned: bool) -> Option<bool> {
    if turn(segment.start, segment.end, point) >= 0.0 {
        return Some(!segment.is_swapped);
    }

    let to_point = between(site.start, point);
    let direction = segment.direction();

    if segment.is_vertical() {
        return match point[1].cmp(&site.start[1]) {
            Ordering::Less if !is_turned => Some(false),
            Ordering::Greater if is_turned => Some(true),
            _ => None,
        };
    }

    if cross_of(direction, to_point) > 0.0 {
        return match (segment.is_swapped, is_turned) {
            (false, true) => Some(true),
            (true, false) => Some(false),
            _ => None,
        };
    }

    let (dx, dy) = (to_point.0 as f64, to_point.1 as f64);
    let (a, b) = (direction.0 as f64, direction.1 as f64);
    let left = a * (dy + dx) * (dy - dx);
    let right = (2.0 * b) * dx * dy;

    match compare(left, right, 4) {
        Ordering::Equal => None,
        order => ((order == Ordering::Greater) != is_turned).then_some(is_turned),
    }
}

fn distance_to_point(site: &Site, point: Spot) -> f64 {
    let dx = f64::from(site.start[0]) - f64::from(point[0]);
    let dy = f64::from(site.start[1]) - f64::from(point[1]);

    (dx * dx + dy * dy) / (2.0 * dx)
}

fn distance_to_segment(site: &Site, point: Spot) -> f64 {
    if site.is_vertical() {
        return (f64::from(site.start[0]) - f64::from(point[0])) * 0.5;
    }

    let direction = site.direction();
    let (a, b) = (direction.0 as f64, direction.1 as f64);
    let length = (a * a + b * b).sqrt();
    let k = if b < 0.0 { (length - b) / (a * a) } else { 1.0 / (b + length) };

    k * cross_of(direction, between(site.start, point))
}

/// The circle that touches three sites, which follow each other along the beach line, if the middle one's arc ends
/// there.
pub fn circle_of(a: &Site, b: &Site, c: &Site) -> Option<Circle> {
    let circle = match (a.is_segment(), b.is_segment(), c.is_segment()) {
        (false, false, false) => (turn(a.start, b.start, c.start) < 0.0).then(|| of_points(a, b, c))?,
        (false, false, true) => may_end_points(a, b, c, 3).then(|| of_points_and_segment(a, b, c, 3))?,
        (false, true, false) => may_end_points(a, c, b, 2).then(|| of_points_and_segment(a, c, b, 2))?,
        (true, false, false) => may_end_points(b, c, a, 1).then(|| of_points_and_segment(b, c, a, 1))?,
        (false, true, true) => may_end_segments(a, b, c, 1).then(|| of_point_and_segments(a, b, c, 1))?,
        (true, false, true) => may_end_segments(b, a, c, 2).then(|| of_point_and_segments(b, a, c, 2))?,
        (true, true, false) => may_end_segments(c, a, b, 3).then(|| of_point_and_segments(c, a, b, 3))?,
        (true, true, true) => (a.order != b.order && b.order != c.order).then(|| of_segments(a, b, c))?,
    };

    (![a, b, c].into_iter().any(|site| is_beyond_vertical(&circle, site))).then_some(circle)
}

fn is_beyond_vertical(circle: &Circle, site: &Site) -> bool {
    if !site.is_segment() || !site.is_vertical() {
        return false;
    }

    let (start, end) = if site.is_swapped { (site.end[1], site.start[1]) } else { (site.start[1], site.end[1]) };

    compare(circle.y, start.into(), TOLERANCE) == Ordering::Less
        || compare(circle.y, end.into(), TOLERANCE) == Ordering::Greater
}

fn may_end_points(a: &Site, b: &Site, segment: &Site, place: u32) -> bool {
    if place == 2 {
        return segment.start != a.start || segment.end != b.start;
    }

    let is_right = |point| turn(a.start, b.start, point) < 0.0;

    if place == 1 && a.start[0] >= b.start[0] {
        is_right(segment.start)
    } else if place == 3 && b.start[0] >= a.start[0] {
        is_right(segment.end)
    } else {
        is_right(segment.start) || is_right(segment.end)
    }
}

fn may_end_segments(point: &Site, a: &Site, b: &Site, place: u32) -> bool {
    if a.order == b.order {
        return false;
    }

    if place == 2 {
        if !a.is_swapped && b.is_swapped {
            return false;
        }

        if a.is_swapped == b.is_swapped && turn(a.start, point.start, b.end) >= 0.0 {
            return false;
        }
    }

    true
}

fn of_points(a: &Site, b: &Site, c: &Site) -> Circle {
    let number = |a: i32, b: i32, sign: f64| f64::from(a) + sign * f64::from(b);
    let difference = |a: &Site, b: &Site, axis: usize| number(a.start[axis], b.start[axis], -1.0);
    let sum = |a: &Site, b: &Site, axis: usize| number(a.start[axis], b.start[axis], 1.0);

    let (dx1, dx2, dx3) = (difference(a, b, 0), difference(b, c, 0), difference(a, c, 0));
    let (dy1, dy2, dy3) = (difference(a, b, 1), difference(b, c, 1), difference(a, c, 1));
    let (sx1, sx2, sy1, sy2) = (sum(a, b, 0), sum(b, c, 0), sum(a, b, 1), sum(b, c, 1));

    let (first, second) = (between(b.start, a.start), between(c.start, b.start));
    let inverse = 0.5 / cross(first.0, second.0, first.1, second.1);

    let product = |a: f64, b: f64, c: f64| Robust::new(a * b * c, 2.0);
    let (mut x, mut y) = (Balance::default(), Balance::default());
    x += product(dx1, sx1, dy2);
    x += product(dy1, sy1, dy2);
    x -= product(dx2, sx2, dy1);
    x -= product(dy2, sy2, dy1);
    y += product(dx2, sx2, dx1);
    y += product(dy2, sy2, dx1);
    y -= product(dx1, sx1, dx2);
    y -= product(dy1, sy1, dx2);

    let mut right = x;
    let squares = (dx1 * dx1 + dy1 * dy1) * (dx2 * dx2 + dy2 * dy2) * (dx3 * dx3 + dy3 * dy3);
    right -= Robust::new(squares.sqrt(), 5.0);

    let (x, y, right) = (x.total(), y.total(), right.total());
    let mut circle = Circle { x: x.value * inverse, y: y.value * inverse, right: right.value * inverse };

    if let Some(unsure) = Unsure::of(x, y, right) {
        exactly_of_points(a, b, c, &mut circle, unsure);
    }

    circle
}

fn exactly_of_points(a: &Site, b: &Site, c: &Site, circle: &mut Circle, unsure: Unsure) {
    let big = |(x, y): (i64, i64)| (Big::from(x), Big::from(y));
    let (dx1, dy1) = big(between(b.start, a.start));
    let (dx2, dy2) = big(between(c.start, b.start));
    let (dx3, dy3) = big(between(c.start, a.start));
    let (sx1, sy1) = big(sum(a.start, b.start));
    let (sx2, sy2) = big(sum(b.start, c.start));

    let inverse = 0.5 / (dx1 * dy2 - dx2 * dy1).to_f64();
    let first = dx1 * sx1 + dy1 * sy1;
    let second = dx2 * sx2 + dy2 * sy2;

    if unsure.x || unsure.right {
        let x = first * dy2 - second * dy1;
        circle.x = x.to_f64() * inverse;

        if unsure.right {
            let square = (dx1 * dx1 + dy1 * dy1) * (dx2 * dx2 + dy2 * dy2) * (dx3 * dx3 + dy3 * dy3);
            let radius = square.to_f64().sqrt();

            circle.right = if circle.x < 0.0 {
                (x * x - square).to_f64() * inverse / (x.to_f64() + radius)
            } else if inverse < 0.0 {
                circle.x - radius * inverse
            } else {
                circle.x + radius * inverse
            };
        }
    }

    if unsure.y {
        circle.y = (second * dx1 - first * dx2).to_f64() * inverse;
    }
}

fn of_points_and_segment(a: &Site, b: &Site, segment: &Site, place: u32) -> Circle {
    let direction = segment.direction();
    let (line_a, line_b) = (direction.1, -direction.0);
    let (to_b, from_b) = (between(a.start, b.start), between(b.start, a.start));
    let (across_x, across_y) = (to_b.1 as f64, from_b.0 as f64);

    let once = |a: (i64, i64), b: (i64, i64)| Robust::new(cross_of(a, b), 1.0);

    let end_from = |site: &Site| {
        let (x, y) = between(site.start, segment.end);

        (y, x)
    };

    let along = once((line_a, line_b), to_b);
    let to_a = once((-line_a, line_b), end_from(a));
    let to_b = once((-line_a, line_b), end_from(b));
    let slant = once((from_b.1, from_b.0), (direction.1, direction.0));
    let (line_a, line_b) = (line_a as f64, line_b as f64);
    let inverse_length = Robust::new(1.0 / (line_a * line_a + line_b * line_b).sqrt(), 3.0);

    let mut t = Balance::default();

    if slant.value == 0.0 {
        t += along / (Robust::exact(8.0) * to_a);
        t -= to_a / (Robust::exact(2.0) * along);
    } else {
        let root = ((along * along + slant * slant) * to_a * to_b).sqrt();

        if place == 2 {
            t -= root / (slant * slant);
        } else {
            t += root / (slant * slant);
        }

        t += along * (to_a + to_b) / (Robust::exact(2.0) * slant * slant);
    }

    let middle = |axis: usize| Robust::exact(0.5 * (f64::from(a.start[axis]) + f64::from(b.start[axis])));
    let (mut x, mut y) = (Balance::default(), Balance::default());
    x += middle(0);
    x += t * Robust::exact(across_x);
    y += middle(1);
    y += t * Robust::exact(across_y);

    let (line_a, line_b) = (Robust::exact(line_a), Robust::exact(line_b));
    let (mut radius, mut right) = (Balance::default(), x);
    radius -= line_a * Robust::exact(segment.start[0].into());
    radius -= line_b * Robust::exact(segment.start[1].into());
    radius += x * line_a;
    radius += y * line_b;

    if radius.is_negative() {
        radius = -radius;
    }

    right += radius * inverse_length;

    let (x, y, right) = (x.total(), y.total(), right.total());
    let mut circle = Circle { x: x.value, y: y.value, right: right.value };

    if let Some(unsure) = Unsure::of(x, y, right) {
        exactly_of_points_and_segment(a, b, segment, place, &mut circle, unsure);
    }

    circle
}

fn exactly_of_points_and_segment(a: &Site, b: &Site, segment: &Site, place: u32, circle: &mut Circle, unsure: Unsure) {
    let direction = segment.direction();
    let (line_a, line_b) = (Big::from(direction.1), Big::from(-direction.0));
    let square_length = line_a * line_a + line_b * line_b;
    let length = || square_length.to_f64().sqrt();

    let (across_x, across_y) = (between(a.start, b.start).1, between(b.start, a.start).0);
    let (across_x, across_y) = (Big::from(across_x), Big::from(across_y));
    let (sum_x, sum_y) = sum(a.start, b.start);
    let along = line_a * across_x + line_b * across_y;
    let slant = across_x * line_b - across_y * line_a;

    let to_line = |site: &Site| {
        let (x, y) = between(segment.end, site.start);

        line_a * x - line_b * -y
    };

    let (to_a, to_b) = (to_line(a), to_line(b));
    let both = to_a + to_b;
    let one = Big::from(1);

    if slant.is_zero() {
        let number = along * along - both * both;
        let divisor = along * both;
        let inverse = 1.0 / divisor.to_f64();
        let x = divisor * sum_x * 2 + number * across_x;
        let y = divisor * sum_y * 2 + number * across_y;

        if unsure.x {
            circle.x = 0.25 * x.to_f64() * inverse;
        }

        if unsure.y {
            circle.y = 0.25 * y.to_f64() * inverse;
        }

        if unsure.right {
            let numbers = [x, divisor * both * 2 + number * along];
            circle.right = 0.25 * sum_of_roots(&numbers, &[square_length, one]).to_f64() * inverse / length();
        }

        return;
    }

    let root = (along * along + slant * slant) * to_a * to_b * 4;
    let inverse = 1.0 / slant.to_f64();
    let inverse = inverse * inverse;
    let signed = |number: Big| if place == 2 { -number } else { number };

    let x = [sum_x, sum_y].map(Big::from).map(|sum| sum * slant * slant);
    let (x, y) = (x[0] + along * both * across_x, x[1] + along * both * across_y);

    if unsure.x {
        circle.x = 0.5 * sum_of_roots(&[x, signed(across_x)], &[one, root]).to_f64() * inverse;
    }

    if unsure.y {
        circle.y = 0.5 * sum_of_roots(&[y, signed(across_y)], &[one, root]).to_f64() * inverse;
    }

    if unsure.right {
        let numbers = [x, signed(across_x), both * (slant * slant + along * along), signed(along)];
        let roots = [square_length, root * square_length, one, root];
        circle.right = 0.5 * sum_of_roots(&numbers, &roots).to_f64() * inverse / length();
    }
}

fn of_point_and_segments(point: &Site, first: &Site, second: &Site, place: u32) -> Circle {
    // The first one is taken from its end to its start.
    let (start1, end1, start2, end2) = (first.end, first.start, second.start, second.end);
    let (along1, along2) = (between(start1, end1), between(start2, end2));
    let (a1, b1) = (along1.0 as f64, along1.1 as f64);
    let (a2, b2) = (along2.0 as f64, along2.1 as f64);

    let once = |a: (i64, i64), b: (i64, i64)| Robust::new(cross_of(a, b), 1.0);
    let flip = |(x, y): (i64, i64)| (y, x);
    let exact = Robust::exact;
    let coordinate = |spot: Spot, axis: usize| f64::from(spot[axis]);
    let slant = once(flip(along1), flip(along2));

    let (x, y, right) = if slant.value == 0.0 {
        let square = Robust::new(a1 * a1 + b1 * b1, 2.0);
        let apart = once(flip(along1), flip(between(start1, start2)));

        let root = Robust::new(
            cross_of(along1, between(start1, point.start)) * cross_of(flip(along1), flip(between(start2, point.start))),
            3.0,
        );

        let middle = |axis: usize| (coordinate(start1, axis) + coordinate(start2, axis)) * 0.5;

        let mut t = Balance::default();
        t -= exact(a1) * exact(middle(0) - coordinate(point.start, 0));
        t -= exact(b1) * exact(middle(1) - coordinate(point.start, 1));

        if place == 2 {
            t += root.sqrt();
        } else {
            t -= root.sqrt();
        }

        t /= square;

        let (mut x, mut y) = (Balance::default(), Balance::default());
        x += exact(middle(0));
        x += t * exact(a1);
        y += exact(middle(1));
        y += t * exact(b1);

        let mut right = x;
        let half = exact(0.5) * apart / square.sqrt();

        if apart.is_negative() {
            right -= half;
        } else {
            right += half;
        }

        (x, y, right)
    } else {
        let length1 = Robust::new((a1 * a1 + b1 * b1).sqrt(), 2.0);
        let length2 = Robust::new((a2 * a2 + b2 * b2).sqrt(), 2.0);
        let a = once(along1, (-along2.1, along2.0));
        let a = if a.is_negative() { (slant * slant) / (length1 * length2 - a) } else { a + length1 * length2 };

        let side1 = once(flip(along1), flip(between(point.start, end1)));
        let side2 = once(along2, between(point.start, end2));
        let root = exact(2.0) * a * side1 * side2;

        let place_of = |spot: Spot| (i64::from(spot[0]), i64::from(spot[1]));
        let c1 = once(flip(along1), flip(place_of(end1)));
        let c2 = once(along2, place_of(end2));
        let inverse = exact(1.0) / slant;

        let (mut meet_x, mut meet_y) = (Balance::default(), Balance::default());
        meet_x += exact(a2) * c1 * inverse;
        meet_x += exact(a1) * c2 * inverse;
        meet_y += exact(b1) * c2 * inverse;
        meet_y += exact(b2) * c1 * inverse;

        let across = (-i64::from(point.start[1]), i64::from(point.start[0]));
        let mut b = Balance::default();
        b += meet_x * (exact(a1) * length2);
        b += meet_x * (exact(a2) * length1);
        b += meet_y * (exact(b1) * length2);
        b += meet_y * (exact(b2) * length1);
        b -= length1 * once(along2, across);
        b -= length2 * once(along1, across);

        let mut t = -b;
        // As an empty sum minus `b`, which counts as one more step.
        let zero = Robust::default();
        t.added = zero + t.added;
        t.taken = zero + t.taken;

        if place == 2 {
            t += root.sqrt();
        } else {
            t -= root.sqrt();
        }

        t /= a * a;

        let (mut x, mut y) = (meet_x, meet_y);
        x += t * (exact(a1) * length2);
        x += t * (exact(a2) * length1);
        y += t * (exact(b1) * length2);
        y += t * (exact(b2) * length1);

        if t.is_negative() {
            t = -t;
        }

        let mut right = x;

        if slant.is_negative() {
            right -= t * slant;
        } else {
            right += t * slant;
        }

        (x, y, right)
    };

    let (x, y, right) = (x.total(), y.total(), right.total());
    let mut circle = Circle { x: x.value, y: y.value, right: right.value };

    if let Some(unsure) = Unsure::of(x, y, right) {
        exactly_of_point_and_segments(point, first, second, place, &mut circle, unsure);
    }

    circle
}

fn exactly_of_point_and_segments(
    point: &Site,
    first: &Site,
    second: &Site,
    place: u32,
    circle: &mut Circle,
    unsure: Unsure,
) {
    let (start1, end1, start2, end2) = (first.end, first.start, second.start, second.end);
    let big = |(x, y): (i64, i64)| (Big::from(x), Big::from(y));
    let (a1, b1) = big(between(start1, end1));
    let (a2, b2) = big(between(start2, end2));
    let (point_x, point_y) = (i64::from(point.start[0]), i64::from(point.start[1]));
    let slant = a2 * b1 - a1 * b2;
    let one = Big::from(1);

    if slant.is_zero() {
        let divisor = 2.0 * (a1 * a1 + b1 * b1).to_f64();
        let apart = between(start1, start2);
        let apart = b1 * apart.0 - a1 * apart.1;
        let (from1, from2) = (between(start1, point.start), between(start2, point.start));
        let (side1, side2) = (a1 * from1.1 - b1 * from1.0, b1 * from2.0 - a1 * from2.1);
        let roots = [side1 * side2, one, a1 * a1 + b1 * b1];
        let (sum_x, sum_y) = sum(start1, start2);
        let sign = if place == 2 { 2 } else { -2 };

        if unsure.y {
            let rest = a1 * a1 * sum_y - a1 * b1 * (sum_x - point_x * 2) + b1 * b1 * (point_y * 2);
            circle.y = sum_of_roots(&[b1 * sign, rest], &roots[..2]).to_f64() / divisor;
        }

        if unsure.x || unsure.right {
            let rest = b1 * b1 * sum_x - a1 * b1 * (sum_y - point_y * 2) + a1 * a1 * (point_x * 2);
            let numbers = [a1 * sign, rest, if apart.is_negative() { -apart } else { apart }];

            if unsure.x {
                circle.x = sum_of_roots(&numbers[..2], &roots[..2]).to_f64() / divisor;
            }

            if unsure.right {
                circle.right = sum_of_roots(&numbers, &roots).to_f64() / divisor;
            }
        }

        return;
    }

    let c1 = b1 * i64::from(end1[0]) - a1 * i64::from(end1[1]);
    let c2 = a2 * i64::from(end2[1]) - b2 * i64::from(end2[0]);
    let meet_x = a1 * c2 + a2 * c1;
    let meet_y = b1 * c2 + b2 * c1;
    let dx = meet_x - slant * point_x;
    let dy = meet_y - slant * point_y;

    if dx.is_zero() && dy.is_zero() {
        let divisor = slant.to_f64();
        let x = meet_x.to_f64() / divisor;
        *circle = Circle { x, y: meet_y.to_f64() / divisor, right: x };

        return;
    }

    let sign = (if place == 2 { 1 } else { -1 }) * (if slant.is_negative() { 1 } else { -1 });

    let roots =
        [a1 * a1 + b1 * b1, a2 * a2 + b2 * b2, a1 * a2 + b1 * b2, (a1 * dy - b1 * dx) * (a2 * dy - b2 * dx) * -2];

    let scale = nested_roots(&[a2 * -dx + b2 * -dy, a1 * -dx + b1 * -dy, Big::from(sign), Big::ZERO], &roots).to_f64();
    let divisor = scale * slant.to_f64();
    let square = dx * dx + dy * dy;
    let (along1, along2) = (dx * a1 + dy * b1, dx * a2 + dy * b2);

    if unsure.y {
        let numbers = [b2 * square - meet_y * along2, b1 * square - meet_y * along1, meet_y * sign, Big::ZERO];
        circle.y = nested_roots(&numbers, &roots).to_f64() / divisor;
    }

    if unsure.x || unsure.right {
        let mut numbers = [a2 * square - meet_x * along2, a1 * square - meet_x * along1, meet_x * sign, Big::ZERO];

        if unsure.x {
            circle.x = nested_roots(&numbers, &roots).to_f64() / divisor;
        }

        if unsure.right {
            numbers[3] = slant * square * if scale < 0.0 { -1 } else { 1 };
            circle.right = nested_roots(&numbers, &roots).to_f64() / divisor;
        }
    }
}

/// a0 sqrt(b0) + a1 sqrt(b1) + a2 sqrt(b3 (sqrt(b0 b1) + b2)) + a3
fn nested_roots(a: &[Big; 4], b: &[Big; 4]) -> Wide {
    let one = Big::from(1);
    let inner = sum_of_roots(&[one, b[2]], &[b[0] * b[1], one]).sqrt();
    let right = sum_of_roots(&a[2..3], &b[3..]) * inner;
    let squares = a[0] * a[0] * b[0] + a[1] * a[1] * b[1];
    let mixed = a[0] * a[1] * 2 - a[2] * a[2] * b[3];

    if a[3].is_zero() {
        let left = sum_of_roots(&a[..2], &b[..2]);

        if left.has_sign_of(right) {
            return left + right;
        }

        let numbers = [squares - a[2] * a[2] * b[3] * b[2], mixed];

        return sum_of_roots(&numbers, &[one, b[0] * b[1]]) / (left - right);
    }

    let left = sum_of_roots(&[a[0], a[1], a[3]], &[b[0], b[1], one]);

    if left.has_sign_of(right) {
        return left + right;
    }

    let numbers = [a[3] * a[0] * 2, a[3] * a[1] * 2, squares + a[3] * a[3] - a[2] * a[2] * b[2] * b[3], mixed];

    four_roots(&numbers, &[b[0], b[1], one, b[0] * b[1]]) / (left - right)
}

/// As [`sum_of_roots`] of four, where the third root is one and the last is the first two multiplied.
fn four_roots(a: &[Big; 4], b: &[Big; 4]) -> Wide {
    let (left, right) = (sum_of_roots(&a[..2], &b[..2]), sum_of_roots(&a[2..], &b[2..]));

    if left.has_sign_of(right) {
        return left + right;
    }

    let numbers = [
        a[0] * a[0] * b[0] + a[1] * a[1] * b[1] - a[2] * a[2] - a[3] * a[3] * b[0] * b[1],
        (a[0] * a[1] - a[2] * a[3]) * 2,
    ];

    sum_of_roots(&numbers, &[Big::from(1), b[3]]) / (left - right)
}

fn of_segments(a: &Site, b: &Site, c: &Site) -> Circle {
    let once = |a: (i64, i64), b: (i64, i64)| Robust::new(cross_of(a, b), 1.0);

    let line = |site: &Site| {
        let spot = |spot: Spot| (i64::from(spot[0]), i64::from(spot[1]));
        let (x, y) = site.direction();
        let (x, y) = (Robust::exact(x as f64), Robust::exact(y as f64));

        (x, y, once(spot(site.start), spot(site.end)), (x * x + y * y).sqrt())
    };

    let (a1, b1, c1, length1) = line(a);
    let (a2, b2, c2, length2) = line(b);
    let (a3, b3, c3, length3) = line(c);
    let cross12 = once(a.direction(), b.direction());
    let cross23 = once(b.direction(), c.direction());
    let cross31 = once(c.direction(), a.direction());

    let mut divisor = Balance::default();
    divisor += cross12 * length3;
    divisor += cross23 * length1;
    divisor += cross31 * length2;

    let mut radius = Balance::default();
    radius -= cross12 * c3;
    radius -= cross23 * c1;
    radius -= cross31 * c2;

    let place = |a1: Robust, a2: Robust, a3: Robust| {
        let mut place = Balance::default();
        place += a1 * c2 * length3;
        place -= a2 * c1 * length3;
        place += a2 * c3 * length1;
        place -= a3 * c2 * length1;
        place += a3 * c1 * length2;
        place -= a1 * c3 * length2;

        place
    };

    let (x, y) = (place(a1, a2, a3), place(b1, b2, b3));
    let mut right = x;
    right += radius;

    let divisor = divisor.total();
    let (x, y, right) = (x.total() / divisor, y.total() / divisor, right.total() / divisor);
    let mut circle = Circle { x: x.value, y: y.value, right: right.value };

    if let Some(unsure) = Unsure::of(x, y, right) {
        exactly_of_segments([a, b, c], &mut circle, unsure);
    }

    circle
}

fn exactly_of_segments(sites: [&Site; 3], circle: &mut Circle, unsure: Unsure) {
    let a = sites.map(|site| Big::from(site.direction().0));
    let b = sites.map(|site| Big::from(site.direction().1));

    let c = sites.map(|Site { start, end, .. }| {
        let product = |a: i32, b: i32| i64::from(a) * i64::from(b);

        Big::from(product(start[0], end[1]).wrapping_sub(product(start[1], end[0])))
    });

    let one = Big::from(1);
    let squares = [0, 1, 2].map(|i| a[i] * a[i] + b[i] * b[i]);

    let crossed = |a: &[Big; 3], b: &[Big; 3]| {
        [0, 1, 2].map(|i| {
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);

            a[j] * b[k] - a[k] * b[j]
        })
    };

    let divisor = sum_of_roots(&crossed(&a, &b), &squares).to_f64();

    if unsure.y {
        circle.y = sum_of_roots(&crossed(&b, &c), &squares).to_f64() / divisor;
    }

    if unsure.x || unsure.right {
        let numbers = crossed(&a, &c);

        if unsure.x {
            circle.x = sum_of_roots(&numbers, &squares).to_f64() / divisor;
        }

        if unsure.right {
            let [first, second, third] = numbers;
            let rest = first * b[0] + second * b[1] + third * b[2];
            let roots = [squares[0], squares[1], squares[2], one];
            circle.right = sum_of_roots(&[first, second, third, rest], &roots).to_f64() / divisor;
        }
    }
}
