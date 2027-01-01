// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: MutablePolygon.hpp and MutablePolygon.cpp (remove_duplicates, clip_narrow_corner,
// smooth_outward), which is from Cura's ConstPolygonRef::smooth_outward() by Tim Kuipers.

//! Fills the narrow corners around a polygon.

use crabslicer_geometry::{Point, Polygon, Scale};

/// Points closer to each other are one, in millimetres.
const SAME: f64 = 0.01;

/// OrcaSlicer's `EPSILON`, in millimetres.
const CLOSE: f64 = 1e-4;

/// Cuts off every narrow corner outside the polygons with a side of `length` units. Holes that get filled are gone.
pub fn smooth_outward(polygons: Vec<Polygon>, length: i64, scale: Scale) -> Vec<Polygon> {
    let smoothed = polygons.into_iter().map(|polygon| {
        let mut ring = Ring::new(&polygon.points);
        ring.join_close(scale.scaled(SAME));
        ring.smooth(length, scale.scaled(CLOSE));

        Polygon::new(ring.points())
    });

    smoothed.filter(|polygon| !polygon.points.is_empty()).collect()
}

fn minus(a: Point, b: Point) -> Point {
    Point::new(a.x - b.x, a.y - b.y)
}

fn dot(a: Point, b: Point) -> i64 {
    a.x.wrapping_mul(b.x).wrapping_add(a.y.wrapping_mul(b.y))
}

fn cross(a: Point, b: Point) -> i64 {
    a.x.wrapping_mul(b.y).wrapping_sub(a.y.wrapping_mul(b.x))
}

fn length_squared(a: Point) -> i64 {
    dot(a, a)
}

fn dot_f64(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn to_f64(a: Point) -> [f64; 2] {
    [a.x as f64, a.y as f64]
}

/// `from` and then `share` of the way along `way`.
fn along(from: Point, way: [f64; 2], share: f64) -> Point {
    Point::new(from.x + (way[0] * share) as i64, from.y + (way[1] * share) as i64)
}

#[derive(Clone, Copy)]
struct Corner {
    point: Point,
    previous: usize,
    next: usize,
}

/// The corners that are still to be looked at, from the first to the last.
#[derive(Clone, Copy)]
struct Pending(Option<(usize, usize)>);

/// How far a crack can be closed on one side.
#[derive(Clone, Copy, PartialEq)]
enum Side {
    Free,

    /// The side of the polygon is in the way.
    Blocked,

    /// The crack is too wide there.
    Far,
}

/// The corners of a polygon, each with the one before and after it.
struct Ring {
    corners: Vec<Corner>,
    count: usize,
    first: usize,

    /// Places in `corners` that are not in use, where the last is taken first.
    unused: Vec<usize>,
}

impl Ring {
    fn new(points: &[Point]) -> Self {
        let count = points.len();

        let corner = |(index, &point): (usize, &Point)| Corner {
            point,
            previous: (index + count - 1) % count,
            next: (index + 1) % count,
        };

        Self { corners: points.iter().enumerate().map(corner).collect(), count, first: 0, unused: Vec::new() }
    }

    /// Nothing, if there are too few for a polygon.
    fn points(&self) -> Vec<Point> {
        if self.count < 3 {
            return Vec::new();
        }

        let next = |&corner: &usize| Some(self.corners[corner].next);

        std::iter::successors(Some(self.first), next).take(self.count).map(|corner| self.at(corner)).collect()
    }

    fn at(&self, corner: usize) -> Point {
        self.corners[corner].point
    }

    fn previous(&self, corner: usize) -> usize {
        self.corners[corner].previous
    }

    fn next(&self, corner: usize) -> usize {
        self.corners[corner].next
    }

    fn clear(&mut self) {
        self.count = 0;
    }

    /// Gives the one after it.
    fn remove(&mut self, corner: usize) -> usize {
        let Corner { previous, next, .. } = self.corners[corner];
        self.unused.push(corner);
        self.count -= 1;

        if self.first == corner {
            self.first = next;
        }

        self.corners[previous].next = next;
        self.corners[next].previous = previous;

        next
    }

    fn insert_before(&mut self, corner: usize, point: Point) -> usize {
        let new = Corner { point, previous: self.previous(corner), next: corner };

        let place = match self.unused.pop() {
            Some(place) => {
                self.corners[place] = new;
                place
            }
            None => {
                self.corners.push(new);
                self.corners.len() - 1
            }
        };

        self.corners[new.previous].next = place;
        self.corners[corner].previous = place;
        self.count += 1;

        place
    }

    /// Takes the first corner off those that are pending.
    fn advance(&self, pending: &mut Pending) {
        pending.0 = pending.0.filter(|(first, last)| first != last).map(|(first, last)| (self.next(first), last));
    }

    /// Removes `corner` and gives the one after it.
    fn remove_forward(&mut self, corner: usize, pending: &mut Pending) -> usize {
        if pending.0.is_some_and(|(first, _)| first == corner) {
            self.advance(pending);
        }

        self.remove(corner)
    }

    /// Removes `corner` and gives the one before it.
    fn remove_backward(&mut self, corner: usize, pending: &mut Pending) -> usize {
        if let Some((first, last)) = pending.0.filter(|&(_, last)| last == corner) {
            pending.0 = (first != last).then(|| (first, self.previous(last)));
        }

        let next = self.remove(corner);

        self.previous(next)
    }

    fn join_close(&mut self, distance: f64) {
        if self.count == 0 {
            return;
        }

        let start = self.first;
        let mut corner = self.next(start);

        while corner != start {
            let gap = to_f64(minus(self.at(corner), self.at(self.previous(corner))));
            let is_close = dot_f64(gap, gap) < distance * distance;

            corner = if is_close { self.remove(corner) } else { self.next(corner) };
        }
    }

    fn smooth(&mut self, length: i64, close: f64) {
        if self.count == 0 {
            return;
        }

        let least = length * length;
        let most = (length + close as i64) * (length + close as i64);
        let mut pending = Pending(Some((self.first, self.previous(self.first))));

        while let Some((corner, _)) = pending.0.filter(|_| self.count > 2) {
            self.advance(&mut pending);

            let (mut before, mut after) = (self.previous(corner), self.next(corner));
            let (p0, p1, p2) = (self.at(before), self.at(corner), self.at(after));
            let (v1, v2) = (minus(p0, p1), minus(p2, p1));

            if cross(v1, v2) <= 0 {
                continue;
            }

            let along_both = dot(v1, v2);
            let squared = [length_squared(v1) as f64, length_squared(v2) as f64];

            // Wider than 135 degrees.
            if along_both <= 0 && (along_both as f64 * along_both as f64) * 2.0 >= squared[0] * squared[1] {
                continue;
            }

            let gap = length_squared(minus(p2, p0));
            self.remove(corner);

            if gap < least {
                if self.close_crack(p1, [&mut before, &mut after], &mut pending, gap, length, close) {
                    return;
                }
            } else if gap > most {
                self.cut_corner(after, p1, [v1, v2], squared, least, close);
            }
        }

        if self.count < 3 || (self.count == 3 && self.is_low_hole(least)) {
            self.clear();
        }
    }

    /// Cuts off a corner that was at `p1` and has been removed, where the sides beside it are long.
    fn cut_corner(&mut self, after: usize, p1: Point, ways: [Point; 2], squared: [f64; 2], least: i64, close: f64) {
        let is_swapped = squared[0] > squared[1];
        let (shorter, longer) = if is_swapped { (1, 0) } else { (0, 1) };
        let (v1, v2) = (to_f64(ways[shorter]), to_f64(ways[longer]));
        let (squared1, squared2) = (squared[shorter], squared[longer]);
        let (length1, length2) = (squared1.sqrt(), squared2.sqrt());

        let middle = [v1[0] / length1 + v2[0] / length2, v1[1] / length1 + v2[1] / length2];
        let on_middle = dot_f64(v1, middle);

        // From the end of the shorter side to the line in the middle.
        let distance = squared1 - on_middle * on_middle / dot_f64(middle, middle);

        if distance < close * close {
            // It has almost no area.
        } else if distance < 0.25 * least as f64 + close {
            // All of the shorter side goes, and the longer one is cut where it is far enough from the other's end.
            let b = -2.0 * dot_f64(v1, v2);
            let under_root = b * b - 4.0 * squared2 * (squared1 - least as f64);
            let share = (-b + under_root.sqrt()) / (2.0 * squared2);

            self.insert_before(after, along(p1, v2, share));
        } else {
            let share1 = (0.25 * least as f64 / distance).sqrt();
            let share2 = share1 * length1 / length2;
            let cuts = [along(p1, v1, share1), along(p1, v2, share2)];
            let [first, last] = if is_swapped { [cuts[1], cuts[0]] } else { cuts };

            let inserted = self.insert_before(after, last);
            self.insert_before(inserted, first);
        }
    }

    /// Closes a narrow crack that ended at `p1`, by going out along both of its sides until it is `length` wide.
    /// `gap` is the square of how wide it is so far, between the corners in `ends`.
    ///
    /// Says whether the polygon is done: it was a hole that is closed now, or is a triangle.
    fn close_crack(
        &mut self,
        p1: Point,
        ends: [&mut usize; 2],
        pending: &mut Pending,
        mut gap: i64,
        length: i64,
        close: f64,
    ) -> bool {
        let [before, after] = ends;
        let most = length * length;
        let almost = (length - close as i64) * (length - close as i64);
        let (mut forward, mut backward) = (Side::Free, Side::Free);
        let (mut p0, mut p2) = (self.at(*before), self.at(*after));
        let (mut p02, mut p22) = (Point::default(), Point::default());
        let mut next_gap = 0;

        while self.count >= 3 {
            if forward == Side::Far && backward == Side::Far {
                p02 = self.at(self.previous(*before));
                p22 = self.at(self.next(*after));
                let outer = length_squared(minus(p22, p02));

                if outer > most {
                    next_gap = outer;
                    break;
                }

                *before = self.remove_backward(*before, pending);
                *after = self.remove_forward(*after, pending);

                if self.count <= 2 {
                    return true;
                }

                (forward, backward) = (Side::Free, Side::Free);
                (gap, p0, p2) = (outer, p02, p22);
            } else if forward != Side::Free && backward != Side::Free {
                break;
            }

            let is_forward_nearer = length_squared(minus(p2, p1)) < length_squared(minus(p0, p1));

            if forward == Side::Free && (backward != Side::Free || is_forward_nearer) {
                p22 = self.at(self.next(*after));
                let wider = length_squared(minus(p22, p0));

                if cross(minus(p2, p0), minus(p22, p0)) > 0 {
                    forward = Side::Blocked;
                } else if wider > most {
                    forward = Side::Far;
                    next_gap = wider;
                } else {
                    *after = self.remove_forward(*after, pending);
                    p2 = p22;
                    gap = wider;
                }
            } else {
                p02 = self.at(self.previous(*before));
                let wider = length_squared(minus(p2, p02));

                if cross(minus(p02, p2), minus(p0, p2)) > 0 {
                    backward = Side::Blocked;
                } else if wider > most {
                    backward = Side::Far;
                    next_gap = wider;
                } else {
                    *before = self.remove_backward(*before, pending);
                    p0 = p02;
                    gap = wider;
                }
            }
        }

        let are_both = |side: Side| forward == side && backward == side;

        if self.count <= 3 {
            if self.count < 3 || are_both(Side::Far) {
                self.clear();
            }

            return true;
        }

        if are_both(Side::Blocked) || gap > almost {
            return false;
        }

        if next_gap < almost {
            // Another step would leave a tiny side.
            if forward == Side::Far {
                *before = self.remove_backward(*before, pending);
            }

            if backward == Side::Far {
                *after = self.remove_forward(*after, pending);
            }

            return self.count <= 2;
        }

        if forward == Side::Blocked || backward == Side::Blocked {
            if forward == Side::Far {
                std::mem::swap(&mut p0, &mut p2);
                std::mem::swap(&mut p02, &mut p22);
            }

            // Where the side is `length` away from the other end. OrcaSlicer moves the end that is blocked.
            let (way, apart) = (to_f64(minus(p02, p0)), to_f64(minus(p0, p2)));
            let a = dot_f64(way, way);
            let b = 2.0 * dot_f64(apart, way);
            let root = (b * b - 4.0 * a * (dot_f64(apart, apart) - most as f64)).sqrt();
            let moved = if backward == Side::Far { *after } else { *before };

            self.corners[moved].point = along(self.at(moved), way, (-b + root) / (2.0 * a));
        } else {
            let width = (gap as f64).sqrt();
            let share = (length as f64 - width) / ((next_gap as f64).sqrt() - width);

            self.corners[*before].point = along(self.at(*before), to_f64(minus(p02, p0)), share);
            self.corners[*after].point = along(self.at(*after), to_f64(minus(p22, p2)), share);
        }

        false
    }

    /// Whether this is a triangle the other way round, and lower than the root of `least`.
    fn is_low_hole(&self, least: i64) -> bool {
        let (p0, p1, p2) = (self.at(self.previous(self.first)), self.at(self.first), self.at(self.next(self.first)));
        let (mut v1, mut v2, v3) = (minus(p0, p1), minus(p2, p1), minus(p2, p0));

        if cross(v1, v2) <= 0 {
            return false;
        }

        let (mut first, mut second, third) = (length_squared(v1), length_squared(v2), length_squared(v3));

        if second > first && second > third {
            std::mem::swap(&mut v1, &mut v2);
            std::mem::swap(&mut first, &mut second);
        } else if third > first && third > second {
            (v1, first) = (v3, third);
        }

        let on_longest = dot(v1, v2) as f64;

        second as f64 - on_longest * on_longest / (first as f64) < least as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MM: i64 = 1_000_000;

    fn polygon(corners: &[(i64, i64)]) -> Polygon {
        Polygon::new(corners.iter().map(|&(x, y)| Point::new(x * MM, y * MM)).collect())
    }

    fn smoothed(polygon: &Polygon, length: i64) -> Vec<Polygon> {
        smooth_outward(vec![polygon.clone()], length, Scale::default())
    }

    #[test]
    fn what_has_no_corner_going_in_stays() {
        let square = polygon(&[(0, 0), (10, 0), (10, 10), (0, 10)]);

        assert_eq!(smoothed(&square, MM), [square]);
    }

    #[test]
    fn a_corner_going_in_is_cut_off() {
        let angle = polygon(&[(0, 0), (20, 0), (20, 10), (10, 10), (10, 20), (0, 20)]);
        let result = smoothed(&angle, MM);

        assert_eq!(result[0].points.len(), 7);
        assert!(result[0].area() > angle.area());

        let cut = result[0].points.windows(2).map(|pair| pair[0].distance_squared(pair[1]).sqrt());

        assert!((cut.fold(f64::MAX, f64::min) - MM as f64).abs() < 10.0);
    }

    #[test]
    fn a_narrow_crack_is_filled() {
        let cracked = Polygon::new(
            [(0, 0), (20, 0), (20, 10), (20, 20), (12, 20), (11, 5), (10, 20), (0, 20)]
                .map(|(x, y)| Point::new(x * MM / 4, y * MM))
                .to_vec(),
        );

        let result = smoothed(&cracked, MM);

        assert!((result[0].area() - 100.0 * (MM as f64).powi(2)).abs() < 0.01 * result[0].area());
    }

    #[test]
    fn a_hole_that_is_too_small_is_gone() {
        let hole = polygon(&[(0, 0), (0, 1), (1, 1), (1, 0)]);

        assert!(smoothed(&hole, 3 * MM).is_empty());
        assert!(!smoothed(&hole, MM / 10).is_empty());
        assert!(smoothed(&Polygon::default(), MM).is_empty());
    }
}
