// SPDX-License-Identifier: AGPL-3.0-only
// What std::map and std::priority_queue do for Boost.Polygon's Voronoi diagram.

//! The sorted tree and the queue of the sweep.
//!
//! Rounding can make the order of two items depend on which others they are compared with, and two events can be as
//! early. What comes out then depends on the shape of the tree and of the heap. Both are kept as the C++ library that
//! the reference is built with (libc++) keeps them, so that diagrams come out the same.

pub const NONE: usize = usize::MAX;

/// Also the root's parent, whose left child the root is.
pub const END: usize = 0;

struct Node<T> {
    /// Nothing for the end.
    item: Option<T>,
    left: usize,
    right: usize,
    parent: usize,
    is_black: bool,
}

/// A red-black tree whose nodes keep their number for as long as they are in it.
pub struct Tree<T> {
    nodes: Vec<Node<T>>,
    free: Vec<usize>,
}

impl<T> Tree<T> {
    pub fn new() -> Self {
        let end = Node { item: None, left: NONE, right: NONE, parent: NONE, is_black: false };
        Self { nodes: vec![end], free: Vec::new() }
    }

    /// The item of a node that is in the tree.
    pub fn get(&self, node: usize) -> &T {
        self.nodes[node].item.as_ref().expect("the node is in the tree")
    }

    pub fn get_mut(&mut self, node: usize) -> &mut T {
        self.nodes[node].item.as_mut().expect("the node is in the tree")
    }

    fn root(&self) -> usize {
        self.nodes[END].left
    }

    pub fn first(&self) -> usize {
        self.lowest(END)
    }

    fn lowest(&self, mut node: usize) -> usize {
        while self.nodes[node].left != NONE {
            node = self.nodes[node].left;
        }

        node
    }

    fn is_left(&self, node: usize) -> bool {
        self.nodes[self.nodes[node].parent].left == node
    }

    pub fn next(&self, mut node: usize) -> usize {
        if self.nodes[node].right != NONE {
            return self.lowest(self.nodes[node].right);
        }

        while !self.is_left(node) {
            node = self.nodes[node].parent;
        }

        self.nodes[node].parent
    }

    pub fn previous(&self, mut node: usize) -> usize {
        if self.nodes[node].left != NONE {
            node = self.nodes[node].left;

            while self.nodes[node].right != NONE {
                node = self.nodes[node].right;
            }

            return node;
        }

        while self.is_left(node) {
            node = self.nodes[node].parent;
        }

        self.nodes[node].parent
    }

    /// The first node that does not come before `item`, or the end.
    pub fn lower_bound(&self, item: &T, is_before: impl Fn(&T, &T) -> bool) -> usize {
        let (mut node, mut result) = (self.root(), END);

        while node != NONE {
            if is_before(item, self.get(node)) {
                result = node;
                node = self.nodes[node].left;
            } else if is_before(self.get(node), item) {
                node = self.nodes[node].right;
            } else {
                return node;
            }
        }

        result
    }

    /// Adds an item, before `hint` if it belongs there. Gives its node, or that of an equal item.
    pub fn insert(&mut self, hint: usize, item: T, is_before: impl Fn(&T, &T) -> bool) -> usize {
        let (parent, is_left) = match self.place(hint, &item, is_before) {
            Ok(place) => place,
            Err(equal) => return equal,
        };

        let new = Node { item: Some(item), left: NONE, right: NONE, parent, is_black: false };

        let node = match self.free.pop() {
            Some(node) => {
                self.nodes[node] = new;

                node
            }
            None => {
                self.nodes.push(new);

                self.nodes.len() - 1
            }
        };

        if is_left {
            self.nodes[parent].left = node;
        } else {
            self.nodes[parent].right = node;
        }

        self.balance(node);

        node
    }

    /// The parent for an item, and whether it goes on the left. Fails with the node of an equal item.
    fn place(&self, hint: usize, item: &T, is_before: impl Fn(&T, &T) -> bool) -> Result<(usize, bool), usize> {
        if hint == END || is_before(item, self.get(hint)) {
            let is_first = hint == self.first();

            if is_first || is_before(self.get(self.previous(hint)), item) {
                return Ok(match self.nodes[hint].left {
                    NONE => (hint, true),
                    _ => (self.previous(hint), false),
                });
            }
        } else if is_before(self.get(hint), item) {
            let next = self.next(hint);

            if next == END || is_before(item, self.get(next)) {
                return Ok(match self.nodes[hint].right {
                    NONE => (hint, false),
                    _ => (next, true),
                });
            }
        } else {
            return Err(hint);
        }

        let mut node = self.root();

        if node == NONE {
            return Ok((END, true));
        }

        loop {
            let (next, is_left) = if is_before(item, self.get(node)) {
                (self.nodes[node].left, true)
            } else if is_before(self.get(node), item) {
                (self.nodes[node].right, false)
            } else {
                return Err(node);
            };

            if next == NONE {
                return Ok((node, is_left));
            }

            node = next;
        }
    }

    fn rotate(&mut self, node: usize, to_left: bool) {
        let child = self.child(node, !to_left);
        let inner = self.child(child, to_left);
        *self.child_mut(node, !to_left) = inner;

        if inner != NONE {
            self.nodes[inner].parent = node;
        }

        let (parent, is_left) = (self.nodes[node].parent, self.is_left(node));
        self.nodes[child].parent = parent;
        *self.child_mut(parent, is_left) = child;
        *self.child_mut(child, to_left) = node;
        self.nodes[node].parent = child;
    }

    fn child(&self, node: usize, is_left: bool) -> usize {
        if is_left { self.nodes[node].left } else { self.nodes[node].right }
    }

    fn child_mut(&mut self, node: usize, is_left: bool) -> &mut usize {
        if is_left { &mut self.nodes[node].left } else { &mut self.nodes[node].right }
    }

    fn is_black_or_none(&self, node: usize) -> bool {
        node == NONE || self.nodes[node].is_black
    }

    fn balance(&mut self, mut node: usize) {
        self.nodes[node].is_black = node == self.root();

        while node != self.root() && !self.nodes[self.nodes[node].parent].is_black {
            let parent = self.nodes[node].parent;
            let above = self.nodes[parent].parent;
            let is_left = self.is_left(parent);
            let beside = self.child(above, !is_left);

            if !self.is_black_or_none(beside) {
                self.nodes[parent].is_black = true;
                self.nodes[above].is_black = above == self.root();
                self.nodes[beside].is_black = true;
                node = above;
                continue;
            }

            if self.is_left(node) != is_left {
                node = parent;
                self.rotate(node, is_left);
            }

            let parent = self.nodes[node].parent;
            self.nodes[parent].is_black = true;
            let above = self.nodes[parent].parent;
            self.nodes[above].is_black = false;
            self.rotate(above, !is_left);
            break;
        }
    }

    pub fn remove(&mut self, node: usize) {
        let Node { left, right, .. } = self.nodes[node];
        // The one that leaves its place: the node, or the next one, which then takes the node's.
        let moved = if left == NONE || right == NONE { node } else { self.next(node) };
        let child = if self.nodes[moved].left != NONE { self.nodes[moved].left } else { self.nodes[moved].right };
        let parent = self.nodes[moved].parent;
        let is_left = self.is_left(moved);

        if child != NONE {
            self.nodes[child].parent = parent;
        }

        // Before anything moves. The root has none beside it.
        let beside = if parent == END { NONE } else { self.child(parent, !is_left) };
        *self.child_mut(parent, is_left) = child;
        let was_black = self.nodes[moved].is_black;

        if moved != node {
            let Node { left, right, parent, is_black, .. } = self.nodes[node];
            let is_left = self.is_left(node);
            *self.child_mut(parent, is_left) = moved;
            self.nodes[moved] = Node { item: self.nodes[moved].item.take(), left, right, parent, is_black };
            self.nodes[left].parent = moved;

            if right != NONE {
                self.nodes[right].parent = moved;
            }
        }

        self.nodes[node].item = None;
        self.free.push(node);

        if was_black && self.root() != NONE {
            if child != NONE {
                self.nodes[child].is_black = true;
            } else {
                self.balance_beside(beside);
            }
        }
    }

    /// After a black node beside `beside` is gone.
    fn balance_beside(&mut self, mut beside: usize) {
        loop {
            // Which side of its parent the missing node was on.
            let is_left = !self.is_left(beside);

            if !self.nodes[beside].is_black {
                let parent = self.nodes[beside].parent;
                self.nodes[beside].is_black = true;
                self.nodes[parent].is_black = false;
                self.rotate(parent, is_left);
                beside = self.child(self.child(beside, is_left), !is_left);
            }

            let (near, far) = (self.child(beside, is_left), self.child(beside, !is_left));

            if self.is_black_or_none(near) && self.is_black_or_none(far) {
                self.nodes[beside].is_black = false;
                let parent = self.nodes[beside].parent;

                if parent == self.root() || !self.nodes[parent].is_black {
                    self.nodes[parent].is_black = true;

                    return;
                }

                beside = self.child(self.nodes[parent].parent, !self.is_left(parent));
                continue;
            }

            if self.is_black_or_none(far) {
                self.nodes[near].is_black = true;
                self.nodes[beside].is_black = false;
                self.rotate(beside, !is_left);
                beside = self.nodes[beside].parent;
            }

            let parent = self.nodes[beside].parent;
            self.nodes[beside].is_black = self.nodes[parent].is_black;
            self.nodes[parent].is_black = true;
            let far = self.child(beside, !is_left);
            self.nodes[far].is_black = true;
            self.rotate(parent, is_left);

            return;
        }
    }
}

/// A queue whose first item is one that no other comes before.
pub struct Queue<T, F> {
    items: Vec<T>,
    is_before: F,
}

impl<T: Copy, F: Fn(&T, &T) -> bool> Queue<T, F> {
    pub fn new(is_before: F) -> Self {
        Self { items: Vec::new(), is_before }
    }

    pub fn first(&self) -> Option<&T> {
        self.items.first()
    }

    pub fn push(&mut self, item: T) {
        self.items.push(item);
        self.lift(self.items.len() - 1);
    }

    fn lift(&mut self, mut index: usize) {
        let item = self.items[index];

        while index > 0 {
            let parent = (index - 1) / 2;

            if !(self.is_before)(&item, &self.items[parent]) {
                break;
            }

            self.items[index] = self.items[parent];
            index = parent;
        }

        self.items[index] = item;
    }

    pub fn pop(&mut self) {
        let Some(last) = self.items.len().checked_sub(1) else {
            return;
        };

        // The empty place goes all the way down, and the last item comes up from there.
        let (mut hole, mut child) = (0, 1);

        while child <= last {
            if child < last && (self.is_before)(&self.items[child + 1], &self.items[child]) {
                child += 1;
            }

            self.items[hole] = self.items[child];
            hole = child;
            child = 2 * hole + 1;
        }

        if hole != last {
            self.items[hole] = self.items[last];
            self.lift(hole);
        }

        self.items.pop();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    /// Always the same.
    fn numbers(count: u32) -> impl Iterator<Item = u32> {
        (1..=count).scan(1u32, |state, _| {
            *state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);

            Some(*state >> 16)
        })
    }

    #[test]
    fn the_tree_stays_sorted_while_items_come_and_go() {
        let is_before = |a: &u32, b: &u32| a < b;
        let (mut tree, mut expected) = (Tree::new(), BTreeMap::new());

        for number in numbers(4000) {
            if number % 3 == 0 && !expected.is_empty() {
                let key = *expected.range(number..).next().or(expected.first_key_value()).unwrap().0;
                tree.remove(expected.remove(&key).unwrap());
            } else {
                let hint = tree.lower_bound(&number, is_before);
                expected.insert(number, tree.insert(hint, number, is_before));
            }

            let mut node = tree.first();

            for (number, &place) in &expected {
                assert_eq!((node, tree.get(node)), (place, number));

                node = tree.next(node);
            }

            assert_eq!(node, END);

            for &place in expected.values().rev() {
                node = tree.previous(node);

                assert_eq!(node, place);
            }
        }
    }

    #[test]
    fn the_queue_gives_the_least_first() {
        let mut queue = Queue::new(|a: &u32, b: &u32| a < b);
        let mut expected: Vec<u32> = numbers(1000).collect();
        expected.iter().for_each(|&number| queue.push(number));
        expected.sort();

        for number in expected {
            assert_eq!(queue.first(), Some(&number));

            queue.pop();
        }

        assert_eq!(queue.first(), None);
    }
}
