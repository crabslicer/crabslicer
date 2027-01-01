// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: ShortestPath.cpp (chain_extrusion_entities_impl, chain_points_with_postprocessing) and
// GCode/OrderingStrategies.cpp.

//! Shortens the way between things to print by trying what changes to their order would do.

use std::collections::{HashMap, VecDeque};

use crabslicer_geometry::{Point, Scale};

use crate::order::{best_order, order_by_distance, order_with_directions};

type Place = [f64; 2];

/// In millimetres. Saving less is not worth a change.
const LEAST_GAIN: f64 = 1e-4;

/// As [`order_with_directions`], and then shortened. What is printed in between counts for nothing.
pub fn order_with_least_travel(
    items: &[(Point, Point)],
    start: Point,
    is_reversible: impl Fn(usize) -> bool,
    scale: Scale,
) -> Vec<(usize, bool)> {
    /// So many items are put in the best order of all.
    const MOST_IN_BEST_ORDER: usize = 8;

    if items.len() > 1 && items.len() <= MOST_IN_BEST_ORDER {
        return best_order(items, Some(start), is_reversible);
    }

    let order = order_with_directions(items, start, &is_reversible);

    if items.len() < 2 {
        return order;
    }

    let row = Row {
        ends: &items.iter().flat_map(|&(first, last)| [place(first), place(last)]).collect::<Vec<_>>(),
        is_reversible: &(0..items.len()).map(is_reversible).collect::<Vec<_>>(),
        start: place(start),
        least_gain: scale.scaled(LEAST_GAIN),
    };

    let order = Search::new(&row, &order).run();
    // Small changes cannot turn one sweep into another, so try that one too.
    let other = row.closest_next();

    if row.travel(&other) < row.travel(&order) - row.least_gain { Search::new(&row, &other).run() } else { order }
}

/// A round trip along all places, which ends at the one closest to `end`. Gives their numbers.
pub fn order_round_trip(places: &[Point], end: Point, scale: Scale) -> Vec<usize> {
    /// So many places are put in the best order of all.
    const MOST_IN_BEST_ORDER: usize = 10;

    /// Each way of shortening makes room for the others.
    const ROUNDS: usize = 3;

    let mut trip;

    if places.len() <= MOST_IN_BEST_ORDER {
        trip = shortest_round_trip(places);

        if trip.len() > 2 {
            let to_end = |&item: &usize| places[item].distance_squared(end);
            let closest = (0..trip.len()).min_by(|&a, &b| to_end(&trip[a]).total_cmp(&to_end(&trip[b])));
            trip.rotate_left(closest.unwrap_or(0));

            let from_first = |item: usize| places[item].distance_squared(places[trip[0]]);

            if from_first(trip[trip.len() - 1]) < from_first(trip[1]) {
                trip[1..].reverse();
            }
        }
    } else {
        let items: Vec<_> = places.iter().map(|&place| (place, place)).collect();
        trip = order_by_distance(&items, Some(end)).into_iter().map(|(item, _)| item).collect();

        for _ in 0..ROUNDS {
            let has_turned = turn_parts(&mut trip, places);
            let has_moved = move_parts(&mut trip, places, scale.scaled(LEAST_GAIN));
            let has_untangled = remove_crossings(&mut trip, places);

            if !has_turned && !has_moved && !has_untangled {
                break;
            }
        }
    }

    trip.reverse();

    trip
}

fn place(point: Point) -> Place {
    [point.x as f64, point.y as f64]
}

fn distance(a: Place, b: Place) -> f64 {
    distance_squared(a, b).sqrt()
}

fn distance_squared(a: Place, b: Place) -> f64 {
    let [x, y] = [a[0] - b[0], a[1] - b[1]];

    x * x + y * y
}

/// Places in square cells of about two each, to find those close to another.
struct Grid<'a> {
    places: &'a [Place],
    min: Place,
    cell: f64,
    size: [i64; 2],

    /// The places of each cell, row after row.
    cells: Vec<Vec<usize>>,
}

impl<'a> Grid<'a> {
    fn new(places: &'a [Place]) -> Self {
        let (mut min, mut max) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);

        for place in places {
            for axis in 0..2 {
                min[axis] = min[axis].min(place[axis]);
                max[axis] = max[axis].max(place[axis]);
            }
        }

        let [width, depth] = [max[0] - min[0], max[1] - min[1]];
        let count = places.len().max(1) as f64;
        let cell = (2.0 * width * depth / count).sqrt().max(width.max(depth) / count);
        let cell = if cell > 0.0 { cell } else { 1.0 };
        let size = [width, depth].map(|length| (length / cell) as i64 + 1);

        let mut grid = Self { places, min, cell, size, cells: vec![Vec::new(); (size[0] * size[1]) as usize] };

        for (index, &place) in places.iter().enumerate() {
            let [x, y] = grid.cell_of(place);
            grid.cells[(y * size[0] + x) as usize].push(index);
        }

        grid
    }

    /// The closest one, for a place outside.
    fn cell_of(&self, place: Place) -> [i64; 2] {
        [0, 1].map(|axis| {
            let cell = ((place[axis] - self.min[axis]) / self.cell).floor();

            cell.clamp(0.0, (self.size[axis] - 1) as f64) as i64
        })
    }

    /// Up to `count` of the closest wanted places, the closest first. Of those as close, the one with the lower number.
    fn closest(&self, place: Place, count: usize, is_wanted: impl Fn(usize) -> bool) -> Vec<usize> {
        let mut found: Vec<(f64, usize)> = Vec::with_capacity(count + 1);
        let [x, y] = self.cell_of(place);

        for ring in 0..=self.size[0].max(self.size[1]) {
            let mut visit = |x: i64, y: i64| {
                if (0..self.size[0]).contains(&x) && (0..self.size[1]).contains(&y) {
                    let cell = &self.cells[(y * self.size[0] + x) as usize];
                    self.add_closest(cell, place, count, &is_wanted, &mut found);
                }
            };

            if ring == 0 {
                visit(x, y);
            } else {
                for offset in -ring..=ring {
                    visit(x + offset, y - ring);
                    visit(x + offset, y + ring);

                    if offset.abs() != ring {
                        visit(x - ring, y + offset);
                        visit(x + ring, y + offset);
                    }
                }
            }

            // Whatever is outside this ring is at least this far away.
            let reach = ring as f64 * self.cell;

            if found.len() == count && found[count - 1].0 <= reach * reach {
                break;
            }
        }

        found.into_iter().map(|(_, index)| index).collect()
    }

    fn add_closest(
        &self,
        cell: &[usize],
        place: Place,
        count: usize,
        is_wanted: impl Fn(usize) -> bool,
        found: &mut Vec<(f64, usize)>,
    ) {
        for &index in cell.iter().filter(|&&index| is_wanted(index)) {
            let new = (distance_squared(self.places[index], place), index);

            if found.len() < count || new < found[count - 1] {
                found.insert(found.partition_point(|old| *old < new), new);
                found.truncate(count);
            }
        }
    }
}

/// Items in a row. Item `n` has the ends `2n` and `2n + 1`.
struct Row<'a> {
    ends: &'a [Place],
    is_reversible: &'a [bool],
    start: Place,
    least_gain: f64,
}

impl Row<'_> {
    /// Always goes on to the closest end.
    fn closest_next(&self) -> Vec<(usize, bool)> {
        let grid = Grid::new(self.ends);
        let mut is_taken = vec![false; self.is_reversible.len()];
        let mut here = self.start;

        std::iter::from_fn(|| {
            let is_entry = |end: usize| {
                let item = end / 2;

                !is_taken[item] && (end.is_multiple_of(2) || self.is_reversible[item])
            };

            let end = *grid.closest(here, 1, is_entry).first()?;
            is_taken[end / 2] = true;
            here = self.ends[end ^ 1];

            Some((end / 2, end % 2 == 1))
        })
        .collect()
    }

    fn travel(&self, order: &[(usize, bool)]) -> f64 {
        let mut here = self.start;

        let lengths = order.iter().map(|&(item, is_reversed)| {
            let entry = 2 * item + usize::from(is_reversed);
            let from = std::mem::replace(&mut here, self.ends[entry ^ 1]);

            distance(self.ends[entry], from)
        });

        lengths.fold(0.0, |sum, length| sum + length)
    }
}

/// Stands for no item, before the first.
const FRONT: usize = usize::MAX;

/// Changes an order as long as that makes it shorter: turns parts of it round, and moves short ones elsewhere. Only
/// ends that are close to each other are joined, and after a change only what is next to it is looked at again, which
/// keeps this fast.
struct Search<'a> {
    row: &'a Row<'a>,
    order: Vec<usize>,

    /// Where in the order each item is.
    position: Vec<usize>,

    /// For each item, 1 if it is printed from its last point to its first.
    turned: Vec<usize>,

    /// How many items before each position may not be turned.
    fixed_before: Vec<usize>,

    /// The ends closest to each end, and to the start.
    close: Vec<Vec<usize>>,
    close_to_start: Vec<usize>,

    /// The items to look at.
    queue: VecDeque<usize>,
    is_queued: Vec<bool>,
}

impl<'a> Search<'a> {
    fn new(row: &'a Row<'a>, order: &[(usize, bool)]) -> Self {
        /// Fewer would miss much.
        const CLOSE: usize = 32;

        let count = order.len();
        let grid = Grid::new(row.ends);
        let closest = |(end, &place)| grid.closest(place, CLOSE, |other| other / 2 != end / 2);

        let mut search = Self {
            row,
            order: order.iter().map(|&(item, _)| item).collect(),
            position: vec![0; count],
            turned: vec![0; count],
            fixed_before: vec![0; count + 1],
            close: row.ends.iter().enumerate().map(closest).collect(),
            close_to_start: grid.closest(row.start, CLOSE, |_| true),
            queue: VecDeque::with_capacity(count),
            is_queued: vec![false; count],
        };

        for &(item, is_reversed) in order {
            search.turned[item] = is_reversed.into();
        }

        search.update(0, count - 1);

        search
    }

    fn run(mut self) -> Vec<(usize, bool)> {
        let count = self.order.len();
        let mut changes = 0;
        // A change can make room for what is far from it, so everything is looked at again until nothing changes.
        let mut has_changed = true;

        while changes < 50 * count {
            if self.queue.is_empty() {
                if !std::mem::take(&mut has_changed) {
                    break;
                }

                (0..count).for_each(|at| self.look_again(at));
            }

            let Some(item) = self.queue.pop_front() else {
                break;
            };

            self.is_queued[item] = false;

            if self.improve_at(self.position[item]) {
                changes += 1;
                has_changed = true;
                self.look_again(self.position[item]);
            }
        }

        self.order.iter().map(|&item| (item, self.turned[item] == 1)).collect()
    }

    fn look_again(&mut self, at: usize) {
        if let Some(&item) = self.order.get(at)
            && !std::mem::replace(&mut self.is_queued[item], true)
        {
            self.queue.push_back(item);
        }
    }

    /// After a change from one position to another.
    fn update(&mut self, from: usize, to: usize) {
        for at in from..=to {
            let item = self.order[at];
            self.position[item] = at;
            self.fixed_before[at + 1] = self.fixed_before[at] + usize::from(!self.row.is_reversible[item]);
        }
    }

    fn entry(&self, at: usize) -> usize {
        2 * self.order[at] + self.turned[self.order[at]]
    }

    fn exit(&self, at: usize) -> usize {
        self.entry(at) ^ 1
    }

    fn is_exit(&self, end: usize) -> bool {
        end % 2 != self.turned[end / 2]
    }

    fn place(&self, end: usize) -> Place {
        self.row.ends[end]
    }

    fn may_turn(&self, from: usize, to: usize) -> bool {
        self.fixed_before[to + 1] == self.fixed_before[from]
    }

    /// Where the head comes from.
    fn before(&self, at: usize) -> Place {
        if at > 0 { self.place(self.exit(at - 1)) } else { self.row.start }
    }

    /// Where it goes next, if anywhere.
    fn after(&self, at: usize) -> Option<Place> {
        (at + 1 < self.order.len()).then(|| self.place(self.entry(at + 1)))
    }

    /// Turns all from one position to another round, if that is shorter.
    fn turn(&mut self, from: usize, to: usize) -> bool {
        if !self.may_turn(from, to) {
            return false;
        }

        let (before, after) = (self.before(from), self.after(to));
        let (entry, exit) = (self.place(self.entry(from)), self.place(self.exit(to)));
        let new = distance(before, exit) + distance_to(entry, after);

        if new > distance(before, entry) + distance_to(exit, after) - self.row.least_gain {
            return false;
        }

        self.reverse(from, to);
        self.update(from, to);

        for at in [from.wrapping_sub(1), from, to, to + 1] {
            self.look_again(at);
        }

        true
    }

    fn reverse(&mut self, from: usize, to: usize) {
        self.order[from..=to].reverse();

        for at in from..=to {
            self.turned[self.order[at]] ^= 1;
        }
    }

    /// How much shorter it is without these.
    fn gain_without(&self, from: usize, to: usize) -> f64 {
        let (before, after) = (self.before(from), self.after(to));

        distance(before, self.place(self.entry(from))) + distance_to(self.place(self.exit(to)), after)
            - distance_to(before, after)
    }

    /// Moves all from one position to another to after `target`, either way round, if that is shorter.
    fn move_after(&mut self, from: usize, to: usize, target: usize) -> bool {
        let next = target.wrapping_add(1);

        if next == from || (from..=to).contains(&target) {
            return false;
        }

        let before = if target == FRONT { self.row.start } else { self.place(self.exit(target)) };
        let after = (next < self.order.len()).then(|| self.place(self.entry(next)));
        let (entry, exit) = (self.place(self.entry(from)), self.place(self.exit(to)));
        let gain = self.gain_without(from, to);
        let now = distance_to(before, after);
        let cost = distance(before, entry) + distance_to(exit, after) - now;

        let cost_turned =
            if self.may_turn(from, to) { distance(before, exit) + distance_to(entry, after) - now } else { f64::MAX };

        if cost.min(cost_turned) > gain - self.row.least_gain {
            return false;
        }

        let count = to - from + 1;
        let is_forward = target != FRONT && target > to;
        let first = if is_forward { target + 1 - count } else { next };

        if is_forward {
            self.order[from..=target].rotate_left(count);
        } else {
            self.order[first..=to].rotate_right(count);
        }

        if cost_turned < cost {
            self.reverse(first, first + count - 1);
        }

        if is_forward {
            self.update(from, target);
        } else {
            self.update(first, to);
        }

        let old = if is_forward { from.wrapping_sub(1) } else { to };

        for at in [first.wrapping_sub(1), first, first + count - 1, first + count, old, old.wrapping_add(1)] {
            self.look_again(at);
        }

        true
    }

    /// The ends next to a place, up to some distance.
    fn closer(&self, close: &[usize], place: Place, limit: f64) -> Vec<usize> {
        close.iter().copied().take_while(|&end| distance(self.place(end), place) < limit).collect()
    }

    /// Makes the first change found that is shorter.
    fn improve_at(&mut self, at: usize) -> bool {
        // Instead of coming here from the last one.
        let (before, entry) = (self.before(at), self.entry(at));
        let length = distance(before, self.place(entry));
        let close = if at > 0 { &self.close[self.exit(at - 1)] } else { &self.close_to_start };

        for end in self.closer(close, before, length) {
            let other = self.position[end / 2];

            if self.is_exit(end) && other >= at && self.turn(at, other) {
                return true;
            }
        }

        if at > 0 {
            for end in self.closer(&self.close[entry], self.place(entry), length) {
                let other = self.position[end / 2];

                if !self.is_exit(end) && other < at && self.turn(other, at - 1) {
                    return true;
                }
            }
        }

        // Instead of going on to the next one.
        if at + 1 < self.order.len() {
            let (exit, next) = (self.exit(at), self.entry(at + 1));
            let length = distance(self.place(exit), self.place(next));

            for end in self.closer(&self.close[exit], self.place(exit), length) {
                let other = self.position[end / 2];

                if self.is_exit(end) && other > at && self.turn(at + 1, other) {
                    return true;
                }
            }

            for end in self.closer(&self.close[next], self.place(next), length) {
                let other = self.position[end / 2];

                if !self.is_exit(end) && other <= at && self.turn(other, at) {
                    return true;
                }
            }
        }

        at == 0 && self.improve_start() || self.move_from(at)
    }

    /// Moves what has an end close to the start to the front, however much it is.
    fn improve_start(&mut self) -> bool {
        for end in self.close_to_start.clone() {
            let at = self.position[end / 2];

            if at == 0 {
                continue;
            }

            let has_moved = if self.is_exit(end) {
                (1..=at).any(|from| self.move_after(from, at, FRONT))
            } else {
                (at..self.order.len()).any(|to| self.move_after(at, to, FRONT))
            };

            if has_moved {
                return true;
            }
        }

        false
    }

    /// Moves up to three from here on to where they are closer to others.
    fn move_from(&mut self, at: usize) -> bool {
        const MOST: usize = 3;

        for to in at..self.order.len().min(at + MOST) {
            if self.move_after(at, to, FRONT) {
                return true;
            }

            let gain = self.gain_without(at, to);

            for end in [self.entry(at), self.exit(to)] {
                for other in self.closer(&self.close[end], self.place(end), gain) {
                    let position = self.position[other / 2];

                    if (at..=to).contains(&position) {
                        continue;
                    }

                    let target = if self.is_exit(other) {
                        position
                    } else if position == to + 1 {
                        at.wrapping_sub(1)
                    } else {
                        position.wrapping_sub(1)
                    };

                    if self.move_after(at, to, target) {
                        return true;
                    }
                }
            }
        }

        false
    }
}

/// Nowhere is no distance at all.
fn distance_to(place: Place, other: Option<Place>) -> f64 {
    other.map_or(0.0, |other| distance(place, other))
}

/// The shortest round trip of all, which starts at the first place.
fn shortest_round_trip(places: &[Point]) -> Vec<usize> {
    if places.len() <= 3 {
        return (0..places.len()).collect();
    }

    // All but the first place. A trip is known by the set of its places and its last one.
    let count = places.len() - 1;
    let between = |a: usize, b: usize| places[a].distance_squared(places[b]).sqrt();
    let mut length = vec![f64::MAX; (1 << count) * count];
    let mut before = vec![0; length.len()];

    for last in 0..count {
        length[(1 << last) * count + last] = between(0, last + 1);
    }

    for set in 1..1 << count {
        for last in 0..count {
            let trip = set * count + last;

            if length[trip] == f64::MAX {
                continue;
            }

            for next in (0..count).filter(|next| set >> next & 1 == 0) {
                let longer = (set | 1 << next) * count + next;
                let new = length[trip] + between(last + 1, next + 1);

                if new < length[longer] {
                    length[longer] = new;
                    before[longer] = trip;
                }
            }
        }
    }

    let all = ((1 << count) - 1) * count;
    let whole = |last: usize| length[all + last] + between(last + 1, 0);
    let last = (1..count).fold(0, |best, last| if whole(last) < whole(best) { last } else { best });

    let mut order: Vec<_> = std::iter::successors(Some(all + last), |&trip| Some(before[trip]))
        .take(count)
        .map(|trip| trip % count + 1)
        .collect();

    order.push(0);
    order.reverse();

    order
}

/// Turns the part of a round trip round that saves the most, again and again.
fn turn_parts(trip: &mut [usize], places: &[Point]) -> bool {
    /// More would take too long.
    const MOST: usize = 10;

    let count = trip.len();
    let mut has_changed = false;

    for _ in 0..MOST {
        let here: Vec<Place> = trip.iter().map(|&item| place(places[item])).collect();
        let next = |index: usize| here[(index + 1) % count];
        let squared: Vec<f64> = (0..count).map(|index| distance_squared(here[index], next(index))).collect();
        let length: Vec<f64> = squared.iter().map(|length| length.sqrt()).collect();
        let mut best = (0.0, None);

        for from in 0..count {
            for to in from + 2..count {
                // That would turn all of it round.
                if from == 0 && to + 1 == count {
                    continue;
                }

                let new = [distance_squared(here[to], here[from]), distance_squared(next(to), next(from))];

                if new[0] >= squared[from] && new[1] >= squared[to] {
                    continue;
                }

                let gain = length[from] + length[to] - new[0].sqrt() - new[1].sqrt();

                if gain > best.0 {
                    best = (gain, Some((from, to)));
                }
            }
        }

        let Some((from, to)) = best.1 else {
            break;
        };

        trip[from + 1..=to].reverse();
        has_changed = true;
    }

    has_changed
}

/// Moves up to three places of a round trip next to one they are close to, while that saves something.
fn move_parts(trip: &mut Vec<usize>, places: &[Point], least_gain: f64) -> bool {
    const MOST: usize = 3;
    const CLOSE: usize = 8;

    let count = trip.len();
    let places: Vec<Place> = places.iter().copied().map(place).collect();
    let grid = Grid::new(&places);
    let mut position = vec![0; count];

    let update = |trip: &[usize], position: &mut [usize]| {
        trip.iter().enumerate().for_each(|(at, &item)| position[item] = at);
    };

    update(trip, &mut position);

    let mut has_changed = false;
    let mut is_shorter = true;

    while std::mem::take(&mut is_shorter) {
        for length in 1..=MOST {
            for from in 1..=count - length {
                let to = from + length - 1;

                let between =
                    |trip: &[usize], a: usize, b: usize| distance(places[trip[a % count]], places[trip[b % count]]);

                let gain = between(trip, from - 1, from) + between(trip, to, to + 1) - between(trip, from - 1, to + 1);

                if gain <= least_gain {
                    continue;
                }

                let ends = [trip[from], trip[to]];
                let close = ends.iter().flat_map(|&end| grid.closest(places[end], CLOSE, |other| other != end));
                // Before or after each of them.
                let mut targets = close.flat_map(|item| [(position[item] + count - 1) % count, position[item]]);

                let found = targets.find_map(|target| {
                    if target + 1 >= from && target <= to {
                        return None;
                    }

                    let now = between(trip, target, target + 1);
                    let cost = between(trip, target, from) + between(trip, to, target + 1) - now;
                    let cost_turned = between(trip, target, to) + between(trip, from, target + 1) - now;

                    (cost.min(cost_turned) <= gain - least_gain).then_some((target, cost_turned < cost))
                });

                let Some((target, is_turned)) = found else {
                    continue;
                };

                let mut part: Vec<_> = trip.drain(from..=to).collect();

                if is_turned {
                    part.reverse();
                }

                let first = if target < from { target + 1 } else { target + 1 - length };
                trip.splice(first..first, part);
                update(trip, &mut position);
                is_shorter = true;
                has_changed = true;
            }
        }
    }

    has_changed
}

/// Turns the part between two lines of a round trip that cross round, again and again.
fn remove_crossings(trip: &mut [usize], places: &[Point]) -> bool {
    let count = trip.len();
    let most = count * count;
    // Lines that only touch may go on touching. Once an order comes back, the same changes follow, so skip those.
    let mut seen = HashMap::from([(trip.to_vec(), 0)]);
    let mut has_changed = false;
    let mut changes = 0;

    while changes < most && remove_first_crossing(trip, places) {
        has_changed = true;
        changes += 1;

        if let Some(before) = seen.insert(trip.to_vec(), changes) {
            for _ in 0..(most - changes) % (changes - before) {
                remove_first_crossing(trip, places);
            }

            break;
        }
    }

    has_changed
}

fn remove_first_crossing(trip: &mut [usize], places: &[Point]) -> bool {
    let count = trip.len();
    let line = |index: usize| (places[trip[index]], places[trip[(index + 1) % count]]);

    let crossing = (0..count).find_map(|from| {
        // The last line and the first share a place.
        let mut others = from + 2..count - usize::from(from == 0);

        others.find(|&to| do_cross(line(from), line(to))).map(|to| (from, to))
    });

    let Some((from, to)) = crossing else {
        return false;
    };

    trip[from + 1..=to].reverse();

    true
}

/// Whether two straight lines have a point in common. As in OrcaSlicer, lines that only meet at an end of both do not.
fn do_cross((a, b): (Point, Point), (c, d): (Point, Point)) -> bool {
    let is_apart = |a: i64, b: i64, c: i64, d: i64| a.max(b) < c.min(d) || c.max(d) < a.min(b);

    if is_apart(a.x, b.x, c.x, d.x) || is_apart(a.y, b.y, c.y, d.y) {
        return false;
    }

    // On which side of a line a place is.
    let side = |from: Point, to: Point, place: Point| {
        let side = i128::from(to.x - from.x) * i128::from(place.y - from.y)
            - i128::from(to.y - from.y) * i128::from(place.x - from.x);

        side.signum()
    };

    let (of_second, of_first) = ([side(a, b, c), side(a, b, d)], [side(c, d, a), side(c, d, b)]);

    match [of_second, of_first].map(|[from, to]| from * to) {
        // Where all are on one line, they overlap, as what they span does.
        [0, 0] => of_second == [0, 0],
        products => products.iter().all(|&product| product <= 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points(places: &[(i64, i64)]) -> Vec<Point> {
        places.iter().map(|&(x, y)| Point::new(x * 1_000_000, y * 1_000_000)).collect()
    }

    #[test]
    fn lines_that_only_share_an_end_do_not_cross() {
        let cross = |places: [(i64, i64); 4]| {
            let [a, b, c, d] = places.map(|(x, y)| Point::new(x, y));

            do_cross((a, b), (c, d))
        };

        assert!(cross([(0, 0), (4, 4), (0, 4), (4, 0)]));
        // An end of one in the middle of the other.
        assert!(cross([(0, 0), (4, 0), (2, 0), (2, 3)]));
        assert!(cross([(0, 0), (4, 0), (4, 0), (7, 0)]));
        assert!(!cross([(0, 0), (4, 0), (4, 0), (4, 3)]));
        // A line without length, on the other and beside it.
        assert!(cross([(0, 0), (4, 4), (2, 2), (2, 2)]));
        assert!(!cross([(0, 0), (4, 4), (2, 1), (2, 1)]));
    }

    /// The same numbers each time, but without a pattern.
    fn scattered(count: usize) -> Vec<Point> {
        let mut seed = 7_u64;

        let mut next = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);

            (seed >> 33) as i64 % 200
        };

        points(&(0..count).map(|_| (next(), next())).collect::<Vec<_>>())
    }

    fn travel(items: &[(Point, Point)], order: &[(usize, bool)], start: Point) -> f64 {
        let row = Row {
            ends: &items.iter().flat_map(|&(first, last)| [place(first), place(last)]).collect::<Vec<_>>(),
            is_reversible: &[],
            start: place(start),
            least_gain: 0.0,
        };

        row.travel(order)
    }

    #[test]
    fn travels_less_than_without_a_search() {
        for count in [0, 1, 2, 5, 9, 40, 200] {
            let ends = scattered(2 * count);
            let items: Vec<_> = ends.chunks(2).map(|pair| (pair[0], pair[1])).collect();
            let start = Point::new(0, 0);

            for is_reversible in [|_: usize| true, |item: usize| item.is_multiple_of(3)] {
                let first = order_with_directions(&items, start, is_reversible);
                let order = order_with_least_travel(&items, start, is_reversible, Scale::STANDARD);

                let mut numbers: Vec<_> = order.iter().map(|item| item.0).collect();
                numbers.sort_unstable();

                assert_eq!(numbers, (0..count).collect::<Vec<_>>());
                assert!(order.iter().all(|&(item, is_reversed)| !is_reversed || is_reversible(item)));
                assert!(travel(&items, &order, start) <= travel(&items, &first, start));
            }
        }
    }

    /// Lines at random, of up to about `length` millimetres. From OrcaSlicer's test_shortest_path.cpp, as all below that
    /// use them.
    fn lines(seed: u64, count: usize) -> Vec<(Point, Point)> {
        let ends = scattered(2 * (count + 1) * seed as usize);
        ends[ends.len() - 2 * count..].chunks(2).map(|pair| (pair[0], pair[1])).collect()
    }

    /// The way from one line to the nearest next.
    fn nearest_travel(items: &[(Point, Point)], is_reversible: bool, start: Point) -> f64 {
        let mut left: Vec<usize> = (0..items.len()).collect();
        let (mut length, mut last) = (0.0, place(start));

        while !left.is_empty() {
            let ways = left.iter().enumerate().flat_map(|(index, &item)| {
                let (first, end) = (place(items[item].0), place(items[item].1));
                let back = is_reversible.then_some((distance(end, last), index, first));

                [Some((distance(first, last), index, end)), back].into_iter().flatten()
            });

            let (step, index, end) = ways.min_by(|a, b| a.0.total_cmp(&b.0)).expect("some are left");
            left.remove(index);
            length += step;
            last = end;
        }

        length
    }

    /// Over every order and direction.
    fn shortest_travel(items: &[(Point, Point)], is_reversible: bool, start: Point) -> f64 {
        fn go_on(items: &[(Place, Place)], left: u32, last: Place, is_reversible: bool) -> f64 {
            if left == 0 {
                return 0.0;
            }

            let each = (0..items.len()).filter(|item| left >> item & 1 == 1).map(|item| {
                let (first, end) = items[item];
                let rest = |last| go_on(items, left & !(1 << item), last, is_reversible);
                let ahead = distance(first, last) + rest(end);

                if is_reversible { ahead.min(distance(end, last) + rest(first)) } else { ahead }
            });

            each.fold(f64::MAX, f64::min)
        }

        let items: Vec<_> = items.iter().map(|&(first, end)| (place(first), place(end))).collect();

        go_on(&items, (1 << items.len()) - 1, place(start), is_reversible)
    }

    #[test]
    fn many_lines_take_less_travel_than_going_to_the_nearest() {
        let start = Point::new(-10_000_000, -10_000_000);

        for count in [2, 3, 10, 60, 300] {
            for is_reversible in [true, false] {
                let (mut before, mut after) = (0.0, 0.0);

                for seed in 1..=10 {
                    let items = lines(seed, count);
                    let first = order_with_directions(&items, start, |_| is_reversible);
                    let order = order_with_least_travel(&items, start, |_| is_reversible, Scale::STANDARD);
                    let [first, order] = [first, order].map(|order| travel(&items, &order, start));

                    assert!(order <= first + 100.0, "{count} {seed}");
                    assert!(order <= nearest_travel(&items, is_reversible, start) + 100.0, "{count} {seed}");

                    before += first;
                    after += order;
                }

                assert!(count < 10 || after < 0.95 * before, "{count}: {after} of {before}");
            }
        }
    }

    #[test]
    fn a_few_lines_take_the_least_travel_there_is() {
        let start = Point::new(-10_000_000, -10_000_000);

        for count in 2..=6 {
            for is_reversible in [true, false] {
                for seed in 1..=10 {
                    let items = lines(seed, count);
                    let least = shortest_travel(&items, is_reversible, start);
                    let order = order_with_least_travel(&items, start, |_| is_reversible, Scale::STANDARD);

                    assert!(travel(&items, &order, start) <= least + 100.0, "{count} {seed}");

                    // Without the search, up to four.
                    let first = order_with_directions(&items, start, |_| is_reversible);

                    assert!(count > 4 || travel(&items, &first, start) <= least + 100.0, "{count} {seed}");
                }
            }
        }
    }

    #[test]
    fn the_nearest_line_need_not_be_the_first() {
        let line = |a: (i64, i64), b: (i64, i64)| {
            let [a, b] = [a, b].map(|(x, y)| Point::new(x * 100_000, y * 100_000));

            (a, b)
        };

        // It leads away from the others.
        let items = [line((-9, 0), (-100, 0)), line((10, 0), (20, 0)), line((30, 10), (40, 10))];
        let start = Point::new(0, 0);
        let least = shortest_travel(&items, true, start);

        for order in [
            order_with_directions(&items, start, |_| true),
            order_with_least_travel(&items, start, |_| true, Scale::STANDARD),
        ] {
            assert_eq!(order.last().map(|item| item.0), Some(0));
            assert!((travel(&items, &order, start) - least).abs() < 100.0);
        }
    }

    #[test]
    fn a_round_trip_ends_where_it_should() {
        let ring = [(0, 0), (30, 30), (30, 0), (0, 30), (15, 40)];
        let trip = order_round_trip(&points(&ring), Point::new(-1, -1), Scale::STANDARD);

        assert_eq!(trip, [2, 1, 4, 3, 0]);
        assert_eq!(order_round_trip(&[], Point::new(0, 0), Scale::STANDARD), [0; 0]);
        assert_eq!(order_round_trip(&points(&[(5, 5)]), Point::new(0, 0), Scale::STANDARD), [0]);
    }

    #[test]
    fn a_long_round_trip_does_not_cross_itself() {
        let places = scattered(60);
        let trip = order_round_trip(&places, Point::new(0, 0), Scale::STANDARD);
        let line = |index: usize| (places[trip[index]], places[trip[(index + 1) % trip.len()]]);

        for from in 0..trip.len() {
            for to in from + 2..trip.len() - usize::from(from == 0) {
                assert!(!do_cross(line(from), line(to)), "{from} and {to}");
            }
        }
    }

    #[test]
    fn places_in_a_grid_come_to_an_end() {
        let places = points(&(0..100).map(|index| (index % 10 * 10, index / 10 * 10)).collect::<Vec<_>>());
        let mut trip = order_round_trip(&places, Point::new(0, 0), Scale::STANDARD);
        trip.sort_unstable();

        assert_eq!(trip, (0..100).collect::<Vec<_>>());
    }
}
