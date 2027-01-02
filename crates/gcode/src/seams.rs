// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: GCode/SeamPlacer.cpp.

//! Decides where each wall starts and ends. That leaves a mark, so it goes to the back and into corners, in a smooth
//! line from layer to layer.

use std::f32::consts::PI;

use crabslicer_clipper::ClipError;
use crabslicer_geometry::{Point, PointTree, Polygon, Region, Scale, math};

use crate::contours::{Contour, Contours};
use crate::lines::{Loop, Place, Role};
use crate::outline_tree::OutlineTree;
use crate::params::SeamPosition;
use crate::seam_paint::{OVERSAMPLED, Outline, PaintedOutline, SAME, SeamPaint, Wish};
use crate::seam_shapes::{SeamShape, Shaped, Zone, shape_wall};
use crate::spline::Spline;
use crate::surface::{ModelSurface, Visibility};
use crate::vectors::{dot, length_squared, minus, normalized};
use crate::writer::EPSILON;
use crate::{GcodeError, for_each_layer};

/// In radians. At sharper corners the seam stays in the corner instead of following the smooth line.
const SHARP: f32 = 55.0 * PI / 180.0;

/// Walls may lean this far out, in radians, without counting as an overhang.
const STEEPEST: f32 = 45.0 * PI / 180.0;

/// Fewer seams than this are not worth a smooth line.
const LEAST_SEAMS: usize = 6;

/// How much smooth line, in millimetres, bends only once.
const SEGMENT: f32 = 4.0;

/// How many widths of the wall a seam may be off from one layer to the next.
const REACH: f32 = 4.0;

/// How much worse than the best one a seam may be to be in line with others.
const TOLERANCE: f32 = 0.3;

/// Where somebody wants the seams of a model, or does not want them.
#[derive(Clone, Debug, Default)]
pub struct SeamRequests {
    pub paint: SeamPaint,

    /// Where two say something else of the same place, the first one counts. One that gives a single place counts more
    /// than any that does not.
    pub shapes: Vec<SeamShape>,
}

/// A place where a wall could start, in millimetres.
#[derive(Clone, Debug)]
struct Candidate {
    position: [f32; 3],
    wall: usize,

    /// How far the wall turns here, in radians. Positive where the part sticks out.
    angle: f32,

    /// How far it hangs over the layer below.
    overhang: f32,

    /// How far out of the layer it is, negative inside. Known only where regions meet.
    outside: f32,

    /// How well it can be seen, where that matters.
    visibility: f32,
    wish: Wish,

    /// Whether it is the best place of those that are wanted.
    is_center: bool,
}

/// The candidates of one outer wall.
#[derive(Clone, Debug)]
struct Wall {
    start: usize,
    end: usize,

    /// Whether the part is outside of it. `None` is as it is wound.
    is_hole: bool,
    is_reliable: bool,
    width: f32,

    /// Whether it is known where the paint for wanted seams ends.
    has_exact_ends: bool,

    /// The same of the paint for blocked ones.
    has_exact_gaps: bool,

    /// Where a shape puts the seam, whatever else there is.
    fixed: Option<usize>,
    seam: usize,

    /// Where the smooth line goes, once there is one, or where chance puts the seam.
    aligned: Option<[f32; 3]>,
}

struct Layer {
    widest_nozzle: f64,

    /// How high its middle is.
    height: f32,
    candidates: Vec<Candidate>,
    walls: Vec<Wall>,
    tree: PointTree<f32, 3>,
}

/// A candidate of a layer.
type Seam = (usize, usize);

/// What the seams of a layer depend on.
pub struct LayerInput<'a> {
    /// For each region of the object, the walls of each island, and how wide the outer ones are, in millimetres.
    pub walls: Vec<(&'a [Vec<Loop>], f32)>,

    /// The outlines of them all.
    pub regions: &'a [Region],

    /// In millimetres, of its middle above the bed.
    pub middle: f64,
    pub height: f64,

    pub nozzle_diameter: f32,

    /// Of all nozzles of the printer.
    pub widest_nozzle: f64,
}

pub struct Seams {
    layers: Vec<Layer>,
    position: SeamPosition,
    scale: Scale,
}

impl Seams {
    pub fn new(
        input: &[LayerInput],
        requests: Option<&SeamRequests>,
        position: SeamPosition,
        surface: Option<&ModelSurface>,
        scale: Scale,
        is_cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Self, GcodeError> {
        let visibility = if position.needs_surface() {
            let surface = surface.ok_or(GcodeError::NoSurface)?;

            Some(surface.visibility(position == SeamPosition::AlignedBack))
        } else {
            None
        };

        let chooser = Chooser { position, visibility };

        let layers = for_each_layer(input.len(), |number| {
            if is_cancelled() {
                return Err(GcodeError::Cancelled);
            }

            let below = number.checked_sub(1).map(|below| input[below].regions);

            Ok(Layer::new(&input[number], below, requests.map(|requests| (requests, number)), &chooser, scale)?)
        })?;

        let mut seams = Self { layers, position, scale };

        if !matches!(position, SeamPosition::Nearest | SeamPosition::Random) {
            seams.align(is_cancelled)?;
        }

        for layer in &mut seams.layers {
            for wall in &mut layer.walls {
                if let Some(fixed) = wall.fixed {
                    wall.seam = fixed;
                    wall.aligned = None;
                }
            }
        }

        Ok(seams)
    }

    fn candidate(&self, (layer, index): Seam) -> &Candidate {
        &self.layers[layer].candidates[index]
    }

    fn wall(&self, seam: Seam) -> &Wall {
        &self.layers[seam.0].walls[self.candidate(seam).wall]
    }

    /// Lines up the seams of layer after layer, the best ones first.
    fn align(&mut self, is_cancelled: &(dyn Fn() -> bool + Sync)) -> Result<(), GcodeError> {
        let seams_of = |(number, layer): (usize, &Layer)| -> Vec<Seam> {
            layer.walls.iter().map(|wall| (number, wall.seam)).collect()
        };

        let mut seams: Vec<Seam> = self.layers.iter().enumerate().flat_map(seams_of).collect();

        let mut contours = Contours::new(self.layers.iter().map(Layer::contours).collect());

        merge_sort(&mut seams, &|&a, &b| self.position.is_better(self.candidate(a), self.candidate(b), NOWHERE));

        for seam in seams {
            // As long as the walls that get lined up are other ones.
            while self.wall(seam).aligned.is_none() {
                if is_cancelled() {
                    return Err(GcodeError::Cancelled);
                }

                let mut row = self.row_from(seam, &mut contours);
                let step = 1 + row.len() / 20;
                let mut start = 0;

                while start < row.len() {
                    let (layer, _) = row[start];
                    let other = self.row_from((layer, self.wall(row[start]).seam), &mut contours);

                    if other.len() > row.len() {
                        row = other;
                    }

                    start += step;
                }

                if row.len() < LEAST_SEAMS {
                    break;
                }

                row.sort_by_key(|&(layer, _)| layer);
                self.straighten(&row);
            }
        }

        Ok(())
    }

    /// Seams above and below that are close to one another, from `start` on.
    fn row_from(&self, start: Seam, contours: &mut Contours) -> Vec<Seam> {
        let count = self.layers.len();
        let reach = REACH * self.wall(start).width;
        let mut row = vec![start];

        self.extend_row(&mut row, start, start.0 + 1..count, reach, contours);
        self.extend_row(&mut row, start, (0..start.0).rev(), reach, contours);

        row
    }

    /// Goes on from `last` for as long as there is a seam nearby.
    fn extend_row(
        &self,
        row: &mut Vec<Seam>,
        mut last: Seam,
        layers: impl Iterator<Item = usize>,
        reach: f32,
        contours: &mut Contours,
    ) {
        for layer in layers {
            let &Candidate { position: [x, y, _], wall, .. } = self.candidate(last);
            let point = last.1 - self.wall(last).start;
            let walls = contours.next((last.0, wall), point, layer > last.0, reach.into());

            let Some(next) = self.next_in_row([x, y, self.layers[layer].height], layer, reach, walls) else {
                break;
            };

            last = (layer, next);
            row.push(last);
        }
    }

    /// Only on these walls, if any.
    fn next_in_row(&self, place: [f32; 3], number: usize, reach: f32, walls: &[usize]) -> Option<usize> {
        let layer = &self.layers[number];
        let mut nearby = layer.tree.within(place, reach);

        if !walls.is_empty() {
            nearby.retain(|&index| walls.contains(&layer.candidates[index].wall));
        }

        let candidate = |index: usize| &layer.candidates[index];
        let is_aligned = |index: usize| layer.walls[candidate(index).wall].aligned.is_some();
        let distance = |index: usize| length_squared(minus(candidate(index).position, place));
        let mut best = *nearby.first()?;
        let mut nearest = best;

        for &index in nearby.iter().filter(|&&index| !is_aligned(index)) {
            if self.position.is_better(candidate(index), candidate(best), NOWHERE) || is_aligned(best) {
                best = index;
            }

            if distance(index) < distance(nearest) || is_aligned(nearest) {
                nearest = index;
            }
        }

        if is_aligned(nearest) {
            return None;
        }

        let wall = &layer.walls[candidate(nearest).wall];
        let seam = candidate(wall.seam);

        if seam.is_center && length_squared(minus(seam.position, place)) < (3.0 * reach) * (3.0 * reach) {
            return Some(wall.seam);
        }

        let is_good = |index: usize| {
            let width = layer.walls[candidate(index).wall].width;

            self.position.is_not_much_worse(candidate(index), seam, width)
        };

        [nearest, best].into_iter().find(|&index| is_good(index))
    }

    /// Puts a smooth line through a row of seams, but leaves those in sharp corners where they are.
    fn straighten(&mut self, row: &[Seam]) {
        let candidates: Vec<&Candidate> = row.iter().map(|&seam| self.candidate(seam)).collect();

        let places: Vec<[f32; 2]> =
            candidates.iter().map(|candidate| [candidate.position[0], candidate.position[1]]).collect();

        let heights: Vec<f32> = candidates.iter().map(|candidate| candidate.position[2]).collect();

        let weight = |candidate: &&Candidate| {
            let extra = if candidate.wish == Wish::Wanted { 3.0 } else { 0.0 };

            1.0 / (0.1 + corner_penalty(candidate.angle)) + extra
        };

        let weights: Vec<f32> = candidates.iter().map(weight).collect();

        let mut length = 0.0f32;

        for index in 1..candidates.len() {
            let candidate = candidates[index];
            let step = minus(candidate.position, candidates[index - 1].position);

            let bend = candidates.get(index + 1).map_or(0.0, |next| {
                let [a, b] = [step, minus(next.position, candidate.position)].map(normalized);

                math::acosf(dot(a, b)).abs()
            });

            // A row that goes to and fro gets a stiffer line.
            let is_bent = bend > 2.0 * candidate.angle.abs() && candidate.wish != Wish::Wanted;
            let share = if is_bent { -0.8 } else { 1.0 };
            length += share * length_squared(step).sqrt();
        }

        // The back of the part is where it should go, so it may not wander much.
        if self.position == SeamPosition::Back {
            length *= 0.3;
        }

        let segments = ((length.max(0.0) / SEGMENT) as usize).max(1);
        let curve = Spline::fit(&places, &heights, &weights, segments);

        for &(layer, index) in row {
            let Candidate { position, angle, wall, wish, .. } = self.layers[layer].candidates[index];
            let mut own = math::powf(angle.abs() / SHARP, 3.0).min(1.0);
            let [x, y] = curve.at(position[2]);
            let smooth = [x, y, position[2]];
            let layer = &mut self.layers[layer];
            let wall = &mut layer.walls[wall];

            let candidates = &layer.candidates[wall.start..wall.end];

            if wish == Wish::Wanted && own < 1.0 {
                let reach = wall.width.max(layer.widest_nozzle as f32);
                let reach = if reach > 0.0 { reach } else { 0.5 };
                own = own.max(0.4 * corner_nearby(candidates, index - wall.start, reach));
            }

            let aligned = if own >= 1.0 {
                position
            } else {
                let target = [0, 1].map(|axis| own * position[axis] + (1.0 - own) * smooth[axis]);

                place_on_wall(candidates, index - wall.start, target, wall.has_exact_ends)
            };

            wall.seam = index;
            wall.aligned = Some(aligned);
        }
    }

    /// Opens a wall of a layer where its seam goes, if the nozzle is at `last`.
    pub fn open(&self, layer: usize, ring: &mut Loop, last: Point) {
        /// In millimetres. Shorter lines would be lost when the numbers are rounded.
        const SHORTEST: f64 = 0.0015;

        let layer = &self.layers[layer];

        let Some(wall) = self.wall_of(layer, ring) else {
            return;
        };

        let index = if self.position == SeamPosition::Nearest && wall.fixed.is_none() {
            self.position.best_of(&layer.candidates, wall, self.to_mm(last))
        } else {
            wall.seam
        };

        let position = wall.aligned.unwrap_or(layer.candidates[index].position);
        let mut seam = self.to_point(position);

        if ring.lines[0].role == Role::InnerWall {
            seam = self.behind_corner(layer, (wall, index), position, seam, ring);
        }

        if !ring.open_at_point(seam, self.scale.scaled(SHORTEST)) {
            ring.open_near(seam, true, self.scale);
        }
    }

    /// The outer wall that is closest to a loop.
    fn wall_of<'a>(&self, layer: &'a Layer, ring: &Loop) -> Option<&'a Wall> {
        let mut found = None;

        // Until two points in a row agree.
        for &point in ring.lines.iter().flat_map(|line| &line.points) {
            let [x, y] = self.to_mm(point);
            let closest = layer.tree.closest([x, y, layer.height], |_| true)?;
            let wall = layer.candidates[closest].wall;

            if found == Some(wall) {
                break;
            }

            found = Some(wall);
        }

        found.map(|wall| &layer.walls[wall])
    }

    /// Where an inner wall starts so that its seam is in line with that of the outer wall. In a dent that is not the
    /// closest place, but its own corner. `seam` is that of the outer wall, and `index` the candidate next to it.
    fn behind_corner(
        &self,
        layer: &Layer,
        (wall, index): (&Wall, usize),
        position: [f32; 3],
        seam: Point,
        ring: &Loop,
    ) -> Point {
        /// At sharper corners the other lines are too far away.
        const LEAST_OPENING: f32 = 0.05;

        let corner = &layer.candidates[index];
        let Place { point: foot, .. } = ring.closest(seam, false);
        let [dx, dy] = [seam.x - foot.x, seam.y - foot.y].map(|value| value as f64 * self.scale.mm_per_unit());
        let depth = (dx * dx + dy * dy).sqrt() as f32;
        let is_at_corner = length_squared(minus(position, corner.position)) < depth;
        let opening = math::cosf(corner.angle / 2.0);

        if !is_at_corner || f64::from(corner.angle) >= -EPSILON || opening <= LEAST_OPENING {
            return foot;
        }

        let before = if index == wall.start { wall.end - 1 } else { index - 1 };
        let after = if index == wall.end - 1 { wall.start } else { index + 1 };

        let [from_before, from_after] = [before, after].map(|index| {
            let [x, y, _] = minus(corner.position, layer.candidates[index].position);

            normalized([x, y, 0.0])
        });

        // A little further than the corner of the inner wall.
        #[allow(clippy::approx_constant)]
        const BEYOND: f64 = 1.4142;

        let depth = (BEYOND * f64::from(depth) / f64::from(opening)) as f32;
        let place = [0, 1].map(|axis| corner.position[axis] + depth * ((from_before[axis] + from_after[axis]) * 0.5));

        ring.closest(self.to_point([place[0], place[1], 0.0]), false).point
    }

    /// In single precision all the way, which decides between walls that are as close.
    fn to_mm(&self, point: Point) -> [f32; 2] {
        [point.x, point.y].map(|value| value as f32 * self.scale.mm_per_unit() as f32)
    }

    fn to_point(&self, [x, y, _]: [f32; 3]) -> Point {
        let [x, y] = [x, y].map(|value| self.scale.scaled(value.into()) as i64);

        Point::new(x, y)
    }
}

impl Layer {
    /// What is asked for comes with the number of the layer.
    fn new(
        input: &LayerInput,
        below: Option<&[Region]>,
        requests: Option<(&SeamRequests, usize)>,
        chooser: &Chooser,
        scale: Scale,
    ) -> Result<Self, ClipError> {
        let mut layer = Self {
            widest_nozzle: input.widest_nozzle,
            height: input.middle as f32,
            candidates: Vec::new(),
            walls: Vec::new(),
            tree: PointTree::new(&[]),
        };

        let mut has_outline = false;

        let islands =
            input.walls.iter().flat_map(|&(islands, width)| islands.iter().map(move |island| (island, width)));

        for (island, width) in islands {
            let points_of = |ring: &Loop| ring.lines.iter().flat_map(|line| line.points.clone()).collect();

            let outer = island.iter().filter(|ring| {
                // An open wall counts as what its first line is.
                let count = if ring.is_closed { ring.lines.len() } else { 1 };

                ring.is_closed && ring.is_outermost
                    || ring.lines.iter().take(count).any(|line| line.role == Role::OuterWall)
            });

            let mut outlines: Vec<(Vec<Point>, Option<bool>)> =
                outer.map(|ring| (points_of(ring), ring.is_closed.then_some(ring.is_hole))).collect();

            // Without an outer wall, it all counts as one wall.
            if outlines.is_empty() {
                outlines.push((island.iter().flat_map(points_of).collect(), None));
            }

            has_outline = true;

            for (outline, is_hole) in outlines {
                layer.add_wall(outline, is_hole, width, input.nozzle_diameter, requests, scale)?;
            }
        }

        if !has_outline {
            layer.add_wall(vec![Point::default()], None, 0.0, 0.5, None, scale)?;
        }

        if let Some(below) = below {
            let below = OutlineTree::new(below, scale);

            for candidate in &mut layer.candidates {
                let width = layer.walls[candidate.wall].width;
                let [x, y, _] = candidate.position.map(f64::from);
                let leaning = f64::from(math::tanf(STEEPEST)) * input.height;
                let overhang = (below.distance([x, y]) + f64::from(0.65 * width) - leaning) as f32;
                candidate.overhang = if overhang < 0.0 { 0.0 } else { overhang };
            }
        }

        // Where regions meet, a wall can be inside of the part.
        if input.walls.iter().filter(|(islands, _)| !islands.is_empty()).count() > 1 {
            let outlines = OutlineTree::new(input.regions, scale);

            for candidate in &mut layer.candidates {
                let [x, y, _] = candidate.position.map(f64::from);
                let width = layer.walls[candidate.wall].width;
                candidate.outside = (outlines.distance([x, y]) + f64::from(0.65 * width)) as f32;
            }
        }

        if let Some(visibility) = &chooser.visibility {
            for candidate in &mut layer.candidates {
                candidate.visibility = visibility.at(candidate.position);
            }
        }

        for wall in &mut layer.walls {
            match chooser.position {
                // Only known once the nozzle gets there.
                SeamPosition::Nearest => (),
                SeamPosition::Random => {
                    let (index, place) = by_chance(&layer.candidates, wall);
                    wall.seam = index;
                    wall.aligned = Some(place);
                }
                position => wall.seam = position.best_of(&layer.candidates, wall, NOWHERE),
            }
        }

        let places: Vec<[f32; 3]> = layer.candidates.iter().map(|candidate| candidate.position).collect();
        layer.tree = PointTree::new(&places);

        Ok(layer)
    }

    /// As [`Contours`] takes them.
    fn contours(&self) -> Vec<Contour> {
        let contour = |wall: &Wall| {
            let points = self.candidates[wall.start..wall.end].iter();
            let points = points.map(|&Candidate { position: [x, y, _], .. }| [f64::from(x), f64::from(y)]);

            Contour::new(points.collect(), wall.is_hole, wall.is_reliable, wall.width.into(), self.widest_nozzle)
        };

        self.walls.iter().map(contour).collect()
    }

    fn add_wall(
        &mut self,
        mut points: Vec<Point>,
        is_hole: Option<bool>,
        width: f32,
        nozzle_diameter: f32,
        requests: Option<(&SeamRequests, usize)>,
        scale: Scale,
    ) -> Result<(), ClipError> {
        let requests = requests.map(|(requests, layer)| (&requests.paint, &requests.shapes[..], layer));
        let (paint, shapes, layer) = requests.unwrap_or((const { &SeamPaint::NONE }, &[], 0));

        if !shapes.is_empty() {
            points.dedup();

            while points.len() > 1 && points.first() == points.last() {
                points.pop();
            }
        }

        if points.is_empty() {
            return Ok(());
        }

        let mut outline = Polygon::new(points);
        let is_clockwise = !outline.is_counter_clockwise();
        outline.make_counter_clockwise();

        let shaped = shape_wall(shapes, layer, &mut outline.points, scale)?;

        let start = self.candidates.len();
        let angles = angles(&outline.points, nozzle_diameter, scale);

        let places =
            outline.points.iter().map(|point| [point.x, point.y].map(|value| value as f64 * scale.mm_per_unit()));
        let painted =
            paint.along(&Outline::new(places.collect(), self.height.into()), width, shaped != Shaped::Nothing);

        for point in &painted.points {
            let angle = point.corner.map_or(0.0, |corner| angles[corner]);

            self.candidates.push(Candidate {
                position: point.place,
                wall: self.walls.len(),
                angle: if is_clockwise && point.corner.is_some() { -angle } else { angle },
                overhang: 0.0,
                outside: 0.0,
                visibility: 0.0,
                wish: point.wish,
                is_center: false,
            });
        }

        let place = |point: Point| {
            let [x, y] = [point.x, point.y].map(|value| (value as f64 * scale.mm_per_unit()) as f32);

            [x, y, self.height]
        };

        let candidates = &mut self.candidates[start..];
        let mut fixed = None;

        if let Shaped::Zones(zones) = &shaped {
            apply_zones(candidates, zones, place);
        }

        if let Shaped::Seam(seam) = shaped {
            for (index, candidate) in candidates.iter_mut().enumerate() {
                let is_seam = candidate.position == place(seam);
                candidate.is_center = is_seam;
                candidate.wish = if is_seam { Wish::Wanted } else { Wish::Blocked };

                if is_seam {
                    fixed = Some(start + index);
                }
            }
        } else {
            choose_center(candidates, &painted);
        }

        self.walls.push(Wall {
            start,
            end: self.candidates.len(),
            is_hole: is_hole.unwrap_or(is_clockwise),
            is_reliable: is_hole.is_some(),
            width,
            has_exact_ends: painted.has_exact_ends,
            has_exact_gaps: painted.has_exact_gaps,
            fixed,
            seam: start,
            aligned: None,
        });

        Ok(())
    }
}

/// What shapes say counts more than paint.
fn apply_zones(candidates: &mut [Candidate], zones: &[Zone], place: impl Fn(Point) -> [f32; 3]) {
    let count = candidates.len();

    for zone in zones {
        let Some(ends) = zone.ends else {
            candidates.iter_mut().for_each(|candidate| candidate.wish = zone.wish);
            continue;
        };

        let index_of = |end: Point| candidates.iter().position(|candidate| candidate.position == place(end));

        if let [Some(mut index), Some(last)] = ends.map(index_of) {
            candidates[index].wish = zone.wish;

            while index != last {
                index = (index + 1) % count;
                candidates[index].wish = zone.wish;
            }
        }
    }
}

/// Finds the best place where seams are wanted, if that is not everywhere: a sharp corner, or else the middle.
fn choose_center(candidates: &mut [Candidate], painted: &PaintedOutline) {
    let count = candidates.len();
    let is_wanted = |index: usize| candidates[index % count].wish == Wish::Wanted;
    let mut longest = 0..0;

    // The first one comes last, as its neighbor is the last one.
    for start in (1..=count).filter(|&start| is_wanted(start) && !is_wanted(start - 1)) {
        let length = (0..count).take_while(|&step| is_wanted(start + step)).count();

        if length > longest.len() {
            longest = start..start + length;
        }
    }

    if longest.is_empty() {
        return;
    }

    let all: Vec<usize> = longest.map(|index| index % count).collect();
    let corners: Vec<usize> = all.iter().copied().filter(|&index| candidates[index].angle.abs() > SHARP).collect();
    let mut center = all[all.len() / 2];

    if !corners.is_empty() {
        center = corners[corners.len() / 2];
    } else {
        let mut best = -1.0;

        for &index in &all {
            for &(middle, length) in &painted.middles {
                let distance = length_squared(minus(candidates[index].position, middle)).sqrt();

                if length > best && f64::from(distance) <= SAME {
                    (center, best) = (index, length);
                }
            }
        }
    }

    candidates[center].is_center = true;
}

impl Candidate {
    /// More than half a millimetre inside of the part, where nobody sees the seam.
    fn is_hidden(&self) -> bool {
        self.outside < -0.5
    }

    /// How bad a seam is here, from about 0 to 2. `of_corners` is how much corners count.
    fn penalty(&self, of_corners: f32) -> f32 {
        self.overhang + self.visibility + of_corners * corner_penalty(self.angle)
    }
}

/// Where the nozzle is, where that makes no difference.
const NOWHERE: [f32; 2] = [0.0; 2];

/// What is needed to choose one of the candidates.
struct Chooser<'a> {
    position: SeamPosition,
    visibility: Option<Visibility<'a>>,
}

impl SeamPosition {
    fn of_corners(self) -> f32 {
        if self == Self::Nearest { 1.0 } else { 0.6 }
    }

    /// Whether the best place of those that are wanted comes before the others.
    fn goes_to_center(self) -> bool {
        matches!(self, Self::Aligned | Self::AlignedBack)
    }

    /// The nozzle is at `last`, in millimetres.
    fn is_better(self, one: &Candidate, other: &Candidate, last: [f32; 2]) -> bool {
        if self.goes_to_center() && one.is_center != other.is_center {
            return one.is_center;
        }

        if one.wish != other.wish {
            return one.wish > other.wish;
        }

        if one.overhang > 0.0 || other.overhang > 0.0 {
            return one.overhang < other.overhang;
        }

        if one.is_hidden() != other.is_hidden() {
            return one.is_hidden();
        }

        // Further back.
        if self == Self::Back && one.position[1] != other.position[1] {
            return one.position[1] > other.position[1];
        }

        let penalty = |candidate: &Candidate| {
            let distance = if self == Self::Nearest {
                let [x, y] = [0, 1].map(|axis| candidate.position[axis] - last[axis]);

                1.0 - bell((x * x + y * y).sqrt(), 0.005)
            } else {
                0.0
            };

            candidate.penalty(self.of_corners()) + distance
        };

        penalty(one) < penalty(other)
    }

    /// Whether a seam may be at `one` instead of at `other`, on a wall of some width.
    fn is_not_much_worse(self, one: &Candidate, other: &Candidate, width: f32) -> bool {
        if self.goes_to_center() && one.is_center != other.is_center {
            return one.is_center;
        }

        if one.wish != other.wish {
            return one.wish > other.wish;
        }

        if one.wish == Wish::Wanted {
            return true;
        }

        let is_hanging = one.overhang > 0.0 || other.overhang > 0.0;

        if is_hanging && (one.overhang - other.overhang).abs() > 0.1 * width {
            return one.overhang < other.overhang;
        }

        if one.is_hidden() != other.is_hidden() {
            return one.is_hidden();
        }

        match self {
            Self::Random => true,
            // In millimetres.
            Self::Back => one.position[1] + TOLERANCE * 5.0 > other.position[1],
            _ => {
                let [one, other] = [one, other].map(|candidate| candidate.penalty(self.of_corners()));

                one <= other || one - other < TOLERANCE
            }
        }
    }

    fn best_of(self, candidates: &[Candidate], wall: &Wall, last: [f32; 2]) -> usize {
        let better = |best: usize, index: usize| {
            if self.is_better(&candidates[index], &candidates[best], last) { index } else { best }
        };

        (wall.start..wall.end).fold(wall.start, better)
    }
}

/// Any place on a wall that is as good as the best ones, always the same for the same wall, and the candidate before it.
fn by_chance(candidates: &[Candidate], wall: &Wall) -> (usize, [f32; 3]) {
    let next_of = |index: usize| if index == wall.end - 1 { wall.start } else { index + 1 };

    // Nothing if it goes to where a seam may not be.
    let to_next = |index: usize| {
        let (here, next) = (&candidates[index], &candidates[next_of(index)]);
        let leaves_paint = wall.has_exact_ends && here.wish == Wish::Wanted && next.wish != Wish::Wanted;
        let enters_gap = wall.has_exact_gaps && here.wish != Wish::Blocked && next.wish == Wish::Blocked;

        if leaves_paint || enters_gap { [0.0; 3] } else { minus(next.position, here.position) }
    };

    let is_good = |one: usize, other: usize| {
        SeamPosition::Random.is_not_much_worse(&candidates[one], &candidates[other], wall.width)
    };

    let mut best = wall.start;
    let mut good = Vec::new();

    for index in wall.start..wall.end {
        let (is_as_good, is_worse) = (is_good(index, best), is_good(best, index));

        if !is_as_good && is_worse {
            continue;
        }

        if !(is_as_good && is_worse) {
            best = index;
            good.clear();
        }

        good.push((index, length_squared(to_next(index)).sqrt()));
    }

    let seed = math::sinf(dot(candidates[wall.start].position, [12.9898, 78.233, 133.3333])) * 43_758.547;
    let chance = seed.abs().fract();
    let mut left = good.iter().fold(0.0, |sum, &(_, length)| sum + length) * chance;
    let mut chosen = 0;

    while chosen + 1 < good.len() && left - good[chosen].1 > 0.0 {
        left -= good[chosen].1;
        chosen += 1;
    }

    let (index, length) = good[chosen];
    let left = left.clamp(0.0, length);
    let position = candidates[index].position;

    if length <= 0.0 {
        return (index, position);
    }

    let way = normalized(to_next(index));

    (index, std::array::from_fn(|axis| position[axis] + way[axis] * left))
}

/// How much of a corner is at a place on a wall or near it: all of it up to `reach`, and nothing twice as far away.
fn corner_nearby(wall: &[Candidate], start: usize, reach: f32) -> f32 {
    /// In radians. Less than the first is no corner, and more than the second is one.
    const LEAST: f32 = 15.0 * PI / 180.0;
    const MOST: f32 = 30.0 * PI / 180.0;

    let count = wall.len();

    let smooth = |share: f32| {
        let share = share.clamp(0.0, 1.0);

        share * share * (3.0 - 2.0 * share)
    };

    let corner = |index: usize, distance: f32| {
        let corner = smooth((wall[index].angle.abs() - LEAST) / (MOST - LEAST));
        let weight = if distance <= reach { 1.0 } else { 1.0 - smooth((distance - reach) / (2.0 * reach - reach)) };

        corner * weight
    };

    if wall[start].angle.abs() >= MOST {
        return 1.0;
    }

    let mut most = corner(start, 0.0);

    for step in [count - 1, 1] {
        let mut index = start;
        let mut distance = 0.0;

        for _ in 1..count {
            if most >= 1.0 {
                break;
            }

            let next = (index + step) % count;
            let [x, y, _] = minus(wall[next].position, wall[index].position);
            distance += (x * x + y * y).sqrt();

            if distance >= 2.0 * reach {
                break;
            }

            most = most.max(corner(next, distance));
            index = next;
        }
    }

    most
}

/// The place on a wall that is straight across from `target`, as one goes around the wall: of those the closest, or else
/// the candidate `start` itself. A seam that is wanted at `start` stays where it is wanted, and one that is not blocked
/// there stays out of where it is. If it is not known where that ends, it may go a little further than the candidates.
fn place_on_wall(wall: &[Candidate], start: usize, target: [f32; 2], has_exact_ends: bool) -> [f32; 3] {
    /// In millimetres, to tell apart equations that have no square or no slope.
    const NOTHING: f64 = 1e-12;

    let count = wall.len();
    let Candidate { position, wish, .. } = wall[start];

    if count < 2 {
        return position;
    }

    let after = |index: usize| (index + 1) % count;
    let before = |index: usize| (index + count - 1) % count;
    let place = |index: usize| [f64::from(wall[index].position[0]), f64::from(wall[index].position[1])];
    let minus = |a: [f64; 2], b: [f64; 2]| [a[0] - b[0], a[1] - b[1]];
    let dot = |a: [f64; 2], b: [f64; 2]| a[0] * b[0] + a[1] * b[1];
    let cross = |a: [f64; 2], b: [f64; 2]| a[0] * b[1] - a[1] * b[0];
    let length = |a: [f64; 2]| dot(a, a).sqrt();

    // To the left of a line.
    let across = |from: [f64; 2], to: [f64; 2]| {
        let along = minus(to, from);
        let length = length(along);

        if length > 0.0 { [-along[1] / length, along[0] / length] } else { [0.0; 2] }
    };

    // The next point that is somewhere else.
    let other = |index: usize, next: &dyn Fn(usize) -> usize| {
        let all = std::iter::successors(Some(index), |&index| Some(next(index)));

        all.take(count).find(|&other| place(other) != place(index)).unwrap_or(index)
    };

    let across_corner = |index: usize| {
        let here = place(index);
        let [a, b] = [across(place(other(index, &before)), here), across(here, place(other(index, &after)))];
        let sum = [a[0] + b[0], a[1] + b[1]];
        let length = length(sum);

        if length > 0.0 { [sum[0] / length, sum[1] / length] } else { [0.0; 2] }
    };

    // How far it may go to one side, and where that is. None if it may go all around.
    let limit = |next: &dyn Fn(usize) -> usize| {
        let mut gone = 0.0;
        let mut extra = if wish == Wish::Wanted && !has_exact_ends { f64::from(OVERSAMPLED) } else { 0.0 };
        let mut is_within = true;
        let mut index = start;

        for _ in 0..count {
            let other = next(index);

            is_within &= match wish {
                Wish::Wanted => wall[other].wish == Wish::Wanted,
                Wish::Neutral => wall[other].wish != Wish::Blocked,
                Wish::Blocked => true,
            };

            if !is_within && (wish != Wish::Wanted || wall[other].wish == Wish::Blocked) {
                return Some((gone, place(index)));
            }

            let along = minus(place(other), place(index));
            let length = length(along);

            if !is_within {
                let reach = extra.min(length);
                extra -= reach;

                if reach < length {
                    let [x, y] = place(index);
                    let share = reach / length;

                    return Some((gone + reach, [x + share * along[0], y + share * along[1]]));
                }
            }

            gone += length;
            index = other;
        }

        None
    };

    let target = target.map(f64::from);
    let mut best = (None, f64::INFINITY);
    // Which way the best one is, and how far.
    let mut way = (true, 0.0);
    // How far it has gone back and ahead, and where it is. The shorter side is next.
    let mut gone = [0.0; 2];
    let mut ends = [start; 2];

    for _ in 0..count {
        let is_ahead = gone[1] <= gone[0];
        let end = &mut ends[usize::from(is_ahead)];
        let next = if is_ahead { after(*end) } else { before(*end) };
        let [a, b] = if is_ahead { [*end, next] } else { [next, *end] };
        *end = next;

        let along = minus(place(b), place(a));
        let whole = length(along);
        let gone_before = gone[usize::from(is_ahead)];
        gone[usize::from(is_ahead)] += whole;

        if whole <= 0.0 {
            continue;
        }

        let to = minus(target, place(a));

        let distance = |share: f64| {
            let apart = minus(to, [share * along[0], share * along[1]]);

            dot(apart, apart)
        };

        let closest = (dot(to, along) / (whole * whole)).clamp(0.0, 1.0);

        if distance(closest) >= best.1 {
            continue;
        }

        // What is straight across turns evenly from one corner to the other.
        let [mut from, mut until] = [a, b].map(across_corner);

        if dot(from, from) == 0.0 || dot(until, until) == 0.0 {
            from = across(place(a), place(b));
            until = from;
        }

        let turn = minus(until, from);
        let (constant, slope, square) = (cross(to, from), cross(to, turn) - cross(along, from), -cross(along, turn));

        let shares = if square.abs() < NOTHING && slope.abs() < NOTHING {
            [(constant.abs() < NOTHING).then_some(closest), None]
        } else if square.abs() < NOTHING {
            [Some(-constant / slope), None]
        } else {
            let root = (slope * slope - 4.0 * square * constant).sqrt();

            [-root, root].map(|root| (!root.is_nan()).then(|| (-slope + root) / (2.0 * square)))
        };

        for share in shares.into_iter().flatten().filter(|share| (0.0..=1.0).contains(share)) {
            if distance(share) < best.1 {
                let [x, y] = place(a);
                best = (Some([x + share * along[0], y + share * along[1]]), distance(share));
                way = (is_ahead, gone_before + if is_ahead { share } else { 1.0 - share } * whole);
            }
        }
    }

    let Some(mut best) = best.0 else {
        return position;
    };

    let whole = gone[0] + gone[1];
    let ahead = if way.0 { way.1 } else { whole - way.1 };

    if let (Some((most_ahead, end_ahead)), Some((most_back, end_back))) = (limit(&after), limit(&before))
        && ahead > most_ahead
        && whole - ahead > most_back
    {
        let distance = |end: [f64; 2]| dot(minus(end, best), minus(end, best));
        best = if distance(end_ahead) <= distance(end_back) { end_ahead } else { end_back };
    }

    [best[0] as f32, best[1] as f32, position[2]]
}

/// How well a seam can be seen at a corner: least in dents, and less at sharp corners than on a straight wall.
fn corner_penalty(angle: f32) -> f32 {
    bell(angle, 3.0) + 1.0 / (2.0 + math::expf(-angle))
}

/// 1 at 0, and less the further it is away, faster the larger `slope` is.
fn bell(value: f32, slope: f32) -> f32 {
    let share = 1.0 / (slope * value * value + 1.0);

    1.0 * (math::expf(share) - 1.0) / (math::expf(1.0) - 1.0)
}

/// How far a contour turns at each point, between places `arm` millimetres before and after it.
fn angles(points: &[Point], arm: f32, scale: Scale) -> Vec<f32> {
    let count = points.len();

    if count < 2 {
        return vec![0.0; count];
    }

    let length = |a: Point, b: Point| {
        let [dx, dy] =
            [(a.x, b.x), (a.y, b.y)].map(|(a, b)| a as f64 * scale.mm_per_unit() - b as f64 * scale.mm_per_unit());

        (dx * dx + dy * dy).sqrt()
    };

    let mut lengths: Vec<f32> = points.windows(2).map(|pair| length(pair[0], pair[1]) as f32).collect();
    lengths.push(length(points[0], points[count - 1]).max(0.1) as f32);

    let next_of = |index: usize| (index + 1) % count;
    let before_of = |index: usize| (index + count - 1) % count;
    let (mut before, mut after) = (0, 0);
    let (mut to_before, mut to_after) = (0.0f32, 0.0f32);

    while to_before < arm {
        before = before_of(before);
        to_before += lengths[before];
    }

    (0..count)
        .map(|index| {
            while to_before - lengths[before] > arm {
                to_before -= lengths[before];
                before = next_of(before);
            }

            while to_after < arm {
                to_after += lengths[after];
                after = next_of(after);
            }

            let minus = |a: Point, b: Point| [(a.x - b.x) as f64, (a.y - b.y) as f64];
            let first = minus(points[index], points[before]);
            let second = minus(points[after], points[index]);
            let cross = first[0] * second[1] - first[1] * second[0];
            let dot = first[0] * second[0] + first[1] * second[1];

            to_before += lengths[index];
            to_after -= lengths[index];

            math::atan2(cross, dot) as f32
        })
        .collect()
}

/// Keeps equals in order. Unlike the standard library's sort, it takes any comparison: whether a seam is better may
/// go around in circles, since overhangs count before places.
fn merge_sort<T: Copy>(items: &mut [T], is_before: &impl Fn(&T, &T) -> bool) {
    if items.len() < 2 {
        return;
    }

    let half = items.len() / 2;
    merge_sort(&mut items[..half], is_before);
    merge_sort(&mut items[half..], is_before);

    let (low, high) = (items[..half].to_vec(), items[half..].to_vec());
    let (mut low, mut high) = (low.into_iter().peekable(), high.into_iter().peekable());

    for item in items {
        let takes_high = match (low.peek(), high.peek()) {
            (Some(a), Some(b)) => is_before(b, a),
            (None, _) => true,
            _ => false,
        };

        let next = if takes_high { high.next() } else { low.next() };
        *item = next.expect("there are as many items as before");
    }
}

/// From OrcaSlicer's test_seam_placer.cpp.
#[cfg(test)]
mod tests {
    use crabslicer_mesh::{Color, Transform, TriangleMesh};
    use crabslicer_slicing::SliceParams;
    use crabslicer_toolpaths::Flow;

    use super::*;
    use crate::seam_paint::tests::{cube, painted};
    use crate::seam_shapes::SeamKind;
    use crate::surface::SurfacePart;

    type Corners<'a> = &'a [(f64, f64)];

    #[test]
    fn a_straight_row_has_no_bend() {
        // Two steps of a row of seams, from a part with layers of 1.75 mm.
        let step = normalized([0.336_669_92, -0.111_240_39, 1.75]);

        assert_eq!(dot(step, step), 1.0);
    }

    const SQUARE: Corners = &[(2.0, 2.0), (18.0, 2.0), (18.0, 18.0), (2.0, 18.0)];

    fn points(corners: Corners) -> Vec<Point> {
        corners.iter().map(|&(x, y)| Point::new((x * 1e6) as i64, (y * 1e6) as i64)).collect()
    }

    fn square([x, y]: [f64; 2], size: f64) -> [(f64, f64); 4] {
        [(x, y), (x + size, y), (x + size, y + size), (x, y + size)]
    }

    fn ring(corners: Corners, role: Role, is_outermost: bool) -> Loop {
        let mut points = points(corners);
        points.push(points[0]);
        let line = crate::lines::Line::new(role, points, &Flow::new(0.45, 0.2).unwrap());

        Loop { lines: vec![line], is_closed: true, is_hole: false, is_outermost }
    }

    /// Each layer is its islands.
    fn seams(layers: &[Vec<Vec<Loop>>]) -> Seams {
        let plate = [Region::new(Polygon::new(points(&square([0.0; 2], 22.0))), Vec::new())];

        let inputs: Vec<LayerInput> = layers
            .iter()
            .enumerate()
            .map(|(number, islands)| LayerInput {
                walls: vec![(islands, 0.45)],
                regions: &plate,
                middle: 0.1 + 0.2 * number as f64,
                height: 0.2,
                nozzle_diameter: 0.4,
                widest_nozzle: 0.4,
            })
            .collect();

        Seams::new(&inputs, None, SeamPosition::Back, None, Scale::STANDARD, &|| false).unwrap()
    }

    /// The first corner of each outer wall of a single layer.
    fn outer_walls(islands: Vec<Vec<Loop>>) -> Vec<[f32; 2]> {
        let layer = &seams(&[islands]).layers[0];

        let first = |wall: &Wall| {
            assert_eq!(wall.end - wall.start, 5);
            let [x, y, _] = layer.candidates[wall.start].position;

            [x, y]
        };

        layer.walls.iter().map(first).collect()
    }

    #[test]
    fn an_outer_wall_may_hang_over_all_around() {
        let usual = vec![ring(&square([2.0; 2], 6.0), Role::OuterWall, true)];

        let hanging = vec![
            ring(&square([12.0, 2.0], 6.0), Role::OverhangWall, true),
            ring(&square([13.5, 3.5], 3.0), Role::OverhangWall, false),
        ];

        assert_eq!(outer_walls(vec![usual.clone(), hanging.clone()]), [[2.0, 2.0], [12.0, 2.0]]);
        assert_eq!(outer_walls(vec![hanging, usual]), [[12.0, 2.0], [2.0, 2.0]]);
    }

    #[test]
    fn what_a_wall_is_for_says_that_it_is_an_outer_one() {
        let inner = ring(&square([3.5; 2], 3.0), Role::InnerWall, false);
        let outer = ring(&square([2.0; 2], 6.0), Role::OuterWall, false);

        assert_eq!(outer_walls(vec![vec![outer.clone(), inner.clone()]]), [[2.0, 2.0]]);

        // A part of it hangs over.
        for is_outermost in [true, false] {
            let mut mixed = Loop { is_outermost, ..outer.clone() };
            let mut rest = mixed.lines[0].clone();
            rest.points.drain(..1);
            mixed.lines[0].points.truncate(2);
            mixed.lines[0].role = Role::OverhangWall;
            mixed.lines.push(rest);
            let seams = seams(&[vec![vec![mixed, inner.clone()]]]);

            assert_eq!(seams.layers[0].walls.len(), 1);
        }
    }

    #[test]
    fn an_island_without_an_outer_wall_counts_as_one() {
        let usual = vec![ring(&square([2.0; 2], 6.0), Role::OuterWall, true)];
        let unknown = vec![ring(&square([12.0, 2.0], 6.0), Role::OverhangWall, false)];

        assert_eq!(outer_walls(vec![usual, unknown]), [[2.0, 2.0], [12.0, 2.0]]);
    }

    #[test]
    fn a_hole_is_one_whichever_way_it_runs() {
        for is_hole in [false, true] {
            for is_turned in [false, true] {
                let mut wall = Loop { is_hole, ..ring(SQUARE, Role::OuterWall, true) };

                if is_turned {
                    wall.lines[0].points.reverse();
                }

                assert_eq!(seams(&[vec![vec![wall]]]).layers[0].walls[0].is_hole, is_hole);
            }
        }
    }

    /// Whether any wall of each layer but the lowest is part of a smooth line.
    fn are_aligned(layers: &[Vec<Vec<Loop>>]) -> Vec<bool> {
        let layers = &seams(layers).layers[1..];
        layers.iter().map(|layer| layer.walls.iter().any(|wall| wall.aligned.is_some())).collect()
    }

    #[test]
    fn seams_line_up_where_no_wall_goes_on_as_another() {
        // An outline is never a hole in the next layer.
        let layer =
            |number: usize| vec![vec![Loop { is_hole: number % 2 == 1, ..ring(SQUARE, Role::OuterWall, true) }]];

        assert_eq!(are_aligned(&(0..10).map(layer).collect::<Vec<_>>()), [true; 9]);
    }

    #[test]
    fn seams_line_up_where_a_wall_goes_on_as_either_of_two() {
        let layer = |number: usize| {
            let wider = |by: f64| ring(&[(2.0, 2.0), (by, 2.0), (18.0, 18.0), (2.0, 18.0)], Role::OuterWall, true);

            let walls = if number.is_multiple_of(2) {
                vec![ring(SQUARE, Role::OuterWall, true)]
            } else {
                vec![wider(20.0), wider(21.0)]
            };

            walls.into_iter().map(|wall| vec![wall]).collect()
        };

        assert_eq!(are_aligned(&(0..10).map(layer).collect::<Vec<_>>()), [true; 9]);
    }

    /// The last is out of reach of the ones below.
    #[test]
    fn no_layer_below_is_left_out() {
        let layer = |number: usize| {
            let corners = if number == 40 { square([9.0; 2], 2.0) } else { square([0.0; 2], 20.0) };

            vec![vec![ring(&corners, Role::OuterWall, true)]]
        };

        assert_eq!(are_aligned(&(0..41).map(layer).collect::<Vec<_>>())[..39], [true; 39]);
    }

    fn candidates(corners: Corners) -> Vec<Candidate> {
        let candidate = |&(x, y): &(f64, f64)| Candidate {
            position: [x as f32, y as f32, 0.2],
            wall: 0,
            angle: 0.0,
            overhang: 0.0,
            outside: 0.0,
            visibility: 0.0,
            wish: Wish::Neutral,
            is_center: false,
        };

        corners.iter().map(candidate).collect()
    }

    fn placed(wall: &[Candidate], start: usize, [x, y]: [f64; 2]) -> [f64; 2] {
        let [x, y, _] = place_on_wall(wall, start, [x as f32, y as f32], false).map(f64::from);
        [x, y]
    }

    #[test]
    fn on_a_round_wall_a_seam_is_straight_out_from_the_middle() {
        const COUNT: u32 = 24;
        const RADIUS: f64 = 5.0;
        const STEP: f64 = 2.0 * std::f64::consts::PI / COUNT as f64;
        let on_ray = |angle: f64, distance: f64| [3.0 + distance * angle.cos(), -2.0 + distance * angle.sin()];

        let corners: Vec<(f64, f64)> =
            (0..COUNT).map(|index| on_ray((0.3 + f64::from(index)) * STEP, RADIUS).into()).collect();

        let wall = candidates(&corners);

        for offset in [-0.1, -0.03, 0.0, 0.05, 0.12] {
            for distance in [3.5, 5.0, 6.5] {
                let angle = 5.3 * STEP + offset;
                let [from_5, from_6] = [5, 6].map(|start| placed(&wall, start, on_ray(angle, distance)));
                let [x, y] = [from_5[0] - 3.0, from_5[1] + 2.0];

                assert!((y.atan2(x) - angle).abs() < 1e-5, "{offset} {distance}");
                assert!((RADIUS * (STEP / 2.0).cos() - 1e-5..RADIUS + 1e-5).contains(&x.hypot(y)));
                assert!((from_5[0] - from_6[0]).hypot(from_5[1] - from_6[1]) < 1e-5);
            }
        }
    }

    #[test]
    fn it_does_not_matter_from_where_a_place_is_looked_for() {
        let wall = candidates(&[(-1.0, 0.0), (0.0, 0.0), (0.2, 0.0), (1.0, 0.0), (1.0, 5.0), (-6.0, 5.0)]);

        for target in [[0.0, 3.0], [0.0, 0.5], [0.5, 1.0]] {
            let [a, b] = [1, 2].map(|start| placed(&wall, start, target));

            assert!((a[0] - b[0]).hypot(a[1] - b[1]) < 1e-5, "{target:?}: {a:?} {b:?}");
        }

        let [x, y] = placed(&wall, 2, [0.0, 0.5]);

        assert!(x.hypot(y) < 1e-5);
    }
    /// With a wish for each candidate.
    fn wished(corners: Corners, wishes: &[Wish]) -> Vec<Candidate> {
        let mut wall = candidates(corners);

        for (candidate, &wish) in wall.iter_mut().zip(wishes) {
            candidate.wish = wish;
        }

        wall
    }

    fn is_near([ax, ay]: [f64; 2], [bx, by]: [f64; 2], most: f64) -> bool {
        (ax - bx).hypot(ay - by) < most
    }

    #[test]
    fn a_seam_stays_where_it_may_be() {
        let corner = |index: usize| {
            let angle = 2.0 * std::f64::consts::PI * index as f64 / 60.0;

            (10.0 * angle.cos(), 10.0 * angle.sin())
        };

        let corners: Vec<(f64, f64)> = (0..60).map(corner).collect();
        let (target, end, next) = (<[f64; 2]>::from(corner(16)), <[f64; 2]>::from(corner(13)), corner(14));
        let way = [next.0 - end[0], next.1 - end[1]];
        let past = [0, 1].map(|axis| end[axis] + 0.2 * way[axis] / way[0].hypot(way[1]));

        let found = |wishes: &[Wish], has_exact_ends: bool| {
            let [x, y] = target.map(|value| value as f32);
            let [x, y, _] = place_on_wall(&wished(&corners, wishes), 12, [x, y], has_exact_ends);

            [f64::from(x), f64::from(y)]
        };

        let mut wishes = [Wish::Neutral; 60];
        wishes[10..14].fill(Wish::Wanted);

        // A bit further than it is wanted, unless it is known where that ends.
        assert!(is_near(found(&wishes, false), past, 1e-5));
        assert!(is_near(found(&wishes, true), end, 1e-5));

        wishes[14] = Wish::Blocked;

        assert!(is_near(found(&wishes, false), end, 1e-5));

        // Between two that are blocked.
        wishes[10..14].fill(Wish::Neutral);
        wishes[40] = Wish::Blocked;

        assert!(is_near(found(&wishes, false), end, 1e-5));

        // With only one of them, it gets there the other way around.
        wishes[40] = Wish::Neutral;

        assert!(is_near(found(&wishes, false), target, 1e-5));
    }

    #[test]
    fn on_a_small_wall_the_closest_place_stays_it() {
        let wall = wished(&[(-1.0, 0.0), (0.0, 0.0), (1.0, 0.0), (1.0, 2.0), (-1.0, 2.0)], &[Wish::Wanted; 5]);
        let mut before = placed(&wall, 1, [-0.1, 1.0]);

        for step in 1..=1000 {
            let found = placed(&wall, 1, [-0.1, 1.0 + 0.0001 * f64::from(step)]);

            assert!((found[0] + 1.0).abs() < 1e-5 && is_near(found, before, 0.0011), "{step}: {found:?}");

            before = found;
        }
    }

    #[test]
    fn a_seam_may_be_wanted_up_to_the_last_line() {
        let mut corners = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (-10.0, 10.0), (-10.0, 0.1), (-10.0, 0.0)];
        let mut wishes = [Wish::Wanted; 6];
        wishes[5] = Wish::Neutral;

        for (turns, start) in [(0, 0), (3, 3)] {
            corners.rotate_left(turns);
            wishes.rotate_left(turns);

            assert!(is_near(placed(&wished(&corners, &wishes), start, [-5.0, 0.0]), [-0.2, 0.0], 1e-5));
        }
    }

    #[test]
    fn a_seam_does_not_change_ends() {
        let mut wishes = [Wish::Neutral; 5];
        wishes[0] = Wish::Wanted;
        let wall = wished(&[(0.0, 0.0), (10.0, 0.0), (10.0, 1.0), (-1.0, 1.0), (-1.0, 0.0)], &wishes);

        for step in 0..=200 {
            let found = placed(&wall, 0, [8.9 + 0.001 * f64::from(step), 1.0]);

            assert!(is_near(found, [0.2, 0.0], 1e-5), "{step}: {found:?}");
        }

        let corners = [(0.0, 0.0), (3.0, 0.0), (4.2, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)];
        let mut wishes = [Wish::Wanted; 6];
        wishes[1] = Wish::Neutral;
        let wall = wished(&corners, &wishes);
        let slope = 0.5_f64.sqrt();

        for step in 0..=200 {
            let x = 0.1 + 0.001 * f64::from(step);
            let normal = [slope * (1.0 - x / 3.0), slope + (1.0 - slope) * x / 3.0];
            let found = placed(&wall, 2, [x + 2.15 * normal[0] / normal[1], 2.15]);

            assert!(is_near(found, [x.min(0.2), 0.0], 1e-4), "{x}: {found:?}");
        }
    }

    #[test]
    fn a_seam_does_not_jump_where_a_point_is_twice() {
        let wall = candidates(&[(0.0, 0.0), (9.0, 0.0), (10.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]);
        let mut before = placed(&wall, 1, [10.1, 0.0]);

        for step in 1..=200 {
            let found = placed(&wall, 1, [10.1, -0.001 * f64::from(step)]);

            assert!(is_near(found, before, 0.0011) && is_near(found, [10.0, 0.0], 0.11), "{step}: {found:?}");

            before = found;
        }
    }

    #[test]
    fn a_corner_counts_less_further_from_it() {
        let row = (0..=30).map(|step| (0.1 * f64::from(step), 0.0));
        let corners: Vec<(f64, f64)> = row.chain([(3.0, 3.0), (0.0, 3.0)]).collect();

        for (degrees, start, expected) in [
            (45.0, 10, 1.0),
            (-45.0, 14, 1.0),
            (45.0, 6, 1.0),
            (45.0, 16, 0.5),
            (45.0, 18, 0.0),
            (45.0, 25, 0.0),
            (22.5, 10, 0.5),
            (10.0, 10, 0.0),
        ] {
            let mut wall = candidates(&corners);
            wall[10].angle = f32::to_radians(degrees);
            let found = corner_nearby(&wall, start, 0.4);

            assert!((found - expected).abs() < 1e-4, "{degrees}° from {start}: {found}");
        }
    }

    const ALL: [SeamPosition; 5] = [
        SeamPosition::Nearest,
        SeamPosition::Aligned,
        SeamPosition::AlignedBack,
        SeamPosition::Back,
        SeamPosition::Random,
    ];

    /// How high the middle of a layer is, in millimetres.
    fn middle_of(layer: usize) -> f64 {
        0.1 + 0.2 * layer as f64
    }

    /// The cube of the tests of paint, or something else of that size, with a wall in each layer.
    struct Print {
        walls: Vec<Vec<(f64, f64)>>,
        mesh: TriangleMesh,
        requests: Option<SeamRequests>,
        position: SeamPosition,
    }

    impl Print {
        fn new(walls: Vec<Vec<(f64, f64)>>, position: SeamPosition) -> Self {
            Self { mesh: cube(0.2 * walls.len() as f32), walls, requests: None, position }
        }

        /// With a color for each side: the bottom, the top, the front, the back, the left and the right.
        fn with_paint(mut self, colors: [Color; 6]) -> Self {
            let paint = painted(0.2 * self.walls.len() as f32, colors);
            self.requests = Some(SeamRequests { paint, shapes: Vec::new() });

            self
        }

        fn with_shape(mut self, kind: SeamKind, low: [f32; 3], high: [f32; 3]) -> Self {
            let mut mesh = cube(20.0);

            for vertex in &mut mesh.vertices {
                *vertex = std::array::from_fn(|axis| low[axis] + vertex[axis] / 20.0 * (high[axis] - low[axis]));
            }

            let heights: Vec<f32> = (0..self.walls.len()).map(|layer| middle_of(layer) as f32).collect();
            let shape = SeamShape::new(kind, &mesh, &heights, &SliceParams::default(), &|| false).unwrap();
            self.requests.get_or_insert_default().shapes.push(shape);

            self
        }

        fn seams(&self) -> (Vec<Vec<Vec<Loop>>>, Seams) {
            let layers: Vec<_> = self.walls.iter().map(|wall| vec![vec![ring(wall, Role::OuterWall, true)]]).collect();
            let plate = [Region::new(Polygon::new(points(&square([-10.0; 2], 40.0))), Vec::new())];

            let inputs: Vec<LayerInput> = layers
                .iter()
                .enumerate()
                .map(|(number, islands)| LayerInput {
                    walls: vec![(islands, 0.4)],
                    regions: &plate,
                    middle: middle_of(number),
                    height: 0.2,
                    nozzle_diameter: 0.4,
                    widest_nozzle: 0.4,
                })
                .collect();

            let part = SurfacePart { mesh: &self.mesh, transform: Transform::IDENTITY, is_cut_out: false };
            let surface = || ModelSurface::new(&[part], &Transform::IDENTITY, &|| false).unwrap();
            let surface = self.position.needs_surface().then(surface);
            let requests = self.requests.as_ref();
            let seams = Seams::new(&inputs, requests, self.position, surface.as_ref(), Scale::STANDARD, &|| false);

            (layers.clone(), seams.unwrap())
        }

        /// Where the wall of each layer begins, if the nozzle comes from `last`.
        fn starts_from(&self, last: [f64; 2]) -> Vec<[f64; 2]> {
            let (layers, seams) = self.seams();

            let start = |(number, mut islands): (usize, Vec<Vec<Loop>>)| {
                let wall = &mut islands[0][0];
                seams.open(number, wall, points(&[last.into()])[0]);
                let Point { x, y } = wall.lines[0].points[0];

                [x, y].map(|value| value as f64 / 1e6)
            };

            layers.into_iter().enumerate().map(start).collect()
        }

        fn starts(&self) -> Vec<[f64; 2]> {
            self.starts_from([0.0; 2])
        }
    }

    const NONE: Color = Color::NONE;

    /// Paint on the front only.
    fn front(color: Color) -> [Color; 6] {
        [NONE, NONE, color, NONE, NONE, NONE]
    }

    fn are_same(some: &[[f64; 2]], others: &[[f64; 2]], most: f64) -> bool {
        some.len() == others.len() && some.iter().zip(others).all(|(&one, &other)| is_near(one, other, most))
    }

    #[test]
    fn seams_by_chance_stay_where_they_are_wanted() {
        for origin in 0..3 {
            for has_gap in [false, true] {
                let mut wall = vec![(-5.0, 0.2), (10.0, 0.2), (25.0, 0.2), (25.0, 10.0), (-5.0, 10.0)];
                wall.rotate_left(origin);
                let mut print = Print::new(vec![wall; 100], SeamPosition::Random).with_paint(front(Color::WANTED));

                if has_gap {
                    print = print.with_shape(SeamKind::Blocked, [8.0, -2.0, -1.0], [12.0, 2.0, 21.0]);
                }

                let starts = print.starts();
                let is_allowed = |x: f64| (-1e-3..=20.001).contains(&x) && !(has_gap && x > 8.001 && x < 11.999);

                assert!(starts.iter().all(|&[x, y]| (y - 0.2).abs() < 1e-3 && is_allowed(x)), "{starts:?}");

                let (low, high) =
                    starts.iter().fold((f64::MAX, f64::MIN), |(low, high), [x, _]| (low.min(*x), high.max(*x)));

                assert!(high - low > 1.0);
            }
        }
    }

    #[test]
    fn no_seam_goes_where_it_may_not() {
        let wall = vec![(-5.0, 0.2), (-0.1, 0.2), (10.0, 0.2), (20.1, 0.2), (25.0, 0.2), (25.0, 10.0), (-5.0, 10.0)];

        for position in ALL {
            let starts = Print::new(vec![wall.clone(); 10], position).with_paint(front(Color::BLOCKED)).starts();
            let is_on_paint = |&[x, y]: &[f64; 2]| (0.0..=20.0).contains(&x) && (y - 0.2).abs() < 1e-3;

            assert!(!starts.iter().any(is_on_paint), "{position:?}: {starts:?}");
        }
    }

    #[test]
    fn aligned_seams_follow_the_middle_of_the_paint() {
        // A corner in front of the paint is elsewhere in each layer.
        let wall = |layer: usize| {
            vec![(-5.0, 0.2), (-0.05 - 0.04 * layer as f64, 0.2), (25.0, 0.2), (25.0, 10.0), (-5.0, 10.0)]
        };

        let print = Print::new((0..10).map(wall).collect(), SeamPosition::Aligned);
        let starts = print.with_paint(front(Color::WANTED)).starts();

        assert!(are_same(&starts, &[[10.0, 0.2]; 10], 1e-3), "{starts:?}");
    }

    #[test]
    fn paint_everywhere_is_as_good_as_none() {
        let corners = vec![(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)];

        let bevels = vec![
            (0.0, 1.0),
            (1.0, 0.0),
            (19.0, 0.0),
            (20.0, 1.0),
            (20.0, 19.0),
            (19.0, 20.0),
            (1.0, 20.0),
            (0.0, 19.0),
        ];

        for position in [SeamPosition::Back, SeamPosition::Aligned, SeamPosition::Random] {
            for wall in [&corners, &bevels] {
                let print = || Print::new(vec![wall.clone(); 10], position);

                assert!(are_same(&print().with_paint([Color::WANTED; 6]).starts(), &print().starts(), 1e-6));
            }
        }
    }

    #[test]
    fn shapes_that_say_exactly_where_count_most() {
        for position in [SeamPosition::Back, SeamPosition::Aligned, SeamPosition::Nearest] {
            for (kind, x) in [(SeamKind::Center, 5.0), (SeamKind::Left, 4.0), (SeamKind::Right, 6.0)] {
                for is_painted in [false, true] {
                    let mut print = Print::new(vec![square([0.2; 2], 19.6).to_vec(); 10], position);

                    if is_painted {
                        print = print.with_paint([Color::WANTED; 6]);
                    }

                    let starts = print.with_shape(kind, [4.0, -3.0, -1.0], [6.0, 3.0, 3.0]).starts();

                    assert!(are_same(&starts, &[[x, 0.2]; 10], 0.01), "{position:?} {kind:?}: {starts:?}");
                }
            }
        }
    }

    #[test]
    fn where_all_is_blocked_seams_are_as_if_nothing_was() {
        for position in ALL {
            let print = || Print::new(vec![square([0.2; 2], 19.6).to_vec(); 10], position);
            let blocked = print().with_shape(SeamKind::Blocked, [-5.0, -5.0, -1.0], [25.0, 25.0, 3.0]);

            assert!(are_same(&blocked.starts(), &print().starts(), 0.01), "{position:?}");
        }
    }

    #[test]
    fn seams_stay_in_the_corners_of_what_is_painted() {
        for position in [SeamPosition::Back, SeamPosition::Aligned] {
            let corners = square([0.0; 2], 20.0);
            let sides = [NONE, NONE, Color::WANTED, Color::WANTED, NONE, NONE];
            let starts = Print::new(vec![corners.to_vec(); 10], position).with_paint(sides).starts();
            let is_in_corner = |&start: &[f64; 2]| corners.iter().any(|&corner| is_near(start, corner.into(), 0.45));

            assert!(starts.iter().all(is_in_corner), "{position:?}: {starts:?}");
        }
    }

    #[test]
    fn the_nearest_seam_is_where_the_nozzle_comes_from() {
        let corners = square([0.2; 2], 19.6);
        let print = Print::new(vec![corners.to_vec(); 2], SeamPosition::Nearest);

        for corner in corners {
            let starts = print.starts_from(corner.into());

            assert!(are_same(&starts, &[corner.into(); 2], 0.01), "{starts:?}");
        }
    }

    #[test]
    fn aligned_seams_hide_in_a_dent() {
        // The front has a notch.
        let wall = vec![(0.2, 0.2), (8.0, 0.2), (10.0, 5.0), (12.0, 0.2), (19.8, 0.2), (19.8, 19.8), (0.2, 19.8)];

        for position in [SeamPosition::Aligned, SeamPosition::AlignedBack] {
            let starts = Print::new(vec![wall.clone(); 10], position).starts();

            assert!(are_same(&starts, &[[10.0, 5.0]; 10], 0.1), "{position:?}: {starts:?}");
        }
    }

    #[test]
    fn hidden_seams_need_to_know_the_model() {
        for position in ALL {
            let found = Seams::new(&[], None, position, None, Scale::STANDARD, &|| false);

            assert_eq!(found.err(), position.needs_surface().then_some(GcodeError::NoSurface));
        }
    }
}
