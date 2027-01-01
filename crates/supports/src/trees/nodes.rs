// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TreeSupport3D.cpp (create_nodes_from_area, set_points_on_areas,
// set_to_model_contact_to_model_gracious, set_to_model_contact_simple and remove_deleted_elements).

//! Chooses where each branch goes, from the bed up.

use crabslicer_toolpaths::ToolpathError;

use super::{Branch, Settings, Volumes, closest_within};
use crate::intersect;

type Layers = [Vec<Branch>];

/// Gives each branch its place, and leaves out those that end in the air.
pub(super) fn choose_places(layers: &mut Layers, settings: &Settings, volumes: &Volumes) -> Result<(), ToolpathError> {
    for layer in 0..layers.len() {
        if let Some(above) = layers.get_mut(layer + 1) {
            above.iter_mut().for_each(|branch| branch.state.is_marked = false);
        }

        for index in 0..layers[layer].len() {
            if layer == 0 {
                place_as_wanted(&mut layers[0][index]);
                place_above(layers, 0, index);
                continue;
            }

            if layers[layer][index].state.place.is_none() {
                let state = &mut layers[layer][index].state;
                let is_too_low = state.below_tip < settings.least_layers_on_model && !state.holds_roof;

                if state.is_to_bed || is_too_low {
                    state.is_deleted = true;
                } else if state.stands_well {
                    place_on_model(layers, layer, index, settings, volumes)?;
                } else {
                    place_as_wanted(&mut layers[layer][index]);
                }
            }

            let state = &mut layers[layer][index].state;

            // A tip that nothing holds.
            state.is_deleted |= !state.is_marked && state.tip == layer;

            if state.is_deleted {
                for above in layers[layer][index].above.clone() {
                    layers[layer + 1][above].state.place = None;
                }
            } else {
                place_above(layers, layer, index);
            }
        }
    }

    remove_deleted(layers);

    Ok(())
}

fn place_as_wanted(branch: &mut Branch) {
    branch.state.place = Some(closest_within(&branch.area, branch.state.wanted));
}

/// Puts those that a branch holds as close to being above it as they can be.
fn place_above(layers: &mut Layers, layer: usize, index: usize) {
    let Some(place) = layers[layer][index].state.place else {
        return;
    };

    for above in layers[layer][index].above.clone() {
        let branch = &mut layers[layer + 1][above];

        if branch.state.place.is_none() {
            branch.state.place = Some(closest_within(&branch.area, place));
        }

        branch.state.is_marked = true;
    }
}

/// Lets a branch begin as high up as it can stand on the model.
fn place_on_model(
    layers: &mut Layers,
    layer: usize,
    index: usize,
    settings: &Settings,
    volumes: &Volumes,
) -> Result<(), ToolpathError> {
    let mut way = Vec::new();
    let (mut layer, mut index) = (layer, index);
    let first = (layer, index);

    loop {
        let Branch { state, above, area } = &layers[layer][index];

        if intersect(area, &volumes.placeable(state.free_radius(settings), layer)?)?.is_empty() {
            break;
        }

        way.push((layer, index));

        let &[only] = &above[..] else {
            break;
        };

        (layer, index) = (layer + 1, only);
    }

    let Some((layer, index)) = way.pop() else {
        let branch = &mut layers[first.0][first.1];
        branch.state.stands_well = false;
        place_as_wanted(branch);

        return Ok(());
    };

    for (layer, index) in way {
        layers[layer][index].state.is_deleted = true;
    }

    place_as_wanted(&mut layers[layer][index]);

    Ok(())
}

/// The last ones take the places of those that are deleted.
fn remove_deleted(layers: &mut Layers) {
    let mut above: Vec<Option<usize>> = Vec::new();

    for layer in layers.iter_mut().rev() {
        let mut numbers: Vec<Option<usize>> = (0..layer.len()).map(Some).collect();
        let mut index = 0;

        while index < layer.len() {
            if layer[index].state.is_deleted {
                while layer.last().is_some_and(|last| last.state.is_deleted) {
                    layer.pop();
                    numbers[layer.len()] = None;
                }

                if index < layer.len() {
                    layer.swap_remove(index);
                    numbers[index] = None;
                    numbers[layer.len()] = Some(index);
                }
            } else {
                let kept = layer[index].above.iter().filter_map(|&number| above[number]).collect();
                layer[index].above = kept;
                index += 1;
            }
        }

        above = numbers;
    }
}
