// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: PerimeterGenerator.cpp (process_classic and what it calls).

use crabslicer_clipper::{
    ClipError, Corner, FillRule, Operation, cut_contours, cut_paths, offset, offset_polygons, offset_to_regions,
    offset_twice, simplify, simplify_to_polygons, trim_to_bounds, unite,
};
use crabslicer_geometry::{Bounds, Point, Polygon, Region, Scale};

use crate::arachne::VariableWidth;
use crate::top::{Replaced, Split, filled_top, replace_walls, split_top};
use crate::{Flow, ToolpathError, for_each_layer, order_by_distance, polygons, subtract, unite_both};

/// How much closer than usual two lines may be laid before one is left out.
pub(crate) const LINE_OVERLAP: f64 = 0.4;

/// The same for the two sides of a small part's outer wall, which is then printed with a narrower line.
const NARROW_LINE_OVERLAP: f64 = 0.22;

/// A part that is narrow and longer than this, in millimetres, is not small.
const LONGEST_NARROW_PART: f64 = 10.0;

/// Added to a gap's sides when looking for others, and to a box around a wall.
pub(crate) const MARGIN: i64 = 100;

/// Shorter lengths than this many millimetres count as none.
pub(crate) const LEAST_LENGTH: f64 = 1e-4;

/// A wall that is not of varying width is at least as wide as the nozzle divided by this.
const LEAST_CLASSIC_WALL: f64 = 3.0;

/// Lines closer than this many units could give walls without end.
const LEAST_SPACING: i64 = 100;

/// The largest length that makes sense, in units: a kilometre at the standard scale.
const MAX_LENGTH: f64 = 1e12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Length {
    Millimetres(f64),

    /// Of the width of the wall it is about.
    Percent(f64),
}

impl Length {
    /// In millimetres.
    pub fn of(self, whole: f64) -> f64 {
        match self {
            Length::Millimetres(length) => length,
            Length::Percent(percent) => whole * percent / 100.0,
        }
    }

    fn value(self) -> f64 {
        match self {
            Length::Millimetres(value) | Length::Percent(value) => value,
        }
    }
}

/// The lines that walls are made of, and the infill beside them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flows {
    pub outer: Flow,
    pub inner: Flow,

    /// Where nothing is under a wall.
    pub overhang: Flow,
    pub solid_infill: Flow,
}

impl Flows {
    /// What OrcaSlicer uses for a nozzle where no widths are set.
    pub fn usual(nozzle_diameter: f32, layer_height: f32) -> Result<Self, ToolpathError> {
        let line = Flow::new(Flow::usual_width(nozzle_diameter), layer_height)?;
        let overhang = Flow::new(nozzle_diameter, layer_height)?;

        Ok(Self { outer: line, inner: line, overhang, solid_infill: line })
    }
}

/// Which walls of an island are printed first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WallSequence {
    /// From the inside out, for clean overhangs.
    #[default]
    InnerOuter,

    /// From the outside in, for exact sizes.
    OuterInner,

    /// The third wall and on, then the outer one, then the second. The first layer goes from the inside out.
    InnerOuterInner,
}

/// Which way an outline runs, seen from above. Holes run the other way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WallDirection {
    #[default]
    CounterClockwise,
    Clockwise,
}

/// Prints the walls of every other layer backwards where they hang over, which bends them less.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverhangReversal {
    /// How far beyond the layer below a wall must reach. With zero, every wall is turned.
    pub threshold: Length,

    /// Leaves the outer walls as they are.
    pub is_only_inside: bool,
}

/// Lengths are in millimetres.
#[derive(Clone, Copy, Debug)]
pub struct WallParams {
    pub scale: Scale,
    pub flows: Flows,
    pub first_layer_flows: Flows,
    pub nozzle_diameter: f64,

    /// How many walls a layer has, the outer one included.
    pub walls: u32,
    pub sequence: WallSequence,
    pub direction: WallDirection,

    /// Lays the second wall a little further in, so that it does not push the outer one. Only from the inside out.
    pub is_outer_wall_precise: bool,

    /// Prints what hangs over by more than half the nozzle as [`WallKind::Overhang`].
    pub finds_overhangs: bool,
    pub overhang_reversal: Option<OverhangReversal>,

    /// One more wall in every other layer, which locks it to the infill.
    pub has_alternate_extra_wall: bool,
    pub has_one_wall_on_first_layer: bool,

    /// One wall only around parts seen from the top that are at least this wide.
    pub one_wall_on_top: Option<Length>,

    /// The infill of tops grows, by [`SurfaceParams::top_expansion`](crabslicer_slicing::SurfaceParams). It then takes
    /// the place of the walls that `one_wall_on_top` leaves out, and the others stay where they would be without it.
    pub has_expanded_top: bool,

    /// Finds the gaps between walls that are too narrow for another.
    pub finds_gaps: bool,

    /// The width of a line of sparse infill, which keeps the infill of a top inside its wall.
    pub infill_width: f64,

    /// How much of the inside is filled, in percent.
    pub infill_density: f64,

    /// How far infill reaches into the walls, in percent of a line's width.
    pub infill_overlap: f64,

    /// The same for the first and the last layer, and tops.
    pub top_bottom_infill_overlap: f64,

    /// Details smaller than this are left out.
    pub resolution: f64,

    /// Keeps smaller details in walls, so that arcs can be found in them later.
    pub keeps_arcs: bool,

    /// Prints the first layer from the outside in, as is best beside a brim.
    pub starts_outside_on_first_layer: bool,

    /// Makes lines wider and narrower where that fills thin parts better. `None` is all of one width.
    pub variable_width: Option<VariableWidth>,

    /// Vase mode: above this many layers only the largest island is kept.
    pub vase_bottom_layers: Option<usize>,

    /// Layers of a raft below the model, which count where every other layer is different. With any, no layer of the
    /// model lies on the bed.
    pub raft_layers: usize,
}

impl WallParams {
    /// OrcaSlicer's own settings, with the same height for all layers.
    pub fn usual(nozzle_diameter: f32, layer_height: f32) -> Result<Self, ToolpathError> {
        let flows = Flows::usual(nozzle_diameter, layer_height)?;

        Ok(Self {
            scale: Scale::default(),
            flows,
            first_layer_flows: flows,
            nozzle_diameter: nozzle_diameter.into(),
            walls: 2,
            sequence: WallSequence::default(),
            direction: WallDirection::default(),
            is_outer_wall_precise: true,
            finds_overhangs: true,
            overhang_reversal: None,
            has_alternate_extra_wall: false,
            has_one_wall_on_first_layer: false,
            one_wall_on_top: None,
            has_expanded_top: false,
            finds_gaps: true,
            infill_width: Flow::usual_width(nozzle_diameter).into(),
            infill_density: 20.0,
            infill_overlap: 15.0,
            top_bottom_infill_overlap: 25.0,
            resolution: 0.01,
            keeps_arcs: false,
            starts_outside_on_first_layer: false,
            variable_width: Some(VariableWidth::default()),
            vase_bottom_layers: None,
            raft_layers: 0,
        })
    }

    pub(crate) fn check(&self) -> Result<(), ToolpathError> {
        let is_usable = |length: f64| length >= 0.0 && self.scale.scaled(length) <= MAX_LENGTH;
        let lengths = [self.nozzle_diameter, self.infill_width, self.resolution];
        let percents = [self.infill_density, self.infill_overlap, self.top_bottom_infill_overlap];
        let others = [self.one_wall_on_top, self.overhang_reversal.map(|reversal| reversal.threshold)];

        let is_length_usable = |length: &Length| match length {
            Length::Millimetres(length) => is_usable(*length),
            Length::Percent(_) => (0.0..=1e6).contains(&length.value()),
        };

        if !lengths.into_iter().all(is_usable)
            || !percents.iter().all(|percent| (0.0..=100.0).contains(percent))
            || !others.iter().flatten().all(is_length_usable)
            || self.variable_width.is_some_and(|settings| !settings.is_usable())
        {
            return Err(ToolpathError::OutOfRange);
        }

        for flows in [self.flows, self.first_layer_flows] {
            for flow in [flows.outer, flows.inner, flows.overhang, flows.solid_infill] {
                if flow.scaled_spacing(self.scale) < LEAST_SPACING {
                    return Err(ToolpathError::LineTooNarrow);
                }

                if !is_usable(flow.width().into()) || !is_usable(flow.height().into()) {
                    return Err(ToolpathError::OutOfRange);
                }
            }
        }

        Ok(())
    }

    /// What of a layer is wide enough to be printed. The rest holds nothing up.
    pub(crate) fn printable(&self, regions: &[Region]) -> Result<Vec<Region>, ClipError> {
        let least = self.nozzle_diameter / LEAST_CLASSIC_WALL;

        let least = match &self.variable_width {
            Some(settings) => {
                let least_feature = f64::from((settings.least_feature * 0.01 * self.nozzle_diameter) as f32);

                // The bottom of a vase has the one kind of wall, and its side the other.
                if self.vase_bottom_layers.is_some() { least.min(least_feature) } else { least_feature }
            }
            None => least,
        };

        if least <= LEAST_LENGTH {
            return Ok(regions.to_vec());
        }

        let half = self.scale.scaled(least / 2.0) as f32;

        offset_twice(regions, -half, half, Corner::default())
    }

    /// The lines of a layer of the model.
    pub(crate) fn flows_of(&self, layer: usize) -> Flows {
        if layer + self.raft_layers == 0 { self.first_layer_flows } else { self.flows }
    }

    fn is_vase(&self, layer: usize) -> bool {
        self.vase_bottom_layers.is_some_and(|bottom| layer >= bottom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WallKind {
    /// Seen from outside.
    Outer,
    Inner,

    /// Nothing is under it.
    Overhang,
}

/// A line of one kind and size.
#[derive(Clone, Debug, PartialEq)]
pub struct WallPath {
    pub kind: WallKind,

    /// From end to end; in a loop of one path the first point is also the last.
    pub points: Vec<Point>,
    pub flow: Flow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopKind {
    Outline,

    /// An outline with no other outline inside it.
    InnermostOutline,
    Hole,

    /// It does not end where it starts, as in a part too thin for two walls.
    Open,
}

/// A wall, closed unless it is [`LoopKind::Open`]. Each path begins where the one before ends.
#[derive(Clone, Debug, PartialEq)]
pub struct WallLoop {
    pub kind: LoopKind,

    /// How many walls are outside this one.
    pub depth: usize,
    pub paths: Vec<WallPath>,
}

impl WallLoop {
    pub fn reverse(&mut self) {
        self.paths.iter_mut().for_each(|path| path.points.reverse());
        self.paths.reverse();
    }

    pub fn polygon(&self) -> Polygon {
        let without_last = |path: &WallPath| path.points[..path.points.len().saturating_sub(1)].to_vec();

        Polygon::new(self.paths.iter().flat_map(without_last).collect())
    }

    fn first_point(&self) -> Point {
        self.paths.first().and_then(|path| path.points.first()).copied().unwrap_or_default()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayerWalls {
    /// The walls of each island, in the order they are printed.
    pub islands: Vec<Vec<WallLoop>>,

    /// What is left inside, reaching a little into the walls.
    pub infill: Vec<Region>,

    /// The same, but not reaching into them.
    pub infill_without_overlap: Vec<Region>,

    /// Between walls, too narrow for another. They are parts of no infill unless infill happens to reach them.
    pub gaps: Vec<Region>,
}

/// The layers beside one.
#[derive(Clone, Copy)]
pub(crate) struct Neighbours<'a> {
    /// Only what can be printed.
    pub below: Option<&'a [Region]>,
    pub above: Option<&'a [Region]>,
}

/// In whole units.
pub(crate) struct Sizes {
    pub outer_width: i64,
    pub outer_spacing: i64,
    pub inner_width: i64,
    pub inner_spacing: i64,
}

/// The walls of every layer, lowest first. Their lines are as wide as [`WallParams::flows`] says ("classic"), or vary
/// around that ([`VariableWidth`], "Arachne").
///
/// `is_cancelled` is asked now and then, possibly from several threads.
pub fn make_walls(
    layers: &[Vec<Region>],
    params: &WallParams,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<LayerWalls>, ToolpathError> {
    params.check()?;

    for_each_layer(layers.len(), |index| {
        let below = index.checked_sub(1).map(|below| params.printable(&layers[below])).transpose()?;
        let near = Neighbours { below: below.as_deref(), above: layers.get(index + 1).map(|above| &above[..]) };

        Layer::new(index, near, params, is_cancelled)?.make(&layers[index])
    })
}

/// A wall, and those directly inside an outline or directly around a hole.
pub(crate) struct Ring {
    pub polygon: Polygon,
    is_outline: bool,

    /// Printed with a narrower line.
    is_narrow: bool,
    depth: usize,

    /// How much room there is between an outer wall around a hole and the one outside it. More than that of other
    /// walls, until it is known.
    room: Room,
    children: Vec<Ring>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Room {
    /// Not even for a line in a gap.
    Nothing,

    /// Not for another wall.
    Gap,
    #[default]
    Wall,
}

/// Whether anything hangs over enough to turn the layer's walls.
#[derive(Clone, Copy, Default)]
pub(crate) struct Steep {
    pub outlines: bool,
    pub holes: bool,
}

impl Steep {
    pub(crate) fn of(&mut self, is_outline: bool) -> &mut bool {
        if is_outline { &mut self.outlines } else { &mut self.holes }
    }
}

pub(crate) struct Layer<'a> {
    /// Of those of the model.
    pub index: usize,

    /// Of all that are printed, with the raft.
    pub number: usize,
    pub near: Neighbours<'a>,
    pub params: &'a WallParams,
    pub is_cancelled: &'a (dyn Fn() -> bool + Sync),
    pub flows: Flows,
    narrow: Flow,
    pub sizes: Sizes,

    /// What walls can rest on: the layer below, grown by half the nozzle.
    pub support: Vec<Polygon>,
}

impl<'a> Layer<'a> {
    pub(crate) fn new(
        index: usize,
        near: Neighbours<'a>,
        params: &'a WallParams,
        is_cancelled: &'a (dyn Fn() -> bool + Sync),
    ) -> Result<Self, ToolpathError> {
        let number = index + params.raft_layers;
        let flows = params.flows_of(index);
        let scale = params.scale;

        let sizes = Sizes {
            outer_width: flows.outer.scaled_width(scale),
            outer_spacing: flows.outer.scaled_spacing(scale),
            inner_width: flows.inner.scaled_width(scale),
            inner_spacing: flows.inner.scaled_spacing(scale),
        };

        let narrow = sizes.outer_width as f64 - 0.5 * NARROW_LINE_OVERLAP * sizes.outer_spacing as f64;
        let narrow = Flow::new((scale.mm_per_unit() * narrow) as f32, flows.outer.height())?;

        let support = match near.below {
            Some(below) if params.finds_overhangs => {
                let half_nozzle = (0.5 * f64::from(params.nozzle_diameter as f32)) as f32;

                offset(below, scale.scaled(half_nozzle.into()) as f32, Corner::default())?
            }
            _ => Vec::new(),
        };

        Ok(Self { index, number, near, params, is_cancelled, flows, narrow, sizes, support })
    }

    pub(crate) fn make(&self, regions: &[Region]) -> Result<LayerWalls, ToolpathError> {
        let mut walls = LayerWalls::default();

        if let Some(settings) = self.params.variable_width.filter(|_| !self.params.is_vase(self.index)) {
            for region in regions {
                self.add_variable_island(region, &settings, &mut walls)?;
            }

            return Ok(walls);
        }

        let centers = regions.iter().map(|region| {
            let Bounds { min, max } = Bounds::of_polygons([&region.outline]).unwrap_or_default();
            let center = Point::new((min.x + max.x) / 2, (min.y + max.y) / 2);

            (center, center)
        });

        for (region, _) in order_by_distance(&centers.collect::<Vec<_>>(), None) {
            self.add_island(&regions[region], &mut walls)?;
        }

        Ok(walls)
    }

    /// The number of walls that are wanted.
    pub(crate) fn count(&self) -> usize {
        let WallParams { walls, infill_density, .. } = *self.params;
        let has_infill = infill_density >= 1.0;
        let mut count = walls as usize;

        if self.params.has_alternate_extra_wall
            && self.number % 2 == 1
            && !self.params.is_vase(self.index)
            && has_infill
        {
            count += 1;
        }

        if self.index == 0 && self.params.has_one_wall_on_first_layer {
            count = 1;
        }

        if count > 1 && self.params.one_wall_on_top.is_some() && self.near.above.is_none() {
            count = 1;
        }

        count
    }

    fn add_island(&self, region: &Region, walls: &mut LayerWalls) -> Result<(), ToolpathError> {
        let corner = Corner::default();
        let (scale, sizes) = (self.params.scale, &self.sizes);
        let inner_spacing = sizes.inner_spacing as f64;

        let resolution = scale.scaled(self.params.resolution.max(LEAST_LENGTH));
        let wall_resolution = if self.params.keeps_arcs { 0.2 * resolution } else { resolution };

        // Two walls may be squeezed a little closer than this before one is left out.
        let least_spacing = shrink(sizes.inner_spacing, LINE_OVERLAP) as f64;

        let mut left = simplify(region, wall_resolution)?;
        let mut gaps: Vec<Region> = Vec::new();
        let mut top: Option<Split> = None;
        let mut outlines: Vec<Vec<Ring>> = Vec::new();
        let mut holes: Vec<Vec<Ring>> = Vec::new();

        let count = self.count();

        // Once more than there are walls, to find the gaps inside the last.
        for depth in 0..=count {
            if count == 0 {
                break;
            }

            if (self.is_cancelled)() {
                return Err(ToolpathError::Cancelled);
            }

            let mut narrow = Vec::new();

            let inside = if depth == 0 {
                let (wide, small) = self.outer_walls(&left)?;
                narrow = small;

                wide
            } else {
                let distance = if depth == 1 { self.first_distance() } else { sizes.inner_spacing } as f64;
                let half_least = least_spacing / 2.0 - 1.0;
                let shrunk = (distance + least_spacing / 2.0 - 1.0) as f32;
                let inside = offset_twice(&left, -shrunk, half_least as f32, corner)?;

                if self.params.finds_gaps {
                    let around = offset(&left, -((0.5 * distance) as f32), corner)?;
                    let covered = offset(&inside, (0.5 * distance + 10.0) as f32, corner)?;
                    gaps.append(&mut subtract(&around, &covered)?);
                }

                inside
            };

            if inside.is_empty() && narrow.is_empty() {
                left.clear();
                break;
            }

            if depth == count {
                break;
            }

            let mut ring = [Vec::new(), Vec::new()];

            for (regions, is_narrow) in [(&inside, false), (&narrow, true)] {
                for region in regions {
                    for (index, polygon) in region.polygons().enumerate() {
                        let is_outline = index == 0;
                        let polygon = polygon.clone();

                        ring[usize::from(!is_outline)].push(Ring {
                            polygon,
                            is_outline,
                            is_narrow,
                            depth,
                            room: Room::default(),
                            children: Vec::new(),
                        });
                    }
                }
            }

            let [ring_outlines, ring_holes] = ring;
            outlines.push(ring_outlines);
            holes.push(ring_holes);
            left = inside;

            if depth == 0 {
                self.find_room(&left, &mut holes[0])?;
            }

            if let (0, true, Some(least_width), Some(above)) =
                (depth, count > 1, self.params.one_wall_on_top, self.near.above)
            {
                let mut split = split_top(&left, above, &self.near, sizes, self.params, least_width)?;

                if !self.params.has_expanded_top {
                    left = std::mem::take(&mut split.rest);
                }

                top = Some(split);
            }

            if depth + 1 == count && (!self.params.finds_gaps || self.params.infill_density == 0.0) {
                break;
            }
        }

        let made = outlines.len();
        let top = top.filter(|split| !split.top.is_empty());
        let top = top.map(|split| filled_top(&split.top, &split.limit, sizes)).transpose()?;
        let mut replaced = Replaced::default();

        if let Some(top) = top.as_ref().filter(|_| self.params.has_expanded_top) {
            let inner = outlines.iter_mut().zip(&mut holes).skip(1);
            replaced = replace_walls(inner.flat_map(|(outlines, holes)| [outlines, holes]), top, sizes)?;
            gaps = if gaps.is_empty() { gaps } else { subtract(polygons(&gaps), polygons(top))? };
        }

        let mut steep = Steep::default();
        let rings = nest(outlines, holes);
        let mut island = self.follow(&rings, &mut steep)?;

        // Two outer walls with nothing but a gap between them.
        let is_thin =
            matches!(&rings[..], [Ring { children, .. }] if matches!(&children[..], [hole] if hole.room != Room::Wall));

        self.turn_steep(&mut island, steep);
        self.put_in_sequence(&mut island, is_thin);

        if !island.is_empty() {
            walls.islands.push(island);
        }

        if !gaps.is_empty() {
            let half = (self.narrowest_gap() / 2.0) as f32;
            let widest = 2.0 * inner_spacing;
            let wide_enough = offset_twice(&gaps, -half, half, corner)?;

            let too_wide = offset_twice(
                &gaps,
                -((widest / 2.0) as f32),
                (widest / 2.0 + f64::from(crate::SAFETY_OFFSET)) as f32,
                corner,
            )?;

            walls.gaps.extend(subtract(polygons(&wide_enough), polygons(&too_wide))?.into_iter().map(|gap| {
                let simplified = |polygon: &Polygon| polygon.simplified(wall_resolution);

                Region::new(simplified(&gap.outline), gap.holes.iter().map(simplified).collect())
            }));
        }

        self.add_infill(&left, made, resolution, top, replaced, walls)
    }

    /// Turns the walls of a layer where they hang over.
    pub(crate) fn turn_steep(&self, walls: &mut [WallLoop], mut steep: Steep) {
        let Some(reversal) = self.params.overhang_reversal else {
            return;
        };

        for wall in walls.iter_mut().filter(|wall| wall.kind != LoopKind::Open) {
            let is_outer = wall.paths.iter().any(|path| path.kind == WallKind::Outer);

            if *steep.of(wall.kind != LoopKind::Hole) && !(reversal.is_only_inside && is_outer) {
                wall.reverse();
            }
        }
    }

    /// Between the middles of the outer wall and the next.
    fn first_distance(&self) -> i64 {
        let Flows { outer, inner, .. } = self.flows;
        let is_precise = self.params.is_outer_wall_precise && self.params.sequence == WallSequence::InnerOuter;
        let sum = if is_precise { outer.width() + inner.width() } else { outer.spacing() + inner.spacing() };

        (0.5 * sum / self.params.scale.mm_per_unit() as f32) as i64
    }

    fn narrowest_gap(&self) -> f64 {
        0.2 * self.sizes.inner_width.min(self.sizes.outer_width) as f64 * (1.0 - LINE_OVERLAP)
    }

    /// Finds what fits beside each outer wall around a hole. `left` is what the middles of the outer walls run around.
    fn find_room(&self, left: &[Region], holes: &mut [Ring]) -> Result<(), ClipError> {
        if holes.is_empty() {
            return Ok(());
        }

        let reach = |room: f64| {
            let wide = offset_twice(left, -(room as f32), room as f32 + MARGIN as f32, Corner::default())?;

            Ok(polygons(&wide).cloned().collect::<Vec<_>>())
        };

        let is_out_of_reach = |hole: &Polygon, reach: &[Polygon]| {
            let closed: Vec<Point> = hole.points.iter().chain(hole.points.first()).copied().collect();
            let near = trim_to_bounds(reach, Bounds::of_polygons([hole]).unwrap_or_default().grown(MARGIN));

            Ok::<_, ClipError>(cut_paths(Operation::Intersection, [&closed[..]], &near)?.is_empty())
        };

        let (distance, least) = (self.first_distance() as f64, shrink(self.sizes.inner_spacing, LINE_OVERLAP) as f64);
        let beside_gaps = reach(0.5 * (distance + self.narrowest_gap()))?;

        // Only then does it matter.
        let beside_walls = match self.params.sequence {
            WallSequence::InnerOuterInner => Some(reach(distance + least / 2.0)?),
            _ => None,
        };

        for hole in holes {
            if is_out_of_reach(&hole.polygon, &beside_gaps)? {
                hole.room = Room::Nothing;
            } else if let Some(beside_walls) = &beside_walls
                && is_out_of_reach(&hole.polygon, beside_walls)?
            {
                hole.room = Room::Gap;
            }
        }

        Ok(())
    }

    /// What the outer walls run around: those of the usual width, and those of small parts with a narrower line.
    fn outer_walls(&self, left: &[Region]) -> Result<(Vec<Region>, Vec<Region>), ClipError> {
        let corner = Corner::default();
        let (width, scale) = (self.sizes.outer_width as f64, self.params.scale);
        let least_spacing = shrink(self.sizes.outer_spacing, NARROW_LINE_OVERLAP) as f64;
        let small_area = (width + least_spacing) * scale.scaled(LONGEST_NARROW_PART);
        let (mut wide, mut small) = (Vec::new(), Vec::new());

        for region in left {
            let shrunk = (width / 2.0 + least_spacing / 2.0) as f32;
            let one = std::slice::from_ref(region);
            let is_narrow = offset_twice(one, -shrunk, (least_spacing / 2.0) as f32, corner)?.is_empty();

            if is_narrow && region.area() < small_area {
                let width = self.narrow.scaled_width(scale) as f64;
                small.append(&mut offset_to_regions(one, -((width / 2.0) as f32), corner)?);
            } else {
                wide.append(&mut offset_to_regions(one, -((width / 2.0) as f32), corner)?);
            }
        }

        if self.params.is_vase(self.index) && (wide.len() > 1 || small.len() > 1) {
            keep_largest(&mut wide);

            if wide.is_empty() {
                keep_largest(&mut small);
            } else {
                small.clear();
            }
        }

        Ok((wide, small))
    }

    /// Turns rings, and those in them, into loops in the order they are printed: from the inside out.
    fn follow(&self, rings: &[Ring], steep: &mut Steep) -> Result<Vec<WallLoop>, ClipError> {
        let mut loops = Vec::new();

        for ring in rings {
            let paths = self.split_overhangs(ring, steep)?;

            // OrcaSlicer leaves these out before it matches loops with rings, too.
            if !paths.is_empty() {
                let is_innermost = !ring.children.iter().any(|child| child.is_outline);

                let kind = match ring.is_outline {
                    true if is_innermost => LoopKind::InnermostOutline,
                    true => LoopKind::Outline,
                    false => LoopKind::Hole,
                };

                loops.push(Some(WallLoop { kind, depth: 0, paths }));
            }
        }

        let ends: Vec<_> = loops.iter().flatten().map(|wall| (wall.first_point(), wall.first_point())).collect();
        let mut result = Vec::new();

        for (index, _) in order_by_distance(&ends, Some(Point::new(0, 0))) {
            let ring = &rings[index];
            let mut children = self.follow(&ring.children, steep)?;

            let Some(mut wall) = loops[index].take() else {
                continue;
            };

            let is_left = self.params.direction == WallDirection::CounterClockwise;

            // Two walls right beside each other run the same way.
            if wall.polygon().is_counter_clockwise() != (is_left == (ring.is_outline || ring.room == Room::Nothing)) {
                wall.reverse();
            }

            wall.depth = ring.depth;

            if ring.is_outline {
                result.append(&mut children);
                result.push(wall);
            } else {
                result.push(wall);
                result.append(&mut children);
            }
        }

        Ok(result)
    }

    /// The paths of one ring: whole, or cut where it leaves what is under it.
    fn split_overhangs(&self, ring: &Ring, steep: &mut Steep) -> Result<Vec<WallPath>, ClipError> {
        let (kind, flow) = match (ring.depth, ring.is_narrow) {
            (0, true) => (WallKind::Outer, self.narrow),
            (0, false) => (WallKind::Outer, self.flows.outer),
            _ => (WallKind::Inner, self.flows.inner),
        };

        let polygon = &ring.polygon;
        let reversal = self.params.overhang_reversal.filter(|_| self.index > 0 && self.number % 2 == 1);

        if !self.params.finds_overhangs || self.index == 0 {
            if reversal.is_some() {
                *steep = Steep { outlines: true, holes: true };
            }

            let points = polygon.points.iter().chain(polygon.points.first()).copied().collect();

            return Ok(vec![WallPath { kind, points, flow }]);
        }

        let mut bounds = Bounds::of_polygons([polygon]).unwrap_or_default();
        bounds.min = Point::new(bounds.min.x - MARGIN, bounds.min.y - MARGIN);
        bounds.max = Point::new(bounds.max.x + MARGIN, bounds.max.y + MARGIN);

        if let Some(reversal) = reversal
            && !*steep.of(ring.is_outline)
        {
            *steep.of(ring.is_outline) = self.is_steep(polygon, bounds, flow, reversal.threshold)?;
        }

        let support = trim_to_bounds(&self.support, bounds);
        let mut paths = Vec::new();

        for (operation, kind, flow) in
            [(Operation::Intersection, kind, flow), (Operation::Difference, WallKind::Overhang, self.flows.overhang)]
        {
            let parts = cut_contours(operation, [polygon], &support)?;

            paths.extend(parts.into_iter().filter(|part| part.len() >= 2).map(|points| WallPath {
                kind,
                points,
                flow,
            }));
        }

        let ends: Vec<_> = paths.iter().map(|path| (path.points[0], path.points[path.points.len() - 1])).collect();
        let start = ends.first().map(|&(first, _)| first);
        let mut paths: Vec<_> = paths.into_iter().map(Some).collect();

        Ok(order_by_distance(&ends, start)
            .into_iter()
            .filter_map(|(index, is_reversed)| {
                let mut path = paths[index].take()?;

                if is_reversed {
                    path.points.reverse();
                }

                Some(path)
            })
            .collect())
    }

    /// Whether a wall reaches further than `threshold` beyond the layer below.
    fn is_steep(&self, polygon: &Polygon, bounds: Bounds, flow: Flow, threshold: Length) -> Result<bool, ClipError> {
        let closed: Vec<Point> = polygon.points.iter().chain(polygon.points.first()).copied().collect();

        self.reaches_beyond(&[&closed], bounds, flow.width().into(), threshold)
    }

    /// The same for paths as wide as `width`, which lie in `bounds`.
    pub(crate) fn reaches_beyond(
        &self,
        paths: &[&[Point]],
        bounds: Bounds,
        width: f64,
        threshold: Length,
    ) -> Result<bool, ClipError> {
        let threshold = threshold.of(width);

        if threshold < LEAST_LENGTH {
            return Ok(true);
        }

        let below = polygons(self.near.below.unwrap_or_default());

        // Whole contours: they are grown afterwards.
        let below: Vec<Polygon> =
            below.filter(|polygon| !trim_to_bounds([*polygon], bounds).is_empty()).cloned().collect();

        let distance = self.params.scale.scaled(threshold - 0.5 * width) as f32;
        let reachable = offset_polygons(&below, distance, Corner::default())?;

        Ok(!cut_paths(Operation::Difference, paths.iter().copied(), &reachable)?.is_empty())
    }

    pub(crate) fn is_first_from_outside(&self) -> bool {
        self.number == 0 && self.params.starts_outside_on_first_layer
    }

    /// Loops come from the inside out. Those that are only the two sides of a thin wall stay so.
    fn put_in_sequence(&self, island: &mut Vec<WallLoop>, is_thin: bool) {
        if self.params.sequence == WallSequence::OuterInner || self.is_first_from_outside() {
            island.reverse();
        } else if self.params.sequence == WallSequence::InnerOuterInner && self.number > 0 && !is_thin {
            island.reverse();

            if island.len() > 2 {
                *island = sandwiched(std::mem::take(island));
            }
        }
    }

    /// `left` is what the middle of the last wall runs around.
    fn add_infill(
        &self,
        left: &[Region],
        made: usize,
        resolution: f64,
        top: Option<Vec<Region>>,
        replaced: Replaced,
        walls: &mut LayerWalls,
    ) -> Result<(), ToolpathError> {
        let corner = Corner::default();
        let scale = self.params.scale;
        let solid_spacing = self.flows.solid_infill.scaled_spacing(scale);

        let mut inset = match made {
            0 => 0,
            1 => self.sizes.outer_spacing / 2,
            _ => self.sizes.inner_spacing / 2,
        };

        let (mut overlap, mut top_overlap) = (0, 0);

        if inset > 0 {
            let whole = (inset + solid_spacing / 2) as f64 * scale.mm_per_unit();
            let of_whole = |percent| scale.scaled(Length::Percent(percent).of(whole)) as i64;

            if self.number == 0 || self.near.above.is_none() {
                overlap = of_whole(self.params.top_bottom_infill_overlap);
            } else {
                overlap = of_whole(self.params.infill_overlap);
                top_overlap = of_whole(self.params.top_bottom_infill_overlap);
            }

            inset -= overlap;
        }

        let mut simple = Vec::new();

        for region in left {
            simple.append(&mut simplify_to_polygons(region, resolution)?);
        }

        let not_filled = unite(&simple, FillRule::NonZero)?;

        // Out and in again, to leave out what is too narrow for infill.
        let least_spacing = shrink(solid_spacing, LINE_OVERLAP);
        let half_least = least_spacing as f64 / 2.0;
        let shrunk = (-inset as f64 - half_least) as f32;

        let mut infill = offset_twice(&not_filled, shrunk, half_least as f32, corner)?;

        let mut without_overlap = if least_spacing / 2 > overlap {
            offset_twice(&not_filled, shrunk, (least_spacing / 2 - overlap) as f32, corner)?
        } else {
            offset_to_regions(&not_filled, (-inset - overlap) as f32, corner)?
        };

        if let Some(mut top) = top {
            if !replaced.kept.is_empty() {
                top = subtract(polygons(&top), &replaced.kept)?;
            }

            infill = unite_both(&infill, &offset_to_regions(&top, top_overlap as f32, corner)?)?;
            without_overlap = unite_both(&without_overlap, &top)?;
        }

        if !replaced.freed.is_empty() {
            infill = unite_both(&infill, &replaced.freed)?;
            without_overlap = unite_both(&without_overlap, &replaced.freed)?;
        }

        walls.infill.append(&mut infill);
        walls.infill_without_overlap.append(&mut without_overlap);

        Ok(())
    }
}

/// Cut off to whole units.
pub(crate) fn shrink(spacing: i64, share: f64) -> i64 {
    (spacing as f64 * (1.0 - share)) as i64
}

fn keep_largest(regions: &mut Vec<Region>) {
    if regions.len() < 2 {
        return;
    }

    let mut largest = (0.0, 0);

    for (index, region) in regions.iter().enumerate() {
        let area = region.outline.area();

        if area > largest.0 {
            largest = (area, index);
        }
    }

    *regions = vec![regions.swap_remove(largest.1)];
}

/// Puts each ring in the one around it: a hole's in the next hole further in, and at last in an outline. Rings come
/// by depth, and what is left are the outer outlines.
fn nest(mut outlines: Vec<Vec<Ring>>, mut holes: Vec<Vec<Ring>>) -> Vec<Ring> {
    let count = outlines.len();

    let around = |rings: &[Vec<Ring>], depth: usize, ring: &Ring| {
        let point = *ring.polygon.points.first()?;

        Some((depth, rings[depth].iter().position(|parent| parent.polygon.contains(point))?))
    };

    for depth in 0..count {
        let mut index = 0;

        while index < holes[depth].len() {
            let ring = &holes[depth][index];
            let hole = (depth + 1..count).find_map(|depth| around(&holes, depth, ring));
            let outline = (0..count).rev().find_map(|depth| around(&outlines, depth, ring)).filter(|_| hole.is_none());

            if hole.is_none() && outline.is_none() {
                index += 1;
                continue;
            }

            let ring = holes[depth].remove(index);

            if let Some((depth, index)) = hole {
                holes[depth][index].children.push(ring);
            } else if let Some((depth, index)) = outline {
                outlines[depth][index].children.push(ring);
            }
        }
    }

    for depth in (1..count).rev() {
        let mut index = 0;

        while index < outlines[depth].len() {
            let ring = &outlines[depth][index];

            let Some((parent_depth, parent)) = (0..depth).rev().find_map(|depth| around(&outlines, depth, ring)) else {
                index += 1;
                continue;
            };

            let ring = outlines[depth].remove(index);
            outlines[parent_depth][parent].children.push(ring);
        }
    }

    outlines.into_iter().next().unwrap_or_default()
}

/// Takes walls from the outside in, and puts those from the third on before the outer one.
fn sandwiched(walls: Vec<WallLoop>) -> Vec<WallLoop> {
    // First brings every second wall before any third.
    let mut order = Vec::with_capacity(walls.len());
    let mut later = Vec::new();

    for (index, wall) in walls.iter().enumerate() {
        match wall.depth {
            0 => {
                order.append(&mut later);
                order.push(index);
            }
            1 => order.push(index),
            _ => later.push(index),
        }
    }

    order.append(&mut later);

    let depth = |place: usize| walls[order[place]].depth;
    // Islands without a third wall, and all after them, stay as they came.
    let mut result: Vec<usize> = (0..walls.len()).collect();
    let mut start = 0;

    while start < order.len() {
        let (mut outer, mut second, mut third) = (None, None, None);
        let mut end = order.len();

        for place in start..order.len() {
            match depth(place) {
                0 if second.is_some() && third.is_some() => {
                    end = place;
                    break;
                }
                0 => outer = outer.or(Some(place)),
                1 if outer.is_some() => second = second.or(Some(place)),
                2 if outer.is_some() => third = third.or(Some(place)),
                _ => {}
            }
        }

        let (Some(_), Some(_), Some(third)) = (outer, second, third) else {
            break;
        };

        let new_order = (third..end).rev().chain(start..third).map(|place| order[place]);
        result.splice(start..end, new_order.collect::<Vec<_>>());
        start = end;
    }

    let mut walls: Vec<_> = walls.into_iter().map(Some).collect();

    result.into_iter().filter_map(|index| walls[index].take()).collect()
}
