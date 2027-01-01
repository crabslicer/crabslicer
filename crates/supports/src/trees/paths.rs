// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TreeSupport3D.cpp (create_layer_pathing, increase_areas_one_layer,
// increase_single_area, merge_influence_areas and the functions these need) and AABBTreeIndirect.hpp.

//! Brings branches down, one layer at a time, and joins those that meet.
//!
//! For each branch, this keeps the area in which its middle can be. Going down a layer, the area gets as much larger as
//! the branch may move, without the places from which there is no way on.

use crabslicer_clipper::offset_polygons;
use crabslicer_geometry::{Bounds, Polygon, partition};
use crabslicer_toolpaths::ToolpathError;

use super::settings::divide_up;
use super::volumes::Pace;
use super::{
    Branch, Growth, MITER, Settings, State, Volumes, area, closest_within, grow_around, subtract_near, unite_lines,
    widened,
};
use crate::{CLOSE, for_each, intersect};

/// How much faster than they may branches move, in units. OrcaSlicer means this to be micrometres.
const MORE_SPEED: i64 = 5;

/// A way for a branch to get to the next layer.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Attempt {
    pace: Pace,
    speed: i64,
    gets_wider: bool,

    /// It may end up in a part of the model.
    is_last_resort: bool,
    has_least_gap: bool,
    moves: bool,
}

/// Where a branch can be if it is to reach the bed, and where if it may stand on the model.
#[derive(Clone, Debug, Default)]
struct Reach {
    to_bed: Vec<Polygon>,
    to_model: Vec<Polygon>,
}

/// A branch on its way to the next layer, where it may join others.
#[derive(Clone, Debug)]
struct Candidate {
    state: State,
    above: Vec<usize>,
    area: Vec<Polygon>,

    /// Empty for one that joins no others here.
    reach: Reach,
    bounds: Bounds,
}

struct Walker<'a> {
    settings: &'a Settings,
    volumes: &'a Volumes<'a>,
}

/// Adds to each layer what comes down from the one above it.
pub(super) fn go_down(
    layers: &mut [Vec<Branch>],
    settings: &Settings,
    volumes: &Volumes,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<(), ToolpathError> {
    let walker = Walker { settings, volumes };

    for layer in (1..layers.len()).rev() {
        if is_cancelled() {
            return Err(ToolpathError::Cancelled);
        }

        let (lower, upper) = layers.split_at_mut(layer);
        let (own, below) = (&mut upper[0], &mut lower[layer - 1]);
        let moved = for_each(own.len(), |index| walker.go_down(&own[index], index, layer))?;
        let mut joining = Vec::new();

        for (branch, moved) in own.iter_mut().zip(moved) {
            match moved {
                Some(moved) if moved.reach.to_bed.is_empty() && moved.reach.to_model.is_empty() => {
                    below.push(moved.into_branch());
                }
                Some(moved) => joining.push(moved),
                None => {
                    branch.state.place = None;
                    branch.state.stands_well = false;
                    branch.state.is_lost = true;
                }
            }
        }

        for mut joined in walker.join_all(joining, layer)? {
            if !joined.area.is_empty() {
                joined.area = unite_lines(&joined.area, &[], settings)?;
                below.push(joined.into_branch());
            }
        }
    }

    Ok(())
}

impl Candidate {
    fn into_branch(self) -> Branch {
        Branch { state: self.state, above: self.above, area: self.area }
    }

    fn clear(&mut self) {
        self.above.clear();
        self.area.clear();
        self.reach = Reach::default();
    }
}

fn bounds_of<'a>(polygons: impl IntoIterator<Item = &'a Polygon>) -> Bounds {
    Bounds::of_polygons(polygons).unwrap_or_default().grown(CLOSE as i64)
}

impl Walker<'_> {
    /// How far a branch may move at once without passing through something.
    fn safe_step(&self, has_least_gap: bool) -> i64 {
        /// Where nothing else limits it, in millimetres.
        const USUAL: f64 = 0.1;

        let Settings { top_gap, bottom_gap, least_feature, least_side_gap, side_gap, .. } = *self.settings;
        let gap = if has_least_gap { least_side_gap } else { side_gap };
        let step = gap + if top_gap.min(bottom_gap) > 0 { least_feature } else { 0 };

        if step == 0 { self.settings.scaled(USUAL) } else { step }
    }

    /// `None` if it cannot go further down.
    fn go_down(&self, parent: &Branch, index: usize, layer: usize) -> Result<Option<Candidate>, ToolpathError> {
        let Self { settings, volumes } = self;
        let Settings { fast, slow, .. } = **settings;

        let state = parent.state.one_lower();
        let parent_radius = parent.state.free_radius(settings);
        let parent_gap = parent.state.has_least_gap;
        let walls = volumes.walls(parent_radius, layer, parent_gap)?;
        let radius = state.free_radius(settings);
        let safe_step = self.safe_step(state.has_least_gap);

        // A branch that gets wider on all sides needs that much more room, but is not really faster.
        let (mut more, mut more_slowly) = (MORE_SPEED, 0);
        let ceiled = volumes.ceil_with_gap(parent_radius, parent_gap);
        let wider = settings.radius(parent.state.grown_layers + 1, parent.state.foot);
        let growth = wider - parent_radius;

        if ceiled == volumes.ceil_with_gap(wider, parent_gap) || wider < settings.branch_radius {
            more += growth;
        } else {
            more_slowly += growth.min((fast + more) - (slow + more_slowly));
        }

        if settings.foot_layers > layer as i64
            && settings.least_radius(layer - 1) < settings.radius(state.grown_layers + 1, state.foot)
        {
            let with_foot = settings.radius(parent.state.grown_layers + 1, parent.state.foot + 1.0);

            if ceiled == volumes.ceil_with_gap(with_foot, parent_gap) {
                more = (more as f64 + settings.foot_growth) as i64;
            } else {
                more_slowly += (settings.foot_growth as i64).min(fast - (slow + more_slowly));
            }
        }

        let fast_speed = fast + more;
        let slow_speed = slow + more + more_slowly;

        let is_far = radius / safe_step - i64::from(fast + more < radius + safe_step)
            > divide_up(more + more_slowly + slow, safe_step);

        let unchecked = if is_far { safe_step + radius } else { 0 };
        let attempts = self.attempts(parent, &state, slow_speed, fast_speed, layer)?;
        let (mut reached_slowly, mut reached_fast) = (None, None);

        for attempt in attempts {
            let is_slow = attempt.speed == slow_speed;

            if attempt.moves && reached_slowly.is_none() && (is_slow || !is_far) {
                let growth = Growth { distance: slow_speed, step: safe_step, unchecked, least_steps: 2 };
                reached_slowly = Some(grow_around(&parent.area, growth, &walls, settings)?);
            }

            if attempt.moves && reached_fast.is_none() && !is_slow {
                let growth = Growth { distance: fast_speed, step: safe_step, unchecked, least_steps: 1 };

                reached_fast = Some(match &reached_slowly {
                    Some(slowly) if !is_far => {
                        let distance = fast - (slow + more_slowly);
                        let growth = Growth { distance, unchecked: safe_step + radius, ..growth };

                        grow_around(slowly, growth, &walls, settings)?
                    }
                    _ => grow_around(&parent.area, growth, &walls, settings)?,
                });
            }

            let nothing = Vec::new();

            let moved = if attempt.is_last_resort {
                /// Lines get this wide, in millimetres, so that they can get larger.
                const WIDTH: f64 = 0.005;

                let outlines = widened(&parent.area, settings, WIDTH)?;
                let all = super::unite_both(&parent.area, &outlines)?;

                self.try_out(&attempt, parent, &all, ((fast + more) as f64 * 1.5) as i64, layer)?
            } else {
                let reached = if is_slow { &reached_slowly } else { &reached_fast };

                self.try_out(&attempt, parent, reached.as_ref().unwrap_or(&nothing), 0, layer)?
            };

            if let Some((state, free, reach)) = moved {
                return self.moved(state, &attempt, parent, index, free, reach, layer).map(Some);
            }
        }

        Ok(None)
    }

    /// What to try, the best first.
    fn attempts(
        &self,
        parent: &Branch,
        state: &State,
        slow: i64,
        fast: i64,
        layer: usize,
    ) -> Result<Vec<Attempt>, ToolpathError> {
        let Self { settings, volumes } = self;

        let attempt = |pace, speed, gets_wider, moves| Attempt {
            pace,
            speed,
            gets_wider,
            is_last_resort: false,
            has_least_gap: false,
            moves,
        };

        let mut attempts = Vec::new();

        if state.is_safe {
            attempts.push(attempt(Pace::Slow, slow, true, true));
            attempts.push(attempt(Pace::Slow, slow, false, true));

            if state.below_tip < settings.tip_layers {
                attempts.push(attempt(Pace::FastSafe, slow, true, true));
            }

            attempts.push(attempt(Pace::FastSafe, fast, true, true));
            attempts.push(attempt(Pace::FastSafe, fast, false, true));
        } else {
            attempts.push(attempt(Pace::Slow, slow, true, false));

            if state.below_tip < settings.tip_layers.div_ceil(2) {
                attempts.push(attempt(Pace::Fast, slow, true, false));
            }

            attempts.push(attempt(Pace::FastSafe, fast, true, false));
            attempts.push(attempt(Pace::FastSafe, fast, false, true));
            attempts.push(attempt(Pace::Fast, fast, false, true));
        }

        if state.has_least_gap {
            attempts = attempts
                .into_iter()
                .flat_map(|attempt| [attempt, Attempt { has_least_gap: true, ..attempt }])
                .collect();
        }

        let has_last_resort = state.is_to_bed
            || (state.stands_well
                && intersect(&parent.area, &volumes.placeable(state.free_radius(settings), layer)?)?.is_empty());

        if has_last_resort {
            attempts.push(Attempt {
                is_last_resort: true,
                has_least_gap: state.has_least_gap,
                ..attempt(Pace::Fast, fast, false, true)
            });
        }

        if state.is_still() && state.is_safe {
            attempts.insert(0, attempt(Pace::Slow, 0, true, false));
        }

        // The first of equal ones is enough.
        let mut kept: Vec<Attempt> = Vec::with_capacity(attempts.len());

        for attempt in attempts {
            if !kept.contains(&attempt) {
                kept.push(attempt);
            }
        }

        Ok(kept)
    }

    /// Gives how the branch is then, where it can move to, and what of that is free.
    ///
    /// `distance` is how much further than `reached` it may move.
    fn try_out(
        &self,
        attempt: &Attempt,
        parent: &Branch,
        reached: &[Polygon],
        distance: i64,
        layer: usize,
    ) -> Result<Option<(State, Vec<Polygon>, Reach)>, ToolpathError> {
        let Self { settings, volumes } = self;
        let tiny = settings.tiny_area();
        let Attempt { pace, has_least_gap, .. } = *attempt;
        let below = layer - 1;

        let mut state = parent.state.one_lower();
        state.grown_layers += usize::from(attempt.gets_wider);
        let mut radius = state.free_radius(settings);

        let reached = if !attempt.moves {
            parent.area.clone()
        } else if distance > 0 {
            let step = self.safe_step(state.has_least_gap);
            let growth = Growth { distance, step, unchecked: step + radius, least_steps: 1 };
            let walls = volumes.walls(parent.state.free_radius(settings), layer, parent.state.has_least_gap)?;

            grow_around(reached, growth, &walls, settings)?
        } else {
            reached.to_vec()
        };

        let free_of = |others: &[Polygon]| unite_lines(&subtract_near(&reached, others)?, &[], settings);

        let mut reach = Reach {
            to_bed: free_of(&volumes.avoidance(radius, below, pace, false, has_least_gap)?)?,
            to_model: Vec::new(),
        };

        state.is_to_bed |= area(&reach.to_bed) > tiny;

        if settings.stands_on_model {
            reach.to_model = free_of(&volumes.avoidance(radius, below, pace, true, has_least_gap)?)?;

            if !state.stands_well {
                if area(&reach.to_model) >= tiny {
                    state.stands_well = true;
                } else {
                    reach.to_model = free_of(&volumes.collision(radius, below, has_least_gap)?)?;
                }
            }
        }

        let free_area =
            |state: &State, reach: &Reach| area(if state.is_to_bed { &reach.to_bed } else { &reach.to_model });

        if attempt.gets_wider && free_area(&state, &reach) > tiny {
            let before = volumes.ceil_with_gap(radius, has_least_gap);
            self.widen(&mut state, attempt, &reached, layer)?;
            radius = state.free_radius(settings);

            if before != volumes.ceil_with_gap(radius, has_least_gap) {
                if state.is_to_bed {
                    reach.to_bed = free_of(&volumes.avoidance(radius, below, pace, false, has_least_gap)?)?;
                }

                if settings.stands_on_model {
                    reach.to_model = free_of(&self.in_way_to_model(&state, radius, attempt, below)?)?;
                }
            }
        }

        Ok((free_area(&state, &reach) > tiny).then_some((state, reached, reach)))
    }

    fn in_way_to_model(
        &self,
        state: &State,
        radius: i64,
        attempt: &Attempt,
        layer: usize,
    ) -> Result<super::Areas, ToolpathError> {
        if state.stands_well {
            self.volumes.avoidance(radius, layer, attempt.pace, true, attempt.has_least_gap)
        } else {
            self.volumes.collision(radius, layer, attempt.has_least_gap)
        }
    }

    /// Makes a branch as wide as it should be, if there is room for that.
    fn widen(
        &self,
        state: &mut State,
        attempt: &Attempt,
        reached: &[Polygon],
        layer: usize,
    ) -> Result<(), ToolpathError> {
        let Self { settings, volumes } = self;
        let has_least_gap = attempt.has_least_gap;
        let radius = state.free_radius(settings);
        let (is_to_bed, unchanged) = (state.is_to_bed, *state);

        let has_room = |radius: i64, wider: i64| -> Result<bool, ToolpathError> {
            if volumes.ceil_with_gap(wider, has_least_gap) <= volumes.ceil_with_gap(radius, has_least_gap) {
                return Ok(true);
            }

            let in_way = if is_to_bed {
                volumes.avoidance(wider, layer - 1, attempt.pace, false, has_least_gap)?
            } else if settings.stands_on_model {
                self.in_way_to_model(&unchanged, wider, attempt, layer - 1)?
            } else {
                return Ok(false);
            };

            Ok(area(&subtract_near(reached, &in_way)?) > settings.tiny_area())
        };

        let wanted = state.radius(settings);

        if radius < settings.branch_radius && radius < wanted {
            let target = wanted.min(settings.branch_radius);
            let mut free = volumes.next_ceil(radius, has_least_gap);

            while free < target {
                let next = volumes.next_ceil(free + 1, has_least_gap);

                if !has_room(radius, next)? {
                    break;
                }

                free = next;
            }

            while state.grown_layers + 1 < state.below_tip {
                let next = settings.radius(state.grown_layers + 1, state.foot);

                if next > free || next > state.radius(settings) {
                    break;
                }

                state.grown_layers += 1;
            }
        }

        let growth = (settings.foot_growth - settings.growth).max(0.0) as i64;
        let wanted = state.radius(settings);
        let foot = ((settings.least_radius(layer - 1) - wanted) as f64 / growth as f64).min(1.0);

        if foot > 0.0
            && is_to_bed
            && wanted >= settings.branch_radius
            && has_room(state.free_radius(settings), settings.radius(state.grown_layers, state.foot + foot))?
        {
            state.foot += foot;
        }

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn moved(
        &self,
        mut state: State,
        attempt: &Attempt,
        parent: &Branch,
        index: usize,
        reached: Vec<Polygon>,
        reach: Reach,
        layer: usize,
    ) -> Result<Candidate, ToolpathError> {
        let Self { settings, volumes } = self;
        let joins = attempt.moves && !(attempt.has_least_gap && state.below_tip < settings.tip_layers);

        if attempt.moves {
            state.still_layers = 0;
        } else {
            state.place = parent.state.place;
        }

        state.is_safe = attempt.pace != Pace::Fast;
        state.has_least_gap &= attempt.has_least_gap;

        let collision = volumes.collision(state.free_radius(settings), layer - 1, state.has_least_gap)?;
        let free = subtract_near(&reached, &collision)?;
        let area = unite_lines(&free, &unite_lines(&reach.to_bed, &reach.to_model, settings)?, settings)?;

        let reach = Reach {
            to_bed: if joins && state.is_to_bed { reach.to_bed } else { Vec::new() },
            to_model: if joins { reach.to_model } else { Vec::new() },
        };

        Ok(Candidate { state, above: vec![index], bounds: bounds_of(&area), area, reach })
    }

    /// Joins branches that can meet. Which ones do depends on the order, so this is OrcaSlicer's.
    fn join_all(&self, candidates: Vec<Candidate>, layer: usize) -> Result<Vec<Candidate>, ToolpathError> {
        /// As many are compared with each other at first.
        const GROUP: usize = 4;

        if candidates.len() < 2 {
            return Ok(candidates);
        }

        let middles: Vec<[f64; 2]> = candidates
            .iter()
            .map(|Candidate { bounds: Bounds { min, max }, .. }| {
                [((min.x + max.x) / 2) as f64, ((min.y + max.y) / 2) as f64]
            })
            .collect();

        let mut order: Vec<usize> = (0..candidates.len()).collect();
        put_together(&candidates, &middles, &mut order);

        let mut candidates: Vec<Option<Candidate>> = candidates.into_iter().map(Some).collect();
        let mut groups: Vec<Vec<Candidate>> = Vec::new();

        for group in order.chunks(GROUP) {
            groups.push(group.iter().filter_map(|&index| candidates[index].take()).collect());
        }

        let mut groups = for_each(groups.len(), |index| self.join_group(groups[index].clone(), layer))?;

        while groups.len() > 1 {
            groups = for_each(groups.len().div_ceil(2), |index| match &groups[2 * index..] {
                [some, others, ..] => self.join_groups(some.clone(), others.clone(), layer),
                rest => Ok(rest[0].clone()),
            })?;
        }

        Ok(groups.pop().unwrap_or_default())
    }

    fn join_group(&self, mut group: Vec<Candidate>, layer: usize) -> Result<Vec<Candidate>, ToolpathError> {
        let mut index = 0;

        while index + 1 < group.len() {
            let mut joined = None;

            for other in index + 1..group.len() {
                let (own, others) = group.split_at_mut(other);

                if self.join(&mut own[index], &mut others[0], layer)? {
                    joined = Some(other);
                    break;
                }
            }

            // One that joined another is compared with all the others again.
            match joined {
                Some(other) => drop(group.swap_remove(other)),
                None => index += 1,
            }
        }

        Ok(group)
    }

    fn join_groups(
        &self,
        mut some: Vec<Candidate>,
        mut others: Vec<Candidate>,
        layer: usize,
    ) -> Result<Vec<Candidate>, ToolpathError> {
        let mut first = 0;

        for other in 0..others.len() {
            let mut joined = None;

            for (index, own) in some.iter_mut().enumerate() {
                if self.join(own, &mut others[other], layer)? {
                    joined = Some(index);
                    break;
                }
            }

            let Some(joined) = joined else {
                continue;
            };

            others.swap(first, other);
            first += 1;

            let mut next = joined + 1;

            while next < some.len() {
                let (own, rest) = some.split_at_mut(next);

                if self.join(&mut own[joined], &mut rest[0], layer)? {
                    some.swap_remove(next);
                } else {
                    next += 1;
                }
            }
        }

        some.extend(others.into_iter().skip(first));

        Ok(some)
    }

    /// Makes one of two branches if they can meet in the layer below. The other one is empty then.
    fn join(&self, own: &mut Candidate, other: &mut Candidate, layer: usize) -> Result<bool, ToolpathError> {
        let Self { settings, volumes } = self;
        let (a, b) = (own.state, other.state);

        if a.stands_well != b.stands_well || a.has_least_gap != b.has_least_gap {
            return Ok(false);
        }

        let is_own_wider = a.free_radius(settings) > b.free_radius(settings);
        let (thin, wide) = if is_own_wider { (&*other, &*own) } else { (&*own, &*other) };
        let difference = (wide.state.radius(settings) - thin.state.radius(settings)).abs();

        if !thin.bounds.grown(difference).overlaps(wide.bounds) {
            return Ok(false);
        }

        let is_to_bed = a.is_to_bed && b.is_to_bed;
        let mut growth = 0;

        if !is_to_bed {
            if a.is_to_bed != b.is_to_bed {
                let (on_model, on_bed) = if a.is_to_bed { (b, a) } else { (a, b) };
                let wider = on_bed.radius(settings) - on_model.radius(settings);

                if wider > 0 {
                    growth = on_model.growth_on_model + wider;
                }

                if growth > settings.growth_on_model {
                    return Ok(false);
                }
            }

            let has_roof = a.holds_roof || b.holds_roof;

            if !has_roof && a.below_tip.max(b.below_tip) < settings.least_layers_on_model {
                return Ok(false);
            }
        }

        if !wide.state.is_safe && thin.state.is_safe {
            return Ok(false);
        }

        // The thinner one must also have room for what the other one has more.
        let radius = thin.state.free_radius(settings);
        let collision = volumes.collision(radius, layer - 1, a.has_least_gap && b.has_least_gap)?;
        let step = 2 * (settings.side_gap + radius - 3);
        let to_wider = Growth { distance: difference, step, unchecked: 0, least_steps: 0 };

        let common =
            |thin: &[Polygon], wide: &[Polygon]| intersect(&grow_around(thin, to_wider, &collision, settings)?, wide);

        let shared = if is_to_bed {
            common(&thin.reach.to_bed, &wide.reach.to_bed)?
        } else {
            common(&thin.reach.to_model, &wide.reach.to_model)?
        };

        /// What is narrower than twice this is too little, in millimetres.
        const LEAST: f64 = 0.025;

        let tiny = settings.tiny_area();
        let inwards = -settings.scale.scaled(LEAST) as f32;

        if area(&shared) <= tiny || area(&offset_polygons(&shared, inwards, MITER)?) <= tiny {
            return Ok(false);
        }

        let mut state = self.joined(&a, &b);
        state.wanted = closest_within(&shared, a.wanted);
        state.growth_on_model = if growth == 0 { a.growth_on_model.max(b.growth_on_model) } else { growth };

        let area = unite_lines(&common(&thin.area, &wide.area)?, &shared, settings)?;

        let reach = if !is_to_bed {
            Reach { to_bed: Vec::new(), to_model: shared }
        } else {
            let to_model = match (settings.stands_on_model, state.stands_well) {
                (false, _) => Vec::new(),
                (true, true) => unite_lines(&common(&thin.reach.to_model, &wide.reach.to_model)?, &shared, settings)?,
                (true, false) => area.clone(),
            };

            Reach { to_bed: shared, to_model }
        };

        own.above.append(&mut other.above);
        own.state = state;
        own.bounds = bounds_of(area.iter().chain(&reach.to_bed).chain(&reach.to_model));
        own.area = area;
        own.reach = reach;
        other.clear();

        Ok(true)
    }

    fn joined(&self, a: &State, b: &State) -> State {
        let settings = self.settings;
        let higher = if a.tip > b.tip { a } else { b };
        let missing_roofs = a.missing_roofs.max(b.missing_roofs);

        let mut state = State {
            layer: a.layer,
            tip: higher.tip,
            wanted: a.wanted,
            place: None,
            below_tip: a.below_tip.max(b.below_tip),
            grown_layers: a.grown_layers.max(b.grown_layers),
            foot: 0.0,
            growth_on_model: 0,
            still_layers: a.still_layers.max(b.still_layers),
            missing_roofs,
            roof_depth: if missing_roofs > 0 { a.roof_depth.max(b.roof_depth) } else { 0 },
            is_to_bed: a.is_to_bed && b.is_to_bed,
            stands_well: a.stands_well && b.stands_well,
            has_least_gap: a.has_least_gap || b.has_least_gap,
            holds_roof: a.holds_roof || b.holds_roof,
            is_safe: a.is_safe || b.is_safe,
            is_deleted: false,
            is_marked: false,
            is_lost: false,
        };

        // As wide as the wider one, which may have got so for the bed.
        let wider = a.free_radius(settings).max(b.free_radius(settings)) - state.free_radius(settings);
        let growth = settings.foot_growth - settings.growth;

        if growth != 0.0 {
            state.foot = wider.abs() as f64 / growth;
        }

        state
    }
}

/// Puts candidates next to each other that are close, by halving them again and again.
fn put_together(candidates: &[Candidate], middles: &[[f64; 2]], part: &mut [usize]) {
    if part.len() < 2 {
        return;
    }

    let bounds = part.iter().map(|&index| candidates[index].bounds).reduce(Bounds::merged).unwrap_or_default();
    let is_tall = bounds.max.y - bounds.min.y > bounds.max.x - bounds.min.x;
    let middle = (part.len() - 1) / 2;
    partition(middles, part, usize::from(is_tall), middle);

    let (some, others) = part.split_at_mut(middle + 1);
    put_together(candidates, middles, some);
    put_together(candidates, middles, others);
}
