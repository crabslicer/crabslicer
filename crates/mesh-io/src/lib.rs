// SPDX-License-Identifier: MIT OR Apache-2.0

//! Reads STL (binary and text) and OBJ files into plain arrays. Works on bytes, so it needs no file system.

use std::collections::HashMap;
use std::fmt;

/// Vertices in the file's own unit, and triangles as indices into them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RawMesh {
    pub vertices: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadError(String);

impl fmt::Display for ReadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for ReadError {}

fn error<T>(message: impl Into<String>) -> Result<T, ReadError> {
    Err(ReadError(message.into()))
}

/// Joins vertices that are exactly equal, since an STL repeats each one for every triangle that uses it.
#[derive(Default)]
struct VertexMerger {
    mesh: RawMesh,
    seen: HashMap<[u32; 3], u32>,
}

impl VertexMerger {
    fn add_triangle(&mut self, corners: [[f32; 3]; 3]) -> Result<(), ReadError> {
        if corners.iter().flatten().any(|value| !value.is_finite()) {
            return error("a vertex is not a finite number");
        }

        let triangle = corners.map(|corner| {
            // Adding zero turns -0.0 into 0.0, so the two compare equal bit for bit.
            let corner = corner.map(|value| value + 0.0);
            let vertices = &mut self.mesh.vertices;

            *self.seen.entry(corner.map(f32::to_bits)).or_insert_with(|| {
                vertices.push(corner);
                (vertices.len() - 1) as u32
            })
        });

        let is_degenerate = triangle[0] == triangle[1] || triangle[1] == triangle[2] || triangle[2] == triangle[0];

        if !is_degenerate {
            self.mesh.triangles.push(triangle);
        }

        Ok(())
    }
}

pub fn read_stl(bytes: &[u8]) -> Result<RawMesh, ReadError> {
    const HEADER: usize = 84;
    const RECORD: usize = 50;

    // A text file can start with anything and a binary header can say "solid", so the length decides.
    if let Some(count) = bytes.get(80..HEADER) {
        let count = u32::from_le_bytes([count[0], count[1], count[2], count[3]]) as usize;

        if count.checked_mul(RECORD).and_then(|size| size.checked_add(HEADER)) == Some(bytes.len()) {
            return read_binary_stl(&bytes[HEADER..]);
        }
    }

    read_text_stl(bytes)
}

fn read_binary_stl(records: &[u8]) -> Result<RawMesh, ReadError> {
    let mut merger = VertexMerger::default();

    for record in records.as_chunks::<50>().0 {
        let float = |index: usize| {
            let at = index * 4;
            f32::from_le_bytes([record[at], record[at + 1], record[at + 2], record[at + 3]])
        };

        // The first three numbers are the normal, which the triangle's direction already gives.
        merger.add_triangle([3, 6, 9].map(|at| [float(at), float(at + 1), float(at + 2)]))?;
    }

    Ok(merger.mesh)
}

fn read_text_stl(bytes: &[u8]) -> Result<RawMesh, ReadError> {
    let text = String::from_utf8_lossy(bytes);

    if !text.trim_start().to_ascii_lowercase().starts_with("solid") {
        return error("not an STL file");
    }

    let mut merger = VertexMerger::default();
    let mut corners = Vec::with_capacity(3);
    let mut words = text.split_ascii_whitespace();

    while let Some(word) = words.next() {
        if !word.eq_ignore_ascii_case("vertex") {
            continue;
        }

        let mut corner = [0.0; 3];

        for value in &mut corner {
            *value = match words.next().and_then(|word| word.parse().ok()) {
                Some(number) => number,
                None => return error("a vertex needs three numbers"),
            };
        }

        corners.push(corner);

        if let [a, b, c] = corners[..] {
            merger.add_triangle([a, b, c])?;
            corners.clear();
        }
    }

    if merger.mesh.triangles.is_empty() {
        return error("the STL file has no triangles");
    }

    Ok(merger.mesh)
}

/// Reads vertices and faces; everything else in the file is ignored. A face of more than three corners becomes a fan.
pub fn read_obj(text: &str) -> Result<RawMesh, ReadError> {
    let mut mesh = RawMesh::default();

    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        let mut words = line.split_ascii_whitespace();

        match words.next() {
            Some("v") => {
                let values: Vec<f32> = words.take(3).filter_map(|word| word.parse().ok()).collect();

                match values[..] {
                    [x, y, z] if values.iter().all(|value| value.is_finite()) => mesh.vertices.push([x, y, z]),
                    _ => return error(format!("line {number}: a vertex needs three numbers")),
                }
            }
            Some("f") => {
                let mut corners = Vec::new();

                for word in words {
                    match obj_index(word, mesh.vertices.len()) {
                        Some(corner) => corners.push(corner),
                        None => return error(format!("line {number}: no such vertex: {word}")),
                    }
                }

                if corners.len() < 3 {
                    return error(format!("line {number}: a face needs three corners"));
                }

                for pair in corners[1..].windows(2) {
                    mesh.triangles.push([corners[0], pair[0], pair[1]]);
                }
            }
            _ => {}
        }
    }

    Ok(mesh)
}

/// `7`, `7/1`, `7//3` or, counted from the latest vertex, `-1`.
fn obj_index(word: &str, vertex_count: usize) -> Option<u32> {
    let number: i64 = word.split('/').next()?.parse().ok()?;
    let index = if number < 0 { vertex_count as i64 + number } else { number - 1 };

    (0..vertex_count as i64).contains(&index).then_some(index as u32)
}
