// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Arachne/BeadingStrategy.

//! How many lines lie beside each other where the outlines are so far apart, and how wide each is.

/// Lines beside each other, from one outline to the other.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Beading {
    /// From outline to outline.
    pub thickness: i64,

    /// A width of zero only marks where the innermost line ends, and infill begins.
    pub widths: Vec<i64>,

    /// How far the middle of each line is from the first outline.
    pub places: Vec<i64>,
}

/// What decides about the lines. OrcaSlicer has a class for each rule, in layers; here each layer is a part of this.
#[derive(Clone, Debug)]
pub struct Strategy {
    pub outer_width: i64,
    pub inner_width: i64,

    /// How long it takes for one line to become two.
    pub transition_length: i64,

    /// How sharp a corner may be before it gets lines of its own.
    pub angle: f32,

    /// Part of the outlines thinner than this are not printed.
    pub least_feature: i64,

    /// A single line is at least this wide.
    pub least_width: i64,

    /// At how much more than a line's width the middle line becomes two.
    pub split_threshold: f64,

    /// At how much of a line's width between two lines there is one more.
    pub add_threshold: f64,
    pub most_lines: i64,

    /// How much further in the outer wall lies.
    pub outer_offset: i64,

    /// Over how many lines in the middle the change of width is spread.
    pub spread: i32,

    /// 0.01 mm, and 0.005 mm.
    pub hundredth: i64,
}

/// The least part of the outer width that is still a line.
const LEAST_RATIO: f64 = 0.5;

impl Strategy {
    /// The width of lines that are not next to an outline.
    fn width(&self) -> i64 {
        if self.most_lines <= 2 { self.outer_width } else { self.inner_width }
    }

    pub fn angle(&self) -> f64 {
        self.angle.into()
    }

    pub fn transitioning_length(&self, lines: i64) -> i64 {
        if lines == 0 { self.hundredth } else { self.transition_length }
    }

    /// How much of a change from `lines` to one more lies before the place where it happens.
    pub fn anchor(&self, lines: i64) -> f32 {
        // OrcaSlicer asks the innermost layer, which knows of no outer walls, unless the outer wall is moved.
        let (lower, middle, upper) = if self.outer_offset != 0 {
            (self.thickness_of(lines), self.widened_transition(lines), self.thickness_of(lines + 1))
        } else {
            let width = self.width();

            (width * lines, self.plain_transition(lines), width * (lines + 1))
        };

        (1.0 - f64::from((middle - lower) as f32 / (upper - lower) as f32)) as f32
    }

    /// How thick `lines` lines of the usual widths are.
    fn thickness_of(&self, lines: i64) -> i64 {
        let inner = (lines - 2).max(0);
        self.width() * inner + self.outer_width * (lines - inner)
    }

    fn plain_transition(&self, lines: i64) -> i64 {
        let (lower, upper) = (self.width() * lines, self.width() * (lines + 1));
        let threshold = if lines % 2 == 1 { self.split_threshold } else { self.add_threshold };

        (lower as f64 + threshold * (upper - lower) as f64) as i64
    }

    fn widened_transition(&self, lines: i64) -> i64 {
        match lines {
            0 => self.least_feature,
            1 => ((1.0 + self.split_threshold) * self.outer_width as f64) as i64,
            _ => self.plain_transition(lines - 2) + 2 * self.outer_width,
        }
    }

    /// At which thickness `lines` lines become one more.
    pub fn transition_thickness(&self, lines: i64) -> i64 {
        if lines == self.most_lines {
            self.thickness_of(lines + 1) - self.hundredth
        } else {
            self.widened_transition(lines)
        }
    }

    fn plain_count(&self, thickness: i64) -> i64 {
        let width = self.width();
        let count = thickness / width;
        let threshold = if count % 2 == 1 { self.split_threshold } else { self.add_threshold };
        let least = (width as f64 * threshold) as i64;

        count + i64::from(thickness - count * width >= least)
    }

    /// How many lines fit best.
    pub fn best_count(&self, thickness: i64) -> i64 {
        let outer = self.outer_width as f64;

        let count = if thickness < self.least_feature {
            0
        } else if (thickness as f64) < LEAST_RATIO * outer {
            1
        } else if thickness <= 2 * self.outer_width {
            if thickness as f64 > (1.0 + self.split_threshold) * outer { 2 } else { 1 }
        } else {
            self.plain_count(thickness - 2 * self.outer_width) + 2
        };

        if count <= self.most_lines {
            count
        } else if count == self.most_lines + 1 && thickness < self.thickness_of(count) - self.hundredth {
            self.most_lines
        } else {
            self.most_lines + 1
        }
    }

    /// Spreads what the usual widths leave over the lines in the middle.
    fn spread_out(&self, thickness: i64, count: i64) -> Beading {
        let width = self.width();

        if count > 2 {
            let radius = self.spread - 1;
            let fall = if self.spread >= 2 { 1.0 / radius as f32 * 1.0 / radius as f32 } else { 1.0f32 };
            let left_over = thickness - count * width;
            let middle = (count - 1) as f32 / 2.0;

            let weights: Vec<f32> = (0..count)
                .map(|index| {
                    let away = index as f32 - middle;

                    (1.0 - fall * away * away).max(0.0)
                })
                .collect();

            let total = weights.iter().fold(0.0f32, |sum, weight| sum + weight);
            let mut beading = Beading { thickness, ..Beading::default() };
            let mut filled = 0;

            for (index, weight) in weights.iter().enumerate() {
                let more = (left_over as f32 * (weight / total)) as i64;
                let width = if index as i64 == count - 1 { thickness - filled } else { width + more };

                let place = match (beading.places.last(), beading.widths.last()) {
                    (Some(place), Some(last)) => place + (last + width) / 2,
                    _ => width / 2,
                };

                beading.places.push(place);
                beading.widths.push(width);
                filled += width;
            }

            return beading;
        }

        match count {
            2 => {
                let half = thickness / 2;

                Beading { thickness, widths: vec![half; 2], places: vec![half / 2, thickness - half / 2] }
            }
            1 => Beading { thickness, widths: vec![thickness], places: vec![thickness / 2] },
            _ => Beading { thickness, ..Beading::default() },
        }
    }

    /// With outer walls of their own width.
    fn with_outer_walls(&self, thickness: i64, count: i64) -> Beading {
        if count == 0 || (thickness as f64) < LEAST_RATIO * self.outer_width as f64 {
            return Beading { thickness, ..Beading::default() };
        }

        let (inner_count, inner_thickness) = (count - 2, thickness - 2 * self.outer_width);

        let mut beading = if inner_count > 0 && inner_thickness > 0 {
            self.spread_out(inner_thickness, inner_count)
        } else {
            Beading::default()
        };

        beading.places.iter_mut().for_each(|place| *place += self.outer_width);

        let outer = if count > 2 { (thickness / 2).min(self.outer_width) } else { thickness / count };
        beading.widths.insert(0, outer);
        beading.places.insert(0, outer / 2);

        if count > 1 {
            beading.widths.push(outer);
            beading.places.push(thickness - outer / 2);
        }

        beading.thickness = thickness;

        beading
    }

    /// And with thin parts as a single line that is wide enough, and the outer wall moved.
    fn widened(&self, thickness: i64, count: i64) -> Beading {
        let mut beading = if count <= 1 && thickness < self.widened_transition(1) {
            if thickness >= self.least_feature {
                Beading { thickness, widths: vec![thickness.max(self.least_width)], places: vec![thickness / 2] }
            } else {
                Beading { thickness, ..Beading::default() }
            }
        } else {
            self.with_outer_walls(thickness, count)
        };

        if self.outer_offset != 0 && beading.widths.iter().filter(|&&width| width > 0).count() >= 2 {
            beading.places[0] = (beading.places[0] + self.outer_offset).min(thickness / 2);
        }

        beading
    }

    /// The lines themselves, with a mark where the last of them ends if there are as many as there may be.
    pub fn beading(&self, thickness: i64, count: i64) -> Beading {
        let most = self.most_lines;
        let half = (most / 2) as usize;

        if count <= most {
            let mut beading = self.widened(thickness, count);
            let count = beading.places.len() as i64;

            if count % 2 == 0 && count == most && half > 0 {
                beading.places.insert(half, beading.places[half - 1] + beading.widths[half - 1] / 2);
                beading.widths.insert(half, 0);
            }

            return beading;
        }

        // Too thick for that many lines, so that there is room for infill in the middle.
        let filled = self.thickness_of(most);
        let mut beading = self.widened(filled, most);
        let count = beading.places.len();
        beading.thickness = thickness;

        if count % 2 == 1 {
            beading.places[count / 2] = thickness / 2;
            beading.widths[count / 2] = thickness - filled;
        }

        for index in 0..count.div_ceil(2) {
            beading.places[count - 1 - index] = thickness - beading.places[index];
        }

        if half == 0 || count < half {
            return beading;
        }

        beading.places.insert(half, beading.places[half - 1] + beading.widths[half - 1] / 2);
        beading.widths.insert(half, 0);

        let opposite = count - (half - 1);
        beading.places.insert(opposite, beading.places[opposite] - beading.widths[opposite] / 2);
        beading.widths.insert(opposite, 0);

        beading
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strategy() -> Strategy {
        Strategy {
            outer_width: 400,
            inner_width: 400,
            transition_length: 400,
            angle: 0.17,
            least_feature: 100,
            least_width: 340,
            split_threshold: 0.7,
            add_threshold: 0.85,
            most_lines: 6,
            outer_offset: 0,
            spread: 1,
            hundredth: 10,
        }
    }

    #[test]
    fn thin_parts_are_one_line_that_is_wide_enough() {
        let strategy = strategy();

        assert_eq!(strategy.best_count(90), 0);
        assert_eq!(strategy.best_count(150), 1);
        assert_eq!(strategy.beading(150, 1).widths, [340]);
        assert_eq!(strategy.beading(500, 1).widths, [500]);
    }

    #[test]
    fn the_middle_lines_take_what_is_left() {
        let strategy = strategy();

        assert_eq!(strategy.best_count(1300), 3);
        assert_eq!(strategy.beading(1300, 3).widths, [400, 500, 400]);
        assert_eq!(strategy.beading(1300, 3).places, [200, 650, 1100]);
    }

    #[test]
    fn where_there_is_room_for_infill_it_is_marked() {
        let strategy = strategy();
        let beading = strategy.beading(9000, 7);

        assert_eq!(strategy.best_count(9000), 7);
        assert_eq!(beading.widths, [400, 400, 400, 0, 0, 400, 400, 400]);
        assert_eq!(beading.places[3..5], [1200, 7800]);
    }
    /// From OrcaSlicer's test_arachne_walls.cpp. One line of the full thickness would stick out of a curved wall.
    #[test]
    fn two_lines_stay_two_where_their_number_changes() {
        let strategy = Strategy {
            outer_width: 420_000,
            inner_width: 450_000,
            transition_length: 400_000,
            angle: std::f32::consts::FRAC_PI_4,
            least_feature: 100_000,
            least_width: 340_000,
            split_threshold: 2.0 * 0.34 / 0.42 - 1.0,
            add_threshold: 0.34 / 0.45,
            most_lines: 4,
            hundredth: 10_000,
            ..strategy()
        };

        assert!(strategy.transition_thickness(1) > 500_000);

        let widths = strategy.beading(500_000, 2).widths;

        assert_eq!(widths.len(), 2);
        assert!(widths.iter().all(|&width| width <= 450_000), "{widths:?}");
    }
}
