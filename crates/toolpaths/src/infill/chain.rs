// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: ShortestPath.cpp (chain_polylines).

//! The order of lines that are not joined. Unlike [`crate::order_by_distance`], this may turn round a whole row of
//! lines, and afterwards looks for parts of the row that are better put elsewhere.

use crabslicer_geometry::{Point, PointTree, Scale};

use super::lines::Path;
use crate::order::Queue;
use crate::solid::EPSILON;

pub(super) fn order_paths(mut paths: Vec<Path>, scale: Scale) -> Vec<Path> {
    paths.retain(|path| !path.is_empty());

    if paths.len() < 2 {
        return paths;
    }

    let order = Rows::new(&paths, scale.scaled(EPSILON)).join(paths.len());
    let mut take = |index: usize| std::mem::take(&mut paths[index]);

    let mut paths: Vec<Path> = order
        .into_iter()
        .map(|(index, is_reversed)| {
            let mut path = take(index);

            if is_reversed {
                path.reverse();
            }

            path
        })
        .collect();

    let ends = |path: &Path| [path[0], path[path.len() - 1]].map(place);
    let steps = improve(paths.iter().map(ends).enumerate().map(|(index, ends)| Step { index, ends }).collect());

    steps
        .into_iter()
        .map(|step| {
            let mut path = std::mem::take(&mut paths[step.index]);

            if step.ends[1] == place(path[0]) {
                path.reverse();
            }

            path
        })
        .collect()
}

fn place(point: Point) -> [f64; 2] {
    [point.x as f64, point.y as f64]
}

fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (a[0] - b[0], a[1] - b[1]);

    (dx * dx + dy * dy).sqrt()
}

/// How far the printer moves between the lines of a row as it is, and with every line turned round.
#[derive(Clone, Copy, Default)]
struct Cost([f64; 2]);

impl Cost {
    fn minus(self, other: Self) -> Self {
        Self([self.0[0] - other.0[0], self.0[1] - other.0[1]])
    }
}

#[derive(Clone, Copy, Default)]
struct Row {
    cost: Cost,
    ends: [usize; 2],

    /// The row it has become part of, or itself.
    joined_to: usize,
}

/// Path `n` has the ends `2n` and `2n + 1`.
struct Rows {
    places: Vec<[f64; 2]>,
    tree: PointTree<f64, 2>,
    queue: Queue,
    nothing: f64,

    /// The closest end to each that it could be joined to.
    candidate: Vec<Option<usize>>,

    /// How much longer the row gets by that.
    distance: Vec<f64>,

    /// The end each is joined to.
    next: Vec<Option<usize>>,

    /// The row each end is inside of. Zero is none, or that the end is that of the row.
    row_of: Vec<usize>,
    rows: Vec<Row>,
}

impl Rows {
    fn new(paths: &[Path], nothing: f64) -> Self {
        let places: Vec<_> = paths.iter().flat_map(|path| [path[0], path[path.len() - 1]]).map(place).collect();
        let count = places.len();
        let tree = PointTree::new(&places);

        let mut rows = Self {
            tree,
            queue: Queue::new(count),
            nothing,
            candidate: vec![None; count],
            distance: vec![f64::MAX; count],
            next: vec![None; count],
            row_of: vec![0; count],
            rows: vec![Row::default()],
            places,
        };

        for end in 0..count {
            rows.candidate[end] = rows.tree.closest(rows.places[end], |other| other ^ end > 1);
            rows.distance[end] = rows.candidate[end].map_or(f64::MAX, |other| rows.between(end, other));
        }

        for end in 0..count {
            rows.queue.push(end, &rows.distance);
        }

        rows
    }

    fn between(&self, a: usize, b: usize) -> f64 {
        distance(self.places[a], self.places[b])
    }

    fn row(&self, mut row: usize) -> usize {
        while self.rows[row].joined_to != row {
            row = self.rows[row].joined_to;
        }

        row
    }

    /// How much longer a row is with its lines turned round.
    fn cost_of_turning(&self, row: usize) -> f64 {
        let [cost, turned] = self.rows[self.row(row)].cost.0;

        turned - cost
    }

    fn join(mut self, count: usize) -> Vec<(usize, bool)> {
        let mut left = count - 1;

        // Links that have become impossible are looked at again, so there are more rounds than links.
        for _ in 0..16 * count {
            let Some((a, b)) = self.queue.first().and_then(|a| self.candidate[a].map(|b| (a, b))) else {
                break;
            };

            let Some([row_a, row_b]) = self.rows_to_join(a, b) else {
                self.look_again(a);
                continue;
            };

            let is_turned = [a, b].map(|end| self.row_of[end] > 0);
            let ends = self.join_rows([a, b], [row_a, row_b], is_turned);
            left -= 1;

            if left == 0 {
                break;
            }

            self.look_again(ends[0] ^ 1);
            self.look_again(ends[1] ^ 1);

            for (end, _) in ends.into_iter().zip(is_turned).filter(|&(_, is_turned)| is_turned) {
                self.look_again(end);
            }
        }

        let mut first = None;

        while let Some(end) = self.queue.first().filter(|_| first.is_none()) {
            self.queue.remove(end, &self.distance);
            first = Some(end).filter(|&end| self.next[end].is_none());
        }

        std::iter::successors(first, |&end| self.next[end ^ 1]).map(|end| (end / 2, end % 2 == 1)).take(count).collect()
    }

    /// The rows the ends are in, or `None` when they cannot be joined, or no longer at that price.
    fn rows_to_join(&self, a: usize, b: usize) -> Option<[usize; 2]> {
        let is_taken = self.row_of[b] > 0 && self.row_of[b ^ 1] > 0;
        let row = |end: usize| self.row(if self.row_of[end] > 0 { self.row_of[end] } else { self.row_of[end ^ 1] });
        let rows = [row(a), row(b)];

        if is_taken || (rows[0] == rows[1] && rows[0] != 0) {
            return None;
        }

        let mut distance = self.between(a, b);

        for (end, row) in [a, b].into_iter().zip(rows) {
            if self.row_of[end] > 0 {
                distance += self.cost_of_turning(row);
            }
        }

        ((distance - self.distance[a]).abs() <= self.nothing).then_some(rows)
    }

    /// Gives the ends of the joined row.
    fn join_rows(&mut self, ends: [usize; 2], rows: [usize; 2], is_turned: [bool; 2]) -> [usize; 2] {
        for end in ends {
            self.queue.remove(end, &self.distance);
        }

        for (row, _) in rows.into_iter().zip(is_turned).filter(|&(_, is_turned)| is_turned) {
            self.turn(row);
        }

        let row = match rows {
            [0, 0] => {
                self.rows.push(Row::default());

                self.rows.len() - 1
            }
            [0, row] | [row, 0] => row,
            [a, b] => a.min(b),
        };

        let [a, b] = ends;
        let costs = rows.map(|row| self.rows[row].cost.0);

        let far = |index: usize| match rows[index] {
            0 => ends[index] ^ 1,
            row => {
                let [first, last] = self.rows[row].ends;

                if first == ends[index] { last } else { first }
            }
        };

        let joined = Row {
            cost: Cost([
                costs[0][0] + costs[1][0] + self.between(b, a),
                costs[0][1] + costs[1][1] + self.between(b ^ 1, a ^ 1),
            ]),
            ends: [far(0), far(1)],
            joined_to: row,
        };

        rows.into_iter().filter(|&old| old != 0).for_each(|old| self.rows[old].joined_to = row);
        self.rows[row] = joined;

        for (end, last) in ends.into_iter().zip(joined.ends) {
            if last != end ^ 1 && self.queue.contains(end ^ 1) {
                self.queue.remove(end ^ 1, &self.distance);
            }
        }

        (self.next[a], self.next[b]) = (Some(b), Some(a));
        [a, b, a ^ 1, b ^ 1].into_iter().for_each(|end| self.row_of[end] = row);
        joined.ends.into_iter().for_each(|end| self.row_of[end] = 0);

        joined.ends
    }

    /// Turns every line of a row round, but keeps their order.
    fn turn(&mut self, row: usize) {
        let ends = self.rows[row].ends;
        let mut start = Some(ends[0]);
        let mut before: Option<usize> = None;

        while let Some(end) = start {
            start = self.next[end ^ 1];
            self.next[end ^ 1] = before;

            if let Some(before) = before {
                self.next[before] = Some(end ^ 1);
            }

            before = Some(end);
        }

        if let Some(before) = before {
            self.next[before] = None;
        }

        ends.into_iter().for_each(|end| self.row_of.swap(end, end ^ 1));
        self.rows[row].cost.0.swap(0, 1);
        self.rows[row].ends = ends.map(|end| end ^ 1);
    }

    fn look_again(&mut self, end: usize) {
        let row_at = |end: usize| self.row(self.row_of[end].max(self.row_of[end ^ 1]));
        let own = row_at(end);

        let is_free = |other: usize| {
            other ^ end > 1
                && (self.row_of[other] == 0 || self.row_of[other ^ 1] == 0)
                && (own == 0 || row_at(other) != own)
        };

        let candidate = self.tree.closest(self.places[end], is_free);

        self.distance[end] = candidate.map_or(f64::MAX, |other| {
            let mut distance = self.between(other, end);

            if self.row_of[end] > 0 {
                distance += self.cost_of_turning(own);
            }

            if self.row_of[other] > 0 {
                distance += self.cost_of_turning(self.row_of[other]);
            }

            distance
        });

        self.candidate[end] = candidate;

        if self.queue.contains(end) {
            self.queue.update(end, &self.distance);
        } else {
            self.queue.push(end, &self.distance);
        }
    }
}

#[derive(Clone, Copy)]
struct Step {
    index: usize,
    ends: [[f64; 2]; 2],
}

/// A part of the row. It may go in backwards, and each of its lines may be turned round.
#[derive(Clone, Copy)]
struct Part {
    start: usize,
    end: usize,
    cost: Cost,
}

/// Cuts the row in three and puts it together in another way as long as that makes it shorter.
fn improve(mut steps: Vec<Step>) -> Vec<Step> {
    for _ in 0..steps.len().min(100) {
        let mut costs = vec![Cost::default(); steps.len()];
        let mut gaps = Vec::with_capacity(steps.len() - 1);

        for index in 1..steps.len() {
            let (a, b) = (steps[index - 1].ends, steps[index].ends);
            let [cost, turned] = costs[index - 1].0;
            let gap = distance(b[0], a[1]);

            costs[index] = Cost([cost + gap, turned + distance(b[1], a[0])]);
            gaps.push((gap, index));
        }

        gaps.sort_by(|a, b| b.0.total_cmp(&a.0));

        let Some((parts, way)) = find_better(&steps, &costs, &gaps) else {
            break;
        };

        steps = put_together(&steps, parts, way);
    }

    steps
}

fn find_better(steps: &[Step], costs: &[Cost], gaps: &[(f64, usize)]) -> Option<([Part; 3], usize)> {
    let total = costs[costs.len() - 1];
    let mut is_tried = vec![false; steps.len()];

    // Cuts the row at the longest gap first.
    for &(_, cut) in gaps {
        is_tried[cut] = true;

        let mut shortest = total.0[0];
        let mut best = None;

        for other in (1..steps.len()).filter(|&other| !is_tried[other]) {
            let (a, b) = (cut.min(other), cut.max(other));

            let parts = [
                Part { start: 0, end: a, cost: costs[a - 1] },
                Part { start: a, end: b, cost: costs[b - 1].minus(costs[a]) },
                Part { start: b, end: steps.len(), cost: total.minus(costs[b]) },
            ];

            if let Some((length, way)) = best_way(steps, &parts, shortest) {
                shortest = length;
                best = Some((parts, way));
            }
        }

        if best.is_some() {
            return best;
        }
    }

    None
}

/// The order of the three parts. The other three orders are these backwards.
const ORDERS: [[usize; 3]; 3] = [[0, 1, 2], [0, 2, 1], [1, 0, 2]];

/// The number of a way is that of the order times 64, and for each place two bits: whether the part is backwards, and
/// whether its lines are turned round.
fn flags(way: usize, place: usize) -> (bool, bool) {
    (way >> (2 * place) & 1 == 1, way >> (2 * place + 1) & 1 == 1)
}

/// The best way to put the parts together, if any makes a row shorter than `shortest`.
fn best_way(steps: &[Step], parts: &[Part; 3], mut shortest: f64) -> Option<(f64, usize)> {
    let least = |part: &Part| part.cost.0[0].min(part.cost.0[1]);

    // Even without anything in between.
    if ORDERS.iter().all(|order| order.iter().fold(0.0, |sum, &part| sum + least(&parts[part])) >= shortest) {
        return None;
    }

    let mut best = None;

    for flips in 0..64 {
        for (number, order) in ORDERS.iter().enumerate() {
            let way = 64 * number + flips;

            if way == 0 {
                continue;
            }

            let length = length_of(steps, order.map(|part| &parts[part]), flips);

            if length < shortest {
                shortest = length;
                best = Some((length, way));
            }
        }
    }

    best
}

fn length_of(steps: &[Step], parts: [&Part; 3], flips: usize) -> f64 {
    let flags = [0, 1, 2].map(|place| flags(flips, place));

    // A single line backwards is the same as turned round.
    if parts.iter().zip(flags).any(|(part, (is_backwards, _))| is_backwards && part.start + 1 == part.end) {
        return f64::MAX;
    }

    let point = |place: usize, is_start: bool| {
        let (is_backwards, is_turned) = flags[place];

        if is_start != is_backwards {
            steps[parts[place].start].ends[usize::from(is_turned)]
        } else {
            steps[parts[place].end - 1].ends[usize::from(!is_turned)]
        }
    };

    let cost = |place: usize| parts[place].cost.0[usize::from(flags[place].1)];

    cost(0) + cost(1) + cost(2) + distance(point(1, true), point(0, false)) + distance(point(2, true), point(1, false))
}

fn put_together(steps: &[Step], parts: [Part; 3], way: usize) -> Vec<Step> {
    let mut result = Vec::with_capacity(steps.len());

    for (place, &part) in ORDERS[way / 64].iter().enumerate() {
        let (is_backwards, is_turned) = flags(way, place);
        let start = result.len();
        result.extend_from_slice(&steps[parts[part].start..parts[part].end]);

        if is_backwards {
            result[start..].reverse();
        }

        if is_backwards != is_turned {
            result[start..].iter_mut().for_each(|step| step.ends.swap(0, 1));
        }
    }

    result
}
