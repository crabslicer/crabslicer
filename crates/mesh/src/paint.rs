// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: TriangleSelector.cpp (serialize, deserialize, perform_split, get_facets_strict and what
// they call), MeshSplitImpl.hpp (create_face_neighbors_index) and Model.cpp (FacetsAnnotation).

//! What is painted on a mesh, such as where it should have supports. A triangle may be painted in part: it is split into
//! smaller ones then, and those again.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::ops::Range;

use crate::TriangleMesh;

/// Splits inside of splits. By then a triangle has no size that its corners could tell.
const MAX_DEPTH: usize = 64;

/// What a part of a mesh is painted with. Materials have numbers too.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Color(pub u8);

impl Color {
    pub const NONE: Color = Color(0);

    /// Should have a support, or a seam.
    pub const WANTED: Color = Color(1);

    /// Should have none.
    pub const BLOCKED: Color = Color(2);

    /// The last one that there is.
    pub const LAST: Color = Color(32);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaintError {
    /// What a triangle is painted with is not written as it should be.
    Malformed,

    /// A triangle that the mesh does not have is painted.
    NoSuchTriangle,

    /// A triangle names a vertex the mesh does not have.
    NoSuchVertex,
}

impl fmt::Display for PaintError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            PaintError::Malformed => "what is painted on a triangle cannot be read",
            PaintError::NoSuchTriangle => "a triangle is painted that the mesh does not have",
            PaintError::NoSuchVertex => "a triangle names a vertex the mesh does not have",
        })
    }
}

impl std::error::Error for PaintError {}

/// A triangle, whole or split. Its sides run from each corner to the next.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Piece {
    Whole(Color),

    /// One more child than sides that are split. `side` is the one that is split if it is one and the one that is not
    /// if they are two, counted in OrcaSlicer's way.
    Split {
        sides: usize,
        side: usize,
        children: Vec<Piece>,
    },
}

impl Piece {
    /// Gives whether anything is different now.
    fn paint(&mut self, corners: [[f32; 3]; 3], brush: &Brush, color: Color, depth: usize) -> bool {
        if *self == Piece::Whole(color) || !brush.reaches(corners) {
            return false;
        }

        if corners.iter().all(|&corner| brush.covers(corner)) {
            *self = Piece::Whole(color);

            return true;
        }

        if let Piece::Whole(own) = *self {
            let long: [bool; 3] = std::array::from_fn(|side| brush.is_long(corners[side], corners[(side + 1) % 3]));
            let sides = long.iter().filter(|is_long| **is_long).count();

            if sides == 0 || depth == MAX_DEPTH {
                *self = Piece::Whole(color);

                return true;
            }

            let special = long.iter().position(|&is_long| is_long == (sides == 1)).unwrap_or(1);

            *self = Piece::Split { sides, side: (special + 2) % 3, children: vec![Piece::Whole(own); sides + 1] };
        }

        let Piece::Split { sides, side, children } = self else {
            return false;
        };

        let parts = split_corners(corners, *sides, *side);
        let mut has_changed = false;

        for (child, corners) in children.iter_mut().zip(parts) {
            has_changed |= child.paint(corners, brush, color, depth + 1);
        }

        // What has one color all over needs no split.
        if let Piece::Whole(first) = children[0]
            && children.iter().all(|child| *child == Piece::Whole(first))
        {
            *self = Piece::Whole(first);
        }

        has_changed
    }

    fn collect(&self, corners: [[f32; 3]; 3], color: Color, found: &mut Vec<[[f32; 3]; 3]>) {
        match self {
            Piece::Whole(own) if *own == color => found.push(corners),
            Piece::Whole(_) => {}
            Piece::Split { sides, side, children } => {
                for (child, corners) in children.iter().zip(split_corners(corners, *sides, *side)) {
                    child.collect(corners, color, found);
                }
            }
        }
    }
}

/// The same triangle, seen from its other side.
fn flipped<T>([a, b, c]: [T; 3]) -> [T; 3] {
    [a, c, b]
}

fn corners_of(mesh: &TriangleMesh, triangle: usize) -> Option<[[f32; 3]; 3]> {
    let [a, b, c] = mesh.triangles.get(triangle)?.map(|corner| mesh.vertices.get(corner as usize).copied());

    Some([a?, b?, c?])
}

/// The corners of the children of a triangle, as in [`Pieces::split`].
fn split_corners(corners: [[f32; 3]; 3], sides: usize, side: usize) -> Vec<[[f32; 3]; 3]> {
    let middle = |a: [f32; 3], b: [f32; 3]| std::array::from_fn(|axis| 0.5 * (a[axis] + b[axis]));
    let [a, b, c] = std::array::from_fn(|corner| corners[(side + corner) % 3]);

    match sides {
        1 => {
            let middle = middle(c, b);

            vec![[a, b, middle], [middle, c, a]]
        }
        2 => {
            let (first, second) = (middle(b, a), middle(a, c));

            vec![[a, first, second], [first, b, second], [b, c, second]]
        }
        _ => {
            let (first, second, third) = (middle(b, a), middle(c, b), middle(a, c));

            vec![[a, first, third], [first, b, second], [second, c, third], [first, second, third]]
        }
    }
}

/// A ball to paint with, in the lengths of the mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Brush {
    pub middle: [f32; 3],
    pub radius: f32,
}

impl Brush {
    /// Of its radius, how long the sides of pieces at its edge may be.
    const PRECISION: f32 = 0.25;

    fn covers(&self, place: [f32; 3]) -> bool {
        let way = minus(place, self.middle);

        dot(way, way) <= self.radius * self.radius
    }

    fn is_long(&self, from: [f32; 3], to: [f32; 3]) -> bool {
        let (way, most) = (minus(to, from), Self::PRECISION * self.radius);

        dot(way, way) > most * most
    }

    /// Whether any of a triangle is in it.
    fn reaches(&self, corners: [[f32; 3]; 3]) -> bool {
        if corners.iter().any(|&corner| self.covers(corner)) {
            return true;
        }

        let [a, b, c] = corners;
        let (ab, ac, to_middle) = (minus(b, a), minus(c, a), minus(self.middle, a));

        // The closest place on each side.
        let is_side_near = (0..3).any(|side| {
            let (from, to) = (corners[side], corners[(side + 1) % 3]);
            let way = minus(to, from);
            let part = (dot(minus(self.middle, from), way) / dot(way, way)).clamp(0.0, 1.0);

            self.covers(std::array::from_fn(|axis| from[axis] + part * way[axis]))
        });

        if is_side_near {
            return true;
        }

        // Or right above or below the inside.
        let normal = cross(ab, ac);
        let size = dot(normal, normal);
        let height = dot(to_middle, normal);
        let u = dot(cross(to_middle, ac), normal) / size;
        let v = dot(cross(ab, to_middle), normal) / size;

        u >= 0.0 && v >= 0.0 && u + v <= 1.0 && height * height <= self.radius * self.radius * size
    }
}

fn minus(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|axis| a[axis] - b[axis])
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// What is painted on the triangles of a mesh.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Paint {
    triangles: BTreeMap<usize, Piece>,

    /// Triangles whose last two corners changed places after the texts for them were written.
    mirrored: Vec<Range<usize>>,
}

impl Paint {
    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }

    /// Says that these triangles are of a part that was mirrored, and that the last two corners of each have changed
    /// places since, so that it looks outwards again.
    ///
    /// How a triangle is split depends on the order of its corners. The texts are for the order from before that.
    pub fn mirror(&mut self, triangles: Range<usize>) {
        if !triangles.is_empty() {
            self.mirrored.push(triangles);
        }
    }

    /// What [`Paint::mirror`] was told.
    pub fn mirrored(&self) -> &[Range<usize>] {
        &self.mirrored
    }

    fn is_mirrored(&self, triangle: usize) -> bool {
        self.mirrored.iter().any(|triangles| triangles.contains(&triangle))
    }

    /// The corners in the order that its text is for.
    fn corners_of(&self, mesh: &TriangleMesh, triangle: usize) -> Option<[[f32; 3]; 3]> {
        let corners = corners_of(mesh, triangle)?;

        Some(if self.is_mirrored(triangle) { flipped(corners) } else { corners })
    }

    /// Paints all of a triangle.
    pub fn set(&mut self, triangle: usize, color: Color) {
        if color == Color::NONE {
            self.triangles.remove(&triangle);
        } else {
            self.triangles.insert(triangle, Piece::Whole(color));
        }
    }

    /// Paints a triangle as the text of a project file says, which has a digit for each of its pieces, the last one
    /// first.
    pub fn set_text(&mut self, triangle: usize, text: &str) -> Result<(), PaintError> {
        let mut codes = text.chars().rev().map(|digit| match digit {
            '0'..='9' | 'A'..='F' => digit.to_digit(16),
            _ => None,
        });

        let piece = read_piece(&mut codes, 0)?;

        if codes.next().is_some() {
            return Err(PaintError::Malformed);
        }

        if piece == Piece::Whole(Color::NONE) {
            self.triangles.remove(&triangle);
        } else {
            self.triangles.insert(triangle, piece);
        }

        Ok(())
    }

    /// The text for a project file, which is empty for a triangle with nothing on it.
    pub fn text(&self, triangle: usize) -> String {
        let mut codes = Vec::new();

        if let Some(piece) = self.triangles.get(&triangle) {
            write_piece(piece, &mut codes);
        }

        codes
            .iter()
            .rev()
            .filter_map(|&code| char::from_digit(code, 16))
            .map(|digit| digit.to_ascii_uppercase())
            .collect()
    }

    /// The triangles that have something on them, each with its text.
    pub fn texts(&self) -> impl Iterator<Item = (usize, String)> + '_ {
        self.triangles.keys().map(|&triangle| (triangle, self.text(triangle)))
    }

    /// Paints what the brush reaches from a triangle on, without a gap between. Triangles are split at its edge.
    /// `neighbors` are those of [`face_neighbors`]. Gives whether anything is different now.
    pub fn brush(
        &mut self,
        mesh: &TriangleMesh,
        neighbors: &[[Option<usize>; 3]],
        start: usize,
        brush: &Brush,
        color: Color,
    ) -> bool {
        let mut waiting = vec![start];
        let mut seen = HashSet::from([start]);
        let mut has_changed = false;

        while let Some(triangle) = waiting.pop() {
            let Some(corners) = self.corners_of(mesh, triangle) else {
                continue;
            };

            if !brush.reaches(corners) {
                continue;
            }

            let mut piece = self.triangles.remove(&triangle).unwrap_or(Piece::Whole(Color::NONE));
            has_changed |= piece.paint(corners, brush, color, 0);

            if piece != Piece::Whole(Color::NONE) {
                self.triangles.insert(triangle, piece);
            }

            let beside = neighbors.get(triangle).into_iter().flatten().flatten();
            waiting.extend(beside.copied().filter(|&other| seen.insert(other)));
        }

        has_changed
    }

    /// The corners of all that is painted with `color`, for [`Color::NONE`] also of triangles that nobody painted. Unlike in
    /// [`Paint::painted`], pieces beside each other do not always share their corners. Those of a mirrored part begin where
    /// OrcaSlicer's do, as rounding depends on it.
    pub fn pieces(&self, mesh: &TriangleMesh, color: Color) -> Vec<[[f32; 3]; 3]> {
        let mut found = Vec::new();

        let add = |triangle: usize, piece: &Piece, found: &mut Vec<[[f32; 3]; 3]>| {
            let first = found.len();

            if let Some(corners) = self.corners_of(mesh, triangle) {
                piece.collect(corners, color, found);
            }

            if self.is_mirrored(triangle) {
                found[first..].iter_mut().for_each(|corners| corners.swap(0, 1));
            }
        };

        if color == Color::NONE {
            for triangle in (0..mesh.triangles.len()).filter(|triangle| !self.triangles.contains_key(triangle)) {
                add(triangle, &Piece::Whole(color), &mut found);
            }
        }

        for (&triangle, piece) in &self.triangles {
            add(triangle, piece, &mut found);
        }

        found
    }

    pub fn has(&self, color: Color) -> bool {
        fn is_in(piece: &Piece, color: Color) -> bool {
            match piece {
                Piece::Whole(own) => *own == color,
                Piece::Split { children, .. } => children.iter().any(|child| is_in(child, color)),
            }
        }

        self.triangles.values().any(|piece| is_in(piece, color))
    }

    /// What is painted with `color`. Whole triangles beside split ones are cut so that they share all their corners.
    pub fn painted(&self, mesh: &TriangleMesh, color: Color) -> Result<TriangleMesh, PaintError> {
        if mesh.triangles.iter().flatten().any(|&vertex| vertex as usize >= mesh.vertices.len()) {
            return Err(PaintError::NoSuchVertex);
        }

        if self.triangles.keys().next_back().is_some_and(|&last| last >= mesh.triangles.len()) {
            return Err(PaintError::NoSuchTriangle);
        }

        let mut before = Cow::Borrowed(mesh);

        for triangle in self.mirrored.iter().cloned().flatten() {
            if let Some(corners) = before.to_mut().triangles.get_mut(triangle) {
                *corners = flipped(*corners);
            }
        }

        let neighbors = face_neighbors(&before);
        let mut pieces = Pieces::new(&before);

        for (&triangle, piece) in &self.triangles {
            pieces.apply(triangle, piece, neighbors[triangle]);
        }

        let mut triangles = Vec::new();

        for (triangle, &beside) in neighbors.iter().enumerate() {
            let first = triangles.len();
            pieces.collect(triangle, beside, color, &mut triangles);

            if self.is_mirrored(triangle) {
                triangles[first..].iter_mut().for_each(|corners| *corners = flipped(*corners));
            }
        }

        Ok(without_unused(pieces, mesh, triangles))
    }
}

/// Leaves out the vertices that no triangle has, painted or not.
fn without_unused(pieces: Pieces, mesh: &TriangleMesh, mut triangles: Vec<[usize; 3]>) -> TriangleMesh {
    let mut is_used = vec![false; pieces.vertices.len()];
    is_used[mesh.vertices.len()..].fill(true);

    for &vertex in mesh.triangles.iter().flatten() {
        is_used[vertex as usize] = true;
    }

    let mut numbers = vec![0; pieces.vertices.len()];
    let mut vertices = Vec::new();

    for (index, vertex) in pieces.vertices.into_iter().enumerate() {
        if is_used[index] {
            numbers[index] = vertices.len();
            vertices.push(vertex);
        }
    }

    for vertex in triangles.iter_mut().flatten() {
        *vertex = numbers[*vertex];
    }

    TriangleMesh::new(vertices, triangles.into_iter().map(|corners| corners.map(|corner| corner as u32)).collect())
}

/// Two bits say how many sides are split, and two more which, or what a whole piece is painted with. Colors from 3 on
/// are in one or two digits more.
fn read_piece(codes: &mut impl Iterator<Item = Option<u32>>, depth: usize) -> Result<Piece, PaintError> {
    let mut next = || codes.next().flatten().ok_or(PaintError::Malformed);

    let code = next()?;
    let (sides, rest) = ((code & 3) as usize, code >> 2);

    if sides == 0 {
        let color = match rest {
            3 => match next()? {
                15 => next()? + 18,
                more => more + 3,
            },
            color => color,
        };

        let color = Color(color as u8);

        return Ok(Piece::Whole(if color > Color::LAST { Color::NONE } else { color }));
    }

    if (sides < 3 && rest == 3) || depth == MAX_DEPTH {
        return Err(PaintError::Malformed);
    }

    let mut children = (0..=sides).map(|_| read_piece(codes, depth + 1)).collect::<Result<Vec<_>, _>>()?;
    children.reverse();

    Ok(Piece::Split { sides, side: if sides == 3 { 0 } else { rest as usize }, children })
}

fn write_piece(piece: &Piece, codes: &mut Vec<u32>) {
    match piece {
        Piece::Whole(Color(color @ 0..=2)) => codes.push(u32::from(*color) << 2),
        Piece::Whole(Color(color @ 3..=17)) => codes.extend([12, u32::from(*color) - 3]),
        Piece::Whole(Color(color)) => codes.extend([12, 15, u32::from(*color) - 18]),
        Piece::Split { sides, side, children } => {
            codes.push((side << 2 | sides) as u32);
            children.iter().rev().for_each(|child| write_piece(child, codes));
        }
    }
}

/// The triangle at each side of every triangle, which runs along that side the other way.
pub fn face_neighbors(mesh: &TriangleMesh) -> Vec<[Option<usize>; 3]> {
    let mut of_vertex = vec![Vec::new(); mesh.vertices.len()];

    for (face, corners) in mesh.triangles.iter().enumerate() {
        corners.iter().for_each(|&corner| of_vertex[corner as usize].push(face));
    }

    let mut neighbors = vec![[None; 3]; mesh.triangles.len()];

    for (face, corners) in mesh.triangles.iter().enumerate() {
        for side in 0..3 {
            if neighbors[face][side].is_some() {
                continue;
            }

            let (from, to) = (corners[side], corners[(side + 1) % 3]);

            let found = of_vertex[from as usize].iter().filter(|&&other| other > face).find_map(|&other| {
                let corners = mesh.triangles[other];
                let its_side = corners.iter().position(|&corner| corner == to)?;

                (corners[(its_side + 1) % 3] == from && neighbors[other][its_side].is_none())
                    .then_some((other, its_side))
            });

            if let Some((other, its_side)) = found {
                neighbors[face][side] = Some(other);
                neighbors[other][its_side] = Some(face);
            }
        }
    }

    neighbors
}

/// Which half of a side.
#[derive(Clone, Copy, PartialEq)]
enum Half {
    First,
    Second,
}

/// The triangles at the sides of another, as large as that one. A smaller or larger one does not count.
type Beside = [Option<usize>; 3];

struct Triangle {
    corners: [usize; 3],
    color: Color,

    /// How many sides are split, and which, as in [`Piece::Split`].
    sides: usize,
    side: usize,
    children: [usize; 4],
}

impl Triangle {
    /// The side that starts at a corner.
    fn side_from(&self, corner: usize) -> usize {
        self.corners[..2].iter().position(|&own| own == corner).unwrap_or(2)
    }
}

/// All triangles of a mesh, and those that they are split into.
struct Pieces {
    vertices: Vec<[f32; 3]>,
    triangles: Vec<Triangle>,
}

impl Pieces {
    fn new(mesh: &TriangleMesh) -> Self {
        let mut pieces = Self { vertices: mesh.vertices.clone(), triangles: Vec::with_capacity(mesh.triangles.len()) };

        for corners in &mesh.triangles {
            pieces.add(corners.map(|corner| corner as usize));
        }

        pieces
    }

    fn add(&mut self, corners: [usize; 3]) -> usize {
        self.triangles.push(Triangle { corners, color: Color::NONE, sides: 0, side: 0, children: [0; 4] });

        self.triangles.len() - 1
    }

    fn apply(&mut self, triangle: usize, piece: &Piece, beside: Beside) {
        match piece {
            Piece::Whole(color) => self.triangles[triangle].color = *color,
            Piece::Split { sides, side, children } => {
                self.split(triangle, *sides, *side, beside);

                for (child, piece) in children.iter().enumerate().rev() {
                    let beside = self.beside_child(triangle, beside, child);

                    self.apply(self.triangles[triangle].children[child], piece, beside);
                }
            }
        }
    }

    fn split(&mut self, triangle: usize, sides: usize, side: usize, beside: Beside) {
        let Triangle { corners, .. } = self.triangles[triangle];
        let [i, j, k] = [side, (side + 1) % 3, (side + 2) % 3];
        let [a, b, c] = [corners[i], corners[j], corners[k]];

        let children = match sides {
            1 => {
                let middle = self.middle_or_new(beside[j], c, b);

                vec![[a, b, middle], [middle, c, a]]
            }
            2 => {
                let first = self.middle_or_new(beside[i], b, a);
                let second = self.middle_or_new(beside[k], a, c);

                vec![[a, first, second], [first, b, second], [b, c, second]]
            }
            _ => {
                let first = self.middle_or_new(beside[0], b, a);
                let second = self.middle_or_new(beside[1], c, b);
                let third = self.middle_or_new(beside[2], a, c);

                vec![[a, first, third], [first, b, second], [second, c, third], [first, second, third]]
            }
        };

        let mut numbers = [0; 4];

        for (number, corners) in numbers.iter_mut().zip(children) {
            *number = self.add(corners);
        }

        let split = &mut self.triangles[triangle];
        (split.sides, split.side, split.children) = (sides, side, numbers);
    }

    /// The middle of the side of a triangle that runs from a vertex to the next, if it is split there.
    fn middle(&self, triangle: Option<usize>, from: usize) -> Option<usize> {
        let split = &self.triangles[triangle?];
        let (side, next) = (split.side_from(from), (split.side + 1) % 3);
        let corner = |child: usize, corner: usize| Some(self.triangles[split.children[child]].corners[corner]);

        match split.sides {
            0 => None,
            1 if side == next => corner(0, 2),
            1 => self.middle(Some(split.children[usize::from(side != split.side)]), from),
            2 if side == next => self.middle(Some(split.children[2]), from),
            2 if side == split.side => corner(0, 1),
            2 => corner(1, 2),
            _ if side == 0 => corner(0, 1),
            _ => corner(side, 2),
        }
    }

    fn middle_or_new(&mut self, triangle: Option<usize>, from: usize, to: usize) -> usize {
        self.middle(triangle, from).unwrap_or_else(|| {
            let (a, b) = (self.vertices[from], self.vertices[to]);
            self.vertices.push(std::array::from_fn(|axis| 0.5 * (a[axis] + b[axis])));

            self.vertices.len() - 1
        })
    }

    /// The child of a triangle at one half of a side.
    fn child_at(&self, triangle: Option<usize>, from: usize, half: Half) -> Option<usize> {
        let split = &self.triangles[triangle?];
        let (side, next) = (split.side_from(from), (split.side + 1) % 3);
        let either =
            |first: usize, second: usize| Some(split.children[if half == Half::First { first } else { second }]);

        match split.sides {
            0 => None,
            1 if side == next => either(0, 1),
            1 => self.child_at(Some(split.children[usize::from(side != split.side)]), from, half),
            2 if side == next => self.child_at(Some(split.children[2]), from, half),
            2 if side == split.side => either(0, 1),
            2 => either(2, 0),
            _ => either(side, (side + 1) % 3),
        }
    }

    fn beside_child(&self, triangle: usize, beside: Beside, child: usize) -> Beside {
        let split = &self.triangles[triangle];
        let [i, j, k] = [split.side, (split.side + 1) % 3, (split.side + 2) % 3];

        // The neighbor runs along the side the other way.
        let half = |side: usize, half| self.child_at(beside[side], split.corners[(side + 1) % 3], half);

        let sibling = |child: usize| Some(split.children[child]);

        match (split.sides, child) {
            (1, 0) => [beside[i], half(j, Half::Second), sibling(1)],
            (1, _) => [half(j, Half::First), beside[k], sibling(0)],
            (2, 0) => [half(i, Half::Second), sibling(1), half(k, Half::First)],
            (2, 1) => [half(i, Half::First), sibling(2), sibling(0)],
            (2, _) => [beside[j], half(k, Half::Second), sibling(1)],
            (_, 0) => [half(0, Half::Second), sibling(3), half(2, Half::First)],
            (_, 1) => [half(0, Half::First), half(1, Half::Second), sibling(3)],
            (_, 2) => [half(1, Half::First), half(2, Half::Second), sibling(3)],
            _ => [sibling(1), sibling(2), sibling(0)],
        }
    }

    fn collect(&self, triangle: usize, beside: Beside, color: Color, found: &mut Vec<[usize; 3]>) {
        let own = &self.triangles[triangle];

        if own.sides > 0 {
            for (child, &number) in own.children[..=own.sides].iter().enumerate() {
                self.collect(number, self.beside_child(triangle, beside, child), color, found);
            }
        } else if own.color == color {
            self.cut_at_middles(own.corners, beside, found);
        }
    }

    /// Cuts a triangle wherever one beside it is split.
    fn cut_at_middles(&self, corners: [usize; 3], beside: Beside, found: &mut Vec<[usize; 3]>) {
        let middles: [_; 3] = std::array::from_fn(|side| self.middle(beside[side], corners[(side + 1) % 3]));

        let half = |side: usize, half| self.child_at(beside[side], corners[(side + 1) % 3], half);

        match middles {
            [None, None, None] => found.push(corners),

            [Some(first), Some(second), Some(third)] => {
                let [a, b, c] = corners;

                self.cut_at_middles([a, first, third], [half(0, Half::Second), None, half(2, Half::First)], found);
                self.cut_at_middles([first, b, second], [half(0, Half::First), half(1, Half::Second), None], found);
                self.cut_at_middles([second, c, third], [half(1, Half::First), half(2, Half::Second), None], found);
                found.push([first, second, third]);
            }

            _ if middles.iter().flatten().count() == 1 => {
                let j = middles.iter().position(Option::is_some).unwrap_or(0);
                let [k, i] = [(j + 1) % 3, (j + 2) % 3];
                let middle = middles[j].unwrap_or(corners[j]);

                self.cut_at_middles([corners[i], corners[j], middle], [beside[i], half(j, Half::Second), None], found);
                self.cut_at_middles([middle, corners[k], corners[i]], [half(j, Half::First), beside[k], None], found);
            }

            _ => {
                let j = middles.iter().position(Option::is_none).unwrap_or(0);
                let [k, i] = [(j + 1) % 3, (j + 2) % 3];
                let [a, b, c] = [corners[i], corners[j], corners[k]];
                let (first, second) = (middles[i].unwrap_or(a), middles[k].unwrap_or(c));

                self.cut_at_middles([a, first, second], [half(i, Half::Second), None, half(k, Half::First)], found);
                self.cut_at_middles([first, b, second], [half(i, Half::First), None, None], found);
                self.cut_at_middles([b, c, second], [beside[j], half(k, Half::Second), None], found);
            }
        }
    }
}
