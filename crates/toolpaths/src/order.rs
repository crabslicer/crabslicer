// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: ShortestPath.cpp (chain_segments_greedy and its kin, chain_segments_exact) and
// MutablePriorityQueue.hpp.

//! In which order to print things, so that the printer travels little between them.

use crabslicer_geometry::{Point, PointTree};

/// So many items are put in the best order of all. For more, that would take too long.
const MOST_IN_BEST_ORDER: usize = 4;

/// Joins the closest free ends first, until all are in one row. Not always the shortest way, but a good one. For a few
/// items it is the shortest.
///
/// Gives each item's number, and whether to print it from its last point to its first. If there is a `start`, the row
/// starts at the end closest to it, or for a few items where the whole way from it is shortest.
pub fn order_by_distance(items: &[(Point, Point)], start: Option<Point>) -> Vec<(usize, bool)> {
    if items.len() < 2 {
        let is_reversed = |&(first, last): &(Point, Point)| {
            start.is_some_and(|start| last.distance_squared(start) < first.distance_squared(start))
        };

        return items.iter().map(|item| (0, is_reversed(item))).collect();
    }

    if items.len() <= MOST_IN_BEST_ORDER {
        return best_order(items, start, |_| true);
    }

    let chains = Chains::new(items);
    let tree = PointTree::new(&chains.places);
    let first = start.and_then(|start| tree.closest([start.x as f64, start.y as f64], |_| true));

    chains.join(items.len(), &tree, first)
}

/// As [`order_by_distance`], where not every item may be printed from its last point to its first.
pub fn order_with_directions(
    items: &[(Point, Point)],
    start: impl Into<Option<Point>>,
    is_reversible: impl Fn(usize) -> bool,
) -> Vec<(usize, bool)> {
    let start = start.into();

    if items.len() < 2 {
        let mut order = order_by_distance(items, start);
        order.iter_mut().for_each(|(item, is_reversed)| *is_reversed &= is_reversible(*item));

        return order;
    }

    if items.len() <= MOST_IN_BEST_ORDER {
        return best_order(items, start, is_reversible);
    }

    // An item is entered at its first point, or at its last when it may be reversed.
    let is_entry = |end: usize| end.is_multiple_of(2) || is_reversible(end / 2);
    let chains = Chains::new(items);
    let tree = PointTree::new(&chains.places);
    let first = start.and_then(|start| tree.closest([start.x as f64, start.y as f64], is_entry));
    let places = chains.places.clone();
    let mut order = chains.join(items.len(), &tree, first);
    let is_allowed = |order: &[(usize, bool)]| {
        order.len() == items.len() && order.iter().all(|&(item, is_reversed)| !is_reversed || is_reversible(item))
    };

    if is_allowed(&order) {
        return order;
    }

    // With nowhere to start, the row may just as well go the other way.
    if start.is_none() {
        order.reverse();
        order.iter_mut().for_each(|(_, is_reversed)| *is_reversed = !*is_reversed);

        if is_allowed(&order) {
            return order;
        }
    }

    // Always the closest next, which leaves longer ways for last but never reverses what it may not.
    let mut is_taken = vec![false; items.len()];
    let mut next = first.or(Some(0));

    std::iter::from_fn(|| {
        let entry = next?;
        is_taken[entry / 2] = true;
        next = tree.closest(places[entry ^ 1], |end| !is_taken[end / 2] && is_entry(end));

        Some((entry / 2, entry % 2 == 1))
    })
    .collect()
}

/// The shortest way through all items, found by lengthening the shortest ways through fewer of them.
pub(crate) fn best_order(
    items: &[(Point, Point)],
    start: Option<Point>,
    is_reversible: impl Fn(usize) -> bool,
) -> Vec<(usize, bool)> {
    #[derive(Clone, Copy)]
    struct Way {
        length: f64,
        before: Option<usize>,
    }

    let count = items.len();
    let turns = |item: usize| 0..=usize::from(is_reversible(item));
    let ends = |item: usize, turn: usize| if turn == 0 { items[item] } else { (items[item].1, items[item].0) };
    let between = |a: Point, b: Point| a.distance_squared(b).sqrt();
    // A way is known by the set of its items, its last one, and whether that is turned.
    let way = |set: usize, item: usize, turn: usize| (set * count + item) * 2 + turn;

    let mut ways = vec![Way { length: f64::MAX, before: None }; way(1 << count, 0, 0)];

    for item in 0..count {
        for turn in turns(item) {
            ways[way(1 << item, item, turn)].length = start.map_or(0.0, |start| between(ends(item, turn).0, start));
        }
    }

    for set in 1..1 << count {
        for last in way(set, 0, 0)..way(set + 1, 0, 0) {
            let length = ways[last].length;

            if length == f64::MAX {
                continue;
            }

            let end = ends(last / 2 % count, last % 2).1;

            for item in (0..count).filter(|item| set >> item & 1 == 0) {
                for turn in turns(item) {
                    let length = length + between(ends(item, turn).0, end);
                    let next = &mut ways[way(set | 1 << item, item, turn)];

                    if length < next.length {
                        *next = Way { length, before: Some(last) };
                    }
                }
            }
        }
    }

    let all = way((1 << count) - 1, 0, 0);
    let mut best = all;

    for last in all..ways.len() {
        if ways[last].length < ways[best].length {
            best = last;
        }
    }

    let mut order: Vec<_> = std::iter::successors(Some(best), |&last| ways[last].before)
        .map(|last| (last / 2 % count, last % 2 == 1))
        .collect();

    order.reverse();

    order
}

/// Item `n` has the ends `2n` and `2n + 1`.
struct Chains {
    places: Vec<[f64; 2]>,

    /// The end each is to be joined to, or is.
    next: Vec<Option<usize>>,

    /// The square of how far that is.
    distance: Vec<f64>,
    chains: ChainNumbers,
}

/// Which chain a joined end is part of. Zero is none.
struct ChainNumbers {
    of_end: Vec<usize>,

    /// For each chain, one that it has become part of, or itself.
    joined_to: Vec<usize>,
}

impl ChainNumbers {
    fn add(&mut self) -> usize {
        self.joined_to.push(self.joined_to.len());
        self.joined_to.len() - 1
    }

    fn of(&self, end: usize) -> usize {
        let mut chain = self.of_end[end];

        while self.joined_to[chain] != chain {
            chain = self.joined_to[chain];
        }

        chain
    }

    fn merge(&mut self, a: usize, b: usize) -> usize {
        let chain = a.min(b);
        self.joined_to[a] = chain;
        self.joined_to[b] = chain;

        chain
    }

    /// Whether joining two ends would close a ring.
    fn is_ring(&self, a: usize, b: usize) -> bool {
        let chain = self.of(a ^ 1);

        chain != 0 && chain == self.of(b ^ 1)
    }
}

impl Chains {
    fn new(items: &[(Point, Point)]) -> Self {
        let places: Vec<_> =
            items.iter().flat_map(|&(first, last)| [first, last]).map(|end| [end.x as f64, end.y as f64]).collect();

        let count = places.len();

        Self {
            places,
            next: vec![None; count],
            distance: vec![f64::MAX; count],
            chains: ChainNumbers { of_end: vec![0; count], joined_to: vec![0] },
        }
    }

    /// The row starts at the end `first`, if there is one.
    fn join(mut self, items: usize, tree: &PointTree<f64, 2>, mut first: Option<usize>) -> Vec<(usize, bool)> {
        if let Some(first) = first {
            self.distance[first] = 0.0;
            self.chains.of_end[first] = self.chains.add();
        }

        let ends = || (0..self.places.len()).filter(move |&end| Some(end) != first);

        let closest: Vec<_> = ends()
            .map(|end| (end, tree.closest(self.places[end], |other| Some(other) != first && other ^ end > 1)))
            .collect();

        let mut queue = Queue::new(self.places.len());

        for (end, other) in closest {
            self.point(end, other);
            queue.push(end, &self.distance);
        }

        let mut left = items - 1;

        while left > 0 {
            let Some(end) = queue.first() else {
                break;
            };

            let Some(other) = self.next[end] else {
                break;
            };

            if self.chains.of_end[other] != 0 || self.chains.is_ring(end, other) {
                // Taken meanwhile, so look for another.
                let chains = &self.chains;
                let is_free = |other| other ^ end > 1 && chains.of_end[other] == 0 && !chains.is_ring(end, other);
                let other = tree.closest(self.places[end], is_free);

                self.point(end, other);
                queue.update(end, &self.distance);
                continue;
            }

            queue.remove(end, &self.distance);
            queue.remove(other, &self.distance);

            self.next[other] = Some(end);
            self.distance[other] = self.distance[end];

            let chain = match (self.chains.of(end ^ 1), self.chains.of(other ^ 1)) {
                (0, 0) => self.chains.add(),
                (0, chain) | (chain, 0) => chain,
                (a, b) => self.chains.merge(a, b),
            };

            self.chains.of_end[end] = chain;
            self.chains.of_end[other] = chain;
            left -= 1;
        }

        // Only the row's own ends are left.
        while let Some(end) = queue.first() {
            first = first.or(Some(end));
            self.next[end] = None;
            queue.remove(end, &self.distance);
        }

        std::iter::successors(first, |&end| self.next[end ^ 1]).map(|end| (end / 2, end % 2 == 1)).take(items).collect()
    }

    fn point(&mut self, end: usize, other: Option<usize>) {
        let [x, y] = self.places[end];

        self.next[end] = other;

        self.distance[end] = other.map_or(f64::MAX, |other| {
            let [dx, dy] = [self.places[other][0] - x, self.places[other][1] - y];

            dx * dx + dy * dy
        });
    }
}

/// Ends with the closest to another first. Where several are as close, the outcome depends on every step here.
pub(crate) struct Queue {
    heap: Vec<usize>,

    /// Where in the heap each end is. The highest number when it is not there.
    index: Vec<usize>,
}

impl Queue {
    pub fn new(ends: usize) -> Self {
        Self { heap: Vec::with_capacity(ends), index: vec![usize::MAX; ends] }
    }

    pub fn first(&self) -> Option<usize> {
        self.heap.first().copied()
    }

    pub fn contains(&self, end: usize) -> bool {
        self.index[end] != usize::MAX
    }

    pub fn push(&mut self, end: usize, distance: &[f64]) {
        self.index[end] = self.heap.len();
        self.heap.push(end);
        self.move_up(self.heap.len() - 1, distance);
    }

    pub fn remove(&mut self, end: usize, distance: &[f64]) {
        let index = std::mem::replace(&mut self.index[end], usize::MAX);
        self.heap.swap_remove(index);

        if index < self.heap.len() {
            self.index[self.heap[index]] = index;
            self.move_down(index, distance);
            self.move_up(index, distance);
        }
    }

    pub fn update(&mut self, end: usize, distance: &[f64]) {
        self.remove(end, distance);
        self.push(end, distance);
    }

    fn swap(&mut self, a: usize, b: usize) {
        self.heap.swap(a, b);
        self.index[self.heap[a]] = a;
        self.index[self.heap[b]] = b;
    }

    fn is_less(&self, a: usize, b: usize, distance: &[f64]) -> bool {
        distance[self.heap[a]] < distance[self.heap[b]]
    }

    fn move_up(&mut self, mut child: usize, distance: &[f64]) {
        while child > 0 {
            let parent = (child - 1) / 2;

            if !self.is_less(parent, child, distance) {
                self.swap(parent, child);
            }

            child = parent;
        }
    }

    fn move_down(&mut self, mut parent: usize, distance: &[f64]) {
        loop {
            let mut child = 2 * parent + 1;

            if child >= self.heap.len() {
                return;
            }

            if child + 1 < self.heap.len() && !self.is_less(child, child + 1, distance) {
                child += 1;
            }

            if self.is_less(parent, child, distance) {
                return;
            }

            self.swap(parent, child);
            parent = child;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dots(places: &[(i64, i64)]) -> Vec<(Point, Point)> {
        places.iter().map(|&(x, y)| (Point::new(x, y), Point::new(x, y))).collect()
    }

    #[test]
    fn follows_a_row_from_the_start() {
        let items = dots(&[(30, 0), (10, 0), (40, 0), (20, 0)]);
        let numbers = |start| order_by_distance(&items, start).iter().map(|item| item.0).collect::<Vec<_>>();

        assert_eq!(numbers(Some(Point::new(0, 0))), [1, 3, 0, 2]);
        assert_eq!(numbers(Some(Point::new(50, 0))), [2, 0, 3, 1]);
    }

    #[test]
    fn turns_lines_round_to_travel_less() {
        let line = |a: (i64, i64), b: (i64, i64)| (Point::new(a.0, a.1), Point::new(b.0, b.1));
        let lines = [line((0, 0), (100, 0)), line((0, 10), (100, 10))];

        assert_eq!(order_by_distance(&lines, Some(Point::new(0, 0))), [(0, false), (1, true)]);
        assert_eq!(order_by_distance(&lines[..1], Some(Point::new(99, 0))), [(0, true)]);
        assert_eq!(order_by_distance(&lines[..1], None), [(0, false)]);
        assert_eq!(order_by_distance(&[], None), []);
    }

    #[test]
    fn reverses_only_what_it_may() {
        let line = |a: (i64, i64), b: (i64, i64)| (Point::new(a.0, a.1), Point::new(b.0, b.1));
        let lines = [line((0, 0), (100, 0)), line((0, 10), (100, 10)), line((0, 20), (100, 20))];
        let start = Point::new(0, 0);

        assert_eq!(order_with_directions(&lines, start, |_| true), order_by_distance(&lines, Some(start)));
        assert_eq!(order_with_directions(&lines, start, |_| false), [(0, false), (1, false), (2, false)]);
        assert_eq!(order_with_directions(&lines, Point::new(100, 20), |item| item == 2)[0], (2, true));
        assert_eq!(order_with_directions(&lines[..1], Point::new(99, 0), |_| false), [(0, false)]);
        assert_eq!(order_with_directions(&[], start, |_| true), []);
    }

    #[test]
    fn a_row_without_a_start_goes_the_way_it_may() {
        let row = |step: i64| -> Vec<_> {
            (0..6).map(|index| (Point::new(index * step, 0), Point::new(index * step + step / 2, 0))).collect()
        };

        for step in [100, -100] {
            let order = order_with_directions(&row(step), None, |_| false);

            assert_eq!(order, (0..6).map(|item| (item, false)).collect::<Vec<_>>(), "{step}");
        }
    }

    #[test]
    fn gives_everything_once() {
        // Many ends in the same place, and rings waiting to be closed.
        for count in 2..60 {
            let places: Vec<_> = (0..count).map(|index| (index * 7 % 5, index * 3 % 4)).collect();

            for start in [None, Some(Point::new(2, 2))] {
                let mut order: Vec<_> = order_by_distance(&dots(&places), start).iter().map(|item| item.0).collect();
                order.sort_unstable();

                assert!(order.into_iter().eq(0..count as usize), "{count}");
            }
        }
    }
}
