// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TreeSupport.cpp (plan_layer_heights).

//! The layers of trees, which may be higher than those of the model.

use super::{Forest, Settings};
use crate::EPSILON;

/// A layer of the trees. Heights are in millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Level {
    pub top: f64,
    pub height: f64,

    /// The layer of the model that is as high as this one.
    pub layer: usize,
}

/// Plans the layers, lowest first, and moves the contacts into them.
pub(super) fn plan_heights(settings: &Settings, forest: &mut Forest) -> Vec<Level> {
    let model = settings.model;

    let levels: Vec<Level> = if settings.params.has_own_heights {
        own_heights(settings, forest)
    } else {
        let level = |layer| Level { top: model.top(layer), height: model.height(layer), layer };

        (0..model.layers.len()).map(level).collect()
    };

    let mut layers = vec![Vec::new(); levels.len()];

    for contacts in &forest.layers {
        let Some(&first) = contacts.first() else {
            continue;
        };

        let top = forest.nodes[first].top;
        let mut closest = 0;

        for (index, level) in levels.iter().enumerate() {
            if (level.top - top).abs() < (levels[closest].top - top).abs() {
                closest = index;
            }
        }

        layers[closest].extend(contacts);
    }

    forest.layers = layers;

    for (index, contacts) in forest.layers.iter().enumerate() {
        let Some(&first) = contacts.first() else {
            continue;
        };

        let (gap, height) = (forest.nodes[first].height, levels[index].height);
        let has_no_gap = settings.top_gap < EPSILON && gap < EPSILON;

        if (gap - height).abs() < EPSILON || has_no_gap {
            continue;
        }

        // A large gap is as high as several layers.
        let mut total = 0.0;
        let mut count = 0;

        for level in levels[..=index].iter().rev().filter(|level| level.height > EPSILON) {
            total += level.height;
            count += 1;

            if total > gap - EPSILON {
                break;
            }
        }

        for &node in contacts {
            forest.nodes[node].height = height;
            forest.nodes[node].below_tip = -count;
        }
    }

    levels
}

/// As few layers as can be between the contacts.
fn own_heights(settings: &Settings, forest: &Forest) -> Vec<Level> {
    let Settings { model, params, .. } = settings;
    let lowest = model.top(0);

    // Where a layer must begin or end. Of those at the same height, the first counts.
    let mut bounds = vec![lowest];

    for contacts in &forest.layers[1..] {
        if let Some(&first) = contacts.first() {
            let node = &forest.nodes[first];
            bounds.extend([node.top, lowest.max(node.top - node.height)]);
        }
    }

    bounds.sort_by(f64::total_cmp);

    let mut levels = vec![(lowest, model.height(0))];
    let mut from = bounds[0];

    for &to in &bounds[1..] {
        let distance = to - from;

        if distance < settings.least_height - EPSILON {
            continue;
        }

        let count = (distance / params.most_height).ceil();
        let step = distance / count;
        let mut top = from + step;

        for _ in 0..count as usize {
            levels.push((top, step));
            top += step;
        }

        from = to;
    }

    levels.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut layer = 0;

    levels
        .into_iter()
        .map(|(top, height)| {
            while layer + 1 < model.layers.len() && f64::from(model.top(layer) as f32) < top - height / 2.0 {
                layer += 1;
            }

            Level { top, height, layer }
        })
        .collect()
}
