// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Fill/FillBase.cpp (connect_infill, join_close_ends).

//! Keeps track of which lines are joined, directly or through others.

pub(super) struct Groups {
    /// Another one of the same group, or itself for the one that stands for the group.
    leaders: Vec<usize>,
}

impl Groups {
    /// Each on its own.
    pub fn new(count: usize) -> Self {
        Self { leaders: (0..count).collect() }
    }

    fn leader(&mut self, mut member: usize) -> usize {
        while self.leaders[member] != member {
            self.leaders[member] = self.leaders[self.leaders[member]];
            member = self.leaders[member];
        }

        member
    }

    pub fn are_same(&mut self, a: usize, b: usize) -> bool {
        self.leader(a) == self.leader(b)
    }

    pub fn unite(&mut self, a: usize, b: usize) {
        let (a, b) = (self.leader(a), self.leader(b));
        self.leaders[b] = a;
    }
}
