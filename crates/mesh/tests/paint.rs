// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: tests/libslic3r/test_triangle_selector.cpp.

use crabslicer_mesh::{Brush, Color, Paint, PaintError, TriangleMesh, face_neighbors};

/// A strip of triangles that stand side by side.
fn strip(count: u32) -> TriangleMesh {
    let vertices = (0..count + 2).map(|index| [(index / 2) as f32, (index % 2) as f32, 0.0]).collect();

    let triangles = (0..count)
        .map(|index| if index % 2 == 0 { [index, index + 2, index + 1] } else { [index, index + 1, index + 2] })
        .collect();

    TriangleMesh::new(vertices, triangles)
}

/// The codes in the order in which they are read, which is not that of the text.
fn text(codes: &[u32]) -> String {
    codes.iter().rev().filter_map(|&code| char::from_digit(code, 16)).collect::<String>().to_uppercase()
}

fn area(mesh: &TriangleMesh) -> f32 {
    let of = |&[a, b, c]: &[u32; 3]| {
        let [a, b, c] = [a, b, c].map(|corner| mesh.vertices[corner as usize]);

        ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2.0
    };

    mesh.triangles.iter().map(of).sum()
}

#[test]
fn every_color_is_read_as_it_was_written() {
    let mesh = strip(32);
    let mut paint = Paint::default();

    for color in 1..=32 {
        paint.set(usize::from(color) - 1, Color(color));
    }

    let mut read = Paint::default();

    for triangle in 0..32 {
        read.set_text(triangle, &paint.text(triangle)).unwrap();
    }

    assert_eq!(read, paint);

    for color in 1..=32 {
        assert!(read.has(Color(color)));
        assert_eq!(read.painted(&mesh, Color(color)).unwrap().triangles.len(), 1);
    }
}

#[test]
fn colors_are_written_as_in_project_files() {
    for (expected, color) in [("4", 1), ("8", 2), ("0C", 3), ("DC", 16), ("EC", 17), ("0FC", 18), ("EFC", 32)] {
        let mut paint = Paint::default();
        paint.set(0, Color(color));

        assert_eq!(paint.text(0), expected);
    }
}

#[test]
fn splits_inside_of_splits_are_read_as_they_were_written() {
    let codes = [0b0011, 0b1001, 0b1000, 0b0100, 0b0110, 0b1100, 0b1111, 20 - 18, 0, 0b1100, 8 - 3, 0b1000, 0b0100];

    let mut paint = Paint::default();
    paint.set_text(0, &text(&codes)).unwrap();
    paint.set_text(5, &text(&[0b1100, 0])).unwrap();

    assert_eq!(paint.text(0), text(&codes));

    for color in [Color(20), Color(3)] {
        assert_eq!(paint.painted(&strip(8), color).unwrap().triangles.len(), 1);
    }
}

#[test]
fn what_is_broken_is_an_error() {
    let broken: [&[u32]; 6] = [
        &[],
        &[0b0011, 0b1000, 0b1000],
        &[0b1100],
        &[0b1100, 0b1111],
        &[0b0011, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15],
        &[0b1101, 0b1000, 0b1000],
    ];

    let mut paint = Paint::default();
    paint.set(0, Color(2));
    let before = paint.clone();

    for codes in broken {
        assert_eq!(paint.set_text(1, &text(codes)), Err(PaintError::Malformed));
    }

    for other in ["4 ", "4a", "44", "ä", &"F".repeat(1_000_000)] {
        assert_eq!(paint.set_text(1, other), Err(PaintError::Malformed));
    }

    assert_eq!(paint, before);

    paint.set(9, Color::WANTED);

    assert_eq!(paint.painted(&strip(2), Color::WANTED), Err(PaintError::NoSuchTriangle));
}

#[test]
fn a_whole_triangle_is_cut_where_its_neighbor_is_split() {
    let mesh = strip(2);

    // Every way to split the first one, with and without a split inside of it.
    for split in [0b0001, 0b0101, 0b1001, 0b0010, 0b0110, 0b1010, 0b0011] {
        let children = (split & 3) as usize + 1;

        for inner in [vec![0b0100], vec![0b0011, 0b0100, 0b0100, 0b0100, 0b0100]] {
            let mut codes = vec![split];
            codes.extend(inner.iter().copied().cycle().take(inner.len() * children));

            let mut paint = Paint::default();
            paint.set_text(0, &text(&codes)).unwrap();
            paint.set(1, Color::WANTED);

            let painted = paint.painted(&mesh, Color::WANTED).unwrap();

            assert_eq!(area(&painted), 1.0);

            // Each side is there once more the other way, but for those around the strip.
            let sides: Vec<_> = painted.triangles.iter().flat_map(|&[a, b, c]| [(a, b), (b, c), (c, a)]).collect();

            for &(from, to) in sides.iter().filter(|&&(from, to)| !sides.contains(&(to, from))) {
                let (a, b) = (painted.vertices[from as usize], painted.vertices[to as usize]);

                assert!((0..2).any(|axis| a[axis] == b[axis] && (a[axis] == 0.0 || a[axis] == 1.0)));
            }
        }
    }
}

fn area_of(pieces: &[[[f32; 3]; 3]]) -> f32 {
    let of = |[a, b, c]: &[[f32; 3]; 3]| ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2.0;

    pieces.iter().map(of).sum()
}

#[test]
fn a_brush_paints_a_round_spot_over_more_than_one_triangle() {
    let mesh = strip(40);
    let neighbors = face_neighbors(&mesh);
    let brush = Brush { middle: [10.3, 0.5, 0.0], radius: 0.4 };
    let mut paint = Paint::default();

    assert!(paint.brush(&mesh, &neighbors, 20, &brush, Color::WANTED));

    // Pieces at the edge are painted whole.
    let size = area_of(&paint.pieces(&mesh, Color::WANTED));
    let circle = |radius: f32| std::f32::consts::PI * radius * radius;

    assert!(size > circle(0.4) && size < circle(0.5), "{size}");

    // The same, also with what is not painted and after it was written and read.
    let painted = paint.painted(&mesh, Color::WANTED).unwrap();
    let rest = paint.painted(&mesh, Color::NONE).unwrap();
    let mut read = Paint::default();

    for (triangle, text) in paint.texts() {
        read.set_text(triangle, &text).unwrap();
    }

    assert!((area(&painted) - size).abs() < 1e-4);
    assert!((area(&painted) + area(&rest) - 20.0).abs() < 1e-3);
    assert_eq!(read, paint);

    // Nothing is left to do for the same brush, and a larger one takes all of it away.
    assert!(!paint.brush(&mesh, &neighbors, 20, &brush, Color::WANTED));
    assert!(paint.brush(&mesh, &neighbors, 20, &Brush { radius: 0.6, ..brush }, Color::NONE));
    assert!(paint.is_empty());
}

#[test]
fn a_brush_stays_where_it_began() {
    // Two triangles above each other that share nothing.
    let mesh = TriangleMesh::new(
        vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 0.1], [1.0, 0.0, 0.1], [0.0, 1.0, 0.1]],
        vec![[0, 1, 2], [3, 4, 5]],
    );

    let neighbors = face_neighbors(&mesh);
    let mut paint = Paint::default();

    // In the middle of a triangle that is much larger than it.
    let brush = Brush { middle: [0.3, 0.3, 0.02], radius: 0.05 };

    assert!(paint.brush(&mesh, &neighbors, 0, &brush, Color::BLOCKED));
    assert!(!paint.text(0).is_empty() && paint.text(1).is_empty());

    // All of it is a triangle that is painted whole.
    assert!(paint.brush(&mesh, &neighbors, 1, &Brush { radius: 5.0, ..brush }, Color::BLOCKED));
    assert_eq!(paint.text(1), "8");

    // Beside the mesh, or too high above it.
    assert!(!paint.brush(&mesh, &neighbors, 9, &brush, Color::WANTED));
    assert!(!paint.brush(&mesh, &neighbors, 0, &Brush { middle: [0.3, 0.3, 1.0], ..brush }, Color::WANTED));
}

#[test]
fn paint_is_mirrored_with_its_part() {
    let mesh = strip(4);
    let split = text(&[0b0010, 0b1000, 0b0100, 0b0110, 0b0100, 0, 0b1000]);
    let mirrored_at = |[x, y, z]: [f32; 3]| [-x, y, z];

    let mirrored = TriangleMesh::new(
        mesh.vertices.iter().copied().map(mirrored_at).collect(),
        mesh.triangles.iter().map(|&[a, b, c]| [a, c, b]).collect(),
    );

    let (mut before, mut after) = (Paint::default(), Paint::default());
    before.set_text(1, &split).unwrap();
    after.set_text(1, &split).unwrap();
    after.mirror(0..4);

    for color in [Color::WANTED, Color::BLOCKED] {
        let expected = before.painted(&mesh, color).unwrap();
        let found = after.painted(&mirrored, color).unwrap();
        let corners: Vec<_> = expected.vertices.iter().copied().map(mirrored_at).collect();
        let triangles: Vec<_> = expected.triangles.iter().map(|&[a, b, c]| [a, c, b]).collect();

        assert!(!triangles.is_empty());
        assert_eq!((found.vertices, found.triangles), (corners, triangles));

        // The same for the pieces, which begin with another corner.
        let shown: Vec<_> =
            before.pieces(&mesh, color).into_iter().map(|[a, b, c]| [b, a, c].map(mirrored_at)).collect();

        assert_eq!(after.pieces(&mirrored, color), shown);
    }

    // And for what is painted later.
    let brush = |middle| Brush { middle, radius: 0.4 };
    let paint =
        |paint: &mut Paint, mesh, middle| paint.brush(mesh, &face_neighbors(mesh), 1, &brush(middle), Color::WANTED);

    assert!(paint(&mut before, &mesh, [0.5, 0.5, 0.0]));
    assert!(paint(&mut after, &mirrored, [-0.5, 0.5, 0.0]));
    assert_eq!(before.texts().collect::<Vec<_>>(), after.texts().collect::<Vec<_>>());
}
