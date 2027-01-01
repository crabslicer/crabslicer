// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: SupportCommon.cpp (generate_support_layers, generate_support_toolpaths,
// fill_expolygons_with_sheath_generate_paths and draw_perimeters) and SupportParameters.hpp.

//! The lines that supports are printed with.

use std::f32::consts::PI;

use crabslicer_clipper::{Corner, FillRule, offset_polygons, offset_polygons_to_regions, offset_to_regions, unite};
use crabslicer_geometry::{Point, Polygon, Region};
use crabslicer_toolpaths::{Flow, SupportFilling, SupportPattern, ToolpathError, shorten};

use crate::interfaces::{Interface, fit_first_layer, split_interfaces};
use crate::params::{Densities, Sizes};
use crate::thinning::thin_over;
use crate::trees::draw_walls;
use crate::{CLOSE, EPSILON, InterfacePattern, Model, ShapeStyle, SupportAreas, SupportLayer, SupportParams};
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

    /// What the support covers.
    pub areas: Vec<Region>,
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
    params.check()?;
    model.check()?;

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

    let densities = Densities::new(params);
    let mut interfaces = split_interfaces(&mut areas, params, &densities)?;
    fit_first_layer(model, params, &mut areas, &mut interfaces)?;

    let mut lists = Lists::new(areas, interfaces);
    let printed = lists.align();

    if params.tree.is_some() && !model.bed.is_empty() {
        lists.stay_on(&Polygon::new(model.bed.to_vec()))?;
    }

    let drawing = Drawing::new(model, params, densities)?;

    let drawn = for_each(printed.len(), |index| {
        if is_cancelled() {
            return Err(ToolpathError::Cancelled);
        }

        drawing.draw(&lists, &printed[index], index)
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

    for_each(layers.len(), |index| {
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

        Ok(PrintedSupport { top, height, parts, areas: areas.clone() })
    })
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
}

impl Lists {
    fn new(areas: SupportAreas, interfaces: Vec<Interface>) -> Self {
        let are_bottom = interfaces.iter().map(|interface| interface.is_bottom).collect();
        let interfaces = interfaces.into_iter().map(|interface| interface.layer).collect();

        Self { layers: [areas.bottom_contacts, areas.top_contacts, interfaces, areas.between], are_bottom }
    }

    fn of(&self, kind: Kind) -> &[SupportLayer] {
        &self.layers[kind as usize]
    }

    fn layer_mut(&mut self, kind: Kind, index: usize) -> &mut SupportLayer {
        &mut self.layers[kind as usize][index]
    }

    /// The first layer of a kind that is as high or higher.
    fn first_from(&self, kind: Kind, top: f64) -> usize {
        self.of(kind).partition_point(|layer| layer.top < top - EPSILON)
    }

    /// Gives layers that are all but as high as each other the same top, and tells which there are to print.
    fn align(&mut self) -> Vec<Printed> {
        let mut all: Vec<(Kind, usize)> =
            Kind::ALL.into_iter().flat_map(|kind| (0..self.of(kind).len()).map(move |index| (kind, index))).collect();

        all.sort_by(|&a, &b| compare(&self.of(a.0)[a.1], &self.of(b.0)[b.1]));

        let mut printed: Vec<Printed> = Vec::new();
        let mut next_interface = 0;
        let mut rest = &all[..];

        while let Some(&(kind, index)) = rest.first() {
            let lowest = self.of(kind)[index].top;
            let count = rest.iter().take_while(|&&(kind, index)| self.of(kind)[index].top <= lowest + EPSILON).count();
            let (group, others) = rest.split_at(count);
            rest = others;

            let (kind, index) = group[count - 1];
            let top = 0.5 * (lowest + self.of(kind)[index].top);
            let mut height = f64::MAX;
            let mut is_empty = true;
            let mut dense = 0;
            let mut contact_bottom = None;

            for &(kind, index) in group {
                let layer = self.layer_mut(kind, index);
                layer.top = top;
                height = height.min(layer.height);

                if layer.areas.is_empty() {
                    continue;
                }

                is_empty = false;
                dense += usize::from(kind != Kind::Base);

                if kind == Kind::TopContact {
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
        for layer in self.layers.iter_mut().flatten() {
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
struct Look {
    pattern: SupportPattern,
    density: f64,
    angle: f32,

    /// The lines, and how far apart they would be at most. That is the same for all heights, so that they are in the
    /// same places.
    flow: Flow,
    spacing: f32,
    is_dense: bool,
}

struct Drawing<'a> {
    params: &'a SupportParams,
    densities: Densities,
    contact_pattern: SupportPattern,
    base_pattern: SupportPattern,

    /// The direction of the lines, and the one across it, in radians.
    angle: f32,
    across: f32,
}

impl<'a> Drawing<'a> {
    fn new(model: &Model, params: &'a SupportParams, densities: Densities) -> Result<Self, ToolpathError> {
        let sizes = Sizes::new(params, model)?;

        let (density, is_touching) = if params.top_interface_layers > 0 {
            (densities.top, sizes.touches_above)
        } else {
            (densities.bottom, sizes.touches_below)
        };

        let lines = if density > MOST_FOR_SPARSE { SupportPattern::Rectilinear } else { SupportPattern::Sparse };

        let contact_pattern = match params.interface_pattern {
            InterfacePattern::Grid => SupportPattern::Grid,
            InterfacePattern::Interlaced => SupportPattern::Rectilinear,
            InterfacePattern::Concentric => SupportPattern::Concentric,
            InterfacePattern::Auto if is_touching => SupportPattern::Concentric,
            InterfacePattern::Auto | InterfacePattern::Rectilinear => lines,
        };

        let base_pattern = if densities.base > MOST_FOR_SPARSE || params.has_wall_everywhere() {
            SupportPattern::Rectilinear
        } else {
            SupportPattern::Sparse
        };

        let radians = |degrees: f64| PI * degrees as f32 / 180.0;

        Ok(Self {
            params,
            densities,
            contact_pattern,
            base_pattern,
            angle: radians(params.angle),
            across: radians(params.angle + 90.0),
        })
    }

    fn interface_angle(&self, interface: usize) -> f32 {
        const EIGHTH_TURN: f32 = std::f32::consts::FRAC_PI_4;

        match self.params.interface_pattern {
            InterfacePattern::Rectilinear if self.params.style == ShapeStyle::Snug => self.across - EIGHTH_TURN,
            InterfacePattern::Interlaced if interface % 2 == 1 => self.across + EIGHTH_TURN,
            InterfacePattern::Interlaced => self.across - EIGHTH_TURN,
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

        self.merge(&mut slots, interface_is_bottom)?;

        let has_top = self.params.top_interface_layers > 0;
        let has_bottom = self.params.bottom_interface_layers > 0;
        let [bottom, top, interface, base] = &mut slots;
        let direction = self.interface_angle(printed.interface);

        self.fill_dense(top, has_top.then_some((self.densities.top, direction)), index)?;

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

    /// Makes one of what is printed in the same way, and keeps the rest apart.
    fn merge(&self, slots: &mut [Slot; 4], interface_is_bottom: bool) -> Result<(), ToolpathError> {
        let has_top = self.params.top_interface_layers > 0;
        let has_bottom = self.params.bottom_interface_layers > 0;
        let [bottom, top, interface, base] = slots;

        if has_top {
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
        } else if bottom.can_merge(top) {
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
        if slot.is_empty() || slot.to_fill().is_empty() {
            return Ok(());
        }

        let height = slot.layer.height as f32;
        let flow = if slot.layer.is_bridge { Flow::bridge(height)? } else { self.params.flow.with_height(height)? };
        let (density, angle) = wanted.unwrap_or((self.densities.base, self.base_angle(index)));

        let look = Look {
            pattern: self.contact_pattern,
            density,
            angle,
            flow,
            spacing: self.params.flow.spacing(),
            is_dense: wanted.is_some(),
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
                spacing: flow.spacing(),
                is_dense: false,
            }
        } else {
            Look {
                pattern: self.base_pattern,
                density: self.densities.base,
                angle: self.base_angle(index),
                flow: self.params.flow.with_height(slot.layer.height as f32)?,
                spacing: self.params.flow.spacing(),
                is_dense: false,
            }
        };

        let hollow = self.params.tree.filter(|tree| !is_on_bed && !tree.is_filled);
        let has_wall = is_on_bed || self.params.has_wall || self.params.tree.is_some();
        let width = look.flow.scaled_width(self.params.scale) as f64;
        let inwards = if has_wall { (f64::from(CLOSE) + 0.5 * width) as f32 } else { CLOSE };
        let grown = offset_polygons(slot.to_fill(), CLOSE, Corner::default())?;
        let regions = offset_polygons_to_regions(&grown, -inwards, Corner::default())?;

        if let Some(tree) = hollow {
            slot.parts = draw_walls(regions, look.flow, tree.walls, self.params.scale)?;

            return Ok(());
        }

        let mut free = Vec::new();

        for region in regions {
            let mut lines = Vec::new();

            if has_wall {
                self.fill_with_wall(&region, &look, &mut lines)?;
            } else {
                self.fill(&region, &look, &mut lines)?;
            }

            // On the bed, the wall comes first.
            if is_on_bed && !lines.is_empty() {
                slot.parts.push(SupportPart { lines, is_reversible: false, keeps_order: true });
            } else {
                free.append(&mut lines);
            }
        }

        if !free.is_empty() {
            slot.parts.push(SupportPart { lines: free, is_reversible: true, keeps_order: false });
        }

        Ok(())
    }

    fn fill_with_wall(&self, region: &Region, look: &Look, lines: &mut Vec<SupportLine>) -> Result<(), ToolpathError> {
        let spacing = look.flow.scaled_spacing(self.params.scale) as f64;

        lines.extend(perimeters(region, spacing * SEAM_GAP).filter_map(|path| look.line(path)));

        for inside in offset_to_regions(std::slice::from_ref(region), (-0.4 * spacing) as f32, Corner::default())? {
            self.fill(&inside, look, lines)?;
        }

        Ok(())
    }

    fn fill(&self, region: &Region, look: &Look, lines: &mut Vec<SupportLine>) -> Result<(), ToolpathError> {
        let filling = SupportFilling {
            scale: self.params.scale,
            pattern: look.pattern,
            spacing: look.spacing.into(),
            density: look.density as f32,
            angle: look.angle,
            layer: None,
        };

        lines.extend(filling.fill(region)?.into_iter().filter_map(|path| look.line(path)));

        Ok(())
    }
}

impl Look {
    /// `None` for a path without any length.
    fn line(&self, path: Vec<Point>) -> Option<SupportLine> {
        SupportLine::new(path, self.flow, self.is_dense)
    }
}

impl SupportLine {
    /// `None` for a path without any length.
    pub(crate) fn new(path: Vec<Point>, flow: Flow, is_dense: bool) -> Option<Self> {
        (path.len() > 1).then(|| Self { is_dense, pieces: vec![SupportPiece { flow, path }] })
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
