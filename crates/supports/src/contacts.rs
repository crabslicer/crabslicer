// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: SupportMaterial.cpp (detect_contacts, sync_gap_with_object_layer, new_contact_layer,
// fill_contact_layer, merge_contact_layers, the second half of top_contact_layers, and detect_bottom_contacts).

//! The layers of a support right below and right above the model.

use crabslicer_clipper::{ClipError, Corner, offset_polygons, offset_polygons_twice};
use crabslicer_geometry::Polygon;
use crabslicer_slicing::SurfaceKind;
use crabslicer_toolpaths::ToolpathError;

use crate::overhangs::Overhangs;
use crate::params::Sizes;
use crate::requests::of_layer;
use crate::{
    CLOSE, EPSILON, Model, ShapeStyle, SupportLayer, SupportParams, SupportShapes, bridges, grow, intersect, polygons,
    subtract, unite,
};

/// How far shapes are kept from the lines of the grid on their way down, in units, so that they don't grow.
pub(crate) const ON_THE_WAY_DOWN: i64 = -3;

/// How much larger than the grid shapes are where they are printed, in units, so that lines fit on those of the grid.
pub(crate) fn growth_to_print(params: &SupportParams) -> i64 {
    params.flow.scaled_spacing(params.scale) / 2 + 5
}

/// A layer that holds up the model.
#[derive(Clone, Debug, Default)]
pub(crate) struct TopContact {
    pub layer: SupportLayer,

    /// What the layers below must hold.
    pub projection: Vec<Polygon>,

    /// What of the model it holds only because that was asked for.
    pub wanted: Vec<Polygon>,
}

impl TopContact {
    fn absorb(&mut self, other: Self) -> Result<(), ClipError> {
        let both = |own: &[Polygon], other: Vec<Polygon>| unite(&[own, &other].concat());

        self.layer.areas = both(&self.layer.areas, other.layer.areas)?;

        for (own, other) in [
            (&mut self.projection, other.projection),
            (&mut self.layer.overhangs, other.layer.overhangs),
            (&mut self.wanted, other.wanted),
        ] {
            if own.is_empty() {
                *own = other;
            } else if !other.is_empty() {
                *own = both(own, other)?;
            }
        }

        Ok(())
    }
}

/// From the lowest up.
pub(crate) fn top_contacts(
    model: &Model,
    params: &SupportParams,
    sizes: &Sizes,
    covered: Option<&[Vec<Polygon>]>,
    overhangs: &[Overhangs],
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<TopContact>, ToolpathError> {
    let contacts = crate::for_each(model.layers.len(), |layer| {
        if is_cancelled() {
            return Err(ToolpathError::Cancelled);
        }

        let covered = covered.map(|covered| &covered[layer][..]);
        let mut overhangs = polygons(&overhangs[layer].regions);
        let found = overhangs.len();

        overhangs.extend(wanted_in(model, layer, params, covered)?);

        // Layers with nothing but small overhangs, which are empty now, do have a place.
        if overhangs.is_empty() {
            return Ok(Vec::new());
        }

        let Some(usual) = place_below(model, layer, params, sizes) else {
            return Ok(Vec::new());
        };

        let bridge = place_below_bridge(model, layer, params, sizes, usual.top);

        let contact = match layer {
            0 => fill_raft(params, overhangs)?,
            _ => fill(model, layer, params, sizes, covered, overhangs, found)?,
        };

        let places = [Some(usual), bridge].into_iter().flatten();

        Ok(places
            .map(|place| {
                let SupportLayer { areas, overhangs, .. } = contact.layer.clone();

                TopContact { layer: SupportLayer { areas, overhangs, ..place }, ..contact.clone() }
            })
            .collect())
    })?;

    Ok(merge_near(contacts.into_iter().flatten().collect(), sizes)?)
}

/// Where the support below a layer of the model is. `None` if there is no room for it.
fn place_below(model: &Model, layer: usize, params: &SupportParams, sizes: &Sizes) -> Option<SupportLayer> {
    let place = |top: f64, bottom: f64, height: f64| SupportLayer { top, bottom, height, ..SupportLayer::default() };
    let raft = &sizes.raft;
    let on_raft = place(raft.top, raft.dense_top, raft.contact_height);

    if layer == 0 {
        return Some(on_raft);
    }

    if sizes.touches_above {
        let bottom = if layer == 1 { model.heights.model_bottom() } else { model.top(layer - 2) };

        return Some(place(model.bottom(layer), bottom, model.height(layer - 1)));
    }

    // How high a layer with its own height is depends on what is below it.
    let (top, height) = if params.has_own_heights {
        (model.bottom(layer) - sizes.top_gap, 0.0)
    } else {
        let below = layer_below_gap(model, layer, sizes.top_gap);

        (model.top(below), model.height(below))
    };

    if top < sizes.first_layer - EPSILON {
        return None;
    }

    if top < sizes.lowest_contact() + sizes.least_height {
        return Some(if raft.is_thick() { on_raft } else { place(sizes.first_layer, 0.0, sizes.first_layer) });
    }

    Some(place(top, top - height, height))
}

/// Another one, further below, for the thick threads of a bridge.
fn place_below_bridge(
    model: &Model,
    layer: usize,
    params: &SupportParams,
    sizes: &Sizes,
    usual_top: f64,
) -> Option<SupportLayer> {
    let is_wanted = !sizes.touches_above && params.has_own_heights && params.has_thick_bridges;

    if !is_wanted || layer == 0 || !bridges::has_any(model, layer) {
        return None;
    }

    let lowest = sizes.lowest_contact();
    let top = model.top(layer) - params.bridge_height() - sizes.top_gap;

    if top < lowest {
        return None;
    }

    let top = if usual_top < lowest + sizes.least_height { lowest } else { top };

    if top >= usual_top - EPSILON {
        return None;
    }

    let height = if top == sizes.first_layer { top } else { 0.0 };

    Some(SupportLayer { top, bottom: top - height, height, ..SupportLayer::default() })
}

/// The layer whose top is as near as can be to a gap below `layer`.
fn layer_below_gap(model: &Model, layer: usize, gap: f64) -> usize {
    let mut last = layer - 1;
    let mut next = Some(last);
    let mut found = 0.0f32;

    while let Some(below) = next.filter(|_| f64::from(found) < gap) {
        last = below;
        found = (f64::from(found) + model.height(below)) as f32;
        next = below.checked_sub(1);
    }

    if is_nearer_without(found, model.height(last), gap) {
        last += 1;
    }

    last.saturating_sub(1)
}

/// The layer whose bottom is as near as can be to a gap above `layer`.
fn layer_above_gap(model: &Model, layer: usize, gap: f64) -> usize {
    let highest = model.layers.len() - 1;
    let mut last = layer + 1;
    let mut next = last;
    let mut found = 0.0f32;

    while next <= highest && f64::from(found) < gap {
        last = next;
        found = (f64::from(found) + model.height(next)) as f32;
        next += 1;
    }

    if is_nearer_without(found, model.height(last), gap) {
        last -= 1;
    }

    if gap > 0.0 { (last + 1).min(highest) } else { next }
}

fn is_nearer_without(found: f32, last: f64, gap: f64) -> bool {
    let found = f64::from(found);

    (found - last - gap).abs() < (found - gap).abs()
}

/// The top of a raft, which is below all of the first layer.
fn fill_raft(params: &SupportParams, overhangs: Vec<Polygon>) -> Result<TopContact, ClipError> {
    let expansion = params.raft.map_or(0.0, |raft| params.scaled(raft.expansion));
    let contact =
        if expansion > 0.0 { offset_polygons(&overhangs, expansion, Corner::default())? } else { overhangs.clone() };
    let shapes = SupportShapes::new(&contact, &[], params.shapes(), params.scale)?;
    let projection = shapes.stretched(ON_THE_WAY_DOWN, true)?;
    let areas = shapes.stretched(growth_to_print(params), true)?;

    Ok(TopContact {
        layer: SupportLayer { areas, overhangs, ..SupportLayer::default() },
        projection,
        wanted: Vec::new(),
    })
}

/// What of a layer was asked for, and has nothing below it.
fn wanted_in(
    model: &Model,
    layer: usize,
    params: &SupportParams,
    covered: Option<&[Polygon]>,
) -> Result<Vec<Polygon>, ClipError> {
    let Some(wanted) = of_layer(&model.requests.wanted, layer).filter(|wanted| layer > 0 && !wanted.is_empty()) else {
        return Ok(Vec::new());
    };

    // A tiny bit more than what is below, to stay clear of it.
    let margin = 0.05f32 * params.outer_wall.scaled_width(params.scale) as f32;
    let below = grow(&polygons(&model.layers[layer - 1]), margin)?;
    let hanging = subtract(&intersect(&polygons(&model.layers[layer]), wanted)?, &below)?;

    match covered {
        Some(covered) if !covered.is_empty() => subtract(&hanging, covered),
        _ => Ok(hanging),
    }
}

/// The areas below a layer of the model. Of `overhangs`, those after the first `found` are there because they were asked
/// for.
fn fill(
    model: &Model,
    layer: usize,
    params: &SupportParams,
    sizes: &Sizes,
    covered: Option<&[Polygon]>,
    overhangs: Vec<Polygon>,
    found: usize,
) -> Result<TopContact, ClipError> {
    let width = params.outer_wall.scaled_width(params.scale) as f32;
    let below = polygons(&model.layers[layer - 1]);
    let own: Vec<Polygon> = model.surfaces[layer].iter().flat_map(|own| own.region.polygons()).cloned().collect();
    let wanted = overhangs[found..].to_vec();
    let hanging = intersect(&overhangs[..found], &own)?;

    let left_out = match covered.filter(|covered| !covered.is_empty()) {
        Some(covered) => unite(&[&below, covered].concat())?,
        None => below.clone(),
    };

    let mut contact = Vec::new();

    for own in [&hanging, &wanted].into_iter().filter(|own| !own.is_empty()) {
        contact.extend(subtract(own, &left_out)?);
    }

    let shapes = SupportShapes::new(&contact, &left_out, params.shapes(), params.scale)?;
    let projection = shapes.stretched(ON_THE_WAY_DOWN, true)?;
    let growth = growth_to_print(params);

    let areas = if params.style == ShapeStyle::Snug || sizes.touches_above {
        shapes.stretched(growth, true)?
    } else {
        // Nothing dense where most of each line rests on the layer below.
        let resting = offset_polygons_twice(&below, -(width * 0.5), width * (0.6f32 + 0.5f32), Corner::Square)?;
        let dense = subtract(&overhangs, &resting)?;

        if dense.is_empty() {
            Vec::new()
        } else {
            let dense = subtract(&offset_polygons(&dense, width * 0.1, Corner::default())?, &left_out)?;
            let dense = intersect(&dense, &projection)?;

            SupportShapes::new(&dense, &left_out, params.shapes(), params.scale)?.stretched(growth, false)?
        }
    };

    Ok(TopContact { layer: SupportLayer { areas, overhangs, ..SupportLayer::default() }, projection, wanted })
}

/// Makes one layer of those that are too near to each other, where the lowest of them is.
fn merge_near(mut contacts: Vec<TopContact>, sizes: &Sizes) -> Result<Vec<TopContact>, ClipError> {
    contacts.sort_by(|a, b| a.layer.top.total_cmp(&b.layer.top));

    let first = sizes.first_layer;
    let mut merged: Vec<TopContact> = Vec::new();
    let mut limit = first + sizes.least_height - EPSILON;

    for mut contact in contacts {
        let top = contact.layer.top;

        match merged.last_mut() {
            Some(last) if top < limit => last.absorb(contact)?,
            last => {
                if last.is_none() && top < limit {
                    contact.layer = SupportLayer { top: first, bottom: 0.0, height: first, ..contact.layer };
                } else {
                    limit = top + sizes.least_height + EPSILON;
                }

                merged.push(contact);
            }
        }
    }

    Ok(merged)
}

/// The layer of a support that stands on the top of a layer of the model, if any of it does.
///
/// `projection` is what the support must hold there. What of `areas` is in the way of it is taken out of them. `near`
/// are the contacts from the first that may be as high.
pub(crate) fn bottom_contact(
    model: &Model,
    layer: usize,
    params: &SupportParams,
    sizes: &Sizes,
    projection: &[Polygon],
    near: &[TopContact],
    areas: &mut [Vec<Polygon>],
) -> Result<Option<SupportLayer>, ClipError> {
    let tops = model.surfaces[layer].iter().filter(|surface| surface.kind == SurfaceKind::Top);
    let tops: Vec<Polygon> = tops.flat_map(|surface| surface.region.polygons()).cloned().collect();

    if tops.is_empty() {
        return Ok(None);
    }

    let touching = intersect(&tops, projection)?;

    if touching.is_empty() {
        return Ok(None);
    }

    let (mut height, mut top) = match (params.has_own_heights, sizes.touches_below) {
        (true, true) => (model.height(layer + 1), model.top(layer + 1)),
        (true, false) => (sizes.bottom_height, model.top(layer) + sizes.bottom_height + sizes.bottom_gap),
        (false, _) => {
            let above = layer_above_gap(model, layer, sizes.bottom_gap);

            (model.height(above), model.top(above))
        }
    };

    if !sizes.touches_below {
        let least = sizes.least_height;
        let tops = near.iter().map(|contact| contact.layer.top);

        // Ends where a contact does, if there is one within the least height.
        for near in tops.take_while(|near| *near < top + least + EPSILON) {
            let lower = top - near;

            if near > top - least - EPSILON && (lower <= 0.0 || height - lower > least) {
                top = near;
                height -= lower;
                break;
            }
        }
    }

    let around = offset_polygons(&touching, CLOSE, Corner::default())?;

    for (above, area) in areas.iter_mut().enumerate().skip(layer + 1) {
        if model.top(above) > top - EPSILON {
            break;
        }

        if !area.is_empty() {
            *area = subtract(area, &around)?;
        }
    }

    Ok(Some(SupportLayer {
        top,
        bottom: model.top(layer),
        height,
        is_bridge: !sizes.touches_below && params.has_thick_bridges,
        areas: grow(&touching, params.flow.scaled_width(params.scale) as f32)?,
        overhangs: Vec::new(),
    }))
}
