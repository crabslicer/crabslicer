// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: GCode/SeamPlacer.cpp (what is painted) and AABBTreeIndirect.hpp.

//! Tells which parts of an outline are painted, and where exactly the paint on them begins and ends.

use std::collections::HashMap;

use crabslicer_mesh::{Color, Paint, PaintError, Transform, TriangleMesh};

type Place = [f64; 3];
type Flat = [f64; 2];

/// In millimetres. Places on an outline that are closer than this are the same.
pub const SAME: f64 = 1e-3;

/// Where seams are wanted there is a place for one at least this often, in millimetres.
pub const OVERSAMPLED: f32 = 0.2;

/// What is said of a place. What comes later is better.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Wish {
    Blocked,

    #[default]
    Neutral,
    Wanted,
}

/// What is painted on a model, as it stands when it is cut.
#[derive(Clone, Debug, Default)]
pub struct SeamPaint {
    wanted: Painted,
    blocked: Painted,

    /// All faces that are not wanted ones, if any are wanted.
    others: Faces,
}

/// The faces of one color.
#[derive(Clone, Debug, Default)]
struct Painted {
    faces: Faces,
    border: Border,
}

impl SeamPaint {
    pub(crate) const NONE: Self = Self { wanted: Painted::NONE, blocked: Painted::NONE, others: Faces::NONE };

    /// Of all solid parts, and of those that are cut out of them.
    pub fn new(parts: &[(&TriangleMesh, &Paint)], transform: &Transform) -> Result<Self, PaintError> {
        let [mut wanted, mut blocked, mut others] = [const { Vec::new() }; 3];
        let [mut around_wanted, mut around_blocked] = [const { Vec::new() }; 2];

        for &(mesh, paint) in parts {
            for (color, faces, border) in
                [(Color::WANTED, &mut wanted, &mut around_wanted), (Color::BLOCKED, &mut blocked, &mut around_blocked)]
            {
                if paint.has(color) {
                    faces.extend(paint.pieces(mesh, color).into_iter().map(|face| placed(face, transform)));
                    add_border(&paint.painted(mesh, color)?, transform, border);
                }
            }
        }

        if !wanted.is_empty() {
            for &(mesh, paint) in parts {
                others.extend(paint.pieces(mesh, Color::NONE).into_iter().map(|face| placed(face, transform)));
            }

            others.extend_from_slice(&blocked);
        }

        Ok(Self {
            wanted: Painted { faces: Faces::new(wanted), border: Border::new(around_wanted) },
            blocked: Painted { faces: Faces::new(blocked), border: Border::new(around_blocked) },
            others: Faces::new(others),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.wanted.faces.is_empty() && self.blocked.faces.is_empty()
    }

    /// The corners of an outline of a wall of some width, and between them the places where the paint matters. `is_shaped`
    /// is whether shapes say something of it too.
    pub fn along(&self, outline: &Outline, width: f32, is_shaped: bool) -> PaintedOutline {
        let count = outline.places.len();
        let corner = |index: usize| outline.places[index].map(|value| value as f32);
        let corner = |index: usize| [corner(index)[0], corner(index)[1], outline.height as f32];

        if self.is_empty() {
            let point = |index| PaintedPoint { place: corner(index), corner: Some(index), wish: Wish::Neutral };

            return PaintedOutline { points: (0..count).map(point).collect(), ..PaintedOutline::default() };
        }

        let reach = f64::from(width);
        let whole = outline.length();
        let wanted = self.wanted.parts_of(outline, reach);
        let blocked = self.blocked.parts_of(outline, reach);
        let says_nothing = wanted.is_empty() && !is_shaped && self.is_wanted_everywhere(outline, reach);

        // Places after one that is near to paint.
        let oversampled = |place: [f32; 3], length: f32| {
            let is_near = !says_nothing && self.wanted.is_near(place, length);

            std::iter::successors(is_near.then_some(OVERSAMPLED), |gone| Some(gone + OVERSAMPLED))
                .take_while(move |&gone| gone < length)
        };

        let mut marks: Vec<f64> = Vec::new();
        let mut middles = Vec::new();

        let next_of = |parts: &[[f64; 2]], index: usize| match parts.get(index + 1) {
            Some(next) => next[0],
            None => parts[0][0] + whole,
        };

        for (index, &[begin, end]) in wanted.iter().enumerate() {
            let middle = 0.5 * (begin + end);
            marks.extend([begin, end, middle, 0.5 * (end + next_of(&wanted, index))]);
            let mut at = begin + f64::from(OVERSAMPLED);

            while at < end - SAME {
                marks.push(at);
                at += f64::from(OVERSAMPLED);
            }

            middles.push((outline.at(middle % whole), end - begin));
        }

        for (index, &[begin, end]) in blocked.iter().enumerate() {
            let next = next_of(&blocked, index);
            // Right outside of the paint a seam may be.
            let guard = (2.0 * SAME).min(0.25 * (next - end));
            marks.extend([begin, end, 0.5 * (begin + end), end + guard, next - guard, 0.5 * (end + next)]);
        }

        if wanted.is_empty() && !blocked.is_empty() {
            for (&start, &end) in outline.starts.iter().zip(&outline.starts[1..]) {
                let gone = oversampled(outline.at(start), (end - start) as f32);
                marks.extend(gone.map(|gone| start + f64::from(gone)));
            }
        }

        let is_marked = !marks.is_empty();
        marks.iter_mut().for_each(|mark| *mark %= whole);
        marks.sort_by(f64::total_cmp);
        marks.dedup_by(|mark, kept| *mark - *kept < SAME);

        let is_in = |at: f64, parts: &[[f64; 2]]| {
            let is_between = |at: f64| parts.iter().any(|[begin, end]| at >= begin - SAME && at <= end + SAME);

            parts.is_empty() || is_between(at) || is_between(at + whole)
        };

        let mut points = Vec::with_capacity(count);

        // Also what is between two ends of paint may be too far away from it.
        let mut add = |place: [f32; 3], at: f64, corner: Option<usize>| {
            let wish = if is_in(at, &blocked) && self.blocked.is_near(place, width) {
                Wish::Blocked
            } else if !says_nothing && is_in(at, &wanted) && self.wanted.is_near(place, width) {
                Wish::Wanted
            } else {
                Wish::Neutral
            };

            points.push(PaintedPoint { place, corner, wish });
        };

        for index in 0..count {
            let (start, end) = (outline.starts[index], outline.starts[index + 1]);
            let place = corner(index);
            add(place, start, Some(index));

            if is_marked {
                let first = marks.partition_point(|&mark| mark <= start + SAME);

                for &mark in marks[first..].iter().take_while(|&&mark| mark < end - SAME) {
                    add(outline.at(mark), mark, None);
                }
            } else {
                let along = minus3(corner((index + 1) % count), place);
                let length = dot3(along, along).sqrt();

                for gone in oversampled(place, length) {
                    add(std::array::from_fn(|axis| place[axis] + along[axis] / length * gone), start, None);
                }
            }
        }

        PaintedOutline { points, has_exact_ends: !wanted.is_empty(), has_exact_gaps: !blocked.is_empty(), middles }
    }

    /// Whether seams are wanted all along an outline, which says as little as if they were not wanted anywhere.
    fn is_wanted_everywhere(&self, outline: &Outline, reach: f64) -> bool {
        /// Lines are halved so often to find out.
        const MOST_HALVES: u32 = 8;

        if outline.places.len() < 3 || self.wanted.faces.is_empty() {
            return false;
        }

        if self.others.is_empty() {
            return true;
        }

        if reach <= SAME {
            return false;
        }

        let (min, max) = outline.bounds(reach);
        let low = [min[0], min[1], outline.height - reach].map(|value| f64::from(value as f32));
        let high = [max[0], max[1], outline.height + reach].map(|value| f64::from(value as f32));

        if self.others.reach_into(low, high) {
            return false;
        }

        fn is_covered(paint: &Painted, [a, b]: [Flat; 2], height: f64, reach: f64, halves: u32) -> bool {
            let middle = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
            // Paint this close to the middle is close enough to all of the line.
            let radius = reach - 0.5 * length(minus(b, a)) - SAME;
            let place = [middle[0], middle[1], height].map(|value| value as f32);

            if radius > 0.0 && paint.is_near(place, radius as f32) {
                return true;
            }

            halves > 0
                && is_covered(paint, [a, middle], height, reach, halves - 1)
                && is_covered(paint, [middle, b], height, reach, halves - 1)
        }

        let count = outline.places.len();

        (0..count).all(|index| {
            let line = [outline.places[index], outline.places[(index + 1) % count]];

            is_covered(&self.wanted, line, outline.height, reach, MOST_HALVES)
        })
    }
}

impl Painted {
    const NONE: Self = Self { faces: Faces::NONE, border: Border { edges: Vec::new(), tree: None } };

    /// Whether any of it is less than `radius` from a place.
    fn is_near(&self, place: [f32; 3], radius: f32) -> bool {
        self.faces.are_near(place, radius)
    }

    /// The painted parts of an outline, each from where it begins to where it ends, which may be once around and more.
    /// None if its border is not near, or if that does not say clearly where the paint is.
    fn parts_of(&self, outline: &Outline, reach: f64) -> Vec<[f64; 2]> {
        let Outline { places, starts, height } = outline;
        let count = places.len();

        if count < 3 || self.border.edges.is_empty() {
            return Vec::new();
        }

        // Where the border is on the outline, and whether the paint is ahead of it.
        let mut ends: Vec<(f64, bool)> = Vec::new();

        for (place, inward) in self.border.crossings(*height, outline.bounds(reach)) {
            let mut best = (f64::MAX, 0.0, [0.0; 2]);

            for index in 0..count {
                let along = minus(places[(index + 1) % count], places[index]);
                let squared = dot(along, along);
                let to = minus(place, places[index]);
                let share = if squared > 0.0 { (dot(to, along) / squared).clamp(0.0, 1.0) } else { 0.0 };
                let [x, y] = places[index];
                let apart = minus([x + share * along[0], y + share * along[1]], place);
                let distance = dot(apart, apart);

                if distance < best.0 {
                    let gone = share * (starts[index + 1] - starts[index]);
                    let at = starts[index] + gone;

                    // At a corner, both of its lines count, as rounding decides which one the border is on.
                    let corner = if gone < SAME {
                        Some(index)
                    } else if starts[index + 1] - at < SAME {
                        Some((index + 1) % count)
                    } else {
                        None
                    };

                    let way = match corner {
                        Some(corner) => {
                            let before = outline.direction((corner + count - 1) % count, false);
                            let after = outline.direction(corner, true);

                            [before[0] + after[0], before[1] + after[1]]
                        }
                        None => outline.direction(index, true),
                    };

                    best = (distance, at, way);
                }
            }

            let (distance, at, way) = best;

            if distance > reach * reach {
                continue;
            }

            let side = dot(inward, way);

            // It runs along the outline.
            if side.abs() < 1e-6 {
                return Vec::new();
            }

            ends.push((at, side > 0.0));
        }

        if ends.is_empty() || !ends.len().is_multiple_of(2) {
            return Vec::new();
        }

        ends.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let count = ends.len();

        if (0..count).any(|index| ends[index].1 == ends[(index + 1) % count].1) {
            return Vec::new();
        }

        let first = usize::from(!ends[0].1);

        (first..first + count)
            .step_by(2)
            .map(|index| {
                let [begin, end] = [index, index + 1].map(|index| ends[index % count].0);

                [begin, if end < begin { end + outline.length() } else { end }]
            })
            .collect()
    }
}

/// An outline with the places where paint matters.
#[derive(Clone, Debug, Default)]
pub struct PaintedOutline {
    pub points: Vec<PaintedPoint>,

    /// Whether it is known where the paint for wanted seams begins and ends. Those are points then.
    pub has_exact_ends: bool,

    /// The same of the paint for blocked ones.
    pub has_exact_gaps: bool,

    /// The middle of each part with such ends, and how long it is.
    pub middles: Vec<([f32; 3], f64)>,
}

#[derive(Clone, Copy, Debug)]
pub struct PaintedPoint {
    pub place: [f32; 3],

    /// Its number, if it is a corner of the outline.
    pub corner: Option<usize>,
    pub wish: Wish,
}

/// The points of a wall in millimetres, counter-clockwise, and how far along it each is.
pub struct Outline {
    places: Vec<Flat>,

    /// One more than there are points: the last one is how long it is.
    starts: Vec<f64>,

    /// Of its layer.
    height: f64,
}

impl Outline {
    pub fn new(places: Vec<Flat>, height: f64) -> Self {
        let mut starts = vec![0.0];
        let mut gone = 0.0;

        for index in 0..places.len() {
            gone += length(minus(places[(index + 1) % places.len()], places[index]));
            starts.push(gone);
        }

        Self { places, starts, height }
    }

    fn length(&self) -> f64 {
        self.starts[self.places.len()]
    }

    /// The place that is so far along it.
    fn at(&self, gone: f64) -> [f32; 3] {
        let index = self.starts.partition_point(|&start| start <= gone).min(self.places.len()) - 1;
        let length = self.starts[index + 1] - self.starts[index];
        let share = if length > 0.0 { (gone - self.starts[index]) / length } else { 0.0 };
        let from = self.places[index];
        let along = minus(self.places[(index + 1) % self.places.len()], from);

        [(from[0] + share * along[0]) as f32, (from[1] + share * along[1]) as f32, self.height as f32]
    }

    fn bounds(&self, margin: f64) -> (Flat, Flat) {
        let first = (self.places[0], self.places[0]);

        let (min, max) = self.places.iter().fold(first, |(min, max), place| {
            ([min[0].min(place[0]), min[1].min(place[1])], [max[0].max(place[0]), max[1].max(place[1])])
        });

        (min.map(|value| value - margin), max.map(|value| value + margin))
    }

    /// Which way the first line from one on goes that has any length.
    fn direction(&self, mut index: usize, is_ahead: bool) -> Flat {
        let count = self.places.len();

        for _ in 0..count {
            let along = minus(self.places[(index + 1) % count], self.places[index]);
            let length = length(along);

            if length >= SAME {
                return along.map(|value| value / length);
            }

            index = if is_ahead { (index + 1) % count } else { (index + count - 1) % count };
        }

        [0.0; 2]
    }
}

/// The sides of painted faces that no other one has.
#[derive(Clone, Debug, Default)]
struct Border {
    /// Each with the way into the paint.
    edges: Vec<([Place; 2], Flat)>,
    tree: Option<Node>,
}

impl Border {
    fn new(edges: Vec<([Place; 2], Flat)>) -> Self {
        Self { tree: Node::of(edges.iter().map(|(edge, _)| edge.as_slice())), edges }
    }

    /// Where it goes through a plane, at least inside of these bounds.
    fn crossings(&self, height: f64, (min, max): (Flat, Flat)) -> Vec<(Flat, Flat)> {
        let mut found = Vec::new();

        let Some(tree) = &self.tree else {
            return found;
        };

        let (low, high) = ([min[0], min[1], height], [max[0], max[1], height]);

        tree.find(&|node| node.overlaps(low, high), &mut |index| {
            let ([a, b], inward) = self.edges[index];

            if (a[2] < height) != (b[2] < height) {
                let share = (height - a[2]) / (b[2] - a[2]);
                found.push(([0, 1].map(|axis| a[axis] + (b[axis] - a[axis]) * share), inward));
            }

            false
        });

        found
    }
}

fn add_border(painted: &TriangleMesh, transform: &Transform, border: &mut Vec<([Place; 2], Flat)>) {
    let mut uses: HashMap<[u32; 2], usize> = HashMap::new();
    let sides = |[a, b, c]: [u32; 3]| [[a, b], [b, c], [c, a]];
    let key = |[a, b]: [u32; 2]| [a.min(b), a.max(b)];

    for side in painted.triangles.iter().flat_map(|&corners| sides(corners)) {
        *uses.entry(key(side)).or_default() += 1;
    }

    for &[a, b, c] in &painted.triangles {
        let corners = if is_mirrored(transform) { [b, a, c] } else { [a, b, c] };
        let is_alone = sides(corners).map(|side| uses[&key(side)] == 1);
        let face = corners.map(|corner| painted.vertices[corner as usize]);
        let places = place_corners(face, transform).map(|corner| corner.map(f64::from));
        let minus = |a: Place, b: Place| -> Place { std::array::from_fn(|axis| a[axis] - b[axis]) };

        let cross =
            |a: Place, b: Place| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];

        let normal = cross(minus(places[1], places[0]), minus(places[2], places[0]));

        for side in (0..3).filter(|&side| is_alone[side]) {
            let (from, to) = (places[side], places[(side + 1) % 3]);
            let inward = cross(normal, minus(to, from));
            let length = inward.iter().map(|value| value * value).sum::<f64>().sqrt();

            if length > 0.0 {
                border.push(([from, to], [inward[0] / length, inward[1] / length]));
            }
        }
    }
}

pub fn is_mirrored(transform: &Transform) -> bool {
    let [[a, b, c, _], [d, e, f, _], [g, h, i, _]] = transform.0;

    a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g) < 0.0
}

pub fn place_corners<const N: usize>(face: [[f32; 3]; N], transform: &Transform) -> [[f32; 3]; N] {
    face.map(|corner| {
        let [x, y, z] = corner.map(f64::from);

        transform.0.map(|[a, b, c, shift]| (a * x + b * y + c * z + shift) as f32)
    })
}

/// As [`place_corners`], still counter-clockwise from outside if the transform mirrors.
fn placed(face: [[f32; 3]; 3], transform: &Transform) -> [[f32; 3]; 3] {
    let [a, b, c] = place_corners(face, transform);

    if is_mirrored(transform) { [b, a, c] } else { [a, b, c] }
}

#[derive(Clone, Debug, Default)]
struct Faces {
    faces: Vec<[[f32; 3]; 3]>,
    tree: Option<Node>,
}

impl Faces {
    const NONE: Self = Self { faces: Vec::new(), tree: None };

    fn new(faces: Vec<[[f32; 3]; 3]>) -> Self {
        let corners: Vec<[Place; 3]> = faces.iter().map(|face| face.map(|corner| corner.map(f64::from))).collect();

        Self { tree: Node::of(corners.iter().map(|corners| corners.as_slice())), faces }
    }

    fn is_empty(&self) -> bool {
        self.faces.is_empty()
    }

    fn are_near(&self, place: [f32; 3], radius: f32) -> bool {
        /// Of the square of the distance, so that rounding leaves out no box.
        const MARGIN: f64 = 1.0001;

        let Some(tree) = &self.tree else {
            return false;
        };

        let most = radius * radius;
        let middle = place.map(f64::from);

        tree.find(&|node| node.distance_squared(middle) <= MARGIN * f64::from(most), &mut |index| {
            let apart = minus3(place, closest_on(self.faces[index], place));

            dot3(apart, apart) < most
        })
    }

    /// Whether the box around any face overlaps another one.
    fn reach_into(&self, low: Place, high: Place) -> bool {
        self.tree.as_ref().is_some_and(|tree| tree.find(&|node| node.overlaps(low, high), &mut |_| true))
    }
}

/// A box around some things, in halves of halves.
#[derive(Clone, Debug)]
struct Node {
    min: Place,
    max: Place,
    content: Content,
}

#[derive(Clone, Debug)]
enum Content {
    One(usize),
    Halves(Box<[Node; 2]>),
}

impl Node {
    /// Around each list of corners, which has at least one.
    fn of<'a>(things: impl Iterator<Item = &'a [Place]>) -> Option<Self> {
        let bounds = |corners: &[Place]| {
            corners.iter().fold(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]), |(min, max), corner| {
                (
                    std::array::from_fn(|axis| min[axis].min(corner[axis])),
                    std::array::from_fn(|axis| max[axis].max(corner[axis])),
                )
            })
        };

        let mut boxes: Vec<(usize, (Place, Place))> = things.map(bounds).enumerate().collect();

        (!boxes.is_empty()).then(|| Self::halved(&mut boxes))
    }

    fn halved(boxes: &mut [(usize, (Place, Place))]) -> Self {
        let (mut min, mut max) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);

        for (_, (low, high)) in boxes.iter() {
            for axis in 0..3 {
                min[axis] = min[axis].min(low[axis]);
                max[axis] = max[axis].max(high[axis]);
            }
        }

        if let [(index, _)] = boxes {
            return Self { min, max, content: Content::One(*index) };
        }

        let size = |axis: usize| max[axis] - min[axis];
        let axis = (1..3).fold(0, |best, axis| if size(axis) > size(best) { axis } else { best });
        let half = boxes.len() / 2;
        let middle = |(_, (low, high)): &(usize, (Place, Place))| low[axis] + high[axis];
        boxes.select_nth_unstable_by(half, |a, b| middle(a).total_cmp(&middle(b)));
        let (low, high) = boxes.split_at_mut(half);

        Self { min, max, content: Content::Halves(Box::new([Self::halved(low), Self::halved(high)])) }
    }

    /// Looks at all things whose boxes may matter, until `see` is content. Gives whether it is.
    fn find(&self, matters: &dyn Fn(&Self) -> bool, see: &mut dyn FnMut(usize) -> bool) -> bool {
        if !matters(self) {
            return false;
        }

        match &self.content {
            Content::One(index) => see(*index),
            Content::Halves(halves) => halves.iter().any(|half| half.find(matters, see)),
        }
    }

    fn overlaps(&self, low: Place, high: Place) -> bool {
        (0..3).all(|axis| self.min[axis] <= high[axis] && low[axis] <= self.max[axis])
    }

    fn distance_squared(&self, place: Place) -> f64 {
        (0..3)
            .map(|axis| (self.min[axis] - place[axis]).max(place[axis] - self.max[axis]).max(0.0))
            .map(|outside| outside * outside)
            .sum()
    }
}

/// The place of a triangle that is closest to another one.
fn closest_on([a, b, c]: [[f32; 3]; 3], place: [f32; 3]) -> [f32; 3] {
    let on = |from: [f32; 3], way: [f32; 3], share: f32| std::array::from_fn(|axis| from[axis] + share * way[axis]);
    let (ab, ac) = (minus3(b, a), minus3(c, a));

    let to_a = minus3(place, a);
    let (ab_a, ac_a) = (dot3(ab, to_a), dot3(ac, to_a));

    if ab_a <= 0.0 && ac_a <= 0.0 {
        return a;
    }

    let to_b = minus3(place, b);
    let (ab_b, ac_b) = (dot3(ab, to_b), dot3(ac, to_b));

    if ab_b >= 0.0 && ac_b <= ab_b {
        return b;
    }

    let beside_ab = ab_a * ac_b - ab_b * ac_a;

    if a != b && beside_ab <= 0.0 && ab_a >= 0.0 && ab_b <= 0.0 {
        return on(a, ab, ab_a / (ab_a - ab_b));
    }

    let to_c = minus3(place, c);
    let (ab_c, ac_c) = (dot3(ab, to_c), dot3(ac, to_c));

    if ac_c >= 0.0 && ab_c <= ac_c {
        return c;
    }

    let beside_ac = ab_c * ac_a - ab_a * ac_c;

    if beside_ac <= 0.0 && ac_a >= 0.0 && ac_c <= 0.0 {
        return on(a, ac, ac_a / (ac_a - ac_c));
    }

    let beside_bc = ab_b * ac_c - ab_c * ac_b;
    let (from_b, from_c) = (ac_b - ab_b, ab_c - ac_c);

    if beside_bc <= 0.0 && from_b >= 0.0 && from_c >= 0.0 {
        return on(b, minus3(c, b), from_b / (from_b + from_c));
    }

    let whole = 1.0 / (beside_bc + beside_ac + beside_ab);
    let (to_b, to_c) = (beside_ac * whole, beside_ab * whole);

    std::array::from_fn(|axis| a[axis] + ab[axis] * to_b + ac[axis] * to_c)
}

fn minus3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|axis| a[axis] - b[axis])
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn minus(a: Flat, b: Flat) -> Flat {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: Flat, b: Flat) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn length(vector: Flat) -> f64 {
    dot(vector, vector).sqrt()
}

/// From OrcaSlicer's test_seam_placer.cpp.
#[cfg(test)]
pub mod tests {
    use super::*;

    const WIDTH: f32 = 0.4;
    const SIDE: f32 = 20.0;

    /// From 0 to 20 mm, and so high.
    pub fn cube(height: f32) -> TriangleMesh {
        let corner = |index: usize| [index & 1, index >> 1 & 1, index >> 2].map(|is_far| is_far as f32 * SIDE);

        let vertices = (0..8).map(corner).map(|[x, y, z]| [x, y, z / SIDE * height]).collect();

        // The bottom, the top, the front, the back, the left and the right.
        let sides: [[u32; 4]; 6] = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [3, 2, 6, 7], [2, 0, 4, 6], [1, 3, 7, 5]];

        let triangles = sides.iter().flat_map(|&[a, b, c, d]| [[a, b, c], [a, c, d]]).collect();

        TriangleMesh::new(vertices, triangles)
    }

    /// With a color for each side, in the order above.
    pub fn painted(height: f32, colors: [Color; 6]) -> SeamPaint {
        let mut paint = Paint::default();

        for (side, color) in colors.into_iter().enumerate() {
            paint.set(2 * side, color);
            paint.set(2 * side + 1, color);
        }

        SeamPaint::new(&[(&cube(height), &paint)], &Transform::IDENTITY).unwrap()
    }

    fn front(color: Color) -> SeamPaint {
        painted(0.4, [Color::NONE, Color::NONE, color, Color::NONE, Color::NONE, Color::NONE])
    }

    fn along(paint: &SeamPaint, places: &[Flat], height: f64) -> PaintedOutline {
        paint.along(&Outline::new(places.to_vec(), height), WIDTH, false)
    }

    /// The least and the most of X where the wall has this wish.
    fn reach(outline: &PaintedOutline, wish: Wish) -> [f32; 2] {
        let places = outline.points.iter().filter(|point| point.wish == wish).map(|point| point.place[0]);

        places.fold([f32::MAX, f32::MIN], |[low, high], x| [low.min(x), high.max(x)])
    }

    #[test]
    fn wanted_parts_end_where_the_paint_does() {
        // In front of the cube by 0.2 mm, and wider than it.
        let places = [[-5.0, 0.2], [-0.3, 0.2], [25.0, 0.2], [25.0, 10.0], [-5.0, 10.0]];
        let found = along(&front(Color::WANTED), &places, 0.1);
        let [low, high] = reach(&found, Wish::Wanted);

        assert!(found.has_exact_ends && low.abs() < 1e-3 && (high - SIDE).abs() < 1e-3, "{low} {high}");

        let [(middle, length)] = found.middles[..] else { panic!("there is one part") };

        assert!((middle[0] - 10.0).abs() < 1e-3 && (length - 20.0).abs() < 2e-3);
    }

    #[test]
    fn it_does_not_matter_where_a_wall_begins() {
        let mut places = [[19.8, 0.2], [19.8, 19.8], [0.2, 19.8], [0.2, 0.2]];

        for _ in 0..4 {
            places.rotate_left(1);
            let found = along(&front(Color::WANTED), &places, 0.1);
            let [low, high] = reach(&found, Wish::Wanted);

            assert!(found.has_exact_ends && (low - 0.2).abs() < 1e-3 && (high - 19.8).abs() < 1e-3, "{places:?}");

            let wanted = found.points.iter().filter(|point| point.wish == Wish::Wanted);

            assert!(wanted.clone().count() > 90 && wanted.clone().all(|point| (point.place[1] - 0.2).abs() < 1e-3));
        }
    }

    #[test]
    fn blocked_parts_end_where_the_paint_does() {
        let mut places =
            vec![[-5.0, 0.2], [-0.1, 0.2], [10.0, 0.2], [20.1, 0.2], [25.0, 0.2], [25.0, 10.0], [-5.0, 10.0]];

        for turns in [0, 2] {
            places.rotate_left(turns);
            let found = along(&front(Color::BLOCKED), &places, 0.1);
            let [low, high] = reach(&found, Wish::Blocked);

            assert!(low.abs() < 1e-3 && (high - SIDE).abs() < 1e-3, "{low} {high}");

            // Right beside it nothing is said, though that is nearer than a line is wide.
            for x in [-0.1, 20.1] {
                let point = found.points.iter().find(|point| (point.place[0] - x).abs() < 1e-4);

                assert!(point.is_some_and(|point| point.wish == Wish::Neutral));
            }
        }
    }

    #[test]
    fn paint_on_all_sides_says_nothing() {
        let square = [[0.2, 0.2], [19.8, 0.2], [19.8, 19.8], [0.2, 19.8]];
        let wishes = |colors, height| {
            let found = along(&painted(2.0, colors), &square, height);

            found.points.iter().map(|point| point.wish).collect::<Vec<_>>()
        };

        assert!(wishes([Color::WANTED; 6], 0.1).iter().all(|&wish| wish == Wish::Neutral));
        assert!(wishes([Color::BLOCKED; 6], 0.1).iter().all(|&wish| wish == Wish::Blocked));

        // Without the top and the bottom that is only so halfway up.
        let mut sides = [Color::WANTED; 6];
        sides[..2].fill(Color::NONE);

        assert!(wishes(sides, 0.9).iter().all(|&wish| wish == Wish::Neutral));
        assert!(wishes(sides, 0.1).contains(&Wish::Wanted));

        // Some of it is not painted, or blocked.
        for other in [Color::NONE, Color::BLOCKED] {
            let mut sides = [Color::WANTED; 6];
            sides[2] = other;
            let found = wishes(sides, 0.1);

            assert!(found.contains(&Wish::Wanted) && found.contains(&Wish::Blocked) == (other == Color::BLOCKED));
        }
    }

    #[test]
    fn without_paint_a_wall_stays_as_it_is() {
        let places = [[0.0, 0.0], [5.0, 0.0], [5.0, 5.0]];
        let found = along(&SeamPaint::NONE, &places, 0.1);

        assert_eq!(found.points.iter().map(|point| point.corner).collect::<Vec<_>>(), [Some(0), Some(1), Some(2)]);
        assert!(!found.has_exact_ends && found.middles.is_empty() && SeamPaint::NONE.is_empty());
    }
}
