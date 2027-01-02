// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: PrintObject.cpp (project_and_append_custom_facets), PrintObjectSlice.cpp
// (slice_support_volumes) and TreeSupport.cpp (the upright faces in generate_contact_points).

//! Where somebody asked for supports, or for none.

use crabslicer_geometry::{Point, Polygon, Region};
use crabslicer_mesh::TriangleMesh;
use crabslicer_slicing::{RegionParams, SliceError, SliceParams, SlicingMode, project_up, slice_regions};

use crate::unite;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wish {
    Wanted,
    Blocked,
}

/// Something that says where supports should be or not be, in the coordinates of the model.
#[derive(Clone, Copy, Debug)]
pub enum Request<'a> {
    /// All overhangs inside of a shape.
    Shape(Wish, &'a TriangleMesh),

    /// Faces of the model, such as those that are painted.
    Faces(Wish, &'a TriangleMesh),
}

/// A place on an upright wall that should be held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WallPoint {
    pub place: Point,

    /// Away from the model, of any length.
    pub outward: Point,
}

/// What was asked for, as the layers see it. Each list has an entry for every layer, or none at all.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Requests {
    /// What hangs over here is held, however little it hangs over.
    pub wanted: Vec<Vec<Polygon>>,

    /// Nothing is held here unless it is wanted too.
    pub blocked: Vec<Vec<Polygon>>,

    /// The part of `blocked` that is from shapes. The branches of organic trees stay out of it.
    pub kept_clear: Vec<Vec<Polygon>>,

    /// Only trees hold these.
    pub on_walls: Vec<Vec<WallPoint>>,
}

impl Requests {
    /// `heights` and `params` are those that the model is cut with. The mode is not: holes stay open.
    pub fn new(
        requests: &[Request],
        heights: &[f32],
        params: &SliceParams,
        is_cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Self, SliceError> {
        let params = SliceParams { mode: SlicingMode::Regular, normal_below_layer: 0, ..*params };

        let shapes = |wish: Wish| {
            let of_wish = requests.iter().filter_map(move |request| match *request {
                Request::Shape(own, mesh) if own == wish => Some(mesh),
                _ => None,
            });

            cut_shapes(of_wish, heights, &params, is_cancelled)
        };

        let kept_clear = shapes(Wish::Blocked)?;
        let mut all =
            Self { wanted: shapes(Wish::Wanted)?, blocked: kept_clear.clone(), kept_clear, ..Self::default() };

        for request in requests {
            let Request::Faces(wish, mesh) = *request else {
                continue;
            };

            if mesh.triangles.is_empty() {
                continue;
            }

            let projection = project_up(mesh, heights, &params, is_cancelled)?;

            let list = match wish {
                Wish::Wanted => &mut all.wanted,
                Wish::Blocked => &mut all.blocked,
            };

            list.resize(heights.len(), Vec::new());

            for (own, more) in list.iter_mut().zip(projection.layers) {
                own.extend(more);
            }

            if wish == Wish::Blocked {
                continue;
            }

            all.on_walls.resize(heights.len(), Vec::new());

            for face in projection.upright {
                let layer = heights.partition_point(|&height| height < face.middle[2]);

                // The first layer lies on the bed.
                if layer > 0 && layer < heights.len() {
                    let flat = |[x, y, _]: [f32; 3]| Point::new(x as i64, y as i64);
                    let outward = face.normal.map(|part| part / params.scale.mm_per_unit() as f32);

                    all.on_walls[layer].push(WallPoint { place: flat(face.middle), outward: flat(outward) });
                }
            }
        }

        Ok(all)
    }

    pub(crate) fn are_for(&self, layers: usize) -> bool {
        let counts = [self.wanted.len(), self.blocked.len(), self.kept_clear.len(), self.on_walls.len()];

        counts.iter().all(|&count| count == 0 || count == layers)
    }
}

fn cut_shapes<'a>(
    shapes: impl Iterator<Item = &'a TriangleMesh>,
    heights: &[f32],
    params: &SliceParams,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<Vec<Polygon>>, SliceError> {
    let params = RegionParams { slice: *params, closing_radius: 0.0, extra_offset: 0.0, resolution: 0.0 };
    let mut layers: Vec<Vec<Polygon>> = Vec::new();
    let mut is_shared = vec![false; heights.len()];

    for shape in shapes.filter(|shape| !shape.triangles.is_empty()) {
        let cut = slice_regions(shape, heights, &params, is_cancelled)?;
        layers.resize(heights.len(), Vec::new());

        for ((own, is_shared), regions) in layers.iter_mut().zip(&mut is_shared).zip(cut) {
            *is_shared |= !own.is_empty() && !regions.is_empty();
            own.extend(regions.iter().flat_map(Region::polygons).cloned());
        }
    }

    for (own, _) in layers.iter_mut().zip(is_shared).filter(|(_, is_shared)| *is_shared) {
        *own = unite(own)?;
    }

    Ok(layers)
}

/// What a list has for a layer. `None` if nobody asked for anything of that kind.
pub(crate) fn of_layer<T>(list: &[Vec<T>], layer: usize) -> Option<&[T]> {
    list.get(layer).map(Vec::as_slice)
}
