// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TreeSupport.cpp (smooth_nodes).

use crabslicer_geometry::Point;

use super::{Forest, minus, plus};

/// Takes the kinks out of branches.
pub(super) fn smooth(forest: &mut Forest) {
    const TIMES: usize = 100;

    let Forest { nodes, layers } = forest;
    layers.iter().flatten().for_each(|&node| nodes[node].is_done = false);

    for &node in layers.iter().flatten() {
        if nodes[node].is_done {
            continue;
        }

        // From the node below, which stays where it is, up to the tip or to another branch.
        let below = nodes[node].child.filter(|&child| !nodes[child].is_area);
        let mut branch: Vec<usize> = below.into_iter().chain([node]).collect();
        let mut next = nodes[node].parent;

        while let Some(node) = next.filter(|&node| !nodes[node].is_done) {
            branch.push(node);
            next = nodes[node].parent;
        }

        if branch.len() < 3 {
            continue;
        }

        let mut places: Vec<(Point, f64)> =
            branch.iter().map(|&node| (nodes[node].place, nodes[node].radius)).collect();

        for time in 0..TIMES {
            let before = places.clone();

            for index in 1..branch.len() - 1 {
                let [(a, own), (b, other), (c, last)] = [before[index - 1], before[index], before[index + 1]];
                let sum = plus(plus(a, b), c);
                places[index] = (Point::new(sum.x / 3, sum.y / 3), (own + other + last) / 3.0);

                if time == TIMES - 1 {
                    let way = minus(c, a);
                    let node = &mut nodes[branch[index]];
                    (node.place, node.radius) = places[index];
                    node.way = Point::new(way.x / 2, way.y / 2);
                    node.is_done = true;
                }
            }
        }
    }
}
