// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TreeSupport3D.cpp (organic_draw_branches and recover_pending_branch_roofs) and
// Polygon.cpp (remove_small).

//! Turns branches into the areas of each layer.

use std::f64::consts::PI;
use std::slice;

use crabslicer_geometry::{Point, Polygon};
use crabslicer_slicing::{SliceError, SliceParams, SlicingMode, slice_mesh};
use crabslicer_toolpaths::ToolpathError;

use super::smoothing::smooth;
use super::solid::{Joint, round_branch};
use super::{Branch, Roof, Roofs, Settings, Volumes, area, circle, layer_of, moved, near, simplified, subtract_near};
use crate::smooth::smooth_outward;
use crate::{Model, SupportAreas, for_each, intersect, subtract, subtract_safely, unite};

/// A branch by its layer and its number in it.
type Spot = (usize, usize);

/// A way from one fork to the next, from the lowest place up.
struct Limb {
    path: Vec<Spot>,

    /// Nothing holds it but the bed or the model.
    is_lowest: bool,

    /// It holds a part of the model rather than another limb.
    has_tip: bool,
}

/// What there is of trees in a layer.
#[derive(Clone, Debug, Default)]
struct Slice {
    areas: Vec<Polygon>,

    /// Where they stand on the model.
    contacts: Vec<Polygon>,

    /// How many parts these are of.
    parts: usize,
}

/// Some layers of a tree, of which the first one has this number.
#[derive(Default)]
struct Slices {
    first: usize,
    layers: Vec<Slice>,
}

impl Slice {
    fn add(&mut self, mut areas: Vec<Polygon>, mut contacts: Vec<Polygon>) {
        if !areas.is_empty() || !contacts.is_empty() {
            self.parts += 1;
            self.areas.append(&mut areas);
            self.contacts.append(&mut contacts);
        }
    }

    fn unite(&mut self) -> Result<(), ToolpathError> {
        if self.parts > 1 {
            self.areas = unite(&self.areas)?;
            self.contacts = unite(&self.contacts)?;
            self.parts = 1;
        }

        Ok(())
    }
}

impl Slices {
    fn add(&mut self, first: usize, layers: Vec<Vec<Polygon>>, contacts: Vec<Polygon>) {
        if layers.is_empty() {
            return;
        }

        if self.layers.is_empty() {
            self.first = first;
        }

        let missing = self.first.saturating_sub(first);
        self.layers.splice(0..0, (0..missing).map(|_| Slice::default()));
        self.first -= missing;

        let start = first - self.first;
        let count = self.layers.len().max(start + layers.len());
        self.layers.resize_with(count, Slice::default);

        // Only the lowest layer can stand on something.
        let mut contacts = Some(contacts);

        for (slice, areas) in self.layers[start..].iter_mut().zip(layers) {
            slice.add(areas, contacts.take().unwrap_or_default());
        }
    }
}

struct Drawing<'a> {
    layers: &'a [Vec<Branch>],
    settings: &'a Settings,
    volumes: &'a Volumes<'a>,
    bed: Option<Polygon>,
    is_cancelled: &'a (dyn Fn() -> bool + Sync),
}

pub(super) fn draw(
    model: &Model,
    mut layers: Vec<Vec<Branch>>,
    settings: &Settings,
    volumes: &Volumes,
    mut roofs: Roofs,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<SupportAreas, ToolpathError> {
    let below = find_below(&layers);
    smooth(&mut layers, &below, settings, volumes, is_cancelled)?;

    let bed = (!model.bed.is_empty()).then(|| Polygon::new(model.bed.to_vec()));
    let drawing = Drawing { layers: &layers, settings, volumes, bed, is_cancelled };
    let trees = find_trees(&layers, &below);
    let drawn = for_each(trees.len(), |index| drawing.draw_tree(&trees[index]))?;
    let mut slices: Vec<Slice> = Vec::new();

    for (tree, own) in drawn {
        if settings.top_interface_layers > 0 {
            own.into_iter().for_each(|roof| roofs.add(roof));
        }

        slices.resize_with(slices.len().max(tree.first + tree.layers.len()), Slice::default);

        for (slice, own) in slices[tree.first..].iter_mut().zip(tree.layers) {
            slice.add(own.areas, own.contacts);
        }
    }

    // With a raft, its top holds what they would.
    let on_bed = if settings.layers_below_model() > 0 { Vec::new() } else { drawing.tips_on_bed()? };

    if !on_bed.is_empty() {
        slices.resize_with(slices.len().max(1), Slice::default);
        slices[0].add(on_bed, Vec::new());
    }

    // There are as many layers as there are of branches.
    slices.resize_with(layers.len(), Slice::default);

    let finished = for_each(slices.len(), |layer| {
        if is_cancelled() {
            return Err(ToolpathError::Cancelled);
        }

        finish(slices[layer].clone(), &roofs.contacts[layer], settings)
    })?;

    let listed = |layers: Vec<Vec<Polygon>>| {
        let layers = layers.into_iter().enumerate().filter(|(_, areas)| !areas.is_empty());

        layers.map(|(layer, areas)| layer_of(settings, layer, areas)).collect()
    };

    let (between, contacts) = finished.into_iter().unzip();

    Ok(SupportAreas {
        top_contacts: listed(roofs.contacts),
        bottom_contacts: listed(contacts),
        between: listed(between),
        dense: listed(roofs.dense),
        ..SupportAreas::default()
    })
}

/// For each branch, the one that holds it.
fn find_below(layers: &[Vec<Branch>]) -> Vec<Vec<Option<usize>>> {
    let mut below: Vec<Vec<Option<usize>>> = layers.iter().map(|branches| vec![None; branches.len()]).collect();

    for (layer, branches) in layers.iter().enumerate() {
        for (index, branch) in branches.iter().enumerate() {
            for &above in &branch.above {
                if layers[layer + 1][above].state.place.is_some() {
                    below[layer + 1][above].get_or_insert(index);
                }
            }
        }
    }

    below
}

fn find_trees(layers: &[Vec<Branch>], below: &[Vec<Option<usize>>]) -> Vec<Vec<Limb>> {
    let mut trees = Vec::new();

    for (layer, branches) in layers.iter().enumerate() {
        for (index, branch) in branches.iter().enumerate() {
            if below[layer][index].is_some() || branch.above.is_empty() {
                continue;
            }

            let mut limbs = Vec::new();
            add_limbs(layers, (layer, index), &mut limbs, true);
            trees.push(limbs);
        }
    }

    trees
}

/// Adds all limbs that begin at a fork, each followed by those that it holds.
fn add_limbs(layers: &[Vec<Branch>], fork: Spot, limbs: &mut Vec<Limb>, is_lowest: bool) {
    let above = |(layer, index): Spot| &layers[layer][index].above[..];

    for &first in above(fork) {
        let mut spot = (fork.0 + 1, first);
        let mut path = vec![fork, spot];

        while let &[next] = above(spot) {
            spot = (spot.0 + 1, next);
            path.push(spot);
        }

        let has_tip = above(spot).is_empty();
        limbs.push(Limb { path, is_lowest, has_tip });

        if !has_tip {
            add_limbs(layers, spot, limbs, false);
        }
    }
}

/// What is between the contacts and the contacts below, in a layer.
fn finish(
    mut slice: Slice,
    top: &[Polygon],
    settings: &Settings,
) -> Result<(Vec<Polygon>, Vec<Polygon>), ToolpathError> {
    /// How far the outline may be off, in millimetres.
    const TOLERANCE: f64 = 0.03;

    slice.unite()?;
    let Slice { mut areas, mut contacts, .. } = slice;

    if !areas.is_empty() {
        let tolerance = settings.scale.scaled(TOLERANCE).min(settings.resolution as f64);
        let smoothed = smooth_outward(unite(&areas)?, settings.line_width, settings.scale);
        areas = simplified(&smoothed, tolerance)?;
    }

    if !top.is_empty() && !areas.is_empty() {
        areas = subtract(&areas, top)?;

        if !contacts.is_empty() {
            contacts = subtract(&contacts, top)?;
        }
    }

    if !contacts.is_empty() {
        areas = subtract(&areas, &contacts)?;
    }

    if !areas.is_empty() {
        areas = unite(&areas)?;
    }

    Ok((areas, contacts))
}

impl Drawing<'_> {
    fn branch(&self, (layer, index): Spot) -> &Branch {
        &self.layers[layer][index]
    }

    /// Without what is too small to be there.
    fn kept(&self, mut polygons: Vec<Polygon>) -> Vec<Polygon> {
        let least = self.settings.tiny_area();
        polygons.retain(|polygon| polygon.area().abs() >= least);

        polygons
    }

    fn on_bed(&self, polygons: Vec<Polygon>) -> Result<Vec<Polygon>, ToolpathError> {
        /// How much the bed grows, so that sides that all but coincide leave no slivers. In units.
        const SAFETY_OFFSET: f32 = 10.0;

        let Some(bed) = &self.bed else {
            return Ok(polygons);
        };

        let bed = crabslicer_clipper::offset_polygon(bed, SAFETY_OFFSET, Default::default())?;

        Ok(intersect(&polygons, &bed)?)
    }

    fn draw_tree(&self, limbs: &[Limb]) -> Result<(Slices, Vec<Roof>), ToolpathError> {
        let mut slices = Slices::default();
        let mut roofs = Vec::new();

        for limb in limbs {
            if (self.is_cancelled)() {
                return Err(ToolpathError::Cancelled);
            }

            self.draw_limb(limb, &mut slices, &mut roofs)?;
        }

        for slice in &mut slices.layers {
            slice.unite()?;
        }

        Ok((slices, roofs))
    }

    fn draw_limb(&self, limb: &Limb, slices: &mut Slices, roofs: &mut Vec<Roof>) -> Result<(), ToolpathError> {
        let settings = self.settings;
        let (lowest, highest) = (limb.path[0], limb.path[limb.path.len() - 1]);

        let joints: Vec<Joint> = limb
            .path
            .iter()
            .map(|&spot| {
                let state = &self.branch(spot).state;
                let Point { x, y } = state.place.unwrap_or_default();
                let mm = settings.scale.mm_per_unit();

                Joint {
                    place: [x as f64 * mm, y as f64 * mm, settings.top(spot.0)],
                    radius: state.radius(settings) as f32 * mm as f32,
                }
            })
            .collect();

        let (mesh, [bottom, top]) = round_branch(&joints, limb.is_lowest && lowest.0 == 0);

        let mut first = if limb.is_lowest { lowest.0 } else { lowest.0.min(settings.layer_from(bottom.into())) };
        let last = if limb.has_tip { highest.0 } else { highest.0.max(settings.layer_up_to(top.into())) };
        let middles = (first..=last).map(|layer| (0.5 * (settings.bottom(layer) + settings.top(layer))) as f32);
        let middles: Vec<f32> = middles.collect();
        let params = SliceParams { scale: settings.scale, mode: SlicingMode::Positive, ..SliceParams::default() };

        let mut layers = slice_mesh(&mesh, &middles, &params, self.is_cancelled).map_err(|error| match error {
            SliceError::Cancelled => ToolpathError::Cancelled,
            _ => ToolpathError::OutOfRange,
        })?;

        for (index, areas) in layers.iter_mut().enumerate() {
            let collision = self.volumes.collision(0, first + index, true)?;
            let free = subtract_safely(areas, &near(&collision, areas, 0))?;
            *areas = self.kept(self.on_bed(free)?);
        }

        let Some(empty) = layers.iter().position(|areas| !areas.is_empty()) else {
            return Ok(());
        };

        layers.drain(..empty);
        first += empty;

        let mut contacts = Vec::new();

        if limb.is_lowest {
            let own = layers[0].clone();
            let mut extra = Vec::new();

            if !self.branch(lowest).state.stands_well && first > 0 {
                extra = self.go_further_down(lowest, first, &own)?;
            }

            contacts = self.contacts(lowest, first, &own, &extra)?;
            first -= extra.len();
            layers.splice(0..0, extra.into_iter().rev());
        }

        self.add_roofs(limb, first, &mut layers, roofs);

        while layers.last().is_some_and(Vec::is_empty) {
            layers.pop();
        }

        slices.add(first, layers, contacts);

        Ok(())
    }

    /// Brings a branch that stands on no flat part of the model down beside it. Gives the highest layer first.
    fn go_further_down(&self, lowest: Spot, first: usize, own: &[Polygon]) -> Result<Vec<Vec<Polygon>>, ToolpathError> {
        /// As many times as its radius.
        const MOST: i64 = 5;

        let settings = self.settings;
        let state = &self.branch(lowest).state;
        let radius = state.radius(settings);
        let most = if state.is_lost { first } else { (MOST * radius / settings.layer_height) as usize };
        let circle = |radius: i64| PI * radius as f64 * radius as f64;

        // With less than this, it is no longer a branch.
        let least = (0.2 * PI * (radius as f64 * radius as f64)).max(0.5 * circle(settings.branch_radius));
        let mut extra: Vec<Vec<Polygon>> = Vec::new();

        for layer in (first.saturating_sub(most)..first).rev() {
            let beside = if layer + 1 == first { first } else { layer };
            let collision = self.volumes.collision(0, beside, false)?;
            let above = extra.last().map_or(own, Vec::as_slice);
            let rest = self.kept(subtract_safely(above, &near(&collision, above, 0))?);

            if area(&rest) < least {
                break;
            }

            extra.push(rest);
        }

        Ok(extra)
    }

    /// Where a branch stands on the model. `own` is its first layer, and `extra` has those further down.
    fn contacts(
        &self,
        lowest: Spot,
        first: usize,
        own: &[Polygon],
        extra: &[Vec<Polygon>],
    ) -> Result<Vec<Polygon>, ToolpathError> {
        let settings = self.settings;
        let stands_well = self.branch(lowest).state.stands_well;

        if settings.bottom_interface_layers == 0 || (!stands_well && first == 0) {
            return Ok(Vec::new());
        }

        let on_model = settings.stands_on_model && first > 0;
        let has_gap = settings.bottom_gap > 0;
        let area = extra.last().map_or(own, Vec::as_slice);

        let contacts = if on_model && has_gap {
            if extra.is_empty() { own.to_vec() } else { self.on_bed(area.to_vec())? }
        } else {
            let places = self.volumes.placeable(0, first)?;
            let places = crabslicer_clipper::offset_polygons(&near(&places, area, 0), 10.0, Default::default())?;

            intersect(area, &places)?
        };

        let contacts = self.kept(contacts);

        Ok(if contacts.is_empty() && on_model { own.to_vec() } else { contacts })
    }

    /// Makes dense layers of the top of a branch that has too few of them.
    fn add_roofs(&self, limb: &Limb, first: usize, layers: &mut [Vec<Polygon>], roofs: &mut Vec<Roof>) {
        let most = self.settings.top_interface_layers;

        if most == 0 {
            return;
        }

        for &(layer, index) in limb.path.iter().rev() {
            let state = &self.branch((layer, index)).state;

            if state.missing_roofs == 0 {
                break;
            }

            let Some(areas) = layer.checked_sub(first).and_then(|index| layers.get_mut(index)) else {
                continue;
            };

            if !areas.is_empty() && state.roof_depth <= most {
                roofs.push(Roof { layer, depth: state.roof_depth, areas: std::mem::take(areas) });
            }
        }
    }

    /// Tips in the first layer, which are no branches.
    fn tips_on_bed(&self) -> Result<Vec<Polygon>, ToolpathError> {
        const CORNERS: usize = 25;

        let mut tips = Vec::new();

        for Branch { state, above, .. } in self.layers.first().into_iter().flatten() {
            if let Some(place) = state.place
                && above.is_empty()
                && state.is_to_bed
                && state.holds_roof
            {
                tips.push(moved(&circle(state.radius(self.settings) as f64, CORNERS), place));
            }
        }

        if tips.is_empty() {
            return Ok(tips);
        }

        let free = subtract_near(&unite(&tips)?, &self.volumes.collision(0, 0, true)?)?;

        match &self.bed {
            Some(bed) => Ok(intersect(&free, slice::from_ref(bed))?),
            None => Ok(free),
        }
    }
}
