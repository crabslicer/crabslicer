// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: bbs_3mf.cpp (_load_model_from_file, _generate_volumes_new, _apply_transform),
// Model.cpp (ModelVolume::center_geometry_after_creation), TriangleMesh.cpp (its_volume).

//! Reads 3MF files, which are what OrcaSlicer saves projects as, and many other programs their models. Works on bytes,
//! so it needs no file system.

mod model;
mod plates;
mod settings;
mod xml;
mod zip;

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use crabslicer_mesh::{Paint, Transform, TriangleMesh};

use crate::model::{Id, Package};
use crate::settings::ModelSettings;
use crate::zip::Archive;

pub use crate::plates::Bed;
pub use crate::settings::Texts;

/// In all objects together, each counted once.
const MOST_TRIANGLES: usize = 50_000_000;

/// OrcaSlicer has no more either.
pub const MOST_PLATES: usize = 36;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectError(String);

impl fmt::Display for ProjectError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for ProjectError {}

type Result<T> = std::result::Result<T, ProjectError>;

fn error<T>(message: impl Into<String>) -> Result<T> {
    Err(ProjectError(message.into()))
}

pub struct Project {
    pub objects: Vec<Object>,

    /// Of the printer, the process and the filaments, as JSON. Only OrcaSlicer and its relatives write them.
    pub settings: Option<Vec<u8>>,

    /// Empty if the file says nothing of plates.
    pub plates: Vec<Plate>,

    /// Written by OrcaSlicer or Bambu Studio, so that the places are those of their bed.
    pub is_project: bool,
}

/// What is moved and printed as one.
pub struct Object {
    /// Its number in the file, which plates know it by.
    pub id: i32,

    /// Empty if the file has none.
    pub name: String,
    pub parts: Vec<Part>,
    pub copies: Vec<Copy>,
    pub brim_ears: Vec<BrimEar>,

    /// Its own, where it differs from the project.
    pub settings: Texts,

    /// Stays above or below the bed if it is there. Others may be moved, see [`Project::rise`].
    pub keeps_height: bool,
}

pub struct Part {
    pub name: String,
    pub kind: PartKind,

    /// With the middle at the origin.
    pub mesh: Arc<TriangleMesh>,

    /// From its mesh to the object.
    pub transform: Transform,
    pub supports: Paint,
    pub seams: Paint,
    pub settings: Texts,

    /// These are painted on it too, but not read.
    pub has_colors: bool,
    pub has_fuzzy_skin: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartKind {
    Model,

    /// Is cut out of the others.
    Negative,

    /// Has other settings inside.
    Modifier,
    SupportWanted,
    SupportBlocked,

    /// Says where seams should be.
    Seam(SeamKind),
}

/// What a shape says of the seams where it crosses a wall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeamKind {
    /// In the middle of what is inside of it.
    Center,

    /// Where the wall comes in, as one goes around it counter-clockwise.
    Left,

    /// Where it goes out again.
    Right,

    /// Anywhere inside of it, if that can be.
    Wanted,
    Blocked,

    /// As if nobody had said anything.
    Neutral,
}

pub struct Copy {
    /// From the object to the bed, whose corner is the origin.
    pub transform: Transform,
    pub is_printed: bool,
}

/// A bed of its own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plate {
    pub name: String,

    /// The number of an object, and which of its copies. OrcaSlicer goes by [`Project::on_plates`] instead.
    pub copies: Vec<(i32, usize)>,

    /// Its own, where it differs from the project.
    pub settings: Texts,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrimEar {
    /// In the object.
    pub at: [f32; 3],
    pub radius: f32,
}

impl Project {
    pub fn read(bytes: &[u8]) -> Result<Self> {
        let archive = Archive::new(bytes)?;
        let package = Package::read(&archive)?;
        let triangles: usize = package.shapes.values().map(|shape| shape.mesh.triangles.len()).sum();

        if triangles > MOST_TRIANGLES {
            return error("it has too many triangles");
        }

        let settings = match ModelSettings::read(&archive) {
            Ok(settings) => settings,
            // Others may call a file the same and mean something else.
            Err(_) if !package.is_project => ModelSettings::default(),
            Err(problem) => return Err(problem),
        };

        let mut objects: Vec<Object> = Vec::new();
        let mut index_of: HashMap<&Id, usize> = HashMap::new();
        let mut meshes: Meshes = HashMap::new();
        let mut ears = settings::brim_ears(&archive)?;

        for item in &package.items {
            let transform = if is_usable(&item.transform) { item.transform } else { Transform::IDENTITY };
            let copy = Copy { transform, is_printed: item.is_printed };

            if let Some(&index) = index_of.get(&item.id) {
                objects[index].copies.push(copy);
                continue;
            }

            if !package.shapes.contains_key(&item.id) {
                return error(format!("object {} is missing", item.id.1));
            }

            index_of.insert(&item.id, objects.len());
            let mut object = make_object(&package, &item.id, &settings, &mut meshes)?;
            object.copies.push(copy);
            object.brim_ears = ears.remove(&(objects.len() + 1)).unwrap_or_default();
            objects.push(object);
        }

        objects.retain(|object| !object.parts.is_empty());

        if objects.is_empty() {
            return error("it has no models");
        }

        Ok(Self {
            objects,
            settings: settings::project_settings(&archive)?,
            plates: settings.plates.into_values().collect(),
            is_project: package.is_project,
        })
    }
}

impl Project {
    /// How far a copy is moved up when the file is opened, in millimetres. Down if it is negative.
    ///
    /// What another program wrote is put on the bed. In a project, an object that is a single part may be sunk into the
    /// bed, but not hang above it. One of several parts may do both, as long as some of it is above the bed.
    pub fn rise(&self, object: &Object, copy: &Copy) -> f64 {
        /// Less is from rounding.
        const SUNK: f64 = -0.001_f32 as f64;

        /// So much of an object stays above the bed.
        const LEAST: f64 = 0.05;

        // All copies are moved as the first one is. OrcaSlicer makes an object of each copy from another program.
        let first = if self.is_project { object.copies.first().unwrap_or(copy) } else { copy };

        let Some(([_, _, low], [_, _, high])) = object.bounds(first).filter(|_| !object.keeps_height) else {
            return 0.0;
        };

        match object.solids().count() {
            _ if !self.is_project => -low,
            1 if low >= SUNK || high < 0.0 => -low,
            1 => 0.0,
            _ if high < LEAST => LEAST - high,
            _ => 0.0,
        }
    }
}

impl Object {
    fn solids(&self) -> impl Iterator<Item = &Part> {
        self.parts.iter().filter(|part| part.kind == PartKind::Model)
    }

    /// The corners of the smallest box around what is solid of a copy, where the file has it.
    fn bounds(&self, copy: &Copy) -> Option<([f64; 3], [f64; 3])> {
        let corners = self.solids().flat_map(|part| {
            let place = combined(&copy.transform, &part.transform).0;

            part.mesh.vertices.iter().map(move |vertex| {
                let [a, b, c] = vertex.map(f64::from);

                place.map(|[x, y, z, shift]| x * a + y * b + z * c + shift)
            })
        });

        let (low, high) = corners.fold(([f64::MAX; 3], [f64::MIN; 3]), |(low, high), corner| {
            (
                std::array::from_fn(|axis| low[axis].min(corner[axis])),
                std::array::from_fn(|axis| high[axis].max(corner[axis])),
            )
        });

        (low[0] <= high[0]).then_some((low, high))
    }
}

/// Each mesh with its middle at the origin, and where that was.
type Meshes = HashMap<Id, (Arc<TriangleMesh>, [f64; 3])>;

fn make_object(package: &Package, id: &Id, settings: &ModelSettings, meshes: &mut Meshes) -> Result<Object> {
    let own = settings.objects.get(&id.1);
    let parts_settings = own.map_or(&[][..], |own| &own.parts);
    let mut parts = Vec::new();

    for (index, (id, within)) in package.parts_of(id)?.into_iter().enumerate() {
        let shape = &package.shapes[&id];
        let is_of_shape = |part: &&settings::PartSettings| part.id == id.1;
        // The same mesh can be there several times, with other settings each.
        let settings = parts_settings.get(index).filter(is_of_shape);
        let settings = settings.or_else(|| parts_settings.iter().find(is_of_shape));

        let (mesh, middle) = match meshes.get(&id) {
            Some(known) => known.clone(),
            None => {
                let (mesh, middle) = centered(shape.mesh.clone())?;

                meshes.entry(id.clone()).or_insert((mesh.into(), middle)).clone()
            }
        };

        let mut shift = Transform::IDENTITY;

        for axis in 0..3 {
            shift.0[axis][3] = middle[axis];
        }

        let mut part = Part {
            name: String::new(),
            kind: settings.map_or(PartKind::Model, |settings| settings.kind),
            mesh,
            transform: combined(&within, &shift),
            supports: Paint::default(),
            seams: Paint::default(),
            settings: Vec::new(),
            has_colors: shape.has_colors,
            has_fuzzy_skin: shape.has_fuzzy_skin,
        };

        for (paint, texts) in [(&mut part.supports, &shape.supports), (&mut part.seams, &shape.seams)] {
            for (triangle, text) in texts {
                // One that makes no sense is left as it was.
                let _ = paint.set_text(*triangle, text);
            }
        }

        let mut seam = None;

        for (key, value) in settings.into_iter().flat_map(|settings| &settings.texts) {
            match key.as_str() {
                "name" => part.name = value.clone(),
                "volume_type" | "part_type" => part.kind = PartKind::read(value),
                "precise_seam_type" => seam = SeamKind::read(value),
                "matrix" | "mesh_shared" => (),
                _ if key.starts_with("source_") || key.starts_with("precise_seam_config:") => (),
                _ => part.settings.push((key.clone(), value.clone())),
            }
        }

        if let Some(kind) = seam.filter(|_| part.kind == PartKind::Modifier) {
            part.kind = PartKind::Seam(kind);
        }

        parts.push(part);
    }

    let mut object = Object {
        id: id.1,
        name: package.shapes[id].name.clone(),
        parts,
        copies: Vec::new(),
        brim_ears: Vec::new(),
        settings: Vec::new(),
        keeps_height: own
            .and_then(|own| own.keeps_height)
            .unwrap_or_else(|| package.items.iter().any(|item| item.id.1 == id.1 && item.keeps_height)),
    };

    for (key, value) in own.into_iter().flat_map(|own| &own.texts) {
        match key.as_str() {
            "name" => object.name = value.clone(),
            "module" => (),
            _ => object.settings.push((key.clone(), value.clone())),
        }
    }

    Ok(object)
}

/// Moves a mesh so that its middle is at the origin, and turns one that is inside out. Gives where the middle was.
fn centered(mut mesh: TriangleMesh) -> Result<(TriangleMesh, [f64; 3])> {
    if mesh.triangles.iter().flatten().any(|&corner| corner as usize >= mesh.vertices.len()) {
        return error("a triangle has a corner that is not there");
    }

    if volume(&mesh) < 0.0 {
        for triangle in &mut mesh.triangles {
            triangle.swap(1, 2);
        }
    }

    let mut low = [f32::MAX; 3];
    let mut high = [f32::MIN; 3];

    for vertex in &mesh.vertices {
        for axis in 0..3 {
            low[axis] = low[axis].min(vertex[axis]);
            high[axis] = high[axis].max(vertex[axis]);
        }
    }

    let middle = [0, 1, 2].map(|axis| (f64::from(low[axis]) + f64::from(high[axis])) * 0.5);

    for vertex in &mut mesh.vertices {
        for axis in 0..3 {
            vertex[axis] += -(middle[axis] as f32);
        }
    }

    Ok((mesh, middle))
}

/// Negative for a mesh that is inside out.
fn volume(mesh: &TriangleMesh) -> f32 {
    let from = mesh.vertices[0];
    let minus = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let mut volume = 0.0;

    for triangle in &mesh.triangles {
        let [a, b, c] = triangle.map(|corner| mesh.vertices[corner as usize]);
        let (u, v) = (minus(b, a), minus(c, a));
        let across = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        let squared = across[0] * across[0] + across[1] * across[1] + across[2] * across[2];
        let length = squared.sqrt();
        let normal = if squared > 0.0 { across.map(|value| value / length) } else { across };
        let area = (0.5 * f64::from(length)) as f32;
        let to = minus(a, from);
        let height = normal[0] * to[0] + normal[1] * to[1] + normal[2] * to[2];

        volume += (area * height) / 3.0;
    }

    volume
}

/// Whether it keeps a body a body.
fn is_usable(transform: &Transform) -> bool {
    let rows = transform.0;
    let largest = rows.iter().flat_map(|row| &row[..3]).fold(0.0_f64, |largest, value| largest.max(value.abs()));
    let [a, b, c] = rows.map(|row| [0, 1, 2].map(|axis| row[axis] / largest));

    let size =
        a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0]);

    rows.iter().flatten().all(|value| value.is_finite()) && size.abs() > 1e-14
}

/// First `second`, then `first`.
pub fn combined(first: &Transform, second: &Transform) -> Transform {
    let (a, b) = (first.0, second.0);
    let mut both = [[0.0; 4]; 3];

    for row in 0..3 {
        for column in 0..4 {
            let [x, y, z] = [0, 1, 2].map(|index| a[row][index] * b[index][column]);

            // OrcaSlicer adds up the last row in another order, as two of them are done at once.
            both[row][column] = if row == 2 { x + (y + z) } else { x + y + z };
        }

        both[row][3] += a[row][3];
    }

    Transform(both)
}
