// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: SupportCommon.cpp (generate_support_layers, generate_support_toolpaths,
// fill_expolygons_with_sheath_generate_paths and draw_perimeters) and SupportParameters.hpp.

//! The lines that supports are printed with.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};

use crabslicer_clipper::{Corner, FillRule, offset_polygons, offset_polygons_to_regions, offset_to_regions, unite};
use crabslicer_geometry::{Point, Polygon, Region};
use crabslicer_toolpaths::{Flow, SupportFilling, SupportPattern, ToolpathError, shorten};

use crate::dropped::draw_branches;
use crate::interfaces::{Interface, RaftLayer, fit_first_layer, make_raft, split_interfaces};
use crate::params::{Densities, RaftHeights, Sizes};
use crate::thinning::thin_over;
use crate::trees::draw_walls;
use crate::{CLOSE, EPSILON, InterfacePattern, Model, ShapeStyle, SupportAreas, SupportLayer, SupportParams, TreeKind};
use crate::{for_each, intersect, subtract};

/// How much polygons grow so that those that all but touch become one, in units.
const SAFETY_OFFSET: f32 = 10.0;

/// With more than this, there is no room for lines that go along the outline.
const MOST_FOR_SPARSE: f64 = 0.95;

/// How much of the spacing is between the start and the end of a wall.
pub(crate) const SEAM_GAP: f64 = 0.15;

/// A layer as it is printed. Its parts may be of different heights, which all end at the top.
#[derive(Clone, Debug, PartialEq)]
pub struct PrintedSupport {
    /// In millimetres.
    pub top: f64,

    /// That of the lowest part.
    pub height: f64,

    /// Those that are higher come first.
    pub parts: Vec<SupportPart>,

    /// What the support covers. As in OrcaSlicer, this is not known of a raft below its contact, and for trees that are
    /// not organic it is without dense layers.
    pub areas: Vec<Region>,

    /// Only of trees that are not organic: what this covers if it is the lowest layer.
    pub outline: Option<Vec<Region>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupportPart {
    pub lines: Vec<SupportLine>,

    /// Whether a line may be printed from its end to its start.
    pub is_reversible: bool,

    /// Whether the lines must be printed in this order.
    pub keeps_order: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupportLine {
    /// Of a dense layer next to the model.
    pub is_dense: bool,

    /// It ends where it starts, and may start anywhere.
    pub is_loop: bool,

    /// Each starts where the one before it ends. Most lines have only one.
    pub pieces: Vec<SupportPiece>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupportPiece {
    pub flow: Flow,
    pub path: Vec<Point>,
}

/// Draws the lines in the areas from [`crate::find_support_areas`], from the lowest layer up.
///
/// `is_cancelled` is asked now and then, possibly from several threads.
pub fn draw_supports(
    model: &Model,
    mut areas: SupportAreas,
    params: &SupportParams,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<PrintedSupport>, ToolpathError> {
    model.check(params)?;

    if let Some(tree) = params.tree.as_ref().filter(|tree| tree.kind != TreeKind::Organic) {
        return draw_branches(model, &areas.branches, params, tree, is_cancelled);
    }

    // Trees without dense layers have no contacts.
    let is_empty = match params.tree {
        Some(_) => areas.between.is_empty() && areas.top_contacts.is_empty() && areas.dense.is_empty(),
        None => areas.top_contacts.is_empty(),
    };

    if is_empty || model.layers.is_empty() {
        return Ok(Vec::new());
    }

    // Where the support of one part ends as high as that of another begins, but for rounding, the upper one has no height.
    for layers in [&mut areas.top_contacts, &mut areas.bottom_contacts, &mut areas.between] {
        layers.retain(|layer| layer.height > EPSILON);
    }

    let sizes = Sizes::new(params, model)?;
    let densities = Densities::new(params);
    let mut interfaces = split_interfaces(&mut areas, params, &densities)?;
    let raft = make_raft(params, &sizes, &areas, &interfaces)?;

    if raft.is_empty() {
        fit_first_layer(model, params, &sizes, &mut areas, &mut interfaces)?;
    }

    let mut lists = Lists::new(areas, interfaces, raft);
    let printed = lists.align();

    if params.tree.is_some() && !model.bed.is_empty() {
        lists.stay_on(&Polygon::new(model.bed.to_vec()))?;
    }

    let drawing = Drawing::new(params, &sizes, densities);

    // OrcaSlicer counts on all layers of the raft being printed, and so leaves out others where one of them is empty.
    let raft_count = lists.raft.len().min(printed.len());

    let raft = for_each(raft_count, |index| {
        let Printed { top, height, interface } = printed[index];

        Ok(PrintedSupport {
            top,
            height,
            parts: drawing.draw_raft(&lists, index, top, interface)?,
            areas: Vec::new(),
            outline: None,
        })
    })?;

    let printed = &printed[raft_count..];

    let drawn = for_each(printed.len(), |index| {
        if is_cancelled() {
            return Err(ToolpathError::Cancelled);
        }

        drawing.draw(&lists, &printed[index], raft_count + index)
    })?;

    let mut layers = Vec::with_capacity(drawn.len());

    // What is thinned below depends on what other layers cover in the end.
    for (slots, areas) in drawn {
        let mut parts = Vec::new();

        for slot in slots {
            if let Some((kind, index)) = slot.source {
                lists.layer_mut(kind, index).areas.clone_from(&slot.layer.areas);
            }

            if !slot.is_empty() {
                parts.push(slot);
            }
        }

        layers.push((parts, areas));
    }

    let others = for_each(layers.len(), |index| {
        if is_cancelled() {
            return Err(ToolpathError::Cancelled);
        }

        let (slots, areas) = &layers[index];
        let Printed { top, height, .. } = printed[index];
        let mut parts = Vec::new();

        for slot in slots {
            let below = lists.beside(slot, top);

            for part in &slot.parts {
                let SupportPart { lines, is_reversible, keeps_order } = part.clone();
                let lines = if keeps_order { lines } else { thin_over(lines, top, &below, params.scale)? };

                if !lines.is_empty() {
                    parts.push(SupportPart { lines, is_reversible, keeps_order });
                }
            }
        }

        Ok(PrintedSupport { top, height, parts, areas: areas.clone(), outline: None })
    })?;

    Ok(raft.into_iter().chain(others).collect())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    BottomContact,
    TopContact,
    Interface,
    Base,
}

impl Kind {
    /// In the order in which their lines are printed where they are as high.
    const ALL: [Self; 4] = [Self::BottomContact, Self::TopContact, Self::Interface, Self::Base];
}

/// A layer that is printed in one go.
struct Printed {
    top: f64,
    height: f64,

    /// Which of the dense layers it is, which decides their direction.
    interface: usize,
}

/// The layers of each kind, in the order of [`Kind::ALL`].
struct Lists {
    layers: [Vec<SupportLayer>; 4],
    are_bottom: Vec<bool>,

    /// Below its contact.
    raft: Vec<RaftLayer>,
}

impl Lists {
    fn new(areas: SupportAreas, interfaces: Vec<Interface>, raft: Vec<RaftLayer>) -> Self {
        let are_bottom = interfaces.iter().map(|interface| interface.is_bottom).collect();
        let interfaces = interfaces.into_iter().map(|interface| interface.layer).collect();

        Self { layers: [areas.bottom_contacts, areas.top_contacts, interfaces, areas.between], are_bottom, raft }
    }

    fn of(&self, kind: Kind) -> &[SupportLayer] {
        &self.layers[kind as usize]
    }

    fn layer_mut(&mut self, kind: Kind, index: usize) -> &mut SupportLayer {
        &mut self.layers[kind as usize][index]
    }

    fn at(&self, (kind, index): (Option<Kind>, usize)) -> &SupportLayer {
        match kind {
            Some(kind) => &self.of(kind)[index],
            None => &self.raft[index].layer,
        }
    }

    /// The first layer of a kind that is as high or higher.
    fn first_from(&self, kind: Kind, top: f64) -> usize {
        self.of(kind).partition_point(|layer| layer.top < top - EPSILON)
    }

    /// Gives layers that are all but as high as each other the same top, and tells which there are to print.
    fn align(&mut self) -> Vec<Printed> {
        /// Of the raft, or of one of the other lists.
        type Place = (Option<Kind>, usize);

        let of_raft = (0..self.raft.len()).map(|index| (None, index));

        let others =
            Kind::ALL.into_iter().flat_map(|kind| (0..self.of(kind).len()).map(move |index| (Some(kind), index)));

        let mut all: Vec<Place> = of_raft.chain(others).collect();
        all.sort_by(|&a, &b| compare(self.at(a), self.at(b)));

        let mut printed: Vec<Printed> = Vec::new();
        let mut next_interface = 0;
        let mut rest = &all[..];

        while let Some(&place) = rest.first() {
            let lowest = self.at(place).top;
            let count = rest.iter().take_while(|&&place| self.at(place).top <= lowest + EPSILON).count();
            let (group, others) = rest.split_at(count);
            rest = others;

            let top = 0.5 * (lowest + self.at(group[count - 1]).top);
            let mut height = f64::MAX;
            let mut is_empty = true;
            let mut dense = 0;
            let mut contact_bottom = None;

            for &(kind, index) in group {
                let (layer, is_dense) = match kind {
                    Some(kind) => (self.layer_mut(kind, index), kind != Kind::Base),
                    None => {
                        let RaftLayer { layer, is_dense, .. } = &mut self.raft[index];

                        (layer, *is_dense)
                    }
                };

                layer.top = top;
                height = height.min(layer.height);

                if layer.areas.is_empty() {
                    continue;
                }

                is_empty = false;
                dense += usize::from(is_dense);

                if kind == Some(Kind::TopContact) {
                    contact_bottom = Some(layer.bottom);
                }
            }

            if is_empty {
                continue;
            }

            // A contact by itself goes across the layer that it lies on.
            let interface = match contact_bottom.filter(|_| dense == 1) {
                Some(bottom) => {
                    let below = printed.iter().find(|layer| (layer.top - bottom).abs() < EPSILON);

                    below.map_or(next_interface, |below| below.interface + 1)
                }
                None => {
                    let own = next_interface;
                    next_interface += usize::from(dense > 0);

                    own
                }
            };

            printed.push(Printed { top, height, interface });
        }

        printed
    }

    fn stay_on(&mut self, bed: &Polygon) -> Result<(), ToolpathError> {
        let raft = self.raft.iter_mut().map(|raft| &mut raft.layer);

        for layer in self.layers.iter_mut().flatten().chain(raft) {
            layer.areas = intersect(&layer.areas, std::slice::from_ref(bed))?;
        }

        Ok(())
    }

    /// The layers that are partly as high as this one and end below it, from the lowest up.
    fn beside(&self, slot: &Slot, top: f64) -> Vec<&SupportLayer> {
        let bottom = slot.layer.printed_bottom() + EPSILON;
        let is_on_model = slot.source.is_some_and(|(kind, _)| kind == Kind::BottomContact);

        let kinds: &[Kind] =
            if is_on_model { &[Kind::TopContact, Kind::Base, Kind::Interface] } else { &[Kind::TopContact] };

        let mut beside = Vec::new();

        for &kind in kinds {
            let below = self.of(kind)[..self.first_from(kind, top)].iter().rev();
            beside.extend(below.take_while(|layer| layer.top > bottom));
        }

        beside.sort_by(|a, b| compare(a, b));

        beside
    }
}

/// Lower ones first, and of those with the same top the ones that begin further down.
fn compare(a: &SupportLayer, b: &SupportLayer) -> std::cmp::Ordering {
    a.top.total_cmp(&b.top).then(b.height.total_cmp(&a.height)).then(b.is_bridge.cmp(&a.is_bridge))
}

/// What is printed of one kind in a layer. It may move to another kind.
#[derive(Debug, Default)]
struct Slot {
    source: Option<(Kind, usize)>,
    layer: SupportLayer,

    /// Only this is filled, rather than all of it.
    to_fill: Option<Vec<Polygon>>,
    parts: Vec<SupportPart>,
}

impl Slot {
    fn is_empty(&self) -> bool {
        self.layer.areas.is_empty()
    }

    fn to_fill(&self) -> &[Polygon] {
        self.to_fill.as_deref().unwrap_or(&self.layer.areas)
    }

    fn can_merge(&self, other: &Self) -> bool {
        !self.is_empty()
            && !other.is_empty()
            && (self.layer.height - other.layer.height).abs() < EPSILON
            && self.layer.is_bridge == other.layer.is_bridge
    }

    /// Before anything of either is filled.
    fn merge(&mut self, other: &mut Self) -> Result<(), ToolpathError> {
        let united = |own: &[Polygon], other: &[Polygon]| {
            offset_polygons(&[own, other].concat(), SAFETY_OFFSET, Corner::default())
        };

        if self.to_fill.is_some() || other.to_fill.is_some() {
            self.to_fill = Some(united(self.to_fill(), other.to_fill())?);
            other.to_fill = None;
        }

        self.layer.areas = united(&self.layer.areas, &other.layer.areas)?;
        other.layer.areas.clear();

        Ok(())
    }

    fn leave_out(&mut self, other: &Self) -> Result<(), ToolpathError> {
        self.to_fill = Some(subtract(self.to_fill(), other.to_fill())?);

        Ok(())
    }
}

/// What the slots hold in the end, the highest first, and what they cover together.
type Drawn = ([Slot; 4], Vec<Region>);

/// How areas are filled.
#[derive(Clone, Copy)]
pub(crate) struct Look {
    pub pattern: SupportPattern,
    pub density: f64,
    pub angle: f32,

    /// The lines, and how far apart they would be at most. That is the same for all heights, so that they are in the
    /// same places.
    pub flow: Flow,
    pub spacing: f64,
    pub is_dense: bool,

    /// They go through the middle of what they fill.
    pub is_centered: bool,

    /// Those of a grid are joined in their own order.
    pub keeps_order: bool,
}

pub(crate) struct Drawing<'a> {
    params: &'a SupportParams,
    pub densities: Densities,
    pub contact_pattern: SupportPattern,
    pub base_pattern: SupportPattern,

    /// The direction of the lines, and the one across it, in radians.
    angle: f32,
    across: f32,

    raft: RaftHeights,
    raft_pattern: SupportPattern,
    raft_angles: RaftAngles,
}

/// The directions of the lines of a raft, in radians.
#[derive(Clone, Copy)]
struct RaftAngles {
    first: f32,
    base: f32,

    /// Dense layers turn from here to both sides in turns.
    dense: f32,
}

impl RaftAngles {
    fn new(raft: &RaftHeights, angle: f32, across: f32) -> Self {
        let turned = |angle: f32| (f64::from(angle) + 0.5 * std::f64::consts::PI) as f32;

        match (raft.base_layers, raft.dense_layers) {
            // So that the first layer of the model is laid across the contact.
            (2.., dense) if dense % 2 == 0 => Self { first: across, base: angle, dense: across + FRAC_PI_2 },
            (2.., _) => Self { first: across, base: angle, dense: across },
            (1, _) => Self { first: angle, base: 0.0, dense: turned(across) },
            (0, _) => Self { first: FRAC_PI_2, base: 0.0, dense: FRAC_PI_2 },
        }
    }
}

impl<'a> Drawing<'a> {
    pub fn new(params: &'a SupportParams, sizes: &Sizes, densities: Densities) -> Self {
        let pattern_for =
            |density: f64| if density > MOST_FOR_SPARSE { SupportPattern::Rectilinear } else { SupportPattern::Sparse };

        let (density, is_touching) = if params.top_interface_layers > 0 {
            (densities.top, sizes.touches_above)
        } else {
            (densities.bottom, sizes.touches_below)
        };

        let contact_pattern = match params.interface_pattern {
            InterfacePattern::Grid => SupportPattern::Grid,
            InterfacePattern::Interlaced => SupportPattern::Rectilinear,
            InterfacePattern::Concentric => SupportPattern::Concentric,
            InterfacePattern::Auto if is_touching => SupportPattern::Concentric,
            InterfacePattern::Auto | InterfacePattern::Rectilinear => pattern_for(density),
        };

        let base_pattern =
            if params.has_wall_everywhere() { SupportPattern::Rectilinear } else { pattern_for(densities.base) };

        let radians = |degrees: f64| PI * degrees as f32 / 180.0;
        let (angle, across) = (radians(params.angle), radians(params.angle + 90.0));

        Self {
            params,
            densities,
            contact_pattern,
            base_pattern,
            angle,
            across,
            raft: sizes.raft,
            raft_pattern: pattern_for(densities.raft),
            raft_angles: RaftAngles::new(&sizes.raft, angle, across),
        }
    }

    fn raft_angle(&self, interface: usize) -> f32 {
        self.raft_angles.dense + if interface % 2 == 1 { -FRAC_PI_4 } else { FRAC_PI_4 }
    }

    /// The lines of a layer of a raft below its contact.
    fn draw_raft(
        &self,
        lists: &Lists,
        index: usize,
        top: f64,
        interface: usize,
    ) -> Result<Vec<SupportPart>, ToolpathError> {
        let RaftLayer { layer, is_dense, columns } = &lists.raft[index];
        let flow = self.params.flow.with_height(layer.height as f32)?;
        let spacing = self.params.flow.spacing().into();

        if index == 0 {
            let flow = self.params.first_layer_flow;

            let look = Look {
                pattern: self.raft_pattern,
                density: self.params.first_layer_density * 0.01,
                angle: self.raft_angles.first,
                flow,
                spacing: flow.spacing().into(),
                is_dense: false,
                is_centered: false,
                keeps_order: false,
            };

            return self.fill_regions(&self.regions_in(&layer.areas, flow, true)?, &look, true, true);
        }

        // Trees have been drawn on the bed with the raft, and go through the rest of it.
        let trees = lists.of(Kind::Base).get(index).filter(|trees| (trees.top - top).abs() < EPSILON);
        let trees = trees.map_or(&[][..], |trees| &trees.areas);

        let without_trees = |areas: &[Polygon]| {
            if trees.is_empty() { Ok(areas.to_vec()) } else { subtract(areas, trees) }
        };

        let base = if *is_dense { columns } else { &layer.areas };
        let mut parts = Vec::new();

        if !base.is_empty() {
            let look = Look {
                pattern: self.base_pattern,
                density: self.densities.base,
                angle: self.raft_angles.base,
                flow,
                spacing,
                is_dense: false,
                is_centered: false,
                keeps_order: false,
            };

            let has_wall = self.has_wall();
            let regions = self.regions_in(&without_trees(base)?, flow, has_wall)?;

            parts.append(&mut self.fill_regions(&regions, &look, has_wall, false)?);
        }

        if !trees.is_empty() {
            let walls = self.params.tree.map_or(0, |tree| tree.walls);

            parts.append(&mut draw_walls(self.regions_in(trees, flow, true)?, flow, walls, self.params.scale)?);
        }

        if *is_dense {
            let look = Look {
                pattern: self.raft_pattern,
                density: self.densities.raft,
                angle: self.raft_angle(interface),
                flow,
                spacing,
                is_dense: true,
                is_centered: false,
                keeps_order: false,
            };

            let regions = self.regions_in(&without_trees(&layer.areas)?, flow, false)?;

            parts.append(&mut self.fill_regions(&regions, &look, false, false)?);
        }

        Ok(parts)
    }

    /// Whether there is a wall around the lines on any layer. Trees always have one.
    fn has_wall(&self) -> bool {
        self.params.has_wall || self.params.tree.is_some()
    }

    pub fn interface_angle(&self, interface: usize) -> f32 {
        match self.params.interface_pattern {
            InterfacePattern::Rectilinear if self.params.style == ShapeStyle::Snug => self.across - FRAC_PI_4,
            InterfacePattern::Interlaced if interface % 2 == 1 => self.across + FRAC_PI_4,
            InterfacePattern::Interlaced => self.across - FRAC_PI_4,
            InterfacePattern::Grid => self.angle,
            _ => self.across,
        }
    }

    fn base_angle(&self, index: usize) -> f32 {
        if self.params.is_crossed && index % 2 == 1 { self.across } else { self.angle }
    }

    fn draw(&self, lists: &Lists, printed: &Printed, index: usize) -> Result<Drawn, ToolpathError> {
        let mut slots = Kind::ALL.map(|kind| {
            let index = lists.first_from(kind, printed.top);

            match lists.of(kind).get(index).filter(|layer| layer.top < printed.top + EPSILON) {
                Some(layer) => Slot { source: Some((kind, index)), layer: layer.clone(), ..Slot::default() },
                None => Slot::default(),
            }
        });

        let interface_is_bottom = match slots[Kind::Interface as usize].source {
            Some((_, index)) => lists.are_bottom[index],
            None => false,
        };

        let is_contact_of_raft = self.raft.count() > 0
            && slots[Kind::TopContact as usize].source.is_some()
            && (slots[Kind::TopContact as usize].layer.top - self.raft.top).abs() < EPSILON;

        self.merge(&mut slots, interface_is_bottom, is_contact_of_raft)?;

        let has_top = self.params.top_interface_layers > 0;
        let has_bottom = self.params.bottom_interface_layers > 0;
        let [bottom, top, interface, base] = &mut slots;
        let direction = self.interface_angle(printed.interface);

        if is_contact_of_raft {
            let pattern = if has_top { self.contact_pattern } else { self.raft_pattern };

            self.fill_contact(top, pattern, Some((self.densities.raft, self.raft_angle(printed.interface))), index)?;
        } else {
            self.fill_dense(top, has_top.then_some((self.densities.top, direction)), index)?;
        }

        if self.params.tree.is_none() {
            self.fill_dense(bottom, has_bottom.then_some((self.densities.bottom, direction)), index)?;
        }

        let (is_wanted, density) =
            if interface_is_bottom { (has_bottom, self.densities.bottom) } else { (has_top, self.densities.top) };

        self.fill_dense(interface, is_wanted.then_some((density, direction)), index)?;
        self.fill_base(base, index)?;

        slots.sort_by(|a, b| b.layer.height.total_cmp(&a.layer.height));

        let all: Vec<Polygon> = slots.iter().flat_map(|slot| &slot.layer.areas).cloned().collect();
        let areas = if all.is_empty() { Vec::new() } else { unite(&all, FillRule::NonZero)? };

        Ok((slots, areas))
    }

    /// Makes one of what is printed in the same way, and keeps the rest apart, as the contact of a raft.
    fn merge(
        &self,
        slots: &mut [Slot; 4],
        interface_is_bottom: bool,
        is_contact_of_raft: bool,
    ) -> Result<(), ToolpathError> {
        let has_top = self.params.top_interface_layers > 0;
        let has_bottom = self.params.bottom_interface_layers > 0;
        let [bottom, top, interface, base] = slots;

        if is_contact_of_raft {
            // It has lines of its own.
        } else if has_top {
            if top.can_merge(interface) {
                top.merge(interface)?;
            }
        } else if base.can_merge(top) {
            base.merge(top)?;
        } else if base.is_empty() {
            *base = std::mem::take(top);
        }

        // Those of trees only tell where there are dense layers.
        if self.params.tree.is_some() {
            return Ok(());
        }

        if !has_bottom {
            if base.can_merge(bottom) {
                base.merge(bottom)?;
            } else if base.is_empty() && !bottom.is_empty() && !bottom.layer.is_bridge {
                *base = std::mem::take(bottom);
            }
        } else if bottom.can_merge(top) && !is_contact_of_raft {
            if has_top {
                top.merge(bottom)?;
            } else {
                top.leave_out(bottom)?;
            }
        } else if bottom.can_merge(interface) {
            if interface_is_bottom {
                bottom.merge(interface)?;
            } else {
                bottom.leave_out(interface)?;
            }
        }

        Ok(())
    }

    /// Fills a contact or an interface. Where no dense layers are wanted, it is filled as the others are.
    fn fill_dense(&self, slot: &mut Slot, wanted: Option<(f64, f32)>, index: usize) -> Result<(), ToolpathError> {
        self.fill_contact(slot, self.contact_pattern, wanted, index)
    }

    fn fill_contact(
        &self,
        slot: &mut Slot,
        pattern: SupportPattern,
        wanted: Option<(f64, f32)>,
        index: usize,
    ) -> Result<(), ToolpathError> {
        if slot.is_empty() || slot.to_fill().is_empty() {
            return Ok(());
        }

        let height = slot.layer.height as f32;
        let flow = if slot.layer.is_bridge { Flow::bridge(height)? } else { self.params.flow.with_height(height)? };
        let (density, angle) = wanted.unwrap_or((self.densities.base, self.base_angle(index)));

        let look = Look {
            pattern,
            density,
            angle,
            flow,
            spacing: self.params.flow.spacing().into(),
            is_dense: wanted.is_some(),
            is_centered: false,
            keeps_order: false,
        };

        let regions = offset_polygons_to_regions(slot.to_fill(), SAFETY_OFFSET, Corner::default())?;
        let mut lines = Vec::new();

        for region in &regions {
            self.fill(region, &look, &mut lines)?;
        }

        slot.parts.push(SupportPart { lines, is_reversible: true, keeps_order: false });

        Ok(())
    }

    fn fill_base(&self, slot: &mut Slot, index: usize) -> Result<(), ToolpathError> {
        if slot.is_empty() || slot.to_fill().is_empty() {
            return Ok(());
        }

        let is_on_bed = slot.layer.bottom < EPSILON;

        let look = if is_on_bed {
            let flow = self.params.first_layer_flow;

            Look {
                pattern: SupportPattern::Rectilinear,
                density: self.params.first_layer_density * 0.01,
                angle: self.across,
                flow,
                spacing: flow.spacing().into(),
                is_dense: false,
                is_centered: false,
                keeps_order: false,
            }
        } else {
            Look {
                pattern: self.base_pattern,
                density: self.densities.base,
                angle: self.base_angle(index),
                flow: self.params.flow.with_height(slot.layer.height as f32)?,
                spacing: self.params.flow.spacing().into(),
                is_dense: false,
                is_centered: false,
                keeps_order: false,
            }
        };

        let hollow = self.params.tree.filter(|tree| !is_on_bed && !tree.is_filled);
        let has_wall = is_on_bed || self.has_wall();
        let regions = self.regions_in(slot.to_fill(), look.flow, has_wall)?;

        // On the bed, the wall comes first.
        slot.parts = match hollow {
            Some(tree) => draw_walls(regions, look.flow, tree.walls, self.params.scale)?,
            None => self.fill_regions(&regions, &look, has_wall, is_on_bed)?,
        };

        Ok(())
    }

    /// Where the middle of a line can be.
    pub fn regions_in(&self, areas: &[Polygon], flow: Flow, has_wall: bool) -> Result<Vec<Region>, ToolpathError> {
        let width = flow.scaled_width(self.params.scale) as f64;
        let inwards = if has_wall { (f64::from(CLOSE) + 0.5 * width) as f32 } else { CLOSE };
        let grown = offset_polygons(areas, CLOSE, Corner::default())?;

        Ok(offset_polygons_to_regions(&grown, -inwards, Corner::default())?)
    }

    fn fill_regions(
        &self,
        regions: &[Region],
        look: &Look,
        has_wall: bool,
        keeps_order: bool,
    ) -> Result<Vec<SupportPart>, ToolpathError> {
        let mut parts = Vec::new();
        let mut free = Vec::new();

        for region in regions {
            let mut lines = Vec::new();

            if has_wall {
                self.fill_with_wall(region, look, &mut lines)?;
            } else {
                self.fill(region, look, &mut lines)?;
            }

            if keeps_order && !lines.is_empty() {
                parts.push(SupportPart { lines, is_reversible: false, keeps_order: true });
            } else {
                free.append(&mut lines);
            }
        }

        if !free.is_empty() {
            parts.push(SupportPart { lines: free, is_reversible: true, keeps_order: false });
        }

        Ok(parts)
    }

    pub fn fill_with_wall(
        &self,
        region: &Region,
        look: &Look,
        lines: &mut Vec<SupportLine>,
    ) -> Result<(), ToolpathError> {
        let spacing = look.flow.scaled_spacing(self.params.scale) as f64;

        lines.extend(perimeters(region, spacing * SEAM_GAP).filter_map(|path| look.line(path)));

        for inside in offset_to_regions(std::slice::from_ref(region), (-0.4 * spacing) as f32, Corner::default())? {
            self.fill(&inside, look, lines)?;
        }

        Ok(())
    }

    pub fn fill(&self, region: &Region, look: &Look, lines: &mut Vec<SupportLine>) -> Result<(), ToolpathError> {
        let filling = SupportFilling {
            scale: self.params.scale,
            pattern: look.pattern,
            spacing: look.spacing,
            density: look.density as f32,
            angle: look.angle,
            layer: None,
            is_centered: look.is_centered,
            keeps_order: look.keeps_order,
        };

        lines.extend(filling.fill(region)?.into_iter().filter_map(|path| look.line(path)));

        Ok(())
    }
}

impl Look {
    /// `None` for a path without any length.
    pub fn line(&self, path: Vec<Point>) -> Option<SupportLine> {
        SupportLine::new(path, self.flow, self.is_dense)
    }
}

impl SupportLine {
    /// `None` for a path without any length.
    pub(crate) fn new(path: Vec<Point>, flow: Flow, is_dense: bool) -> Option<Self> {
        (path.len() > 1).then(|| Self { is_dense, is_loop: false, pieces: vec![SupportPiece { flow, path }] })
    }

    /// The same for the whole of a contour, without a gap.
    pub(crate) fn around(polygon: &Polygon, flow: Flow, is_dense: bool) -> Option<Self> {
        let path = polygon.points.iter().chain(polygon.points.first()).copied().collect();

        (polygon.points.len() > 2).then(|| Self { is_dense, is_loop: true, pieces: vec![SupportPiece { flow, path }] })
    }
}

/// The outline and the holes as paths that go counter-clockwise, each `gap` shorter than all around.
pub(crate) fn perimeters(region: &Region, gap: f64) -> impl Iterator<Item = Vec<Point>> {
    region.polygons().enumerate().map(move |(index, polygon)| {
        let mut path = polygon.points.clone();
        path.extend(polygon.points.first());

        if index > 0 {
            path.reverse();
        }

        shorten(&mut path, gap);

        path
    })
}
