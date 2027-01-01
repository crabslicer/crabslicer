// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TreeSupport3D.cpp (organic_smooth_branches_avoid_collisions), AABBTreeLines.hpp,
// AABBTreeIndirect.hpp and Line.hpp.

//! Makes branches go straight, but not through the model.

use crabslicer_geometry::{Point, Polygon, Scale, partition};
use crabslicer_toolpaths::ToolpathError;

use super::{Branch, Settings, Volumes, closed_path};
use crate::{EPSILON, for_each};

type Place = [f64; 2];

/// A branch in a layer, as a ball. In millimetres.
struct Ball {
    layer: usize,
    place: [f32; 2],
    radius: f32,

    /// The same in units.
    units: i64,

    /// Those it is joined to in the layers beside its own.
    below: Option<usize>,
    above: Vec<usize>,

    /// The first layer that it does not reach, going up.
    layers_end: usize,
    stays: bool,
}

/// Moves the branches a little at a time, until nothing is in their way or this has gone on for long.
///
/// `below` has for each branch the one that holds it.
pub(super) fn smooth(
    layers: &mut [Vec<Branch>],
    below: &[Vec<Option<usize>>],
    settings: &Settings,
    volumes: &Volumes,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<(), ToolpathError> {
    const MOST_TIMES: usize = 100;

    let mut balls = Vec::new();
    let mut firsts = vec![0];

    for (layer, branches) in layers.iter().enumerate() {
        let (first_below, first_above) = (firsts[layer.saturating_sub(1)], balls.len() + branches.len());

        for (branch, below) in branches.iter().zip(&below[layer]) {
            let place = branch.state.place.unwrap_or(Point::new(i64::MAX, i64::MAX));
            let in_mm = |part: i64| part as f32 * settings.scale.mm_per_unit() as f32;

            balls.push(Ball {
                layer,
                place: [in_mm(place.x), in_mm(place.y)],
                radius: in_mm(branch.state.radius(settings)),
                units: branch.state.radius(settings),
                below: below.map(|index| first_below + index),
                above: branch.above.iter().map(|index| first_above + index).collect(),
                layers_end: 0,
                stays: branch.above.is_empty() || (below.is_none() && layer > 0),
            });
        }

        firsts.push(balls.len());
    }

    let highest = layers.iter().rposition(|branches| !branches.is_empty()).map_or(0, |layer| layer + 1);
    find_reach(&mut balls, settings, highest);

    let models = for_each(highest, |layer| {
        // OrcaSlicer looks for the radius before it is known, so this is always the smallest there is.
        let collision =
            if layers[layer].is_empty() { Default::default() } else { volumes.collision(0, layer, true)? };

        Ok(Sides::new(&collision, settings.scale))
    })?;

    for _ in 0..MOST_TIMES {
        if is_cancelled() {
            return Err(ToolpathError::Cancelled);
        }

        let moved = for_each(balls.len(), |index| Ok(step(&balls, index, &models, settings)))?;
        let is_done = moved.iter().all(|(_, was_in_way)| !was_in_way);

        for (ball, (place, _)) in balls.iter_mut().zip(moved) {
            ball.place = place;
        }

        if is_done {
            break;
        }
    }

    for (branch, ball) in layers.iter_mut().flatten().zip(&balls) {
        if branch.state.place.is_some() {
            let scaled = |part: f32| (part / settings.scale.mm_per_unit() as f32) as i64;
            branch.state.place = Some(Point::new(scaled(ball.place[0]), scaled(ball.place[1])));
        }
    }

    Ok(())
}

/// Finds up to which layer each ball reaches. Above its tips there is nothing of a branch.
fn find_reach(balls: &mut [Ball], settings: &Settings, count: usize) {
    let mut highest = vec![0.0f32; balls.len()];

    for index in (0..balls.len()).rev() {
        let ball = &balls[index];
        let top = settings.top(ball.layer) as f32;
        let above = ball.above.iter().map(|&above| highest[above]);
        highest[index] = if ball.above.is_empty() { top } else { above.fold(f32::MAX, f32::min) };
    }

    for (ball, highest) in balls.iter_mut().zip(highest) {
        let top = highest.min(settings.top(ball.layer) as f32 + ball.radius);
        ball.layers_end = count.min(ball.layer.max(settings.layer_up_to(top.into())) + 1);
    }
}

fn to_f64(place: [f32; 2]) -> Place {
    place.map(f64::from)
}

fn minus(a: Place, b: Place) -> Place {
    [a[0] - b[0], a[1] - b[1]]
}

fn length([x, y]: Place) -> f64 {
    (x * x + y * y).sqrt()
}

/// Where a ball goes next, and whether something was in its way.
fn step(balls: &[Ball], index: usize, models: &[Sides], settings: &Settings) -> ([f32; 2], bool) {
    /// Kept between a branch and the model, in millimetres.
    const GAP: f64 = 0.1;

    /// How far a branch moves at once, in millimetres.
    const MOST_ASIDE: f64 = 0.5;
    const MOST_STRAIGHTER: f64 = 0.2;

    let ball = &balls[index];
    let mut place = ball.place;

    if ball.stays {
        return (place, false);
    }

    // How deep it is in the model where that is the deepest. OrcaSlicer means to look below it too.
    let mut deepest: (f64, [f32; 2]) = (0.0, [0.0; 2]);

    for (layer, model) in models.iter().enumerate().take(ball.layers_end).skip(ball.layer) {
        let up = (layer - ball.layer) as f64 * settings.height();
        let reach = f64::from(ball.radius * ball.radius) - up * up;

        if reach > 0.0
            && let Some((distance, closest)) = model.closest(to_f64(place), reach)
        {
            let depth = reach.sqrt() - distance.sqrt();

            if depth > deepest.0 {
                deepest = (depth, closest.map(|part| part as f32));
            }
        }
    }

    let (depth, closest) = deepest;

    if depth > 0.0 {
        let by = (depth + GAP).clamp(0.0, MOST_ASIDE);
        let away = [place[0] - closest[0], place[1] - closest[1]].map(f64::from);
        let length = length(away);
        let away = if length > 0.0 { away.map(|part| part / length) } else { away };
        let [x, y] = to_f64(place);

        // As OrcaSlicer, this takes the distance twice.
        let wanted = [x + away[0] * by * by, y + away[1] * by * by];
        place = limited(balls, ball, place, wanted, settings).map(|part| part as f32);
    }

    let mut sum = [0.0; 2];
    let mut weight = 0.0;

    let mut add = |ball: &Ball, own: f64| {
        let place = to_f64(ball.place);
        sum = [sum[0] + own * place[0], sum[1] + own * place[1]];
    };

    for &above in &ball.above {
        add(&balls[above], ball.radius.into());
        weight += f64::from(ball.radius);
    }

    if let Some(below) = ball.below {
        add(&balls[below], weight);
        weight += weight;
    }

    let from = to_f64(place);
    let to = [0, 1].map(|axis| (1.0 - 0.5) * from[axis] + 0.5 * (sum[axis] / weight));
    let shift = minus(to, from);
    let whole = length(shift);
    let by = whole.clamp(0.0, MOST_STRAIGHTER);

    if by > 0.0 {
        let share = by / whole;
        let wanted = [from[0] + shift[0] * share, from[1] + shift[1] * share];
        place = limited(balls, ball, place, wanted, settings).map(|part| part as f32);
    }

    (place, depth > EPSILON)
}

/// No further from those above and below than it may lean, unless it is already.
fn limited(balls: &[Ball], ball: &Ball, place: [f32; 2], mut wanted: Place, settings: &Settings) -> Place {
    let others = ball.below.iter().map(|&below| (&balls[below], balls[below].units - ball.units));
    let others = others.chain(ball.above.iter().map(|&above| (&balls[above], ball.units - balls[above].units)));

    for (other, wider) in others {
        let allowed = (wider.max(0) + settings.slow) as f64 * settings.scale.mm_per_unit();
        let anchor = to_f64(other.place);
        let apart = minus(wanted, anchor);
        let distance = length(apart);
        let allowed = allowed.max(length(minus(to_f64(place), anchor)));

        if distance > allowed && distance > EPSILON {
            let share = allowed / distance;
            wanted = [anchor[0] + apart[0] * share, anchor[1] + apart[1] * share];
        }
    }

    wanted
}

/// The sides of polygons in millimetres, in halves of halves.
#[derive(Default)]
struct Sides {
    lines: Vec<[Place; 2]>,
    root: Option<Node>,
}

#[derive(Clone, Copy)]
struct Area {
    low: Place,
    high: Place,
}

enum Node {
    Leaf(usize, Area),
    Halves(Box<[Node; 2]>, Area),
}

impl Sides {
    fn new(polygons: &[Polygon], scale: Scale) -> Self {
        let in_mm = |point: &Point| [point.x as f64 * scale.mm_per_unit(), point.y as f64 * scale.mm_per_unit()];
        let mut lines: Vec<[Place; 2]> = Vec::new();

        for polygon in polygons {
            let path: Vec<Place> = closed_path(polygon).iter().map(in_mm).collect();
            lines.extend(path.windows(2).map(|side| [side[0], side[1]]));
        }

        let middles: Vec<Place> = lines.iter().map(|[a, b]| [0, 1].map(|axis| (a[axis] + b[axis]) * 0.5)).collect();
        let mut order: Vec<usize> = (0..lines.len()).collect();
        let root = (!order.is_empty()).then(|| Node::new(&lines, &middles, &mut order));

        Self { lines, root }
    }

    /// The closest point, with the square of its distance, which is less than `reach`.
    fn closest(&self, place: Place, reach: f64) -> Option<(f64, Place)> {
        let mut best = (reach, None);

        if let Some(root) = &self.root {
            root.find_closest(&self.lines, place, &mut best);
        }

        best.1.map(|closest| (best.0, closest))
    }
}

impl Node {
    fn new(lines: &[[Place; 2]], middles: &[Place], part: &mut [usize]) -> Self {
        let mut area = Area { low: [f64::MAX; 2], high: [f64::MIN; 2] };

        for end in part.iter().flat_map(|&line| lines[line]) {
            for axis in 0..2 {
                area.low[axis] = area.low[axis].min(end[axis]);
                area.high[axis] = area.high[axis].max(end[axis]);
            }
        }

        if let [only] = part {
            return Self::Leaf(*only, area);
        }

        let [width, depth] = minus(area.high, area.low);
        let middle = (part.len() - 1) / 2;
        partition(middles, part, usize::from(depth > width), middle);

        let (some, others) = part.split_at_mut(middle + 1);

        Self::Halves(Box::new([Self::new(lines, middles, some), Self::new(lines, middles, others)]), area)
    }

    fn area(&self) -> &Area {
        match self {
            Self::Leaf(_, area) | Self::Halves(_, area) => area,
        }
    }

    fn find_closest(&self, lines: &[[Place; 2]], place: Place, best: &mut (f64, Option<Place>)) {
        let halves = match self {
            Self::Leaf(line, _) => {
                let (distance, closest) = closest_on(lines[*line], place);

                if distance < best.0 {
                    *best = (distance, Some(closest));
                }

                return;
            }
            Self::Halves(halves, _) => halves,
        };

        let distances = halves.each_ref().map(|half| half.area().distance_squared(place));
        let is_around = distances.map(|distance| distance == 0.0);

        for half in 0..2 {
            if is_around[half] {
                halves[half].find_closest(lines, place, best);
            }
        }

        for half in if distances[0] < distances[1] { [0, 1] } else { [1, 0] } {
            if !is_around[half] && distances[half] < best.0 {
                halves[half].find_closest(lines, place, best);
            }
        }
    }
}

impl Area {
    fn distance_squared(&self, place: Place) -> f64 {
        let [x, y] = [0, 1].map(|axis| (self.low[axis] - place[axis]).max(place[axis] - self.high[axis]).max(0.0));

        x * x + y * y
    }
}

fn closest_on([a, b]: [Place; 2], place: Place) -> (f64, Place) {
    let (along, to) = (minus(b, a), minus(place, a));
    let dot = |a: Place, b: Place| a[0] * b[0] + a[1] * b[1];
    let whole = dot(along, along);

    if whole == 0.0 {
        return (dot(to, to), a);
    }

    let share = dot(to, along) / whole;

    if share <= 0.0 {
        return (dot(to, to), a);
    }

    if share >= 1.0 {
        let to = minus(place, b);

        return (dot(to, to), b);
    }

    let apart = [share * along[0] - to[0], share * along[1] - to[1]];

    (dot(apart, apart), [a[0] + share * along[0], a[1] + share * along[1]])
}
