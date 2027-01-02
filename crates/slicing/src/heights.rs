// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Slicing.cpp (create_from_config, layer_height_profile_from_ranges and
// generate_object_layers, for layers that are all as high but the first).

//! Where the layers of a model begin and end.

/// Heights closer than this are the same.
const EPSILON: f64 = 1e-4;

/// The top of each layer of a model, in millimetres above the bed or above what the model stands on.
///
/// Rounding decides about the last digit of these, and that in turn about that of some lines, so they are added up in
/// the same way as in OrcaSlicer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayerHeights {
    /// Above the bed.
    tops: Vec<f64>,

    /// The same above the bottom of the model.
    in_model: Vec<f64>,

    /// How high above the bed the model stands.
    model_bottom: f64,
}

impl LayerHeights {
    /// For a model of this height. `least` is the lowest layer that the printer should be asked for.
    ///
    /// Something flat still has a layer.
    pub fn new(first: f64, usual: f64, least: f64, model: f64) -> Self {
        let mut tops = vec![first];
        let even = if (first - usual).abs() < EPSILON { (0.0, first) } else { (first, usual) };
        add_layers(&mut tops, even, usual, least, model);

        Self::on_bed(tops)
    }

    /// For a model that stands this high above the bed, on something that has the first layer.
    pub fn on_raft(usual: f64, least: f64, model: f64, by: f64) -> Self {
        let mut tops = Vec::new();
        add_layers(&mut tops, (0.0, usual), usual, least, (model + by) - by);

        if tops.is_empty() {
            tops.push(usual);
        }

        Self::on_bed(tops).raised(by)
    }

    /// So many layers.
    pub fn even(first: f64, usual: f64, count: usize) -> Self {
        let tops = (0..count).scan(0.0, |top, layer| {
            *top += if layer == 0 { first } else { usual };

            Some(*top)
        });

        Self::on_bed(tops.collect())
    }

    fn on_bed(tops: Vec<f64>) -> Self {
        Self { in_model: tops.clone(), tops, model_bottom: 0.0 }
    }

    /// The same layers of a model that stands this high above the bed.
    pub fn raised(self, by: f64) -> Self {
        let tops = self.in_model.iter().map(|top| top + by).collect();

        Self { tops, in_model: self.in_model, model_bottom: by }
    }

    /// How high above the bed the model stands.
    pub fn model_bottom(&self) -> f64 {
        self.model_bottom
    }

    pub fn count(&self) -> usize {
        self.tops.len()
    }

    /// Of each layer, from the lowest up.
    pub fn tops(&self) -> &[f64] {
        &self.tops
    }

    /// The top of one layer above the bottom of the model.
    pub fn top_in_model(&self, layer: usize) -> f64 {
        self.in_model[layer]
    }

    /// The top of one layer.
    pub fn top(&self, layer: usize) -> f64 {
        self.tops[layer]
    }

    /// Where a layer begins and where it ends.
    pub fn range(&self, layer: usize) -> [f64; 2] {
        [if layer == 0 { self.bottom(0) } else { self.tops[layer - 1] }, self.tops[layer]]
    }

    /// How high a layer is by itself.
    pub fn height(&self, layer: usize) -> f64 {
        let [bottom, top] = self.range_in_model(layer);

        top - bottom
    }

    /// The top of a layer less its height, which is rounded in another way than the top of the one below.
    pub fn bottom(&self, layer: usize) -> f64 {
        self.top(layer) - self.height(layer)
    }

    /// Where a layer is cut, above the bottom of the model.
    pub fn middle(&self, layer: usize) -> f64 {
        let [bottom, top] = self.range_in_model(layer);

        0.5 * (bottom + top)
    }

    fn range_in_model(&self, layer: usize) -> [f64; 2] {
        [if layer == 0 { 0.0 } else { self.in_model[layer - 1] }, self.in_model[layer]]
    }

    /// What [`crate::slice_regions`] asks for.
    pub fn middles(&self) -> Vec<f32> {
        (0..self.count()).map(|layer| self.middle(layer) as f32).collect()
    }
}

/// The layers that are above the last one, up to the top of the model.
///
/// OrcaSlicer lets the height change from one place to another, and looks for the place a little above the last layer.
/// Here it stays the same from `from` all the way up, except for what rounding does to it.
fn add_layers(tops: &mut Vec<f64>, (from, height): (f64, f64), usual: f64, least: f64, model: f64) {
    let least = least.min(usual);
    let mut top = tops.last().copied().unwrap_or(0.0);

    while usual > 0.0 && top + 0.5 * least < model {
        let share = (top + 0.5 * least - from) / (model - from);
        let height = (1.0 - share) * height + share * height;

        if top + 0.5 * height >= model {
            break;
        }

        top += height;
        tops.push(top);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_has_the_layers_whose_middles_are_in_it() {
        let count = |model: f64| LayerHeights::new(0.3, 0.2, 0.07, model).count();

        assert_eq!([0.01, 0.39, 0.41, 0.59, 0.61, 19.9].map(count), [1, 1, 2, 2, 3, 99]);
    }

    #[test]
    fn heights_are_as_asked_for_but_for_rounding() {
        for (first, usual) in [(0.2, 0.2), (0.3, 0.16), (0.1, 0.24), (0.20005, 0.2)] {
            let heights = LayerHeights::new(first, usual, 0.08, 50.0);
            let even = LayerHeights::even(first, usual, heights.count());
            let pairs = heights.tops().iter().zip(even.tops());

            // Almost the same is the same.
            let allowed = if first == 0.20005 { 0.02 } else { 1e-9 };

            assert!(pairs.clone().all(|(a, b)| (a - b).abs() < allowed), "{first} {usual}");
        }
    }

    #[test]
    fn rounding_depends_on_the_height_of_the_model() {
        let second = |model| LayerHeights::new(0.6, 0.6, 0.24, model).top(1);

        // As in OrcaSlicer, where both are 1.2 on paper.
        assert_eq!([20.0, 10.2].map(second), [1.1999999999999997, 1.2]);
    }

    #[test]
    fn a_layer_begins_where_the_one_below_ends() {
        let heights = LayerHeights::even(0.3, 0.2, 2);

        assert_eq!([heights.range(0), heights.range(1)], [[0.0, 0.3], [0.3, 0.5]]);
        assert_eq!(heights.middles(), [0.15, 0.4]);
    }

    #[test]
    fn a_model_on_a_raft_has_no_other_first_layer() {
        let heights = LayerHeights::on_raft(0.2, 0.08, 1.0, 0.9);

        assert_eq!(heights.count(), 5);
        assert!((0..5).all(|layer| (heights.height(layer) - 0.2).abs() < 1e-9));
        assert!((heights.top(4) - 1.9).abs() < 1e-9);
        assert!((heights.top_in_model(4) - 1.0).abs() < 1e-9);
        // Even what is lower than a layer has one.
        assert_eq!(LayerHeights::on_raft(0.2, 0.08, 0.01, 0.9).count(), 1);
    }

    #[test]
    fn a_raised_model_is_cut_in_the_same_places() {
        let heights = LayerHeights::even(0.25, 0.25, 3);
        let raised = heights.clone().raised(1.0);

        assert_eq!(raised.middles(), heights.middles());
        assert_eq!(raised.tops(), [1.25, 1.5, 1.75]);
        assert_eq!([raised.range(0), raised.range(1)], [[1.0, 1.25], [1.25, 1.5]]);
        assert_eq!([raised.bottom(0), raised.height(0)], [1.0, 0.25]);
        assert_eq!(raised.raised(0.0), heights);
    }
}
