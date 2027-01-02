// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: PartPlate.cpp (PartPlateList::compute_shape_position, plate_stride_x, plate_stride_y,
// reset_size, reload_all_objects, PartPlate::get_build_volume, intersect_instance), PartPlate.hpp (compute_colum_count).

//! Which plate each copy is on. They are all in one place in the file, with the plates beside and in front of each other.

use crate::{MOST_PLATES, Project};

/// Of the printer that the project is for, in millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bed {
    /// The corners of the smallest box around it.
    pub low: [f64; 2],
    pub high: [f64; 2],

    /// How high the printer can print.
    pub height: f64,
}

impl Project {
    /// How many there are. A file that says nothing of plates has one.
    pub fn plate_count(&self) -> usize {
        self.plates.len().clamp(1, MOST_PLATES)
    }

    /// How far a plate is from the first one.
    pub fn plate_shift(&self, plate: usize, bed: &Bed) -> [f64; 2] {
        /// Between two plates, as a part of their size.
        const GAP: f64 = 1.0 / 5.0;

        let count = self.plate_count();
        let columns = (1..).find(|columns| columns * columns >= count).unwrap_or(1);
        // OrcaSlicer has them in whole millimetres.
        let [width, depth] = [0, 1].map(|axis| (bed.high[axis] - bed.low[axis]).trunc() * (1.0 + GAP));

        [(plate % columns) as f64 * width, -((plate / columns) as f64) * depth]
    }

    /// For each plate, the objects and their copies on it, by their places in `objects` and `copies`. As in OrcaSlicer,
    /// where they stand decides that, and not what the file says. A copy that reaches over two is on the first of them.
    /// Those that are on none are in no list.
    pub fn on_plates(&self, bed: &Bed) -> Vec<Vec<(usize, usize)>> {
        /// What is this far from a plate is on it too.
        const NEAR: f64 = 1e-4;

        let shifts: Vec<[f64; 2]> = (0..self.plate_count()).map(|plate| self.plate_shift(plate, bed)).collect();
        let mut plates = vec![Vec::new(); shifts.len()];

        for (index, object) in self.objects.iter().enumerate() {
            for (number, copy) in object.copies.iter().enumerate() {
                let Some((low, high)) = object.bounds(copy) else { continue };
                let rise = self.rise(object, copy);

                let is_on = |shift: &[f64; 2]| {
                    (0..2).all(|axis| {
                        let (from, to) = (bed.low[axis] + shift[axis], bed.high[axis] + shift[axis]);

                        from - NEAR < high[axis] && to + NEAR > low[axis]
                    })
                };

                let is_in_reach = low[2] + rise < bed.height + NEAR && high[2] + rise > -NEAR;

                if let Some(plate) = shifts.iter().position(is_on).filter(|_| is_in_reach) {
                    plates[plate].push((index, number));
                }
            }
        }

        plates
    }

    /// The same as the file says it, for when the bed is not known.
    pub fn listed_on_plates(&self) -> Vec<Vec<(usize, usize)>> {
        let copies = |index: usize| (0..self.objects[index].copies.len()).map(move |copy| (index, copy));
        let all = || (0..self.objects.len()).flat_map(copies);

        if self.plates.is_empty() {
            return vec![all().collect()];
        }

        let on = |plate: &crate::Plate| {
            all().filter(|&(index, copy)| plate.copies.contains(&(self.objects[index].id, copy))).collect()
        };

        self.plates.iter().take(MOST_PLATES).map(on).collect()
    }
}
