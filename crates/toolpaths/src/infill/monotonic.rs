// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: Fill/FillRectilinear.cpp.

//! Puts lines in such an order that each is printed after those to its left. The region is split into blocks of lines
//! that can be drawn in one go, and then a good way through all blocks is looked for.

use std::collections::HashMap;

use crabslicer_geometry::{Point, Scale};

use super::lines::{Kind, Line, Outlines, Path, Quality, Way, finished, is_same_place, length_beside};
use crate::solid::EPSILON;

/// With more blocks than this, looking for a better way takes too long.
const MOST_BLOCKS: usize = 2000;

/// The part of a line in a block: the lowest and the highest crossing with inner contours.
type Span = (usize, usize);

#[derive(Clone, Copy, Debug)]
struct End {
    line: usize,
    span: Span,
}

/// Lines beside each other, each with one other to its left and to its right.
struct Block {
    left: End,
    right: End,

    /// How much longer it is than when it is started from the other end.
    lengths: [f32; 2],

    /// Whether a zigzag that starts at the bottom ends at the top.
    is_odd: bool,
    before: Vec<usize>,
    after: Vec<usize>,
}

impl Block {
    fn enter(&self, is_from_top: bool) -> usize {
        if is_from_top { self.left.span.1 } else { self.left.span.0 }
    }

    fn leave(&self, is_from_top: bool) -> usize {
        if is_from_top == self.is_odd { self.right.span.0 } else { self.right.span.1 }
    }
}

/// `None` when the lines do not fit together as they should.
pub(super) fn order_lines(outlines: &Outlines, lines: &mut [Line], scale: Scale) -> Option<Vec<Path>> {
    let mut blocks = find_blocks(lines)?;

    if blocks.is_empty() {
        return Some(Vec::new());
    }

    link_blocks(&mut blocks, lines)?;

    for block in &mut blocks {
        let [first, second] =
            [length_of(block, false, outlines, lines, scale)?, length_of(block, true, outlines, lines, scale)?];

        block.lengths = if first > second { [first - second, 0.0] } else { [0.0, second - first] };
    }

    let order = Search::new(&blocks, lines, scale).run()?;

    draw(&blocks, &order, outlines, lines, scale)
}

/// The highest crossing before the line leaves the outer contour.
fn top_of_part(line: &Line, start: usize) -> Option<usize> {
    let length = line.crossings[start + 1..].iter().position(|crossing| crossing.kind == Kind::OuterHigh)?;
    let end = start + 1 + length;

    Some(if line.crossings[end - 1].is_inner() { end - 1 } else { end })
}

/// As [`top_of_part`], but goes on where the contour joins it to the next part.
fn top_of_run(line: &Line, start: usize) -> Option<usize> {
    let mut end = top_of_part(line, start)?;

    while let Some(next) = line.crossings[end].joined_along(Way::Up) {
        end = top_of_part(line, next)?;
    }

    Some(end)
}

/// The end of what can be drawn in one go from `start`, up or down.
fn end_from(line: &Line, start: usize, is_up: bool) -> Option<usize> {
    let last = if is_up { Kind::InnerHigh } else { Kind::InnerLow };
    let mut number = start;

    loop {
        while line.crossings.get(number)?.kind != last {
            number = step(number, is_up)?;
        }

        number = match next_in_run(line, number, is_up)? {
            Some(next) => next,
            None => return Some(number),
        };
    }
}

fn step(number: usize, is_up: bool) -> Option<usize> {
    if is_up { Some(number + 1) } else { number.checked_sub(1) }
}

/// From the end of a part to the start of the next one. The inner `None` when there is none.
#[expect(clippy::option_option)]
fn next_in_run(line: &Line, number: usize, is_up: bool) -> Option<Option<usize>> {
    let (first, way) = if is_up { (Kind::InnerLow, Way::Up) } else { (Kind::InnerHigh, Way::Down) };
    let next = step(number, is_up)?;

    if line.crossings.get(next)?.kind == first {
        return Some(Some(next));
    }

    Some(line.crossings[number].joined_along(way))
}

/// What the contours lead to on the line beside a span: the part of that line that is drawn in one go with it.
fn overlap(line: &Line, (low, high): Span, beside: &Line, is_right: bool) -> Option<Span> {
    let find = |start: usize, end: usize, is_up: bool| {
        let last = if is_up { Kind::InnerHigh } else { Kind::InnerLow };
        let mut number = start;

        loop {
            let crossing = line.crossings.get(number)?;

            if crossing.is_inner() {
                if let Some(other) = crossing.beside(is_right) {
                    return Some(other);
                }

                if number == end {
                    return None;
                }
            }

            number = if crossing.kind == last { next_in_run(line, number, is_up)?? } else { step(number, is_up)? };
        }
    };

    let bottom = end_from(beside, find(low, high, true)?, false)?;
    let top = end_from(beside, find(high, low, false)?, true)?;

    Some((bottom, top))
}

fn find_blocks(lines: &mut [Line]) -> Option<Vec<Block>> {
    let mut blocks = Vec::new();

    for first in 0..lines.len() {
        let mut number = 1;

        while number + 1 < lines[first].crossings.len() {
            let rest = &lines[first].crossings[number..];

            let Some(offset) = rest.iter().position(|crossing| crossing.kind == Kind::InnerLow) else {
                break;
            };

            let start = number + offset;
            let end = top_of_run(&lines[first], start)?;
            number = end + 1;

            if lines[first].crossings[start].is_used_up {
                continue;
            }

            lines[first].crossings[start].is_used_up = true;

            let left = End { line: first, span: (start, end) };
            let mut right = left;

            // Goes on as long as there is one line to the right, and that has only this one to its left.
            while let Some([line, next]) = lines.get_mut(right.line..right.line + 2) {
                let Some(span) = overlap(line, right.span, next, true) else {
                    break;
                };

                if end_from(next, span.0, true) != Some(span.1) || overlap(next, span, line, false) != Some(right.span)
                {
                    break;
                }

                next.crossings[span.0].is_used_up = true;
                right = End { line: right.line + 1, span };
            }

            blocks.push(Block {
                left,
                right,
                lengths: [0.0; 2],
                is_odd: (right.line - left.line).is_multiple_of(2),
                before: Vec::new(),
                after: Vec::new(),
            });
        }
    }

    Some(blocks)
}

/// Finds out which blocks come before others.
fn link_blocks(blocks: &mut [Block], lines: &[Line]) -> Option<()> {
    let by_end = |end: fn(&Block) -> End| -> HashMap<(usize, usize), usize> {
        let place = |(index, block)| (end(block).line, end(block).span.0, index);

        blocks.iter().enumerate().map(place).map(|(line, low, index)| ((line, low), index)).collect()
    };

    let (starts, ends) = (by_end(|block| block.left), by_end(|block| block.right));
    let mut pairs = Vec::new();

    for (index, block) in blocks.iter().enumerate() {
        for (end, is_right) in [(block.left, false), (block.right, true)] {
            let beside = if is_right { Some(end.line + 1) } else { end.line.checked_sub(1) };

            let Some(beside) = beside.filter(|&beside| beside < lines.len()) else {
                continue;
            };

            let line = &lines[beside];

            let Some((mut low, last)) = overlap(&lines[end.line], end.span, line, is_right) else {
                continue;
            };

            loop {
                let other = *if is_right { &starts } else { &ends }.get(&(beside, low))?;
                pairs.push(if is_right { (index, other) } else { (other, index) });

                let mut next = end_from(line, low, true)?;

                if next == last {
                    break;
                }

                while line.crossings.get(next)?.kind != Kind::InnerLow {
                    next += 1;
                }

                low = next;
            }
        }
    }

    for (before, after) in pairs {
        blocks[before].after.push(after);
        blocks[after].before.push(before);
    }

    for block in blocks {
        for neighbors in [&mut block.before, &mut block.after] {
            neighbors.sort_unstable();
            neighbors.dedup();
        }
    }

    Some(())
}

/// One line of a block, as it is drawn.
struct Stroke {
    /// Pairs of the crossings between which it is drawn. From one pair to the next it follows the contour.
    parts: Vec<Span>,
    is_up: bool,

    /// Where the next line starts, and whether the contour leads there.
    next: Option<(usize, bool)>,
}

fn stroke(lines: &[Line], index: usize, start: usize, is_last: bool) -> Option<Stroke> {
    let line = &lines[index];
    let is_up = line.crossings[start].is_low();

    let (last, outer, way) =
        if is_up { (Kind::InnerHigh, Kind::OuterHigh, Way::Up) } else { (Kind::InnerLow, Kind::OuterLow, Way::Down) };

    let mut parts = Vec::new();
    let mut from = start;
    let mut beside = line.crossings[start].beside(true);

    let end = loop {
        let mut to = from;

        loop {
            to = step(to, is_up)?;
            let crossing = line.crossings.get(to)?;

            // The end that comes last is the closest to where the next line starts.
            beside = match crossing.beside(true) {
                Some(other) if is_up => beside.max(Some(other)),
                Some(other) => Some(other),
                None => beside,
            };

            if crossing.kind == last && line.crossings.get(step(to, is_up)?)?.kind == outer {
                break;
            }
        }

        parts.push((from, to));

        match line.crossings[to].joined_along(way) {
            Some(next) => from = next,
            None => break to,
        }
    };

    let next = if is_last {
        None
    } else {
        let next = end_from(lines.get(index + 1)?, beside?, is_up)?;
        let crossing = &line.crossings[end];

        Some((next, crossing.beside(true) == Some(next) && crossing.right.quality == Quality::Good))
    };

    Some(Stroke { parts, is_up, next })
}

/// The crossing with the outer contour next to an inner one.
fn outer_beside(line: &Line, number: usize) -> Option<usize> {
    let outer = step(number, !line.crossings[number].is_low())?;

    (outer < line.crossings.len()).then_some(outer)
}

fn length(dx: i64, dy: i64) -> f32 {
    let (dx, dy) = (dx as f32, dy as f32);

    (dx * dx + dy * dy).sqrt()
}

/// How far the printer moves between the lines of a block, in millimetres. Following the contour counts for half.
fn length_of(block: &Block, is_from_top: bool, outlines: &Outlines, lines: &[Line], scale: Scale) -> Option<f32> {
    let mut number = block.enter(is_from_top);
    let mut total = 0.0f32;
    let mut last: Option<[f32; 2]> = None;

    for index in block.left.line..=block.right.line {
        let line = &lines[index];

        if let Some([x, y]) = last {
            let start = line.crossings[outer_beside(line, number)?].y();
            let (dx, dy) = (x - line.x as f32, y - start as f32);
            total += (dx * dx + dy * dy).sqrt();
        }

        let stroke = stroke(lines, index, number, index == block.right.line)?;

        let Some((next, is_joined)) = stroke.next else {
            break;
        };

        let end = stroke.parts.last()?.1;

        last = if is_joined {
            total += 0.5 * length_beside(outlines, lines, index, end, next)? as f32;

            None
        } else {
            Some([line.x as f32, line.crossings[outer_beside(line, end)?].y() as f32])
        };

        number = next;
    }

    Some(total * scale.mm_per_unit() as f32)
}

/// A block, and whether it is started from the top.
type Step = (usize, bool);

/// Looks for a short way through all blocks as ants do: many go, partly by chance, and what the best one took is
/// taken more often by the next.
struct Search<'a> {
    blocks: &'a [Block],
    enter: Vec<[Point; 2]>,
    leave: Vec<[Point; 2]>,
    mm_per_unit: f32,

    /// How much a way from one block to another is liked.
    liking: Vec<f32>,
}

/// The blocks still to come.
#[derive(Clone)]
struct Waiting {
    /// How many blocks must come before each, and one for itself.
    counts: Vec<usize>,

    /// Those that can come next.
    ready: Vec<usize>,
}

impl Waiting {
    fn new(blocks: &[Block]) -> Self {
        Self {
            counts: blocks.iter().map(|block| block.before.len() + 1).collect(),
            ready: (0..blocks.len()).filter(|&index| blocks[index].before.is_empty()).collect(),
        }
    }

    fn remove(&mut self, block: usize) -> Option<()> {
        let index = self.ready.iter().position(|&ready| ready == block)?;
        self.ready.swap_remove(index);

        Some(())
    }
}

struct Candidate {
    step: Step,
    link: usize,
    probability: f32,
}

impl<'a> Search<'a> {
    fn new(blocks: &'a [Block], lines: &[Line], scale: Scale) -> Self {
        let place = |end: End, number: usize| {
            let line = &lines[end.line];

            Point::new(line.x, line.crossings[number].y())
        };

        let places = |place: &dyn Fn(&Block, bool) -> Point| {
            blocks.iter().map(|block| [place(block, false), place(block, true)]).collect()
        };

        Self {
            blocks,
            enter: places(&|block, is_from_top| place(block.left, block.enter(is_from_top))),
            leave: places(&|block, is_from_top| place(block.right, block.leave(is_from_top))),
            mm_per_unit: scale.mm_per_unit() as f32,
            liking: Vec::new(),
        }
    }

    fn distance(&self, from: Step, to: Step) -> f32 {
        let (from, to) = (self.leave[from.0][usize::from(from.1)], self.enter[to.0][usize::from(to.1)]);

        length(to.x - from.x, to.y - from.y) * self.mm_per_unit
    }

    fn nearness(&self, from: Step, to: Step) -> f32 {
        1.0 / (self.distance(from, to) + EPSILON as f32)
    }

    fn length_of(&self, (block, is_from_top): Step) -> f32 {
        self.blocks[block].lengths[usize::from(is_from_top)]
    }

    fn link(&self, from: Step, to: Step) -> usize {
        let row = 2 * from.0 + usize::from(from.1);

        row * 2 * self.blocks.len() + 2 * to.0 + usize::from(to.1)
    }

    fn run(mut self) -> Option<Vec<Step>> {
        const ROUNDS: usize = 25;
        const ROUNDS_WITHOUT_CHANGE: usize = 8;
        const EVAPORATION: f32 = 0.1;

        let waiting = Waiting::new(self.blocks);
        let (first, total) = self.go_nearest(waiting.clone())?;

        if self.blocks.len() > MOST_BLOCKS {
            return Some(first);
        }

        let usual_liking = 0.1 / total;
        self.liking = vec![usual_liking; 4 * self.blocks.len() * self.blocks.len()];

        let mut random = Random::new();
        let mut best = Vec::new();
        let mut shortest = f32::MAX;
        let mut unchanged = 0;

        for _ in 0..ROUNDS {
            let mut is_improved = false;
            let mut path = Vec::new();

            for _ in 0..self.blocks.len().min(10) {
                path = self.go_by_chance(waiting.clone(), &mut random, usual_liking)?;
                let length = self.total(&path);

                if length < shortest {
                    shortest = length;
                    std::mem::swap(&mut best, &mut path);

                    if length == 0.0 {
                        return Some(best);
                    }

                    is_improved = true;
                }
            }

            // As in OrcaSlicer, this is the way taken last, or the best before it when that was better still.
            for pair in path.windows(2) {
                let link = self.link(pair[0], pair[1]);
                self.liking[link] = (1.0 - EVAPORATION) * self.liking[link] + EVAPORATION / (shortest + EPSILON as f32);
            }

            unchanged = if is_improved { 0 } else { unchanged + 1 };

            if unchanged == ROUNDS_WITHOUT_CHANGE {
                break;
            }
        }

        Some(best)
    }

    fn total(&self, path: &[Step]) -> f32 {
        let last = path.last().map_or(0.0, |&last| self.length_of(last));

        path.windows(2).fold(last, |total, pair| total + self.length_of(pair[0]) + self.distance(pair[0], pair[1]))
    }

    /// Always goes on to the nearest block, and says how long that way is.
    fn go_nearest(&self, mut waiting: Waiting) -> Option<(Vec<Step>, f32)> {
        let first = (waiting.ready.pop()?, false);
        waiting.counts[first.0] -= 1;

        let mut path = vec![first];
        let mut total = self.length_of(first);
        let mut last = first;

        while !waiting.ready.is_empty() || !self.blocks[last.0].after.is_empty() {
            let after = &self.blocks[last.0].after;

            let nearest = |blocks: &mut dyn Iterator<Item = usize>| {
                let mut best = (None, 0.0);

                for step in blocks.flat_map(|block| [(block, false), (block, true)]) {
                    let nearness = self.nearness(last, step);

                    if nearness > best.1 {
                        best = (Some(step), nearness);
                    }
                }

                best.0
            };

            let direct = nearest(&mut after.iter().copied().filter(|&block| waiting.counts[block] == 2));

            let next = match direct {
                Some(next) => next,
                None => nearest(&mut waiting.ready.iter().copied())?,
            };

            for &block in after {
                waiting.counts[block] -= 1;

                if waiting.counts[block] == 1 && block != next.0 {
                    waiting.ready.push(block);
                }
            }

            if direct.is_none() {
                waiting.remove(next.0)?;
            }

            total += self.length_of(next) + self.distance(last, next);
            waiting.counts[next.0] = 0;
            path.push(next);
            last = next;
        }

        Some((path, total))
    }

    fn go_by_chance(&mut self, mut waiting: Waiting, random: &mut Random, usual_liking: f32) -> Option<Vec<Step>> {
        const TAKE_BEST: f32 = 0.9;
        const DIVERSIFICATION: f32 = 0.1;

        let first = random.below(waiting.ready.len())?;
        let is_from_top = random.next() > u64::MAX / 2;
        let mut last = (waiting.ready.swap_remove(first), is_from_top);
        let mut path = vec![last];
        waiting.counts[last.0] -= 1;

        while !waiting.ready.is_empty() || !self.blocks[last.0].after.is_empty() {
            let candidates_of = |block: usize| {
                [(block, false), (block, true)].map(|step| {
                    let link = self.link(last, step);
                    let nearness = self.nearness(last, step);

                    Candidate { step, link, probability: self.liking[link] * (nearness * nearness) }
                })
            };

            let mut candidates = Vec::new();

            for &block in &self.blocks[last.0].after {
                waiting.counts[block] -= 1;

                if waiting.counts[block] == 1 {
                    candidates.extend(candidates_of(block));
                }
            }

            let direct = candidates.len();

            if direct == 0 {
                candidates.extend(waiting.ready.iter().flat_map(|&block| candidates_of(block)));
            }

            let taken = if random.fraction() < TAKE_BEST {
                let mut best = 0;

                for (index, candidate) in candidates.iter().enumerate() {
                    if candidate.probability > candidates[best].probability {
                        best = index;
                    }
                }

                best
            } else {
                let total = candidates.iter().fold(0.0, |total, candidate| total + candidate.probability);
                let mut rest = random.next() as f32 * total / u64::MAX as f32;

                let is_taken = |candidate: &Candidate| {
                    rest -= candidate.probability;

                    rest <= 0.0
                };

                candidates.iter().position(is_taken).or(candidates.len().checked_sub(1))?
            };

            let next = candidates.get(taken)?.step;

            for candidate in &candidates[..direct] {
                let block = candidate.step.0;

                if waiting.ready.last() != Some(&block) && block != next.0 {
                    waiting.ready.push(block);
                }
            }

            if direct == 0 {
                waiting.remove(next.0)?;
            }

            // Taken a little less often by the next, so that they try other ways.
            let liking = &mut self.liking[candidates[taken].link];
            *liking = (1.0 - DIVERSIFICATION) * *liking + DIVERSIFICATION * usual_liking;

            waiting.counts[next.0] = 0;
            path.push(next);
            last = next;
        }

        Some(path)
    }
}

/// The Mersenne Twister with 64 bits, which gives the same numbers every time.
struct Random {
    state: [u64; 312],
    used: usize,
}

impl Random {
    fn new() -> Self {
        let mut state = [5489; 312];

        for index in 1..state.len() {
            let before: u64 = state[index - 1];
            state[index] = (before ^ before >> 62).wrapping_mul(6_364_136_223_846_793_005).wrapping_add(index as u64);
        }

        Self { state, used: 312 }
    }

    fn next(&mut self) -> u64 {
        if self.used == self.state.len() {
            for index in 0..312 {
                let bits = self.state[index] & !0x7fff_ffff | self.state[(index + 1) % 312] & 0x7fff_ffff;
                let odd = if bits & 1 == 1 { 0xb502_6f5a_a966_19e9 } else { 0 };
                self.state[index] = self.state[(index + 156) % 312] ^ bits >> 1 ^ odd;
            }

            self.used = 0;
        }

        let mut number = self.state[self.used];
        self.used += 1;

        number ^= number >> 29 & 0x5555_5555_5555_5555;
        number ^= number << 17 & 0x71d6_7fff_eda6_0000;
        number ^= number << 37 & 0xfff7_eee0_0000_0000;

        number ^ number >> 43
    }

    /// From 0 to 1.
    fn fraction(&mut self) -> f32 {
        self.next() as f32 / u64::MAX as f32
    }

    /// Less than `count`, or `None` when that is 0.
    fn below(&mut self, count: usize) -> Option<usize> {
        if count < 2 {
            return count.checked_sub(1);
        }

        let mask = count.next_power_of_two() as u64 - 1;

        loop {
            let number = (self.next() & mask) as usize;

            if number < count {
                return Some(number);
            }
        }
    }
}

struct Drawing {
    paths: Vec<Path>,
    path: Path,
    scale: Scale,
}

impl Drawing {
    /// Ends the path at a point instead of where it is now.
    fn end_at(&mut self, point: Point) {
        self.path.pop();
        self.path.push(point);

        let Some(path) = finished(std::mem::take(&mut self.path), self.scale) else {
            return;
        };

        if let Some(before) = self.paths.last_mut()
            && let Some(end) = before.last_mut()
            && is_same_place(path[0], *end, self.scale)
        {
            *end = Point::new((end.x + path[0].x) / 2, (end.y + path[0].y) / 2);
            before.extend_from_slice(&path[1..]);
        } else {
            self.paths.push(path);
        }
    }
}

fn draw(blocks: &[Block], order: &[Step], outlines: &Outlines, lines: &[Line], scale: Scale) -> Option<Vec<Path>> {
    let mut drawing = Drawing { paths: Vec::new(), path: Vec::new(), scale };
    let mut before: Option<End> = None;

    for &(block, is_from_top) in order {
        let block = &blocks[block];
        let mut number = block.enter(is_from_top);
        let first = block.left.line;

        // From the block before to this one.
        if let Some(End { line, span: (last, _) }) = before {
            let crossing = &lines[line].crossings[last];

            let is_joined =
                line + 1 == first && crossing.beside(true) == Some(number) && crossing.right.quality == Quality::Good;

            if is_joined {
                let to = &lines[first].crossings[number];
                outlines.follow(&mut drawing.path, crossing, to, lines[first].x, crossing.is_low());
            } else {
                drawing.end_at(outer_point(&lines[line], last)?);
            }
        }

        for index in first..=block.right.line {
            let line = &lines[index];
            let point = |number: usize| Point::new(line.x, line.crossings[number].y());

            drawing.path.push(if drawing.path.is_empty() { outer_point(line, number)? } else { point(number) });

            let stroke = stroke(lines, index, number, index == block.right.line)?;

            for (part, &(from, to)) in stroke.parts.iter().enumerate() {
                if part > 0 {
                    let (crossing, next) = (&line.crossings[stroke.parts[part - 1].1], &line.crossings[from]);

                    let is_along =
                        if stroke.is_up { crossing.left.is_along(Way::Up) } else { crossing.right.is_along(Way::Down) };

                    outlines.follow(&mut drawing.path, crossing, next, line.x, is_along);
                }

                drawing.path.push(point(to));
            }

            let end = stroke.parts.last()?.1;

            if let Some((next, is_joined)) = stroke.next {
                if is_joined {
                    let (crossing, beside) = (&line.crossings[end], &lines[index + 1]);
                    let to = &beside.crossings[next];
                    outlines.follow(&mut drawing.path, crossing, to, beside.x, crossing.is_low());
                } else {
                    drawing.end_at(outer_point(line, end)?);
                }

                number = next;
            }
        }

        let last = block.leave(is_from_top);
        before = Some(End { line: block.right.line, span: (last, last) });
    }

    let End { line, span: (last, _) } = before?;
    drawing.end_at(outer_point(&lines[line], last)?);

    Some(drawing.paths)
}

fn outer_point(line: &Line, number: usize) -> Option<Point> {
    Some(Point::new(line.x, line.crossings[outer_beside(line, number)?].y()))
}
