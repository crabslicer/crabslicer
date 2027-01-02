// SPDX-License-Identifier: AGPL-3.0-only

use std::convert::Infallible;

use crabslicer_mesh::{Transform, TriangleMesh};
use crabslicer_slicing::{Arrangement, Part, PartKind, RegionParams};

/// A box from one corner to the other.
fn block(low: [f32; 3], high: [f32; 3]) -> TriangleMesh {
    let corner = |index: usize| [0, 1, 2].map(|axis| if index >> axis & 1 == 0 { low[axis] } else { high[axis] });

    let sides = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let triangles = sides.iter().flat_map(|&[a, b, c, d]| [[a, b, c], [a, c, d]]).collect();

    TriangleMesh::new((0..8).map(corner).collect(), triangles)
}

/// The area that each setting has at 5 mm, in square millimetres. Parts have a number as their only setting, and a
/// modifier without one changes nothing.
fn areas(parts: &[(PartKind, &TriangleMesh, Option<u32>)]) -> Vec<(u32, i64)> {
    let settings: Vec<Option<u32>> = parts.iter().map(|part| part.2).collect();

    let parts: Vec<Part> =
        parts.iter().map(|&(kind, mesh, _)| Part { kind, mesh, transform: Transform::IDENTITY }).collect();

    let settings_of = |part: usize, parent: Option<&u32>| -> Result<u32, Infallible> {
        Ok(settings[part].or(parent.copied()).unwrap_or_default())
    };

    let arrangement = Arrangement::new(&parts, settings_of, |one, other| one == other).unwrap();
    let params = RegionParams::default();
    let regions = arrangement.slice(&parts, &[5.0], &params, &|| false).unwrap();
    let unit = params.slice.scale.mm_per_unit();
    let area = |layers: &Vec<Vec<_>>| layers[0].iter().map(crabslicer_geometry::Region::area).sum::<f64>();

    arrangement
        .settings
        .iter()
        .zip(&regions)
        .map(|(&setting, layers)| (setting, (area(layers) * unit * unit).round() as i64))
        .collect()
}

#[test]
fn modifiers_change_what_is_inside_them() {
    let (model, half) = (block([0.0; 3], [20.0, 20.0, 10.0]), block([10.0, -5.0, 0.0], [30.0, 30.0, 10.0]));

    // What is beside the model is not printed.
    let changed = areas(&[(PartKind::Solid, &model, Some(1)), (PartKind::Modifier, &half, Some(2))]);

    assert_eq!(changed, [(1, 200), (2, 200)]);

    let same = areas(&[(PartKind::Solid, &model, Some(1)), (PartKind::Modifier, &half, None)]);

    assert_eq!(same, [(1, 400)]);
}

#[test]
fn later_parts_are_on_top() {
    let (one, other) = (block([0.0; 3], [20.0, 20.0, 10.0]), block([10.0, 0.0, 0.0], [30.0, 20.0, 10.0]));
    let found = areas(&[(PartKind::Solid, &one, Some(1)), (PartKind::Solid, &other, Some(2))]);

    assert_eq!(found, [(1, 200), (2, 400)]);
}

#[test]
fn cuts_go_through_what_is_before_them() {
    let (one, other) = (block([0.0; 3], [20.0, 20.0, 10.0]), block([20.0, 0.0, 0.0], [40.0, 20.0, 10.0]));
    let cut = block([10.0, 0.0, 0.0], [30.0, 10.0, 10.0]);

    let solid = |mesh, setting| (PartKind::Solid, mesh, Some(setting));
    let negative = (PartKind::Negative, &cut, None);

    assert_eq!(areas(&[solid(&one, 1), solid(&other, 2), negative]), [(1, 300), (2, 300)]);
    assert_eq!(areas(&[solid(&one, 1), negative, solid(&other, 2)]), [(1, 300), (2, 400)]);
}

#[test]
fn modifiers_can_be_inside_each_other() {
    let model = block([0.0; 3], [20.0, 20.0, 10.0]);
    let (outer, inner) = (block([0.0; 3], [10.0, 20.0, 10.0]), block([0.0; 3], [10.0, 10.0, 10.0]));

    let found = areas(&[
        (PartKind::Solid, &model, Some(1)),
        (PartKind::Modifier, &outer, Some(2)),
        (PartKind::Modifier, &inner, Some(3)),
    ]);

    assert_eq!(found, [(1, 200), (2, 100), (3, 100)]);
}
