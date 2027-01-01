// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: GCode/ExtrusionProcessor.hpp and GCode.cpp (overhang_fan_overlap_threshold).

//! Finds where along a line the fan has to blow harder, since too little is below.

use crabslicer_geometry::{Point, Scale};

use crate::lines::{Line, Role};
use crate::outline_tree::OutlineTree;
use crate::params::{GcodeParams, OverhangSpeed};
use crate::writer::EPSILON;

type Place = [f64; 2];

/// Changes of speed up to this, in millimetres a second, are not worth a command.
const LEAST_CHANGE: f32 = 1.0;

/// A place on a line.
#[derive(Clone, Copy, Debug)]
struct Sample {
    place: Place,

    /// How far the edge of the line is outside of what is below it, in millimetres.
    overhang: f32,
}

/// What is printed from a place on, as far as the next one.
#[derive(Clone, Copy, Debug)]
pub struct Step {
    pub point: Point,
    pub needs_fan: bool,
}

/// How a line is printed, depending on how far it hangs over.
struct Rules {
    width: f32,

    /// Where nothing hangs over, in millimetres a second.
    speed: f32,

    /// How fast lines are that hang over so far, in order.
    sections: Vec<(f32, f32)>,

    /// The fan blows harder where no more than this share of the width lies on something.
    fan_overlap: Option<f32>,
}

/// Cuts a line where the fan starts or stops blowing harder. `speed` is in millimetres a second and `volume` in mm³ for
/// each millimetre.
pub fn cut_at_overhangs(
    line: &Line,
    below: &OutlineTree,
    params: &GcodeParams,
    speed: f64,
    volume: f64,
    scale: Scale,
) -> Vec<Step> {
    let rules = Rules::new(line, params, speed, volume);
    let offset = 0.5 * line.width;
    let sample = |place: Place| Sample { place, overhang: (below.distance(place) + f64::from(offset)) as f32 };

    let places = line.points.iter().map(|point| [point.x, point.y].map(|value| value as f64 * scale.mm_per_unit()));
    let samples = add_crossings(places.map(sample), below, line.width);
    let samples = add_pockets(samples, &rules, sample);
    let samples = add_ends(samples, &rules, sample);

    let overlap = |sample: &Sample| 1.0 - sample.overhang * (1.0 / line.width);

    let steps = samples.iter().enumerate().map(|(index, here)| {
        let next = samples.get(index + 1).unwrap_or(here);
        let [x, y] = here.place.map(|value| scale.scaled(value) as i64);

        Step { point: Point::new(x, y), needs_fan: rules.needs_fan_at(overlap(here).min(overlap(next))) }
    });

    steps.collect()
}

impl Rules {
    fn new(line: &Line, params: &GcodeParams, speed: f64, volume: f64) -> Self {
        /// How much of the width lies on something, in percent, for each speed below.
        const OVERLAPS: [f64; 6] = [90.0, 75.0, 50.0, 25.0, 13.0, 0.0];

        /// In millimetres a second. Below this, a speed is not set.
        const LEAST_SPEED: f64 = 0.5;

        let speeds = &params.speeds;
        let fastest = params.filament.max_volume / volume;
        let mut usual = if line.role == Role::OuterWall { speeds.outer_wall } else { speeds.inner_wall };

        if usual == 0.0 {
            usual = fastest;
        }

        if params.filament.max_volume > 0.0 {
            usual = usual.min(fastest);
        }

        let percent = |speed: OverhangSpeed| {
            let speed = match speed {
                OverhangSpeed::Absolute(speed) => speed,
                OverhangSpeed::Percent(percent) => usual * percent / 100.0,
            };

            if speed < LEAST_SPEED { 100.0 } else { speed * 100.0 / usual }
        };

        let [first, second, third, fourth] = speeds.overhangs.map(percent);
        let percents = [100.0, first, second, third, fourth, speeds.bridge * 100.0 / usual];

        let section = |(overlap, percent): (f64, f64)| {
            let overhang = f64::from(line.width) * (1.0 - overlap / 100.0);

            (overhang as f32, (f64::from(usual as f32) * percent / 100.0) as f32)
        };

        let sections = OVERLAPS.into_iter().zip(percents).map(section).collect();

        let knows_overlap = !matches!(line.role, Role::Bridge | Role::OverhangWall);
        let fan_overlap = params.cooling.overhang_overlap.filter(|_| knows_overlap).map(|overlap| overlap as f32);

        Self { width: line.width, speed: speed as f32, sections, fan_overlap }
    }

    fn speed_at(&self, overhang: f32) -> f32 {
        let [(first, _), .., (last, slowest)] = self.sections[..] else {
            return self.speed;
        };

        let speed = if overhang <= first {
            self.speed
        } else if overhang >= last {
            slowest
        } else {
            let after = self.sections.partition_point(|section| section.0 < overhang);
            let [(from, before), (to, after)] = [self.sections[after - 1], self.sections[after]];
            let share = ((overhang - from) / (to - from)).clamp(0.0, 1.0);

            (1.0 - share) * before + share * after
        };

        speed.round().min(self.speed)
    }

    fn needs_fan_at(&self, overlap: f32) -> bool {
        self.fan_overlap.is_some_and(|least| overlap <= least)
    }

    fn needs_fan(&self, overhang: f32) -> bool {
        self.needs_fan_at(1.0 - overhang * (1.0 / self.width))
    }

    fn are_alike(&self, a: f32, b: f32) -> bool {
        (self.speed_at(a) - self.speed_at(b)).abs() <= LEAST_CHANGE && self.needs_fan(a) == self.needs_fan(b)
    }

    fn is_worse(&self, a: f32, b: f32) -> bool {
        self.speed_at(a) < self.speed_at(b) - LEAST_CHANGE || self.needs_fan(a) && !self.needs_fan(b)
    }

    /// Whether anything can hang over so far that it matters.
    fn matter(&self) -> bool {
        self.fan_overlap.is_some() || self.sections.iter().any(|&(_, speed)| speed <= self.speed)
    }
}

/// In millimetres. Places closer to each other would make the head stutter.
fn least_spacing(width: f32) -> f64 {
    f64::from(width) * 0.25
}

fn minus(a: Place, b: Place) -> Place {
    [a[0] - b[0], a[1] - b[1]]
}

fn distance(a: Place, b: Place) -> f64 {
    let [x, y] = minus(a, b);

    (x * x + y * y).sqrt()
}

fn between(a: Place, b: Place, share: f64) -> Place {
    let [x, y] = minus(b, a);

    [a[0] + share * x, a[1] + share * y]
}

/// Adds where the line leaves what is below it.
fn add_crossings(samples: impl Iterator<Item = Sample>, below: &OutlineTree, width: f32) -> Vec<Sample> {
    let offset = 0.5 * width;
    let is_outside = |sample: &Sample| f64::from(sample.overhang) > f64::from(offset) + EPSILON;
    let mut all: Vec<Sample> = Vec::new();

    for next in samples {
        if let Some(&before) = all.last()
            && is_outside(&before) != is_outside(&next)
        {
            let is_far = |&place: &Place| {
                distance(place, before.place) > least_spacing(width)
                    && distance(next.place, place) > least_spacing(width)
            };

            let crossings = below.crossings(before.place, next.place).into_iter().filter(is_far);
            all.extend(crossings.map(|place| Sample { place, overhang: offset }));
        }

        all.push(next);
    }

    all
}

/// Adds where something is missing below the middle of a line, though there is something below its ends.
fn add_pockets(samples: Vec<Sample>, rules: &Rules, sample: impl Fn(Place) -> Sample) -> Vec<Sample> {
    /// In millimetres.
    const LEAST_LENGTH: f64 = 2.0;

    /// How often a line is halved at most.
    const DEPTH: usize = 10;

    if !rules.matter() {
        return samples;
    }

    let least_length = LEAST_LENGTH.max(4.0 * least_spacing(rules.width));
    let mut all = Vec::with_capacity(samples.len());

    for (index, here) in samples.iter().enumerate() {
        all.push(*here);

        let Some(next) = samples.get(index + 1) else {
            break;
        };

        let length = distance(next.place, here.place);
        let mut inside: Vec<(f64, Sample)> = Vec::new();
        let mut parts = vec![(0.0, 1.0, DEPTH)];

        while let Some((from, to, depth)) = parts.pop() {
            if depth == 0 || (to - from) * length < least_length {
                continue;
            }

            let middle = 0.5 * (from + to);
            inside.push((middle, sample(between(here.place, next.place, middle))));
            parts.extend([(from, middle, depth - 1), (middle, to, depth - 1)]);
        }

        inside.sort_by(|a, b| a.0.total_cmp(&b.0));

        let first = all.len();

        for (index, &(_, sample)) in inside.iter().enumerate() {
            let is_first = all.len() == first;
            let before = all[all.len() - 1].overhang;
            let after = inside.get(index + 1).map_or(next, |(_, after)| after).overhang;
            let is_last = index + 1 == inside.len();

            // The ends are looked after by `add_ends`.
            let matters = |other: f32, is_end: bool| {
                !rules.are_alike(sample.overhang, other) && (!is_end || rules.is_worse(sample.overhang, other))
            };

            if matters(before, is_first) || matters(after, is_last) {
                all.push(sample);
            }
        }
    }

    all
}

/// Cuts lines next to an end that hangs over, so that not all of them is cooled because of that end.
fn add_ends(samples: Vec<Sample>, rules: &Rules, sample: impl Fn(Place) -> Sample) -> Vec<Sample> {
    /// In millimetres.
    const LEAST_LENGTH: f64 = 2.0;

    /// In millimetres beyond the line. What hangs over further is not near anything.
    const REACH: f32 = 2.0;

    let offset = 0.5 * rules.width;
    let spacing = least_spacing(rules.width);
    let is_near = |sample: Sample| sample.overhang > -offset && sample.overhang < offset + REACH;
    let hangs_over = |sample: Sample| rules.is_worse(sample.overhang, 0.0);
    let mut all = Vec::with_capacity(samples.len());

    for (index, &here) in samples.iter().enumerate() {
        all.push(here);

        let Some(&next) = samples.get(index + 1) else {
            break;
        };

        let length = distance(next.place, here.place);

        if !is_near(here) && !is_near(next) || length < LEAST_LENGTH || !hangs_over(here) && !hangs_over(next) {
            continue;
        }

        let share = |sample: Sample| f64::from(sample.overhang + 3.0 * offset) / length;
        let after_here = share(here).clamp(0.0, 1.0);
        let before_next = (1.0 - share(next)).clamp(0.0, 1.0);
        let shares = [after_here.min(before_next), after_here.max(before_next)];

        let cut = |share: f64| {
            let cut = sample(between(here.place, next.place, share));
            let is_far = distance(cut.place, here.place) > spacing && distance(next.place, cut.place) > spacing;

            is_far.then_some(cut)
        };

        let mut first = (shares[0] < 1.0).then(|| cut(shares[0])).flatten();
        let mut second = (shares[1] > 0.0).then(|| cut(shares[1])).flatten();

        // A cut between two parts that are printed the same is no use.
        let matters = |cut: &Sample, before: Sample, after: Sample| {
            !rules.are_alike(cut.overhang, before.overhang) || !rules.are_alike(cut.overhang, after.overhang)
        };

        first = first.filter(|cut| matters(cut, here, second.unwrap_or(next)));
        second = second.filter(|cut| matters(cut, first.unwrap_or(here), next));

        if let (Some(a), Some(b)) = (first, second)
            && distance(b.place, a.place) <= spacing
        {
            second = None;
        }

        all.extend([first, second].into_iter().flatten());
    }

    all
}

#[cfg(test)]
mod tests {
    use crabslicer_geometry::{Polygon, Region};
    use crabslicer_toolpaths::Flow;

    use super::*;

    fn point(x: f64, y: f64) -> Point {
        Point::new((x * 1e6) as i64, (y * 1e6) as i64)
    }

    fn rectangle([left, front]: Place, [right, back]: Place) -> Region {
        let corners = [(left, front), (right, front), (right, back), (left, back)];
        Region::new(Polygon::new(corners.map(|(x, y)| point(x, y)).to_vec()), Vec::new())
    }

    fn cut(line: &[Place], below: &[Region], overlap: Option<f64>) -> Vec<(f64, f64, bool)> {
        let flow = Flow::new(0.4, 0.2).unwrap();
        let line = Line::new(Role::OuterWall, line.iter().map(|&[x, y]| point(x, y)).collect(), &flow);
        let mut params = GcodeParams::usual(0.4);
        params.cooling.overhang_overlap = overlap;

        let steps =
            cut_at_overhangs(&line, &OutlineTree::new(below, Scale::STANDARD), &params, 20.0, 0.08, Scale::STANDARD);

        let place = |step: Step| (step.point.x as f64 * 1e-6, step.point.y as f64 * 1e-6, step.needs_fan);

        steps.into_iter().map(place).collect()
    }

    #[test]
    fn a_line_on_something_stays_whole() {
        let below = [rectangle([0.0, 0.0], [20.0, 20.0])];

        assert_eq!(cut(&[[1.0, 5.0], [19.0, 5.0]], &below, Some(0.5)), [(1.0, 5.0, false), (19.0, 5.0, false)]);
    }

    #[test]
    fn the_fan_starts_near_the_edge() {
        let below = [rectangle([0.0, 0.0], [10.0, 20.0])];
        let steps = cut(&[[1.0, 5.0], [19.0, 5.0]], &below, Some(0.5));

        assert!(!steps[0].2);

        let first = steps.iter().find(|step| step.2).unwrap();

        assert!((first.0 - 10.0).abs() < 1.0, "{steps:?}");
    }

    #[test]
    fn a_gap_in_the_middle_is_found() {
        let below = [rectangle([0.0, 0.0], [8.0, 20.0]), rectangle([14.0, 0.0], [20.0, 20.0])];
        let steps = cut(&[[1.0, 5.0], [19.0, 5.0]], &below, Some(0.05));

        assert!(!steps[0].2 && steps.iter().any(|step| step.2), "{steps:?}");
        assert!(!steps[steps.len() - 1].2, "{steps:?}");
    }

    #[test]
    fn without_a_threshold_nothing_needs_the_fan() {
        let steps = cut(&[[1.0, 5.0], [19.0, 5.0]], &[], None);

        assert!(steps.iter().all(|step| !step.2));
    }
}
