// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: GCode.cpp (collect_layers_to_print) and GCode/ToolOrdering.cpp (initialize_layers and
// mark_skirt_layers).

//! Which layers of the models and of their supports are printed at the same height.

use crabslicer_supports::PrintedSupport;

use crate::export::Solid;
use crate::writer::EPSILON;

/// What of one model is in a printed layer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Own {
    /// The number of its layer, counted from the lowest.
    pub layer: Option<usize>,

    /// The same for its supports, which may have layers between those of the model.
    pub support: Option<usize>,
}

impl Own {
    /// How OrcaSlicer counts the layer, and whether it lies on the bed. Those of the model come after those of its
    /// raft. One that is only of supports counts among those, so that their first one may be high up.
    pub fn count(self, supports: &[PrintedSupport], raft_layers: usize) -> (usize, bool) {
        match (self.layer, self.support) {
            (Some(layer), _) => (layer + raft_layers, layer + raft_layers == 0),
            (None, Some(support)) => count_support(support, supports),
            (None, None) => (0, false),
        }
    }
}

/// The same for a layer of supports.
pub fn count_support(support: usize, supports: &[PrintedSupport]) -> (usize, bool) {
    (support, support == 0 && is_on_bed(&supports[support]))
}

pub fn is_on_bed(support: &PrintedSupport) -> bool {
    (support.top - support.height).abs() < EPSILON
}

/// A layer of the whole print.
#[derive(Clone, Debug, PartialEq)]
pub struct PrintedLayer {
    /// Where it is printed, in millimetres: where the first model that is in it has its top.
    pub top: f64,

    /// Halfway between the lowest and the highest of the tops that rounding has set apart.
    pub middle: f64,

    /// One for each model.
    pub of_solids: Vec<Own>,

    /// Nothing is where supports have a layer without lines, and no model is. OrcaSlicer leaves out such a layer, but
    /// counts it in how many there are.
    pub is_printed: bool,

    /// Whether a model has a layer at this height, even if it is not in `of_solids`. Trees give a raft of one layer a
    /// second one that is higher than the model's first layer, so that the supports are not in order, and a model can
    /// have two entries for the same height. As in OrcaSlicer, the last one counts, which loses the model's layer.
    pub is_at_model: bool,
}

impl PrintedLayer {
    /// Whether any model is in it, and not only supports.
    pub fn has_model(&self) -> bool {
        self.of_solids.iter().any(|own| own.layer.is_some())
    }

    /// Whether it is a layer of a raft, as the first object with supports in it has it. `raft_layers` tells how many a
    /// model has.
    pub fn is_of_raft(&self, raft_layers: impl Fn(usize) -> usize) -> bool {
        let with_support = self.of_solids.iter().enumerate().find_map(|(index, own)| Some((index, own.support?)));

        with_support.is_some_and(|(index, support)| support < raft_layers(index))
    }

    /// The model that says how the layer as a whole is printed: the first one in it, or else the first with supports.
    pub fn first(&self) -> Option<usize> {
        let with_layer = self.of_solids.iter().position(|own| own.layer.is_some());

        with_layer.or_else(|| self.of_solids.iter().position(|own| own.support.is_some()))
    }
}

/// From the lowest up.
pub fn plan_layers(solids: &[Solid]) -> Vec<PrintedLayer> {
    let mut all: Vec<(f64, usize, Own, [f64; 2])> = Vec::new();

    for (index, solid) in solids.iter().enumerate() {
        all.extend(pair_with_supports(solid).into_iter().map(|(top, own, range)| (top, index, own, range)));
    }

    all.sort_by(|(a, ..), (b, ..)| a.total_cmp(b));

    let mut layers = Vec::new();
    let mut rest = &all[..];

    while let Some(&(lowest, ..)) = rest.first() {
        let count = rest.iter().take_while(|(top, ..)| *top <= lowest + EPSILON).count().max(1);
        let (same, higher) = rest.split_at(count);
        let mut of_solids = vec![Own::default(); solids.len()];
        let mut range = [f64::MAX, f64::MIN];

        for (_, index, own, [low, high]) in same {
            of_solids[*index] = *own;
            range = [range[0].min(*low), range[1].max(*high)];
        }

        let is_at_model = same.iter().any(|(_, _, own, _)| own.layer.is_some());

        let has_lines = same.iter().any(|(_, index, own, _)| {
            let support = own.support.map(|support| &solids[*index].supports[support]);

            support.is_some_and(|support| support.parts.iter().any(|part| !part.lines.is_empty()))
        });

        let middle = 0.5 * (range[0] + range[1]);
        let is_printed = is_at_model || has_lines;
        let mut layer = PrintedLayer { top: lowest, middle, of_solids, is_printed, is_at_model };

        if let Some(first) = layer.first() {
            layer.top = top_of(&solids[first], layer.of_solids[first]);
        }

        layers.push(layer);
        rest = higher;
    }

    layers
}

/// Whether the lowest layer of a model with its supports has any line in it. OrcaSlicer refuses to print one without.
pub fn starts_on_bed(solid: &Solid) -> bool {
    let Some(&(_, own, _)) = pair_with_supports(solid).first() else { return false };
    let of_support = own.support.map(|support| &solid.supports[support]);

    own.layer.is_some() && solid.has_lines_on_bed
        || of_support.is_some_and(|support| support.parts.iter().any(|part| !part.lines.is_empty()))
}

fn top_of(solid: &Solid, own: Own) -> f64 {
    let of_support = || own.support.map_or(0.0, |support| solid.supports[support].top);

    own.layer.map_or_else(of_support, |layer| solid.heights.top(layer))
}

/// The layers of a model and of its supports, together where they end at the same height. Each with its top, and with
/// the lowest and the highest top in it.
fn pair_with_supports(solid: &Solid) -> Vec<(f64, Own, [f64; 2])> {
    let tops = solid.heights.tops();
    let (mut layer, mut support) = (0, 0);
    let mut pairs = Vec::with_capacity(tops.len() + solid.supports.len());

    loop {
        let (of_layer, of_support) = (tops.get(layer).copied(), solid.supports.get(support).map(|own| own.top));

        let (own, top, range) = match (of_layer, of_support) {
            (None, None) => return pairs,
            (Some(top), other) if other.is_none_or(|other| other > top + EPSILON) => {
                (Own { layer: Some(layer), support: None }, top, [top; 2])
            }
            (other, Some(top)) if other.is_none_or(|other| other > top + EPSILON) => {
                (Own { layer: None, support: Some(support) }, top, [top; 2])
            }
            (of_layer, of_support) => {
                let [top, other] = [of_layer, of_support].map(Option::unwrap_or_default);

                (Own { layer: Some(layer), support: Some(support) }, top, [top.min(other), top.max(other)])
            }
        };

        pairs.push((top, own, range));
        layer += usize::from(own.layer.is_some());
        support += usize::from(own.support.is_some());
    }
}

/// How high the skirt is in each layer, which is zero where it is not printed. Layers that are only of supports have one
/// where it would otherwise get higher than `most_height` at once.
pub fn skirt_heights(layers: &[PrintedLayer], count: usize, most_height: f64) -> Vec<f64> {
    let mut heights = vec![0.0; layers.len()];
    let mut below = 0.0;

    for index in layers_with_skirt(layers, most_height).into_iter().take(count) {
        heights[index] = layers[index].middle - below;
        below = layers[index].middle;
    }

    heights
}

fn layers_with_skirt(layers: &[PrintedLayer], most_height: f64) -> Vec<usize> {
    let mut marked = Vec::new();

    if layers.first().is_none_or(|first| !first.is_printed) {
        return marked;
    }

    let mut index = 0;

    while index < layers.len() {
        marked.push(index);

        // There is none above the last layer of the models.
        let Some(next) = (index + 1..layers.len()).find(|&next| layers[next].is_at_model) else {
            break;
        };

        let mut last = layers[index].middle;

        for between in index + 1..next {
            if layers[between + 1].middle - last > most_height + EPSILON {
                let Some(highest) = (index + 1..=between).rev().find(|&layer| layers[layer].is_printed) else {
                    break;
                };

                // The layers that could have it are too far apart.
                if marked.last() == Some(&highest) {
                    break;
                }

                marked.push(highest);
                last = layers[highest].middle;
            }
        }

        index = next;
    }

    marked
}

#[cfg(test)]
mod tests {
    use super::*;
    use crabslicer_slicing::LayerHeights;
    use crabslicer_supports::{SupportLine, SupportPart};

    fn support(top: f64, height: f64) -> PrintedSupport {
        let line = SupportLine { is_dense: false, is_loop: false, pieces: Vec::new() };

        PrintedSupport {
            top,
            height,
            parts: vec![SupportPart { lines: vec![line], is_reversible: true, keeps_order: false }],
            areas: Vec::new(),
            outline: None,
        }
    }

    fn solid<'a>(heights: &'a LayerHeights, supports: &'a [PrintedSupport]) -> Solid<'a> {
        Solid {
            layers: &[],
            heights,
            model_height: 1.0,
            has_lines_on_bed: true,
            copies: &[],
            supports,
            ears: &[],
            own: None,
        }
    }

    fn own(layer: Option<usize>, support: Option<usize>) -> Own {
        Own { layer, support }
    }

    #[test]
    fn supports_share_a_layer_with_the_model_or_have_their_own() {
        let heights = LayerHeights::even(0.2, 0.2, 3);
        let supports = [support(0.2, 0.2), support(0.35, 0.15), support(0.600_01, 0.25), support(0.8, 0.2)];
        let layers = plan_layers(&[solid(&heights, &supports), solid(&heights, &[])]);

        let tops: Vec<f64> = layers.iter().map(|layer| (layer.top * 1e6).round() / 1e6).collect();
        let of_first: Vec<Own> = layers.iter().map(|layer| layer.of_solids[0]).collect();
        let of_second: Vec<Option<usize>> = layers.iter().map(|layer| layer.of_solids[1].layer).collect();

        assert_eq!(tops, [0.2, 0.35, 0.4, 0.6, 0.8]);
        assert_eq!(of_second, [Some(0), None, Some(1), Some(2), None]);

        assert_eq!(
            of_first,
            [own(Some(0), Some(0)), own(None, Some(1)), own(Some(1), None), own(Some(2), Some(2)), own(None, Some(3)),]
        );
    }

    #[test]
    fn layers_without_lines_are_left_out() {
        let heights = LayerHeights::even(0.2, 0.4, 3);
        let mut supports = [support(0.3, 0.1), support(0.4, 0.1), support(1.2, 0.2)];
        supports[1].parts.clear();
        supports[2].parts.clear();
        let layers = plan_layers(&[solid(&heights, &supports)]);
        let is_printed: Vec<bool> = layers.iter().map(|layer| layer.is_printed).collect();
        let has_skirt: Vec<bool> = skirt_heights(&layers, 9, 0.2).iter().map(|&height| height > 0.0).collect();

        assert_eq!(is_printed, [true, true, false, true, true, false]);
        assert_eq!(has_skirt, [true, true, false, true, true, false]);
    }

    /// A raft of one layer with trees: its second layer, at 0.65, comes before those of the trees.
    #[test]
    fn supports_out_of_order_hide_the_model_but_its_height_stays() {
        let heights = LayerHeights::on_raft(0.24, 0.05, 0.72, 0.2);
        let mut supports = [support(0.2, 0.2), support(0.65, 0.45), support(0.44, 0.24), support(0.68, 0.24)];

        for support in &mut supports[1..] {
            support.parts.clear();
        }

        let layers = plan_layers(&[solid(&heights, &supports)]);
        let of_solid: Vec<Own> = layers.iter().map(|layer| layer.of_solids[0]).collect();
        let is_printed: Vec<bool> = layers.iter().map(|layer| layer.is_printed).collect();

        assert_eq!(of_solid[..3], [own(None, Some(0)), own(None, Some(2)), own(None, Some(1))]);
        assert_eq!(of_solid[3..], [own(Some(1), Some(3)), own(Some(2), None)]);
        assert_eq!(is_printed, [true, true, false, true, true]);
    }

    #[test]
    fn only_what_is_on_the_bed_is_a_first_layer() {
        let supports = [support(0.5, 0.2), support(0.7, 0.2)];

        assert_eq!(own(Some(0), None).count(&[], 0), (0, true));
        assert_eq!(own(Some(3), Some(0)).count(&supports, 0), (3, false));
        assert_eq!(own(None, Some(0)).count(&supports, 0), (0, false));
        assert_eq!(own(None, Some(0)).count(&[support(0.3, 0.3)], 0), (0, true));
    }

    #[test]
    fn skirts_skip_layers_of_supports_unless_they_would_get_too_high() {
        let heights = LayerHeights::even(0.2, 0.3, 3);
        let supports = [support(0.3, 0.1), support(0.4, 0.1), support(0.9, 0.1)];
        let layers = plan_layers(&[solid(&heights, &supports)]);
        let rounded = |heights: Vec<f64>| heights.iter().map(|height| (height * 1e6).round() / 1e6).collect::<Vec<_>>();

        assert_eq!(rounded(skirt_heights(&layers, 9, 0.3)), [0.2, 0.0, 0.0, 0.3, 0.3, 0.0]);
        assert_eq!(rounded(skirt_heights(&layers, 9, 0.2)), [0.2, 0.0, 0.2, 0.1, 0.3, 0.0]);
        assert_eq!(rounded(skirt_heights(&layers, 2, 0.2)), [0.2, 0.0, 0.2, 0.0, 0.0, 0.0]);
    }
}
