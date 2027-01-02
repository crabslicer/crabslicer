// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: MinimumSpanningTree.cpp.

use crabslicer_geometry::{Point, Scale};

/// Which points are neighbours if all are joined by lines that are as short as possible together.
pub(super) fn neighbours(points: &[Point], scale: Scale) -> Vec<Vec<usize>> {
    let mm = scale.mm_per_unit();

    let apart = |a: Point, b: Point| {
        let (x, y) = ((a.x - b.x) as f64 * mm, (a.y - b.y) as f64 * mm);

        x * x + y * y
    };

    let mut neighbours = vec![Vec::new(); points.len()];

    // Those that are still to be joined, how far away the joined ones are, and the closest of them.
    let mut left: Vec<(usize, f64, usize)> =
        (1..points.len()).map(|index| (index, apart(points[index], points[0]), 0)).collect();

    while !left.is_empty() {
        let mut closest = 0;

        for index in 1..left.len() {
            let (own, least) = (left[index], left[closest]);

            if own.1 < least.1 || (own.1 == least.1 && points[own.0] < points[least.0]) {
                closest = index;
            }
        }

        let (next, _, joined) = left.swap_remove(closest);
        neighbours[next].push(joined);
        neighbours[joined].push(next);

        for (index, least, to) in &mut left {
            let distance = apart(points[next], points[*index]);

            if distance < *least {
                (*least, *to) = (distance, next);
            }
        }
    }

    neighbours
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_is_joined_along_it() {
        let row = [20, 0, 30, 10].map(|x| Point::new(x, 0));

        assert_eq!(neighbours(&row, Scale::default()), [vec![3, 2], vec![3], vec![0], vec![0, 1]]);
    }

    #[test]
    fn of_points_as_far_away_the_left_one_is_first() {
        let places = [(0, 0), (10, 0), (-10, 0), (0, 10)].map(|(x, y)| Point::new(x, y));

        assert_eq!(neighbours(&places, Scale::default())[0], [2, 3, 1]);
        assert!(neighbours(&[], Scale::default()).is_empty());
        assert_eq!(neighbours(&places[..1], Scale::default()), [vec![]]);
    }
}
