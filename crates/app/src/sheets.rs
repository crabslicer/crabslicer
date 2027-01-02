// SPDX-License-Identifier: AGPL-3.0-only

//! The plates of a project. One of them is on the bed, and the others wait.

use crabslicer_profiles::PlateName;
use crabslicer_project::MOST_PLATES;

use crate::plate::Plate;
use crate::settings::Changes;

#[derive(Default)]
pub struct Sheet {
    /// Empty for most.
    pub name: String,

    /// What it is printed with that is not as in the settings of the project.
    pub settings: Changes,

    /// Empty while it is on the bed, as the app has it then.
    pub plate: Plate,
}

/// There is always one.
pub struct Sheets {
    all: Vec<Sheet>,
    current: usize,
}

impl Default for Sheets {
    fn default() -> Self {
        Self { all: vec![Sheet::default()], current: 0 }
    }
}

impl Sheets {
    /// `current` is the one on the bed.
    pub fn new(all: Vec<Sheet>, current: usize) -> Self {
        if current < all.len() { Self { all, current } } else { Self::default() }
    }

    pub fn len(&self) -> usize {
        self.all.len()
    }

    pub fn index(&self) -> usize {
        self.current
    }

    pub fn current(&self) -> &Sheet {
        &self.all[self.current]
    }

    /// They go after the others. Gives whether there was room for all.
    pub fn add(&mut self, sheets: impl IntoIterator<Item = Sheet>) -> bool {
        let mut sheets = sheets.into_iter();
        let room = MOST_PLATES.saturating_sub(self.all.len());
        self.all.extend(sheets.by_ref().take(room));

        sheets.next().is_none()
    }

    /// Whether there is nothing but what is on the bed.
    pub fn are_others_empty(&self) -> bool {
        self.all.iter().all(|sheet| sheet.plate.is_empty())
    }

    /// All are printed with the same settings from now on.
    pub fn forget_settings(&mut self) {
        for sheet in &mut self.all {
            sheet.settings.clear();
        }
    }

    /// What is on the bed goes back to its place, and another comes there.
    pub fn go_to(&mut self, index: usize, on_bed: &mut Plate) {
        if index < self.all.len() {
            std::mem::swap(on_bed, &mut self.all[self.current].plate);
            self.current = index;
            std::mem::swap(on_bed, &mut self.all[self.current].plate);
        }
    }

    /// What G-code can ask for.
    pub fn plate_name(&self) -> PlateName {
        PlateName { index: self.current, name: self.current().name.clone() }
    }

    /// What is on a button for each, and what it says under the pointer.
    pub fn labels(&self, on_bed: &Plate) -> Vec<(String, String)> {
        /// Of a name.
        const MOST_LETTERS: usize = 18;

        let label = |(index, sheet): (usize, &Sheet)| {
            let number = format!("Plate {}", index + 1);
            let plate = if index == self.current { on_bed } else { &sheet.plate };

            let models = match plate.items().len() {
                0 => "nothing on it".to_owned(),
                1 => "one object".to_owned(),
                count => format!("{count} objects"),
            };

            let name = match sheet.name.chars().count() {
                0 => number.clone(),
                1..=MOST_LETTERS => sheet.name.clone(),
                _ => sheet.name.chars().take(MOST_LETTERS - 1).chain(['…']).collect(),
            };

            let all = if sheet.name.is_empty() { number } else { format!("{number}, {}", sheet.name) };

            (name, format!("{all}: {models}"))
        };

        self.all.iter().enumerate().map(label).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::Model;

    fn with_cubes(count: usize) -> Plate {
        let cube = Model::read("a.obj", include_bytes!("../../../tests/data/20mm_cube.obj")).unwrap();
        let mut plate = Plate::default();

        for _ in 0..count {
            plate.add(cube.clone(), [200.0; 2]);
        }

        plate
    }

    #[test]
    fn there_are_only_so_many() {
        let some =
            |count: usize| (0..count).map(|_| Sheet { settings: [("a", "1".into())].into(), ..Sheet::default() });
        let mut sheets = Sheets::default();

        assert!(sheets.add(some(MOST_PLATES - 1)));
        assert!(!sheets.add(some(1)));
        assert_eq!(sheets.len(), MOST_PLATES);

        sheets.forget_settings();

        assert!(sheets.all.iter().all(|sheet| sheet.settings.is_empty()));
    }

    #[test]
    fn each_plate_keeps_its_models() {
        let mut on_bed = with_cubes(1);
        let second = Sheet { name: "A name that is too long for a button".into(), ..Sheet::default() };
        let third = Sheet { plate: with_cubes(3), ..Sheet::default() };
        let mut sheets = Sheets::new(vec![Sheet::default(), second, third], 0);

        assert!(!sheets.are_others_empty());

        let mut counts = Vec::new();

        for index in [2, 1, 0, 2, 9] {
            sheets.go_to(index, &mut on_bed);
            counts.push((sheets.index(), on_bed.items().len()));
        }

        assert_eq!(counts, [(2, 3), (1, 0), (0, 1), (2, 3), (2, 3)]);

        let labels = sheets.labels(&on_bed);

        assert_eq!(labels[0], ("Plate 1".into(), "Plate 1: one object".into()));
        assert_eq!(labels[1].0, "A name that is to…");
        assert_eq!(labels[1].1, "Plate 2, A name that is too long for a button: nothing on it");
        assert_eq!(labels[2].1, "Plate 3: 3 objects");
        assert_eq!(sheets.plate_name(), PlateName { index: 2, name: String::new() });
    }
}
