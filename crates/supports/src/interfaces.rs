// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: SupportCommon.cpp (generate_interface_layers and generate_raft_base).

//! Dense layers next to those that touch the model, the first layer on the bed and the raft.

use crabslicer_clipper::{ClipError, Corner, offset, offset_polygon, offset_polygons, offset_polygons_twice};
use crabslicer_geometry::{Polygon, Region};
use crabslicer_toolpaths::ToolpathError;

use crate::params::{Densities, Sizes};
use crate::smooth::smooth_outward;
use crate::{
    BrimRoom, CLOSE, EPSILON, Model, ShapeStyle, SupportAreas, SupportLayer, SupportParams, for_each, grow, intersect,
    subtract, unite,
};

/// How much polygons grow so that those that all but touch become one, in units.
const SAFETY_OFFSET: f32 = 10.0;

/// A dense layer that touches nothing of the model.
#[derive(Clone, Debug)]
pub(crate) struct Interface {
    pub layer: SupportLayer,

    /// It is only there for what the support stands on.
    pub is_bottom: bool,
}

/// Takes dense layers out of those between the contacts.
pub(crate) fn split_interfaces(
    areas: &mut SupportAreas,
    params: &SupportParams,
    densities: &Densities,
) -> Result<Vec<Interface>, ToolpathError> {
    // The contacts count as the first ones.
    let above = params.top_interface_layers.saturating_sub(1) as usize;
    // Those of trees on the model are not printed by themselves.
    let of_contact = u32::from(params.tree.is_none());
    let below = params.bottom_interface_layers.saturating_sub(of_contact) as usize;
    let is_snug = params.tree.is_none() && params.style == ShapeStyle::Snug;

    let SupportAreas { top_contacts, bottom_contacts, between, dense: known, .. } = areas;
    let layers = &between[..];

    let split = for_each(layers.len(), |index| {
        let layer = &layers[index];
        let mut from_top: Vec<Polygon> = Vec::new();
        let mut from_bottom: Vec<Polygon> = Vec::new();

        if above > 0 {
            let highest = layers[(index + above - 1).min(layers.len() - 1)].top;
            let first = top_contacts.partition_point(|contact| contact.top < layer.top);

            for contact in top_contacts[first..].iter().take_while(|contact| contact.bottom - EPSILON <= highest) {
                // All that hangs over, so that it meets that of other layers without a gap. The grid does that by itself.
                from_top.extend_from_slice(if is_snug { &contact.overhangs } else { &contact.areas });
            }
        }

        if below > 0 {
            let lowest = layers[(index + 1).saturating_sub(below)].bottom;
            let first = bottom_contacts.partition_point(|contact| contact.top < lowest - EPSILON);

            for contact in bottom_contacts[first..].iter().take_while(|contact| contact.top - EPSILON <= layer.bottom) {
                from_bottom.extend_from_slice(&contact.areas);
            }
        }

        let same = known.partition_point(|dense| dense.top <= layer.top - EPSILON);
        let same = known.get(same).filter(|dense| dense.top < layer.top + EPSILON);

        if from_top.is_empty() && from_bottom.is_empty() && same.is_none() {
            return Ok(None);
        }

        let is_bottom = from_top.is_empty() && same.is_none();
        let mut dense = made_regular(from_bottom, params, densities.bottom)?;
        dense.extend(made_regular(from_top, params, densities.top)?);
        let mut dense = intersect(&dense, &layer.areas)?;

        if let Some(same) = same {
            dense = unite(&[&same.areas[..], &dense].concat())?;
        }

        if dense.is_empty() {
            return Ok(None);
        }

        let rest = subtract(&layer.areas, &dense)?;
        let layer = SupportLayer { areas: dense, overhangs: Vec::new(), ..*layer };

        Ok(Some((Interface { layer, is_bottom }, rest)))
    })?;

    let mut interfaces = Vec::new();

    for (layer, split) in between.iter_mut().zip(split) {
        if let Some((interface, rest)) = split {
            layer.areas = rest;
            known.retain(|dense| (dense.top - interface.layer.top).abs() >= EPSILON);
            interfaces.push(interface);
        }
    }

    // Trees have some where there is nothing else.
    interfaces.extend(known.drain(..).map(|layer| Interface { layer, is_bottom: false }));
    interfaces.sort_by(|a, b| a.layer.top.total_cmp(&b.layer.top));

    Ok(interfaces)
}

/// Closes gaps that are not worth leaving and, without a grid, makes the outline smoother.
fn made_regular(areas: Vec<Polygon>, params: &SupportParams, density: f64) -> Result<Vec<Polygon>, ClipError> {
    if areas.is_empty() {
        return Ok(areas);
    }

    if params.style == ShapeStyle::Grid && params.tree.is_none() {
        return offset_polygons(&areas, SAFETY_OFFSET, Corner::default());
    }

    let spacing = params.flow.scaled_spacing(params.scale) as f64;
    let distance = spacing * 1.5;
    let (out, back) = ((distance + spacing / density) as f32, -(distance as f32));
    let closed = offset_polygons_twice(&areas, out, back, Corner::Square)?;

    Ok(smooth_outward(closed, distance as i64, params.scale))
}

/// A layer of a raft below its contact.
#[derive(Clone, Debug)]
pub(crate) struct RaftLayer {
    pub layer: SupportLayer,

    /// It is one of the dense layers, below which are those of the base.
    pub is_dense: bool,

    /// What supports stand on in a dense layer. It is filled as they are.
    pub columns: Vec<Polygon>,
}

/// The layers of a raft below its contact, from the bed up. They hold the contact and the supports that stand on them.
pub(crate) fn make_raft(
    params: &SupportParams,
    sizes: &Sizes,
    areas: &SupportAreas,
    interfaces: &[Interface],
) -> Result<Vec<RaftLayer>, ToolpathError> {
    /// How much wider it is than what it holds, in millimetres.
    const MARGIN: f64 = 0.5;

    let raft = &sizes.raft;

    if !raft.is_thick() {
        return Ok(Vec::new());
    }

    let margin = params.scaled(MARGIN);
    let is_on_raft = |layer: &&SupportLayer| layer.printed_bottom() <= raft.dense_top + EPSILON;

    let contact = areas.top_contacts.first().filter(|contact| contact.top <= raft.top + EPSILON);
    let interface = interfaces.first().map(|interface| &interface.layer).filter(is_on_raft);
    let mut dense = Vec::new();

    for layer in [contact, interface].into_iter().flatten().filter(|layer| !layer.areas.is_empty()) {
        dense.extend(grow(&layer.areas, margin)?);
    }

    let (mut base, mut columns, mut first) = (Vec::new(), Vec::new(), Vec::new());

    match areas.between.first().filter(is_on_raft) {
        Some(layer) if layer.printed_bottom() > raft.dense_top - EPSILON => {
            base.clone_from(&layer.areas);
            columns = if dense.is_empty() { base.clone() } else { subtract(&base, &dense)? };
        }

        // Trees go through the raft.
        Some(layer) => first.clone_from(&layer.areas),
        None => {}
    }

    if !dense.is_empty() {
        base = unite(&[&base[..], &dense].concat())?;
    }

    first = unite(&[&first[..], &base].concat())?;
    let expansion = (params.scaled(params.first_layer_expansion) - margin).max(0.0);

    if expansion > 0.0 {
        first = offset_polygons(&first, expansion, Corner::default())?;
    }

    let mut layers: Vec<RaftLayer> = Vec::new();

    for index in 0..raft.count() - 1 {
        let bottom = layers.last().map_or(0.0, |below| below.layer.top);
        let height = if index == 0 { sizes.first_layer } else { raft.height };
        let is_dense = index >= raft.base_layers;

        let areas = match index {
            0 => first.clone(),
            _ if is_dense => dense.clone(),
            _ => base.clone(),
        };

        layers.push(RaftLayer {
            layer: SupportLayer { top: bottom + height, bottom, height, areas, ..SupportLayer::default() },
            is_dense,
            columns: if is_dense { columns.clone() } else { Vec::new() },
        });
    }

    Ok(layers)
}

/// Makes the support wider on the bed, and keeps its first layer away from the model and its brim.
pub(crate) fn fit_first_layer(
    model: &Model,
    params: &SupportParams,
    sizes: &Sizes,
    areas: &mut SupportAreas,
    interfaces: &mut [Interface],
) -> Result<(), ToolpathError> {
    let first = sizes.first_layer;
    let is_on_bed = |layer: &&mut SupportLayer| layer.printed_bottom() <= EPSILON;

    let mut contact = areas.top_contacts.first_mut().filter(|contact| contact.top <= first + EPSILON);
    let mut interface = interfaces.first_mut().map(|interface| &mut interface.layer).filter(is_on_bed);
    let mut columns = areas.between.first_mut().filter(is_on_bed);

    if let Some(columns) = &mut columns {
        let mut dense = Vec::new();

        for layer in [&contact, &interface].into_iter().flatten().filter(|layer| !layer.areas.is_empty()) {
            dense.extend(grow(&layer.areas, CLOSE)?);
        }

        columns.areas = widened(std::mem::take(&mut columns.areas), model, params)?;

        if !dense.is_empty() {
            columns.areas = subtract(&columns.areas, &dense)?;
        }
    }

    let Some(brim) = params.brim else {
        return Ok(());
    };

    let taken = around_brim(&model.layers[0], brim, params)?;

    if !taken.is_empty() {
        for layer in [&mut columns, &mut contact, &mut interface].into_iter().flatten() {
            layer.areas = subtract(&layer.areas, &taken)?;
        }
    }

    Ok(())
}

fn widened(mut areas: Vec<Polygon>, model: &Model, params: &SupportParams) -> Result<Vec<Polygon>, ClipError> {
    let beside = offset(&model.layers[0], params.scaled(params.first_layer_gap), Corner::Square)?;
    let growth = (params.scaled(params.first_layer_expansion) - CLOSE).max(0.0);

    if growth <= CLOSE {
        return subtract(&areas, &beside);
    }

    // In steps, so that it goes around walls and not through them.
    let width = params.first_layer_flow.scaled_width(params.scale) as f32;
    let steps = ((growth / width).ceil() as i32).max(5);

    for _ in 0..steps {
        areas = subtract(&offset_polygons(&areas, growth / steps as f32, Corner::default())?, &beside)?;
    }

    Ok(areas)
}

/// The model and the gap around it, up to where its brim begins.
fn around_brim(layer: &[Region], brim: BrimRoom, params: &SupportParams) -> Result<Vec<Polygon>, ClipError> {
    /// How far a round corner may be off, in millimetres.
    const TOLERANCE: f64 = 0.1;

    let gap = params.scaled(brim.gap);
    let round = Corner::Round(params.scaled(TOLERANCE).into());
    let mut taken = Vec::new();

    for region in layer {
        if brim.is_outside && brim.is_inside {
            taken.extend(offset(std::slice::from_ref(region), gap, Corner::default())?);
            continue;
        }

        if brim.is_outside {
            taken.extend(offset_polygon(&region.outline, gap, round)?);
        } else {
            taken.push(region.outline.clone());
        }

        if brim.is_inside {
            let mut holes = region.holes.clone();
            holes.iter_mut().for_each(|hole| hole.points.reverse());

            let mut holes = offset_polygons(&holes, -gap, round)?;
            holes.iter_mut().for_each(|hole| hole.points.reverse());
            taken.append(&mut holes);
        } else {
            taken.extend_from_slice(&region.holes);
        }
    }

    unite(&taken)
}
