// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TreeSupport.cpp (create_tree_support_layers, generate_toolpaths, _make_loops,
// make_perimeter_and_inner_brim and make_perimeter_and_infill).

//! The lines that branches are printed with, and the raft below them.

use std::collections::VecDeque;
use std::f32::consts::FRAC_PI_2;
use std::f64::consts::PI;

use crabslicer_clipper::{Corner, offset, offset_to_regions, offset_twice};
use crabslicer_geometry::{Bounds, Point, Polygon, Region, math};
use crabslicer_toolpaths::{Flow, SupportPattern, ToolpathError, order_with_directions};

use super::{BranchArea, BranchLayer, BranchPart, TreeKind, TreeParams};
use crate::lines::{Drawing, Look, PrintedSupport, SupportLine, SupportPart};
use crate::overhangs::{intersect_regions, subtract_regions};
use crate::params::{Densities, Sizes};
use crate::trees::draw_walls;
use crate::{EPSILON, InterfacePattern, Model, SupportParams, for_each, polygons};

/// Draws the lines of the raft and of all branches, from the lowest layer up.
pub(crate) fn draw_branches(
    model: &Model,
    layers: &[BranchLayer],
    params: &SupportParams,
    tree: &TreeParams,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<PrintedSupport>, ToolpathError> {
    if model.layers.is_empty() {
        return Ok(Vec::new());
    }

    let sizes = Sizes::new(params, model)?;
    let lines = Lines { params, tree, drawing: Drawing::new(params, &sizes, Densities::new(params)) };
    let mut printed = lines.draw_raft(model, layers.first(), &sizes)?;
    let has_raft = !printed.is_empty();

    printed.extend(for_each(layers.len(), |index| {
        if is_cancelled() {
            return Err(ToolpathError::Cancelled);
        }

        lines.draw(&layers[index], index == 0 && !has_raft)
    })?);

    Ok(printed)
}

/// Lines that stay together, or a single one that need not.
enum Item {
    Free(SupportLine),
    InOrder(Vec<SupportLine>),
}

impl Item {
    fn ends(&self) -> Option<(Point, Point)> {
        let lines = match self {
            Self::Free(line) => std::slice::from_ref(line),
            Self::InOrder(lines) => lines,
        };

        let first = lines.first()?.pieces.first()?.path.first()?;
        let last = lines.last()?.pieces.last()?.path.last()?;

        Some((*first, *last))
    }
}

struct Lines<'a> {
    params: &'a SupportParams,
    tree: &'a TreeParams,
    drawing: Drawing<'a>,
}

impl Lines<'_> {
    fn line_width(&self) -> f64 {
        if self.tree.line_width > 0.0 { self.tree.line_width } else { self.params.line_width }
    }

    /// Of all but dense layers, whose width is rounded in another way.
    fn base_flow(&self, height: f32) -> Result<Flow, ToolpathError> {
        let width = self.line_width();

        // Without any width that is told, all lines are as wide as is usual for the nozzle.
        if width <= 0.0 {
            return self.params.flow.with_height(height);
        }

        Flow::new(width as f32, height)
    }

    /// `is_lowest` is for the first layer with branches, also where that is high up on the model.
    fn draw(&self, layer: &BranchLayer, is_lowest: bool) -> Result<PrintedSupport, ToolpathError> {
        let mut items = Vec::new();
        let height = layer.height as f32;
        let flow = self.base_flow(height)?;
        let dense_flow = self.params.flow.with_height(height)?;

        for area in &layer.areas {
            match area.part {
                BranchPart::Base => items.push(Item::InOrder(self.draw_base(area, flow, is_lowest)?)),
                _ => self.draw_dense(area, dense_flow, is_lowest, &mut items)?,
            }
        }

        Ok(PrintedSupport {
            top: layer.top,
            height: layer.height,
            parts: in_order(items),
            areas: layer
                .areas
                .iter()
                .filter(|area| area.part == BranchPart::Base)
                .map(|area| area.region.clone())
                .collect(),
            outline: Some(layer.outline.clone()),
        })
    }

    fn draw_base(&self, area: &BranchArea, flow: Flow, is_on_bed: bool) -> Result<Vec<SupportLine>, ToolpathError> {
        let Self { params, tree, drawing } = self;
        let outlines = polygons(std::slice::from_ref(&area.region));
        let angle = (PI * params.angle / 180.0) as f32;
        let mut lines = Vec::new();

        if is_on_bed {
            let flow = params.first_layer_flow;

            let look = Look {
                pattern: SupportPattern::Rectilinear,
                density: params.first_layer_density * 0.01,
                angle,
                flow,
                spacing: flow.spacing().into(),
                is_dense: false,
                is_centered: false,
                keeps_order: false,
            };

            for region in drawing.regions_in(&outlines, flow, true)? {
                drawing.fill_with_wall(&region, &look, &mut lines)?;
            }

            return Ok(lines);
        }

        let is_wide = tree.kind == TreeKind::Hybrid && tree.fills_wide_parts && area.is_wide;

        if !tree.is_filled && !is_wide {
            let walls = if area.has_extra_wall && tree.walls == 0 { 2 } else { tree.walls };
            let regions = drawing.regions_in(&outlines, flow, true)?;
            let parts = draw_walls(regions, flow, walls, params.scale)?;

            return Ok(parts.into_iter().flat_map(|part| part.lines).collect());
        }

        let spacing = f64::from(flow.spacing());
        let whole = params.line_gap + spacing;
        let density = (spacing / whole).min(1.0);

        let look = Look {
            pattern: drawing.base_pattern,
            density,
            angle,
            flow,
            spacing: whole * density,
            is_dense: false,
            is_centered: false,
            keeps_order: false,
        };

        // What is too thin to stand without one gets a wall.
        let own = std::slice::from_ref(&area.region);
        let is_thin = offset(own, params.scaled(-(whole * 1.5)), Corner::default())?.is_empty();
        let (loops, mut fills) = self.walls_and_fill(&area.region, tree.walls.max(is_thin.into()), &look)?;

        lines.extend(loops);
        lines.append(&mut fills);

        Ok(lines)
    }

    fn draw_dense(
        &self,
        area: &BranchArea,
        flow: Flow,
        is_on_bed: bool,
        items: &mut Vec<Item>,
    ) -> Result<(), ToolpathError> {
        let Self { params, tree, drawing } = self;
        let own = std::slice::from_ref(&area.region);

        let inside = if is_on_bed {
            let flow = params.brim_flow;
            let spacing = flow.scaled_spacing(params.scale) as f32;
            let regions = offset_to_regions(own, -0.5 * spacing, Corner::Square)?;
            let loops = self.loops(regions, tree.walls, flow, area.part == BranchPart::Roof)?;
            items.extend(loops.into_iter().map(Item::Free));

            offset_to_regions(own, -spacing, Corner::default())?
        } else {
            own.to_vec()
        };

        let pattern =
            if area.part == BranchPart::LowestRoof { SupportPattern::Rectilinear } else { drawing.contact_pattern };
        let density = if area.part == BranchPart::Floor { drawing.densities.bottom } else { drawing.densities.raft };
        let is_in_turns = matches!(params.interface_pattern, InterfacePattern::Grid | InterfacePattern::Interlaced);

        let look = Look {
            pattern,
            density,
            angle: drawing.interface_angle(area.interface),
            flow,
            spacing: flow.spacing().into(),
            is_dense: true,
            is_centered: false,
            keeps_order: is_in_turns,
        };

        if area.part == BranchPart::LowestRoof {
            let (mut lines, mut fills) = self.walls_and_fill(&area.region, 1, &look)?;
            lines.append(&mut fills);

            items.push(Item::InOrder(lines));

            return Ok(());
        }

        let mut lines = Vec::new();

        for region in &inside {
            drawing.fill(region, &look, &mut lines)?;
        }

        items.extend(lines.into_iter().map(Item::Free));

        Ok(())
    }

    /// Walls around a region, and the lines inside. Without walls, there are some only where the lines leave room.
    fn walls_and_fill(
        &self,
        region: &Region,
        walls: u32,
        look: &Look,
    ) -> Result<(Vec<SupportLine>, Vec<SupportLine>), ToolpathError> {
        /// Lines are taken to go on this far, in millimetres.
        const REACH: f64 = 10.0;

        let scale = self.params.scale;
        let own = std::slice::from_ref(region);
        let spacing = look.flow.scaled_spacing(scale) as f32;
        let width = look.flow.scaled_width(scale);
        let mut edge = offset_to_regions(own, -0.5 * spacing, Corner::Square)?;
        let mut fills = Vec::new();

        for inside in offset_to_regions(own, -(walls as f32) * spacing, Corner::Square)? {
            let before = fills.len();
            self.drawing.fill(&inside, look, &mut fills)?;

            if walls > 0 {
                continue;
            }

            let paths = fills[before..].iter().flat_map(|line| &line.pieces).map(|piece| piece.path.as_slice());
            let Bounds { mut min, mut max } = box_around(paths);
            let reach = scale.scaled(REACH);
            let (less, more) = (|place: i64| (place as f64 - reach) as i64, |place: i64| (place as f64 + reach) as i64);

            if math::cosf(look.angle) >= math::sinf(look.angle) {
                (min.x, max.x) = (less(min.x), more(max.x));
            } else {
                (min.y, max.y) = (less(min.y), more(max.y));
            }

            let corners = vec![min, Point::new(max.x, min.y), max, Point::new(min.x, max.y)];
            let filled = [Region::new(Polygon::new(corners), Vec::new())];

            edge =
                subtract_regions(&edge, &offset_to_regions(&filled, (0.5 * width as f64) as f32, Corner::default())?)?;
        }

        if walls == 0 {
            let mut wide = Vec::new();

            for region in edge {
                if !offset(std::slice::from_ref(&region), -width as f32, Corner::default())?.is_empty() {
                    wide.push(region);
                }
            }

            edge = wide;
        }

        Ok((self.loops(edge, walls, look.flow, look.is_dense)?, fills))
    }

    /// As many walls inside of each other. There is at least one.
    fn loops(
        &self,
        regions: Vec<Region>,
        count: u32,
        flow: Flow,
        is_dense: bool,
    ) -> Result<Vec<SupportLine>, ToolpathError> {
        let spacing = f64::from(flow.scaled_spacing(self.params.scale) as f32);
        let mut left: VecDeque<(Region, u32)> = regions.into_iter().map(|region| (region, 1)).collect();
        let mut loops = Vec::new();

        while let Some((region, number)) = left.pop_front() {
            loops.extend(region.polygons().filter_map(|polygon| SupportLine::around(polygon, flow, is_dense)));

            if number < count {
                let (first, second) = ((-1.4 * spacing) as f32, (0.4 * spacing) as f32);

                for inside in offset_twice(std::slice::from_ref(&region), first, second, Corner::default())? {
                    left.push_front((inside, number + 1));
                }
            }
        }

        Ok(loops)
    }

    /// The layers of the raft, and those that fill the gap between it and the model.
    fn draw_raft(
        &self,
        model: &Model,
        first: Option<&BranchLayer>,
        sizes: &Sizes,
    ) -> Result<Vec<PrintedSupport>, ToolpathError> {
        let Self { params, drawing, .. } = self;
        let raft = &sizes.raft;

        let Some(wanted) = params.raft else {
            return Ok(Vec::new());
        };

        // OrcaSlicer gives a raft of one layer a second one, which hides the model's first layer.
        let count = raft.base_layers + raft.dense_layers;
        let mut top = wanted.first_layer_height;
        let mut heights = vec![(top, top)];

        for _ in 1..count {
            top += raft.height;
            heights.push((top, raft.height));
        }

        let left = raft.model_bottom - top;

        if left > EPSILON {
            let steps = ((left - EPSILON) / params.most_height).ceil();

            for _ in 0..steps as usize {
                top += left / steps;
                heights.push((top, left / steps));
            }
        }

        let areas = first.map(|first| &first.areas[..]).unwrap_or_default();
        let of = |part: BranchPart| areas.iter().filter(move |area| area.part == part).map(|area| &area.region);
        let parts = [BranchPart::Floor, BranchPart::Roof, BranchPart::Base].into_iter().flat_map(of);
        let all: Vec<Region> = model.layers[0].iter().chain(parts).cloned().collect();
        let expansion = params.scaled(params.first_layer_expansion);
        let all = offset_to_regions(&all, expansion, Corner::default())?;

        // OrcaSlicer has the width of a line here, but in the wrong unit.
        let width = self.line_width();
        let base: Vec<Region> = of(BranchPart::Base).cloned().collect();
        let base = offset_to_regions(&base, width as f32, Corner::default())?;
        let below_base = intersect_regions(&all, &base)?;
        let others = subtract_regions(&all, &below_base)?;

        for_each(heights.len(), |index| {
            let (top, height) = heights[index];
            let flow = self.base_flow(height as f32)?;
            let spacing = f64::from(flow.spacing());

            let look = Look {
                pattern: SupportPattern::Rectilinear,
                density: drawing.densities.raft,
                angle: FRAC_PI_2,
                flow,
                spacing,
                is_dense: false,
                is_centered: true,
                keeps_order: false,
            };

            let on_bed = params.first_layer_density * 0.01;
            let mut lines = Vec::new();

            let mut fill = |regions: &[Region], look: Look| -> Result<(), ToolpathError> {
                for region in regions {
                    drawing.fill(region, &look, &mut lines)?;
                }

                Ok(())
            };

            if index >= raft.base_layers + raft.dense_layers {
                for region in &base {
                    let (mut loops, mut fills) = self.walls_and_fill(region, self.tree.walls.min(1), &look)?;
                    loops.append(&mut lines);
                    loops.append(&mut fills);
                    lines = loops;
                }
            } else if index >= raft.base_layers {
                fill(&others, Look { is_dense: true, ..look })?;
                fill(&below_base, Look { density: on_bed, ..look })?;
            } else if index > 0 {
                let density = (spacing / (params.line_gap + spacing)).min(1.0);

                fill(&offset_to_regions(&all, 0.0, Corner::default())?, Look { density, angle: 0.0, ..look })?;
            } else {
                // As in OrcaSlicer, it gets wider twice.
                let all = offset_to_regions(&all, expansion, Corner::default())?;
                let sides = all.iter().flat_map(Region::polygons);
                let loops: Vec<SupportLine> = sides.filter_map(|side| SupportLine::around(side, flow, false)).collect();
                let half = (-(flow.scaled_spacing(params.scale) as f64) / 2.0) as f32;

                fill(&offset_to_regions(&all, half, Corner::default())?, Look { density: on_bed, ..look })?;
                lines.splice(0..0, loops);
            }

            let parts = if lines.is_empty() {
                Vec::new()
            } else {
                vec![SupportPart { lines, is_reversible: true, keeps_order: false }]
            };

            Ok(PrintedSupport { top, height, parts, areas: Vec::new(), outline: Some(Vec::new()) })
        })
    }
}

/// As OrcaSlicer, this leaves out lines that are exactly upright or level, unless there is nothing else.
fn box_around<'a>(paths: impl Iterator<Item = &'a [Point]>) -> Bounds {
    let has_area = |bounds: &Bounds| bounds.min.x < bounds.max.x && bounds.min.y < bounds.max.y;
    let mut boxes = paths.filter_map(|path| Bounds::of(path.iter().copied()));

    let Some(first) = boxes.next() else {
        return Bounds::default();
    };

    boxes.filter(has_area).fold(first, |all, next| {
        if !has_area(&all) {
            return next;
        }

        Bounds {
            min: Point::new(all.min.x.min(next.min.x), all.min.y.min(next.min.y)),
            max: Point::new(all.max.x.max(next.max.x), all.max.y.max(next.max.y)),
        }
    })
}

/// Puts items in an order with little travel between them.
fn in_order(items: Vec<Item>) -> Vec<SupportPart> {
    let mut items: Vec<(Option<Item>, (Point, Point))> =
        items.into_iter().filter_map(|item| item.ends().map(|ends| (Some(item), ends))).collect();

    let ends: Vec<(Point, Point)> = items.iter().map(|&(_, ends)| ends).collect();
    let order = order_with_directions(&ends, None, |item| matches!(items[item].0, Some(Item::Free(_))));
    let mut parts: Vec<SupportPart> = Vec::new();

    for (number, is_reversed) in order {
        match items[number].0.take() {
            Some(Item::Free(mut line)) => {
                if is_reversed && !line.is_loop {
                    line.pieces.reverse();
                    line.pieces.iter_mut().for_each(|piece| piece.path.reverse());
                }

                match parts.last_mut().filter(|part| !part.keeps_order) {
                    Some(part) => part.lines.push(line),
                    None => parts.push(SupportPart { lines: vec![line], is_reversible: true, keeps_order: false }),
                }
            }
            Some(Item::InOrder(lines)) => parts.push(SupportPart { lines, is_reversible: false, keeps_order: true }),
            None => {}
        }
    }

    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn straight_lines_have_no_box_next_to_others() {
        let upright = [Point::new(0, 0), Point::new(0, 50)];
        let first = [Point::new(10, 10), Point::new(20, 30)];
        let second = [Point::new(15, 5), Point::new(40, 20)];
        let corners = |paths: &[&[Point]]| {
            let Bounds { min, max } = box_around(paths.iter().copied());

            [min.x, min.y, max.x, max.y]
        };

        assert_eq!(corners(&[&upright]), [0, 0, 0, 50]);
        assert_eq!(corners(&[&upright, &first, &second]), [10, 5, 40, 30]);
        assert_eq!(corners(&[&first, &upright]), [10, 10, 20, 30]);
        assert_eq!(corners(&[]), [0, 0, 0, 0]);
    }
}
