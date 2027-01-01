// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Geometry/Curves.hpp and Geometry/Bicubic.hpp, and from Eigen's FullPivHouseholderQR,
// which is under the MPL-2.0.

//! A smooth curve through places that belong to rising heights.

// Rows and columns are clearer as numbers here, and the order of every sum counts.
#![allow(clippy::needless_range_loop)]

/// A cubic B-spline, by height.
pub struct Spline {
    start: f32,
    segment: f32,

    /// Two rows, x and y.
    coefficients: [Vec<f32>; 2],
}

/// How many control points matter at any height.
const SPAN: i32 = 4;

impl Spline {
    /// The curve that is closest to the places, more so where the weight is high.
    pub fn fit(places: &[[f32; 2]], heights: &[f32], weights: &[f32], segments: usize) -> Self {
        let roots: Vec<f32> = weights.iter().map(|weight| weight.sqrt()).collect();
        let start = heights[0];
        let segment = (heights[heights.len() - 1] - start) / segments as f32;
        let mut curve = Self { start, segment, coefficients: [vec![0.0; segments + 1], vec![0.0; segments + 1]] };
        let mut matrix = Matrix::new(heights.len(), segments + 1);

        for (row, &height) in heights.iter().enumerate() {
            for (column, share) in curve.shares(height) {
                *matrix.at(row, column) += share * roots[row];
            }
        }

        let solver = Solver::new(matrix);

        for axis in 0..2 {
            let wanted = places.iter().zip(&roots).map(|(place, root)| place[axis] * root).collect();
            curve.coefficients[axis] = solver.solve(wanted);
        }

        curve
    }

    pub fn at(&self, height: f32) -> [f32; 2] {
        let mut place = [0.0, 0.0];

        for (column, share) in self.shares(height) {
            for axis in 0..2 {
                place[axis] += share * self.coefficients[axis][column];
            }
        }

        place
    }

    /// Which control points matter at a height, and how much.
    fn shares(&self, height: f32) -> impl Iterator<Item = (usize, f32)> + use<> {
        let (start, segment, last) = (self.start, self.segment, self.coefficients[0].len() as i32 - 1);
        let first = ((height - start) / segment).floor() as i32 - SPAN / 2 + 1;

        (first..first + SPAN).map(move |index| {
            let distance = (start + index as f32 * segment - height) / segment;

            (index.clamp(0, last) as usize, kernel(distance))
        })
    }
}

fn kernel(distance: f32) -> f32 {
    const SIXTH: f32 = (1.0 / 6.0) as f32;
    const TWO_THIRDS: f32 = (4.0 / 6.0) as f32;

    let x = distance.abs();

    if x >= 2.0 {
        return 0.0;
    }

    if x <= 1.0 {
        let square = x * x;

        return TWO_THIRDS - square + 0.5 * (square * x);
    }

    let x = x - 1.0;
    let square = x * x;

    SIXTH + -0.5 * x + 0.5 * square + -SIXTH * (square * x)
}

struct Matrix {
    rows: usize,
    columns: usize,

    /// Column by column.
    values: Vec<f32>,
}

impl Matrix {
    fn new(rows: usize, columns: usize) -> Self {
        Self { rows, columns, values: vec![0.0; rows * columns] }
    }

    fn at(&mut self, row: usize, column: usize) -> &mut f32 {
        &mut self.values[column * self.rows + row]
    }

    fn get(&self, row: usize, column: usize) -> f32 {
        self.values[column * self.rows + row]
    }

    fn column(&mut self, column: usize) -> &mut [f32] {
        &mut self.values[column * self.rows..][..self.rows]
    }
}

/// Finds what is closest to solving linear equations, by mirroring them until they are triangular. The largest
/// number comes first each time, for the sake of precision.
struct Solver {
    matrix: Matrix,
    factors: Vec<f32>,
    row_swaps: Vec<usize>,

    /// Which column of the equations each column was.
    columns: Vec<usize>,
    rank: usize,
}

impl Solver {
    fn new(mut matrix: Matrix) -> Self {
        let (rows, columns) = (matrix.rows, matrix.columns);
        let size = rows.min(columns);
        let precision = f32::EPSILON * size as f32;
        let mut factors = vec![0.0; size];
        let mut row_swaps: Vec<usize> = (0..size).collect();
        let mut order: Vec<usize> = (0..columns).collect();
        let (mut biggest, mut largest_pivot) = (0.0f32, 0.0f32);
        let mut used = size;

        for step in 0..size {
            let (mut row, mut column) = (step, step);

            for other_column in step..columns {
                for other_row in step..rows {
                    if matrix.get(other_row, other_column).abs() > matrix.get(row, column).abs() {
                        (row, column) = (other_row, other_column);
                    }
                }
            }

            let pivot = matrix.get(row, column).abs();

            if step == 0 {
                biggest = pivot;
            }

            if pivot <= biggest * precision {
                used = step;
                break;
            }

            row_swaps[step] = row;

            for other in step..columns {
                matrix.column(other).swap(step, row);
            }

            if column != step {
                order.swap(step, column);

                for row in 0..rows {
                    matrix.values.swap(step * rows + row, column * rows + row);
                }
            }

            let (factor, diagonal) = make_mirror(&mut matrix.column(step)[step..]);
            factors[step] = factor;
            largest_pivot = largest_pivot.max(diagonal.abs());
            *matrix.at(step, step) = diagonal;

            let mirror = matrix.column(step)[step + 1..].to_vec();

            for other in step + 1..columns {
                mirror_column(&mut matrix.column(other)[step..], &mirror, factor);
            }
        }

        let least = largest_pivot * (f32::EPSILON * size as f32);
        let rank = (0..used).filter(|&step| matrix.get(step, step).abs() > least).count();

        Self { matrix, factors, row_swaps, columns: order, rank }
    }

    fn solve(&self, mut wanted: Vec<f32>) -> Vec<f32> {
        /// Eigen solves this many rows at a time.
        const PANEL: usize = 8;

        for step in 0..self.rank {
            wanted.swap(step, self.row_swaps[step]);
            let mirror = &self.matrix.values[step * self.matrix.rows..][step + 1..self.matrix.rows];
            mirror_column(&mut wanted[step..], mirror, self.factors[step]);
        }

        let mut end = self.rank;

        while end > 0 {
            let start = end.saturating_sub(PANEL);

            for row in (start..end).rev() {
                if wanted[row] == 0.0 {
                    continue;
                }

                wanted[row] /= self.matrix.get(row, row);

                for above in start..row {
                    wanted[above] -= wanted[row] * self.matrix.get(above, row);
                }
            }

            for above in 0..start {
                let sum = (start..end).fold(0.0, |sum, column| sum + self.matrix.get(above, column) * wanted[column]);
                wanted[above] -= sum;
            }

            end = start;
        }

        let mut solution = vec![0.0; self.columns.len()];

        for (step, &column) in self.columns.iter().enumerate().take(self.rank) {
            solution[column] = wanted[step];
        }

        solution
    }
}

/// The mirror that leaves only the first value of a column: its factor, and that value. The rest becomes the mirror.
fn make_mirror(column: &mut [f32]) -> (f32, f32) {
    let first = column[0];
    let rest = &mut column[1..];
    let squared = rest.iter().map(|value| value * value).reduce(|sum, value| sum + value).unwrap_or(0.0);

    if squared <= f32::MIN_POSITIVE {
        rest.fill(0.0);

        return (0.0, first);
    }

    let length = (first * first + squared).sqrt();
    let diagonal = if first >= 0.0 { -length } else { length };
    rest.iter_mut().for_each(|value| *value /= first - diagonal);

    ((diagonal - first) / diagonal, diagonal)
}

fn mirror_column(column: &mut [f32], mirror: &[f32], factor: f32) {
    if mirror.is_empty() {
        column[0] *= 1.0 - factor;

        return;
    }

    if factor == 0.0 {
        return;
    }

    let along = mirror.iter().zip(&column[1..]).fold(0.0, |sum, (a, b)| sum + a * b) + column[0];
    column[0] -= factor * along;

    for (value, part) in column[1..].iter_mut().zip(mirror) {
        *value -= factor * part * along;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_a_smooth_line() {
        let heights: Vec<f32> = (0..50).map(|layer| layer as f32 * 0.2).collect();
        let places: Vec<[f32; 2]> = heights.iter().map(|height| [3.0 + height * 0.5, height * height * 0.1]).collect();
        let curve = Spline::fit(&places, &heights, &[1.0; 50], 4);

        for (height, place) in heights.iter().zip(&places).skip(5).take(40) {
            let fitted = curve.at(*height);

            assert!((fitted[0] - place[0]).abs() < 0.15 && (fitted[1] - place[1]).abs() < 0.15, "{fitted:?} {place:?}");
        }
    }

    #[test]
    fn solves_equations() {
        let mut matrix = Matrix::new(3, 2);
        [1.0, 1.0, 1.0, 1.0, 2.0, 3.0].iter().enumerate().for_each(|(index, value)| matrix.values[index] = *value);
        let solution = Solver::new(matrix).solve(vec![3.0, 5.0, 7.0]);

        assert!((solution[0] - 1.0).abs() < 1e-5 && (solution[1] - 2.0).abs() < 1e-5, "{solution:?}");
    }
}
