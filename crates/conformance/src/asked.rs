// SPDX-License-Identifier: AGPL-3.0-only

//! Places where supports or seams are asked for and where they are not wanted: paint on a model, and shapes around it.

use std::borrow::Cow;
use std::fmt::Write;

use crabslicer_clipper::{FillRule, Operation, clip_to_regions};
use crabslicer_gcode::{ModelSurface, SeamKind, SeamPaint, SeamRequests, SeamShape, SurfacePart};
use crabslicer_geometry::{Polygon, Region};
use crabslicer_mesh::{Color, Paint, Transform, TriangleMesh};
use crabslicer_slicing::SliceParams;
use crabslicer_supports::{Request, Requests, Wish};

use crate::Failure;

/// In square millimetres. Areas that differ less are the same.
const MOST_ROUNDING: f64 = 1e-4;

/// What a model is given, in a way that depends on nothing but the model.
#[derive(Clone, Copy, Debug, Default)]
pub struct Asks {
    pub paints: bool,
    pub has_shapes: bool,

    /// Nothing is asked for, only blocked.
    pub only_blocks: bool,

    /// The model was painted before it was mirrored.
    pub is_mirrored: bool,
}

/// What is asked for with a model, in its own coordinates.
#[derive(Clone, Debug, Default)]
pub struct Asked {
    /// The number of a triangle, and the text for it.
    paint: Vec<(usize, String)>,
    shapes: Vec<(Wish, TriangleMesh)>,
    is_mirrored: bool,
}

impl Asked {
    pub fn new(mesh: &TriangleMesh, asks: Asks) -> Self {
        let mut chance = Chance(0x9e37_79b9_7f4a_7c15 ^ mesh.triangles.len() as u64);
        let Some([low, high]) = bounds(mesh) else {
            return Self::default();
        };

        let wish = |chance: &mut Chance| if asks.only_blocks || chance.below(3) == 0 { 2 } else { 1 };
        let largest = (0..3).map(|axis| high[axis] - low[axis]).fold(0.0, f32::max).max(1e-3);
        let paint = if asks.paints { spots(mesh, largest, &mut chance, wish) } else { Vec::new() };
        let mut shapes = Vec::new();

        if asks.has_shapes {
            for index in 0..5 {
                let around: [f32; 3] = mesh.vertices[chance.below(mesh.vertices.len() as u64) as usize];
                let size: [f32; 3] = std::array::from_fn(|_| largest * (0.1 + 0.05 * chance.below(8) as f32));
                let is_blocked = asks.only_blocks || index % 3 == 2;
                let shape = if index % 2 == 0 { block(around, size) } else { spike(around, size) };

                shapes.push((if is_blocked { Wish::Blocked } else { Wish::Wanted }, shape));
            }
        }

        Self { paint, shapes, is_mirrored: asks.is_mirrored }
    }

    pub fn requests(&self, mesh: &TriangleMesh, heights: &[f32], params: &SliceParams) -> Result<Requests, Failure> {
        let mut paint = Paint::default();

        for (triangle, text) in &self.paint {
            paint.set_text(*triangle, text)?;
        }

        if !self.is_mirrored {
            return self.requests_with(&paint, mesh, heights, params);
        }

        // As OrcaSlicer has it: the part as it was, and a transform that mirrors it. The contours run the other way then.
        let before = TriangleMesh::new(
            mesh.vertices.iter().map(|&[x, y, z]| [-x, y, z]).collect(),
            mesh.triangles.iter().map(|&[a, b, c]| [a, c, b]).collect(),
        );

        let mut mirrors = *params;
        mirrors.transform.0.iter_mut().for_each(|row| row[0] = -row[0]);
        let found = self.requests_with(&paint, &before, heights, &mirrors)?;

        // As the app has it: the part is mirrored already. That has to ask for the same places.
        paint.mirror(0..mesh.triangles.len());
        let of_app = self.requests_with(&paint, mesh, heights, params)?;

        for (one, other) in [(&found.wanted, &of_app.wanted), (&found.blocked, &of_app.blocked)] {
            if one.len() != other.len() {
                return Err("paint on a mirrored part is on other layers".into());
            }

            for (layer, (one, other)) in one.iter().zip(other).enumerate() {
                let area = not_in(one, other)? + not_in(other, one)?;

                if area * params.scale.mm_per_unit().powi(2) > MOST_ROUNDING {
                    return Err(format!("paint on a mirrored part is somewhere else in layer {layer}").into());
                }
            }
        }

        Ok(found)
    }

    fn requests_with(
        &self,
        paint: &Paint,
        mesh: &TriangleMesh,
        heights: &[f32],
        params: &SliceParams,
    ) -> Result<Requests, Failure> {
        let [wanted, blocked] = [Color::WANTED, Color::BLOCKED].map(|color| paint.painted(mesh, color));
        let (wanted, blocked) = (wanted?, blocked?);

        let shapes = self.shapes.iter().map(|(wish, shape)| Request::Shape(*wish, shape));
        let faces = [Request::Faces(Wish::Wanted, &wanted), Request::Faces(Wish::Blocked, &blocked)];
        let all: Vec<Request> = shapes.chain(faces).collect();

        Ok(Requests::new(&all, heights, params, &|| false)?)
    }

    /// What reference/support_areas.cpp reads.
    pub fn lines(&self) -> String {
        let mut lines = String::new();

        for (triangle, text) in &self.paint {
            let _ = writeln!(lines, "text\tpaint\t{triangle} {text}");
        }

        if self.is_mirrored {
            lines.push_str("text\tmirrored\t1\n");
        }

        for (wish, shape) in &self.shapes {
            let wish = if *wish == Wish::Wanted { "wanted" } else { "blocked" };
            add_shape(&mut lines, &format!("text\tshape\t{wish}"), shape);
        }

        lines
    }
}

fn add_shape(lines: &mut String, start: &str, shape: &TriangleMesh) {
    let _ = write!(lines, "{start} {} {}", shape.vertices.len(), shape.triangles.len());

    for length in shape.vertices.iter().flatten() {
        let _ = write!(lines, " {length}");
    }

    for corner in shape.triangles.iter().flatten() {
        let _ = write!(lines, " {corner}");
    }

    lines.push('\n');
}

/// Paints spots, some of whose triangles are split, and some other triangles.
fn spots(
    mesh: &TriangleMesh,
    largest: f32,
    chance: &mut Chance,
    wish: impl Fn(&mut Chance) -> u32,
) -> Vec<(usize, String)> {
    let spots: Vec<([f32; 3], u32)> = (0..12)
        .map(|_| {
            let corner = mesh.vertices[chance.below(mesh.vertices.len() as u64) as usize];

            (corner, wish(chance))
        })
        .collect();

    let mut paint = Vec::new();

    for (index, triangle) in mesh.triangles.iter().enumerate() {
        let [a, b, c] = triangle.map(|corner| mesh.vertices[corner as usize]);
        let middle: [f32; 3] = std::array::from_fn(|axis| (a[axis] + b[axis] + c[axis]) / 3.0);

        let is_near = |(place, _): &&([f32; 3], u32)| {
            (0..3).map(|axis| (middle[axis] - place[axis]).powi(2)).sum::<f32>() < (0.2 * largest).powi(2)
        };

        let color = match spots.iter().find(is_near) {
            Some(&(_, color)) => color,
            None if chance.below(12) == 0 => wish(chance),
            None => continue,
        };

        let mut digits = String::new();
        split(&mut digits, color, if chance.below(3) == 0 { 4 } else { 0 }, chance);

        paint.push((index, digits.chars().rev().collect()));
    }

    paint
}

/// What is asked for of the seams of a model, in its own coordinates.
#[derive(Clone, Debug, Default)]
pub struct AskedSeams {
    paint: Vec<(usize, String)>,
    shapes: Vec<(SeamKind, TriangleMesh)>,

    /// Cut out of the model, and painted on all sides. It is not really cut out.
    hole: Option<TriangleMesh>,

    /// The model was painted before it was mirrored.
    is_mirrored: bool,
}

impl AskedSeams {
    /// How many ways there are to ask.
    pub const WAYS: usize = 9;

    pub fn new(mesh: &TriangleMesh, way: usize, seed: usize) -> Self {
        use SeamKind::{Blocked, Center, Left, Neutral, Right, Wanted};

        const STRONG: &[SeamKind] = &[Center, Left, Right, Center, Left];
        const WEAK: &[SeamKind] = &[Wanted, Blocked, Neutral, Wanted, Blocked, Wanted, Neutral];
        const ALL: &[SeamKind] = &[Wanted, Left, Blocked, Center, Neutral, Wanted, Right, Blocked];

        let mut chance = Chance(0x9e37_79b9_7f4a_7c15 ^ (mesh.triangles.len() as u64) << 20 ^ seed as u64);

        let Some([low, high]) = bounds(mesh) else {
            return Self::default();
        };

        let largest = (0..3).map(|axis| high[axis] - low[axis]).fold(0.0, f32::max).max(1e-3);

        // Most of it is wanted, blocked, or either.
        let (paints, kinds): (Option<u64>, _) = match way {
            0 | 1 => (Some(3), &[][..]),
            2 => (Some(1), &[][..]),
            3 => (Some(u64::MAX), &[][..]),
            4 => (None, STRONG),
            5 => (None, WEAK),
            6 => (Some(3), WEAK),
            _ => (Some(4), ALL),
        };

        let wish = |chance: &mut Chance, share: u64| if chance.below(share) == 0 { 2 } else { 1 };
        let mut paint = Vec::new();

        if let Some(share) = paints {
            paint = spots(mesh, largest, &mut chance, |chance| wish(chance, share));

            // Everywhere, or nearly.
            if share == u64::MAX {
                let leaves_some = seed.is_multiple_of(2);

                paint = (0..mesh.triangles.len())
                    .filter(|_| !leaves_some || chance.below(9) != 0)
                    .map(|triangle| (triangle, "4".to_owned()))
                    .collect();
            }
        }

        let mut shape = |index: usize| {
            let around: [f32; 3] = mesh.vertices[chance.below(mesh.vertices.len() as u64) as usize];
            let size: [f32; 3] = std::array::from_fn(|_| largest * (0.1 + 0.05 * chance.below(8) as f32));

            if index.is_multiple_of(2) { block(around, size) } else { spike(around, size) }
        };

        Self {
            paint,
            shapes: kinds.iter().enumerate().map(|(index, &kind)| (kind, shape(index))).collect(),
            hole: way.is_multiple_of(4).then(|| shape(0)),
            is_mirrored: way == 1 || way == 7,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.paint.is_empty() && self.shapes.is_empty() && self.hole.is_none() && !self.is_mirrored
    }

    /// As the app has it, where a part is mirrored already.
    pub fn requests(
        &self,
        mesh: &TriangleMesh,
        heights: &[f32],
        params: &SliceParams,
    ) -> Result<SeamRequests, Failure> {
        let mut paint = Paint::default();

        for (triangle, text) in &self.paint {
            paint.set_text(*triangle, text)?;
        }

        if self.is_mirrored {
            paint.mirror(0..mesh.triangles.len());
        }

        let mut of_hole = Paint::default();

        for triangle in 0..self.hole.as_ref().map_or(0, |hole| hole.triangles.len()) {
            of_hole.set(triangle, if triangle % 2 == 0 { Color::WANTED } else { Color::BLOCKED });
        }

        let parts: Vec<_> = [(mesh, &paint)].into_iter().chain(self.hole.iter().map(|hole| (hole, &of_hole))).collect();
        let shape = |(kind, mesh): &(SeamKind, TriangleMesh)| SeamShape::new(*kind, mesh, heights, params, &|| false);

        Ok(SeamRequests {
            paint: SeamPaint::new(&parts, &params.transform)?,
            shapes: self.shapes.iter().map(shape).collect::<Result<_, _>>()?,
        })
    }

    /// The model with what is cut out of it. `params` are those that it was cut with.
    pub fn surface(&self, mesh: &TriangleMesh, params: &SliceParams) -> Result<ModelSurface, Failure> {
        let mut mesh = Cow::Borrowed(mesh);
        let transform = params.transform;
        let mut of_model = transform;

        // As it was before, which decides where its triangles begin.
        if self.is_mirrored {
            let mesh = mesh.to_mut();
            mesh.vertices.iter_mut().for_each(|corner| corner[0] = -corner[0]);
            mesh.triangles.iter_mut().for_each(|triangle| triangle.swap(1, 2));
            of_model.0.iter_mut().for_each(|row| row[0] = -row[0]);
        }

        let whole = SurfacePart { mesh: &mesh, transform: of_model, is_cut_out: false };
        let hole = self.hole.iter().map(|mesh| SurfacePart { mesh, transform, is_cut_out: true });
        let parts: Vec<SurfacePart> = [whole].into_iter().chain(hole).collect();

        Ok(ModelSurface::new(&parts, &Transform::IDENTITY, &|| false)?)
    }

    /// What reference/support_areas.cpp reads.
    pub fn lines(&self) -> String {
        /// The numbers of the kinds of parts in OrcaSlicer.
        const HOLE: usize = 1;
        const FIRST_SEAM: usize = 5;

        let mut lines = String::new();

        if self.is_empty() {
            return lines;
        }

        let _ = writeln!(lines, "text\tseams\t{}", u8::from(self.is_mirrored));

        for (triangle, text) in &self.paint {
            let _ = writeln!(lines, "text\tseam_paint\t{triangle} {text}");
        }

        if let Some(hole) = &self.hole {
            add_shape(&mut lines, &format!("text\tseam_shape\t{HOLE}"), hole);
        }

        for (kind, shape) in &self.shapes {
            add_shape(&mut lines, &format!("text\tseam_shape\t{}", FIRST_SEAM + *kind as usize), shape);
        }

        lines
    }
}

/// How much of some polygons is outside of others.
fn not_in(some: &[Polygon], others: &[Polygon]) -> Result<f64, Failure> {
    let left = clip_to_regions(Operation::Difference, some, others, FillRule::NonZero)?;

    Ok(left.iter().map(Region::area).sum())
}

/// Numbers that look random, and are the same every time.
struct Chance(u64);

impl Chance {
    fn below(&mut self, count: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;

        (self.0 >> 11) % count.max(1)
    }
}

/// Adds the digits of a triangle, in the order in which they are read.
fn split(digits: &mut String, color: u32, depth: u32, chance: &mut Chance) {
    let sides = if depth > 0 { chance.below(4) as u32 } else { 0 };

    if sides == 0 {
        // Parts of it with nothing on them, and some with the other color.
        let own = match chance.below(6) {
            0 if depth < 4 => 0,
            1 if depth < 4 => 3 - color,
            _ => color,
        };

        let _ = write!(digits, "{:X}", own << 2);

        return;
    }

    let side = if sides == 3 { 0 } else { chance.below(3) as u32 };
    let _ = write!(digits, "{:X}", sides | (side << 2));

    for _ in 0..=sides {
        split(digits, color, depth - 1, chance);
    }
}

fn bounds(mesh: &TriangleMesh) -> Option<[[f32; 3]; 2]> {
    let first = *mesh.vertices.first()?;

    Some(mesh.vertices.iter().fold([first; 2], |[low, high], vertex| {
        [
            std::array::from_fn(|axis| low[axis].min(vertex[axis])),
            std::array::from_fn(|axis| high[axis].max(vertex[axis])),
        ]
    }))
}

fn block(middle: [f32; 3], size: [f32; 3]) -> TriangleMesh {
    let corner = |index: u32| -> [f32; 3] {
        std::array::from_fn(|axis| middle[axis] + if index >> axis & 1 == 0 { -size[axis] } else { size[axis] })
    };

    let sides = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let triangles = sides.iter().flat_map(|&[a, b, c, d]| [[a, b, c], [a, c, d]]).collect();

    TriangleMesh { vertices: (0..8).map(corner).collect(), triangles }
}

/// Four sides, and a point at the top.
fn spike([x, y, z]: [f32; 3], [width, depth, height]: [f32; 3]) -> TriangleMesh {
    let bottom = z - height;

    let vertices = vec![
        [x - width, y - depth, bottom],
        [x + width, y - depth, bottom],
        [x + width, y + depth, bottom],
        [x - width, y + depth, bottom],
        [x, y, z + height],
    ];

    TriangleMesh { vertices, triangles: vec![[0, 2, 1], [0, 3, 2], [0, 1, 4], [1, 2, 4], [2, 3, 4], [3, 0, 4]] }
}
