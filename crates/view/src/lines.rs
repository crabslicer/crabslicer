// SPDX-License-Identifier: AGPL-3.0-only

use std::ops::Range;

use bytemuck::{Pod, Zeroable};

/// What a line is for, which gives it its color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    OuterWall,
    InnerWall,
    Overhang,
    Sparse,
    Solid,
    Top,
    Bottom,
    Bridge,
    Support,

    /// Supports right below the model, or right on it.
    SupportInterface,

    /// The skirt, brims, and what the printer does of its own before and after the print.
    Other,
}

impl LineKind {
    pub const ALL: [LineKind; 11] = [
        LineKind::OuterWall,
        LineKind::InnerWall,
        LineKind::Overhang,
        LineKind::Sparse,
        LineKind::Solid,
        LineKind::Top,
        LineKind::Bottom,
        LineKind::Bridge,
        LineKind::Support,
        LineKind::SupportInterface,
        LineKind::Other,
    ];
}

/// One straight line, as the graphics card gets it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct Line {
    /// x and y of the start, then of the end.
    ends: [f32; 4],
    top: f32,

    /// From the lowest bit up: 11 bits of width and 11 of height, both in steps of 2 micrometres, 4 for the kind, and 6
    /// for the value.
    shape: u32,
}

/// One straight line of a print, in millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stroke {
    pub from: [f32; 2],
    pub to: [f32; 2],

    /// The height of its upper side.
    pub top: f32,
    pub width: f32,
    pub height: f32,
    pub kind: LineKind,

    /// Where it is between the first color of the scale, 0, and the last, 1.
    pub value: f32,
}

impl From<Stroke> for Line {
    fn from(stroke: Stroke) -> Self {
        let steps = |length: f32| (length * 500.0).round().clamp(1.0, 2047.0) as u32;
        let value = (stroke.value * 63.0).round().clamp(0.0, 63.0) as u32;
        let ([x, y], [to_x, to_y]) = (stroke.from, stroke.to);

        Self {
            ends: [x, y, to_x, to_y],
            top: stroke.top,
            shape: steps(stroke.width) | steps(stroke.height) << 11 | (stroke.kind as u32) << 22 | value << 26,
        }
    }
}

/// The lines of a print, from the lowest layer up. In millimetres.
#[derive(Default)]
pub struct Lines {
    pub(crate) lines: Vec<Line>,

    /// For each layer, the number of the first line after it.
    layer_ends: Vec<u32>,
}

impl Lines {
    /// Adds lines from point to point to the layer that is not ended yet. `top` is the height of its upper side.
    pub fn add_path(
        &mut self,
        points: impl IntoIterator<Item = [f32; 2]>,
        top: f32,
        width: f32,
        height: f32,
        kind: LineKind,
    ) {
        let mut points = points.into_iter();
        let Some(mut from) = points.next() else { return };

        for to in points {
            if from != to {
                self.add(Stroke { from, to, top, width, height, kind, value: 0.0 });
            }

            from = to;
        }
    }

    /// Adds one line to the layer that is not ended yet.
    pub fn add(&mut self, stroke: Stroke) {
        self.lines.push(stroke.into());
    }

    pub fn end_layer(&mut self) {
        self.layer_ends.push(self.lines.len() as u32);
    }

    pub fn layer_count(&self) -> usize {
        self.layer_ends.len()
    }

    /// How many straight lines there are in all.
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// For each layer, the number of the first line after it.
    pub fn layer_ends(&self) -> &[u32] {
        &self.layer_ends
    }

    /// All lines, for `read` in another part of the same program.
    pub fn as_bytes(&self) -> &[u8] {
        bytemuck::cast_slice(&self.lines)
    }

    /// Lines made elsewhere, from so many of their bytes, which `copy` puts in place.
    pub fn read(size: usize, layer_ends: Vec<u32>, copy: impl FnOnce(&mut [u8])) -> Self {
        let mut lines = vec![Line::zeroed(); size / size_of::<Line>()];
        copy(bytemuck::cast_slice_mut(&mut lines));

        Self { lines, layer_ends }
    }

    pub(crate) fn into_layer_ends(self) -> Vec<u32> {
        self.layer_ends
    }
}

/// The lines of the lowest `count` layers.
pub(crate) fn lowest(layer_ends: &[u32], count: usize) -> Range<usize> {
    0..count.min(layer_ends.len()).checked_sub(1).map_or(0, |last| layer_ends[last] as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_a_line_between_each_two_points() {
        let mut lines = Lines::default();
        lines.add_path([[0.0, 0.0], [1.0, 0.0], [1.0, 0.0], [1.0, 2.0]], 0.4, 0.45, 0.2, LineKind::Sparse);

        assert_eq!(lines.lines.iter().map(|line| line.ends).collect::<Vec<_>>(), [[0., 0., 1., 0.], [1., 0., 1., 2.]]);
        assert_eq!(lines.lines[0].shape & 0x7ff, 225);
        assert_eq!(lines.lines[0].shape >> 11 & 0x7ff, 100);
        assert_eq!(lines.lines[0].shape >> 22, 3);
        assert_eq!(size_of::<Line>(), 24);
    }

    #[test]
    fn lines_can_be_copied_as_bytes() {
        let mut lines = Lines::default();
        lines.add_path([[0.0, 0.0], [1.0, 0.0], [1.0, 2.0]], 0.4, 0.45, 0.2, LineKind::Top);
        lines.end_layer();
        lines.end_layer();

        let bytes = lines.as_bytes();
        let copy = Lines::read(bytes.len(), lines.layer_ends().to_vec(), |into| into.copy_from_slice(bytes));

        assert_eq!((copy.len(), copy.layer_count()), (2, 2));
        assert_eq!(copy.as_bytes(), bytes);
    }

    #[test]
    fn too_short_a_path_has_no_lines() {
        let mut lines = Lines::default();
        lines.add_path([], 0.2, 0.4, 0.2, LineKind::Top);
        lines.add_path([[1.0, 1.0]], 0.2, 0.4, 0.2, LineKind::Top);

        assert!(lines.is_empty());
    }

    #[test]
    fn layers_are_counted_from_below() {
        assert_eq!(lowest(&[3, 3, 10], 0), 0..0);
        assert_eq!(lowest(&[3, 3, 10], 1), 0..3);
        assert_eq!(lowest(&[3, 3, 10], 2), 0..3);
        assert_eq!(lowest(&[3, 3, 10], 99), 0..10);
        assert_eq!(lowest(&[], 5), 0..0);
    }

    #[test]
    fn every_kind_has_its_own_color() {
        for (index, kind) in LineKind::ALL.into_iter().enumerate() {
            assert_eq!(kind as usize, index);
        }
    }
}
