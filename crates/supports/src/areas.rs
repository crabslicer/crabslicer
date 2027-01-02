// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: SupportMaterial.cpp (buildplate_covered, project_support_to_grid,
// bottom_contact_layers_and_layer_support_areas, trim_top_contacts_by_bottom_contacts,
// raft_and_intermediate_support_layers, generate_base_layers and trim_support_layers_by_object) and Polygon.cpp
// (remove_sticks).

//! Brings supports from what they hold down to the bed.

use crabslicer_clipper::{ClipError, Corner, offset};
use crabslicer_geometry::{Point, Polygon, Region};
use crabslicer_toolpaths::ToolpathError;

use crate::contacts::{ON_THE_WAY_DOWN, TopContact, bottom_contact, growth_to_print, top_contacts};
use crate::dropped::find_branches;
use crate::overhangs::find_overhangs;
use crate::params::Sizes;
use crate::trees::find_tree_areas;
use crate::{
    BranchLayer, CLOSE, EPSILON, Model, SupportLayer, SupportParams, SupportShapes, TreeKind, bridges, for_each,
    intersect, subtract, subtract_safely, unite,
};

/// How much larger the model counts when supports may not stand on it, in millimetres.
const COVER_MARGIN: f64 = 0.01;

/// Beside tails, and above and below the model, the gap is this wide, in millimetres.
const USUAL_GAP: f64 = 0.2f32 as f64;

/// The layers of supports, each list from the lowest up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SupportAreas {
    /// Right below the model.
    pub top_contacts: Vec<SupportLayer>,

    /// On top of the model.
    pub bottom_contacts: Vec<SupportLayer>,

    /// All that is between those and the bed.
    pub between: Vec<SupportLayer>,

    /// Dense layers below the top contacts that are there already. Only trees have them.
    pub dense: Vec<SupportLayer>,

    /// Trees that are not organic have these instead of all others.
    pub branches: Vec<BranchLayer>,
}

/// What supports cover, and the top of a raft. Empty if nothing needs any.
///
/// `is_cancelled` is asked now and then, possibly from several threads.
pub fn find_support_areas(
    model: &Model,
    params: &SupportParams,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<SupportAreas, ToolpathError> {
    model.check(params)?;

    // What lies on the bed needs no supports, but may have a raft.
    if model.layers.is_empty() || (model.layers.len() < 2 && params.raft.is_none()) {
        return Ok(SupportAreas::default());
    }

    if let Some(tree) = &params.tree {
        return match tree.kind {
            TreeKind::Organic => find_tree_areas(model, params, tree, is_cancelled),
            _ => find_branches(model, params, tree, is_cancelled),
        };
    }

    let sizes = Sizes::new(params, model)?;
    let covered = if params.is_on_bed_only { Some(covered_by_model(model, params)?) } else { None };
    let overhangs = find_overhangs(model, params, covered.as_deref(), is_cancelled)?;
    let mut top = top_contacts(model, params, &sizes, covered.as_deref(), &overhangs, is_cancelled)?;

    if top.is_empty() {
        return Ok(SupportAreas::default());
    }

    let gaps = Gaps { above: sizes.top_gap, below: sizes.bottom_gap, side: params.side_gap };
    let tails = |layer: usize| &overhangs[layer].tails[..];
    let around = Surroundings { model, params, sizes: &sizes, gaps, tails: &tails, knows_walls: true };
    let trimming = Trimming { around, is_cancelled };
    let (mut bottom_contacts, areas) = go_down(model, params, &sizes, covered.as_deref(), &top, is_cancelled)?;
    trimming.trim(&mut bottom_contacts)?;

    let mut between = layers_between(model, params, &sizes, &mut top, &bottom_contacts);
    let mut top_contacts: Vec<SupportLayer> = top.into_iter().map(|contact| contact.layer).collect();
    trimming.trim(&mut top_contacts)?;

    fill_between(&mut between, model, &top_contacts, &bottom_contacts, &areas)?;
    trimming.trim(&mut between)?;
    leave_room_for(&bottom_contacts, &mut top_contacts)?;

    Ok(SupportAreas { top_contacts, bottom_contacts, between, ..SupportAreas::default() })
}

/// For each layer, where any part of the model is below it.
fn covered_by_model(model: &Model, params: &SupportParams) -> Result<Vec<Vec<Polygon>>, ClipError> {
    let mut covered = vec![Vec::new()];

    for below in &model.layers[..model.layers.len() - 1] {
        let own = offset(below, params.scaled(COVER_MARGIN), Corner::default())?;
        let both = [&covered[covered.len() - 1][..], &own].concat();

        covered.push(unite(&both)?);
    }

    Ok(covered)
}

/// The layers that stand on the model, and for each layer of the model what supports cover beside it.
fn go_down(
    model: &Model,
    params: &SupportParams,
    sizes: &Sizes,
    covered: Option<&[Vec<Polygon>]>,
    contacts: &[TopContact],
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<(Vec<SupportLayer>, Vec<Vec<Polygon>>), ToolpathError> {
    let mut areas = vec![Vec::new(); model.layers.len()];
    let mut bottom = Vec::new();
    let mut projection: Vec<Polygon> = Vec::new();

    // What was asked for goes down by itself too, unless it may not stand on the model.
    let mut wanted: Vec<Polygon> = Vec::new();

    // How many contacts are below the layer.
    let mut left = contacts.len();

    for layer in (0..model.layers.len() - 1).rev() {
        if is_cancelled() {
            return Err(ToolpathError::Cancelled);
        }

        while left > 0 && contacts[left - 1].layer.top > model.top(layer) - EPSILON {
            left -= 1;

            let contact = &contacts[left];
            let overhangs = crabslicer_clipper::offset_polygons(&contact.layer.overhangs, CLOSE, Corner::default())?;

            projection.extend(unite(&[&contact.projection[..], &overhangs].concat())?);

            if !params.is_on_bed_only {
                wanted.extend_from_slice(&contact.wanted);
            }
        }

        if projection.is_empty() && wanted.is_empty() {
            continue;
        }

        let all = unite(&projection)?;

        if !params.is_on_bed_only && !all.is_empty() {
            let near = &contacts[left.saturating_sub(1)..];

            bottom.extend(bottom_contact(model, layer, params, sizes, &all, near, &mut areas)?);
        }

        let left_out = match covered {
            Some(covered) => covered[layer].clone(),
            None => offset(&model.layers[layer], CLOSE, Corner::default())?,
        };

        (areas[layer], projection) = one_lower(&all, &left_out, params)?;

        if !wanted.is_empty() {
            let more;
            (more, wanted) = one_lower(&unite(&wanted)?, &left_out, params)?;

            if areas[layer].is_empty() {
                areas[layer] = more;
            } else if !more.is_empty() {
                areas[layer] = unite(&[&areas[layer][..], &more].concat())?;
            }
        }
    }

    bottom.reverse();

    Ok((bottom, areas))
}

/// What a support covers in a layer of the model, and what it must hold in the one below.
fn one_lower(
    projection: &[Polygon],
    left_out: &[Polygon],
    params: &SupportParams,
) -> Result<(Vec<Polygon>, Vec<Polygon>), ClipError> {
    let mut beside = subtract(projection, left_out)?;
    beside.iter_mut().for_each(remove_sticks);
    beside.retain(|polygon| polygon.points.len() >= 3);

    let shapes = SupportShapes::new(&beside, left_out, params.shapes(), params.scale)?;

    Ok((shapes.stretched(growth_to_print(params), true)?, shapes.stretched(ON_THE_WAY_DOWN, true)?))
}

/// Leaves out points where a contour turns back on itself.
fn remove_sticks(polygon: &mut Polygon) {
    let points = &mut polygon.points;

    if points.len() > 2 {
        let mut kept = vec![points[0]];

        for pair in points[1..].windows(2) {
            if !is_stick(kept[kept.len() - 1], pair[0], pair[1]) {
                kept.push(pair[0]);
            }
        }

        kept.extend(points.last());
        *points = kept;
    }

    while let [first, .., before, last] = points[..]
        && is_stick(before, last, first)
    {
        points.pop();
    }

    while let [first, second, .., last] = points[..]
        && points.len() >= 3
        && is_stick(last, first, second)
    {
        points.remove(0);
    }
}

fn is_stick(a: Point, b: Point, c: Point) -> bool {
    let (first, second) = ((b.x - a.x, b.y - a.y), (c.x - b.x, c.y - b.y));
    let along = i128::from(first.0) * i128::from(second.0) + i128::from(first.1) * i128::from(second.1);

    if along > 0 {
        return false;
    }

    let (first, second) = ((first.0 as f64, first.1 as f64), (second.0 as f64, second.1 as f64));
    let lengths = [first, second].map(|(x, y)| x * x + y * y);

    if along == 0 {
        return lengths.contains(&0.0);
    }

    let across = first.0 * second.1 - second.0 * first.1;

    across * across / lengths[0].max(lengths[1]) < EPSILON * EPSILON
}

/// The layers between the contacts, still without areas. Gives contacts whose height is not known yet one.
fn layers_between(
    model: &Model,
    params: &SupportParams,
    sizes: &Sizes,
    top: &mut [TopContact],
    bottom: &[SupportLayer],
) -> Vec<SupportLayer> {
    #[derive(Clone, Copy)]
    enum End {
        Top(usize),
        Bottom(usize),
    }

    let end_of = |top: &[TopContact], end: End| match end {
        End::Top(index) => top[index].layer.bottom,
        End::Bottom(index) => bottom[index].top,
    };

    let first = sizes.first_layer;

    // Supports stand on this, which without a raft is the bed.
    let ground = sizes.raft.dense_top;
    let new = |bottom: f64, top: f64, height: f64| SupportLayer { top, bottom, height, ..SupportLayer::default() };
    let steps = |distance: f64| ((distance - EPSILON) / params.most_height).ceil().max(0.0) as usize;

    // Where two are as high, the tops come first.
    let mut ends: Vec<End> = (0..top.len()).map(End::Top).chain((0..bottom.len()).map(End::Bottom)).collect();
    ends.sort_by(|&a, &b| end_of(top, a).total_cmp(&end_of(top, b)));

    let mut layers: Vec<SupportLayer> = Vec::new();
    let mut next_of_model = 0;
    let mut previous = None;

    for (index, &end) in ends.iter().enumerate() {
        let mut to = end_of(top, end);

        // A contact on the bed or the raft.
        if index == 0 && (to - ground).abs() < EPSILON {
            continue;
        }

        let before = previous.replace(end);

        if (to - first).abs() < EPSILON {
            if layers.last().is_none_or(|last| last.top < first) {
                layers.push(new(0.0, first, first));
            }

            continue;
        }

        let mut from = before.map_or(ground, |before| end_of(top, before));

        if from.abs() < EPSILON {
            layers.push(new(0.0, first, first));
            from = first;
        }

        if to - from == 0.0 {
            continue;
        }

        if !params.has_own_heights {
            while next_of_model < model.layers.len() && model.top(next_of_model) < from + EPSILON {
                next_of_model += 1;
            }

            if next_of_model == 0 && from == ground {
                let top = model.heights.model_bottom();

                layers.push(new(ground, top, top - ground));
            }

            while next_of_model < model.layers.len() && model.top(next_of_model) < to + EPSILON {
                let [bottom, top] = model.heights.range(next_of_model);

                layers.push(new(bottom, top, model.height(next_of_model)));
                next_of_model += 1;
            }

            continue;
        }

        let mut count = steps(to - from);

        // Nothing but rounding is between them. OrcaSlicer makes layers here until the memory is full.
        if count == 0 {
            continue;
        }

        let mut step = (to - from) / count as f64;

        if let Some(End::Top(before)) = before {
            let before = &top[before].layer;

            // The first of them ends where the contact beside it does, so that the next is not too low.
            if before.top + sizes.least_height > before.bottom + step {
                layers.push(new(before.bottom, before.top, before.height));
                from = before.top;
                count = steps(to - from);

                if count == 0 {
                    continue;
                }

                step = (to - from) / count as f64;
            }
        }

        if let (End::Top(index), false) = (end, sizes.touches_above) {
            let contact = &mut top[index].layer;
            contact.height = step;
            contact.bottom = contact.top - step;
            to = contact.bottom;
            count = count.saturating_sub(1);
        }

        for index in 0..count {
            if index + 1 == count {
                let bottom = if index == 0 { from } else { layers[layers.len() - 1].top };

                layers.push(new(bottom, to, to - bottom));
            } else {
                let bottom = from + index as f64 * step;

                layers.push(new(bottom, bottom + step, step));
            }
        }
    }

    layers
}

/// Gives layers the areas that supports cover where they are, without those of contacts they are inside of.
fn fill_between(
    layers: &mut [SupportLayer],
    model: &Model,
    top: &[SupportLayer],
    bottom: &[SupportLayer],
    areas: &[Vec<Polygon>],
) -> Result<(), ToolpathError> {
    let filled = for_each(layers.len(), |index| {
        let layer = &layers[index];
        let beside = model.heights.tops().partition_point(|&top| top <= layer.top + EPSILON);
        let mut taken: Vec<Polygon> = Vec::new();

        let is_inside = |low: f64, high: f64| layer.top <= high + EPSILON && layer.bottom >= low - EPSILON;
        let count = top.partition_point(|contact| contact.bottom <= layer.top - EPSILON);

        for contact in top[..count].iter().rev().take_while(|contact| contact.top >= layer.bottom + EPSILON) {
            if is_inside(contact.bottom, contact.top) {
                taken.extend_from_slice(&contact.areas);
            }
        }

        let count = bottom.partition_point(|contact| contact.printed_bottom() <= layer.top - EPSILON);

        for contact in
            bottom[..count].iter().rev().take_while(|contact| contact.top >= layer.printed_bottom() + EPSILON)
        {
            if is_inside(contact.printed_bottom(), contact.top) {
                taken.extend_from_slice(&contact.areas);
            }
        }

        let mut areas = areas[beside.saturating_sub(1)].clone();

        // Between a raft and the model, contacts below the second layer of the model are not in the areas.
        if beside == 0 {
            let above = top.partition_point(|contact| contact.bottom <= layer.top - EPSILON);

            for contact in top[above..].iter().take_while(|contact| contact.top <= model.top(0) + EPSILON) {
                areas.extend_from_slice(&contact.areas);
            }
        }

        if taken.is_empty() { Ok(areas) } else { Ok(subtract_safely(&areas, &taken)?) }
    })?;

    layers.iter_mut().zip(filled).for_each(|(layer, areas)| layer.areas = areas);

    Ok(())
}

/// Takes out of contacts below the model what stands on it, where there is no room for both.
fn leave_room_for(bottom: &[SupportLayer], top: &mut [SupportLayer]) -> Result<(), ClipError> {
    for layer in top {
        let count = bottom.partition_point(|contact| contact.printed_bottom() - EPSILON <= layer.bottom);

        for contact in bottom[..count].iter().rev().take_while(|contact| layer.top < contact.top + EPSILON) {
            layer.areas = subtract(&layer.areas, &contact.areas)?;
        }
    }

    Ok(())
}

/// Keeps supports away from the model.
struct Trimming<'a> {
    around: Surroundings<'a>,
    is_cancelled: &'a (dyn Fn() -> bool + Sync),
}

/// The room between a support and the model, in millimetres.
#[derive(Clone, Copy)]
pub(crate) struct Gaps {
    pub above: f64,
    pub below: f64,
    pub side: f64,
}

/// What of the model is so close to a layer of a support that it takes room from it.
pub(crate) struct Surroundings<'a> {
    pub model: &'a Model<'a>,
    pub params: &'a SupportParams,
    pub sizes: &'a Sizes,
    pub gaps: Gaps,

    /// Of a layer of the model.
    pub tails: &'a (dyn Fn(usize) -> &'a [Region] + Sync),

    /// Also walls that are printed as bridges count.
    pub knows_walls: bool,
}

impl Trimming<'_> {
    fn trim(&self, layers: &mut [SupportLayer]) -> Result<(), ToolpathError> {
        let trimmed = for_each(layers.len(), |index| {
            if (self.is_cancelled)() {
                return Err(ToolpathError::Cancelled);
            }

            let layer = &layers[index];

            // The raft is below the model.
            if layer.areas.is_empty() || layer.top < self.around.sizes.raft.top + EPSILON {
                return Ok(layer.areas.clone());
            }

            Ok(subtract(&layer.areas, &self.around.of(layer)?)?)
        })?;

        layers.iter_mut().zip(trimmed).for_each(|(layer, areas)| layer.areas = areas);

        Ok(())
    }
}

impl Surroundings<'_> {
    /// The model beside a layer of a support, and the gap around it.
    pub fn of(&self, support: &SupportLayer) -> Result<Vec<Polygon>, ToolpathError> {
        let Self { model, params, sizes, gaps, .. } = self;
        let usual_gap = params.scaled(USUAL_GAP);
        let side_gap = params.scaled(gaps.side);
        let from = support.printed_bottom() - gaps.below + EPSILON;
        let highest = support.top + gaps.above - EPSILON;
        let first = model.heights.tops().partition_point(|&top| top < from);
        let gap = |is_beside: bool| if is_beside { side_gap } else { usual_gap };

        let mut result = Vec::new();
        let mut layer = first;

        while layer < model.layers.len() && model.bottom(layer) <= highest {
            let gap = gap(self.is_beside(support, layer, model.height(layer)));

            for region in &model.layers[layer] {
                let gap = if self.is_tail(layer, region)? { usual_gap } else { gap };

                result.extend(offset(std::slice::from_ref(region), gap, Corner::Square)?);
            }

            layer += 1;
        }

        if sizes.touches_above || !params.has_thick_bridges {
            return Ok(result);
        }

        // The threads of a bridge reach below the layer that they are of.
        while layer < model.layers.len() {
            let heights = model.regions.iter().map(|region| (region, region.bridge_height(params)));

            // As in OrcaSlicer, one that does not reach down hides those after it.
            let mut reaching = heights.take_while(|(_, height)| model.top(layer) - height <= highest).peekable();

            if reaching.peek().is_none() {
                break;
            }

            for (region, height) in reaching {
                let height = if height > EPSILON { height } else { model.height(layer) };
                result.extend(bridges::around_areas(region, layer, gap(self.is_beside(support, layer, height)))?);

                if self.knows_walls && region.lines.has_overhang_walls {
                    result.extend(bridges::around_walls(region, layer, side_gap, params)?);
                }
            }

            layer += 1;
        }

        Ok(result)
    }

    /// Whether a layer of the model, that high, and one of a support are partly as high as each other.
    fn is_beside(&self, support: &SupportLayer, layer: usize, height: f64) -> bool {
        let top = self.model.top(layer);

        (support.top - top).abs() < EPSILON
            || (support.top < top && support.top > top - height)
            || (support.top > top && support.bottom < top - EPSILON)
    }

    fn is_tail(&self, layer: usize, region: &Region) -> Result<bool, ClipError> {
        let tails = (self.tails)(layer);

        if tails.is_empty() {
            return Ok(false);
        }

        let tails: Vec<Polygon> = tails.iter().flat_map(Region::polygons).cloned().collect();
        let region: Vec<Polygon> = region.polygons().cloned().collect();

        Ok(!intersect(&region, &tails)?.is_empty())
    }
}
