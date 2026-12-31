// SPDX-License-Identifier: MIT OR Apache-2.0

use crabslicer_mesh::{TriangleMesh, read_obj, read_stl};

fn size(mesh: &TriangleMesh) -> [f32; 3] {
    [0, 1, 2].map(|axis| {
        let values = mesh.vertices.iter().map(|vertex| vertex[axis]);
        values.clone().fold(f32::MIN, f32::max) - values.fold(f32::MAX, f32::min)
    })
}

/// Covers the cases of OrcaSlicer's tests/libslic3r/test_stl.cpp, on its files. Files with old Mac line endings, which
/// OrcaSlicer does not support, are read too.
#[test]
fn reads_a_20_mm_box_however_it_was_written() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/data/stl");
    let mut count = 0;

    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let mesh = read_stl(&std::fs::read(&path).unwrap()).unwrap();

        for length in size(&mesh) {
            assert!((length - 20.0).abs() < 1e-4, "{}: {length}", path.display());
        }

        assert_eq!((mesh.vertices.len(), mesh.triangles.len()), (8, 12), "{}", path.display());
        count += 1;
    }

    assert_eq!(count, 5);
}

#[test]
fn refuses_what_is_not_a_mesh() {
    assert!(read_stl(b"").is_err());
    assert!(read_stl(b"hello").is_err());
    assert!(read_stl(b"solid x\nvertex 1 2\n").is_err());
    assert!(read_obj("v 0 0 0\nf 1 2 3").is_err());
    assert!(read_obj("v 0 nan 0").is_err());
}

#[test]
fn obj_faces_may_have_four_corners_and_count_backwards() {
    let mesh = read_obj("v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1/1 2/2 3/3 4/4\nf -4 -3 -2").unwrap();

    assert_eq!(mesh.triangles, [[0, 1, 2], [0, 2, 3], [0, 1, 2]]);
}
