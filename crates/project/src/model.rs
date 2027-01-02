// SPDX-License-Identifier: AGPL-3.0-only
// Ported from OrcaSlicer 2.5.5: bbs_3mf.cpp (_handle_start_object, _handle_end_object, _handle_start_vertex,
// _handle_start_triangle, _handle_start_component, _handle_start_item, _handle_end_metadata,
// _handle_start_relationship, _generate_current_object_list).

//! The `.model` files: meshes, what they are put together to, and what is on the bed.

use std::collections::{HashMap, VecDeque};

use crabslicer_mesh::{Transform, TriangleMesh};

use crate::xml::{Step, Tag, unit, walk};
use crate::zip::Archive;
use crate::{Result, combined, error};

const RELATIONS: &str = "_rels/.rels";

/// More than any real object is made of. A short file can ask for endlessly many.
const MOST_COMPONENTS: usize = 100_000;

/// The file that an object is in, and its number there. The first file has no name.
pub type Id = (String, i32);

/// Painted on a triangle: its number, and how.
pub type Painted = Vec<(usize, String)>;

#[derive(Default)]
pub struct Shape {
    pub name: String,
    pub mesh: TriangleMesh,
    pub supports: Painted,
    pub seams: Painted,
    pub has_colors: bool,
    pub has_fuzzy_skin: bool,
    components: Vec<(Id, Transform)>,

    /// Other programs say with these what is not part of the model.
    is_left_out: bool,
}

pub struct Item {
    pub id: Id,
    pub transform: Transform,
    pub is_printed: bool,

    /// Is not put down on the bed. OrcaSlicer 2.4 wrote it here.
    pub keeps_height: bool,
}

#[derive(Default)]
pub struct Package {
    pub shapes: HashMap<Id, Shape>,
    pub items: Vec<Item>,

    /// Written by OrcaSlicer or Bambu Studio.
    pub is_project: bool,
}

impl Package {
    pub fn read(archive: &Archive) -> Result<Self> {
        let mut package = Self::default();
        let mut models = related(archive, RELATIONS)?.into_iter();
        let Some(root) = models.next() else { return error("it has no model") };
        let mut others: Vec<String> = models.collect();
        let (folder, file) = root.rsplit_once('/').unwrap_or(("", &root));
        let relations = format!("{folder}/_rels/{file}.rels");

        // Large projects keep each object in a file of its own.
        if archive.contains(&relations) {
            others.extend(related(archive, &relations)?);
        }

        for path in &others {
            package.read_model(archive, path, path)?;
        }

        package.read_model(archive, &root, "")?;

        Ok(package)
    }

    fn read_model(&mut self, archive: &Archive, path: &str, name: &str) -> Result<()> {
        let mut scale = 1.0;
        let mut current: Option<(i32, Shape)> = None;
        let mut metadata = String::new();
        let mut text = String::new();

        walk(archive, path, |step| {
            let tag = match step {
                Step::Open(tag) => tag,
                Step::Text(more) => {
                    text.push_str(more);

                    return Ok(());
                }
                Step::Close("object") => {
                    if let Some((id, shape)) = current.take()
                        && self.shapes.insert((file_key(name), id), shape).is_some()
                    {
                        return error("two objects have the same number");
                    }

                    return Ok(());
                }
                Step::Close("metadata") => {
                    self.is_project |= match metadata.as_str() {
                        "Application" => text.starts_with("BambuStudio-") || text.starts_with("OrcaSlicer-"),
                        "OrcaSlicer" => text.starts_with(|first: char| first.is_ascii_digit()),
                        _ => false,
                    };

                    return Ok(());
                }
                Step::Close(_) => return Ok(()),
            };

            text.clear();

            match (tag.name, &mut current) {
                ("model", _) => scale = unit(tag.text("unit")),
                ("metadata", _) => metadata = tag.text("name").to_owned(),
                ("object", _) => {
                    let is_left_out = !matches!(tag.text("type"), "" | "model" | "other");
                    let shape = Shape { name: tag.text("name").to_owned(), is_left_out, ..Shape::default() };
                    current = Some((tag.int("id"), shape));
                }
                ("vertex", Some((_, shape))) => {
                    let vertex = ["x", "y", "z"].map(|axis| scale * tag.float(axis));

                    if vertex.iter().any(|value| !value.is_finite()) {
                        return error("a vertex is not a finite number");
                    }

                    shape.mesh.vertices.push(vertex);
                }
                ("triangle", Some((_, shape))) => {
                    let corners = ["v1", "v2", "v3"].map(|corner| tag.int(corner));
                    let index = shape.mesh.triangles.len();

                    // One that is negative becomes too large, which is looked for when all are there.
                    shape.mesh.triangles.push(corners.map(|corner| corner as u32));

                    for (name, painted) in [("paint_supports", &mut shape.supports), ("paint_seam", &mut shape.seams)] {
                        if !tag.text(name).is_empty() {
                            painted.push((index, tag.text(name).to_owned()));
                        }
                    }

                    shape.has_colors |= !tag.text("paint_color").is_empty();
                    shape.has_fuzzy_skin |= !tag.text("paint_fuzzy_skin").is_empty();
                }
                ("component", Some((_, shape))) => {
                    let file = if name.is_empty() { tag.text("p:path") } else { name };
                    shape.components.push(((file_key(file), tag.int("objectid")), place(tag, scale)));
                }
                ("item", _) if name.is_empty() => self.items.push(Item {
                    id: (file_key(tag.text("p:path")), tag.int("objectid")),
                    transform: place(tag, scale),
                    is_printed: tag.is_on("printable"),
                    keeps_height: !tag.is_on("auto_drop"),
                }),
                _ => (),
            }

            Ok(())
        })
    }

    /// The meshes that an object is made of, and where each is in it.
    pub fn parts_of(&self, id: &Id) -> Result<Vec<(Id, Transform)>> {
        let mut parts = Vec::new();
        let mut queue = VecDeque::from([(id.clone(), Transform::IDENTITY)]);
        let mut count = 0;

        while let Some((id, transform)) = queue.pop_front() {
            let Some(shape) = self.shapes.get(&id).filter(|shape| !shape.is_left_out) else { continue };

            if shape.components.is_empty() {
                if !shape.mesh.vertices.is_empty() && !shape.mesh.triangles.is_empty() {
                    parts.push((id, transform));
                }

                continue;
            }

            count += shape.components.len();

            if count > MOST_COMPONENTS {
                return error("an object is made of itself, or of too many others");
            }

            let components = shape.components.iter();
            queue.extend(components.map(|(other, within)| (other.clone(), combined(&transform, within))));
        }

        Ok(parts)
    }
}

/// The models that one of the files with relations names.
fn related(archive: &Archive, path: &str) -> Result<Vec<String>> {
    let mut models = Vec::new();

    walk(archive, path, |step| {
        if let Step::Open(tag) = step
            && tag.name == "Relationship"
            && tag.text("Type").starts_with("http://schemas.microsoft.com/3dmanufacturing/")
            && tag.text("Type").ends_with("3dmodel")
        {
            models.push(tag.text("Target").to_owned());
        }

        Ok(())
    })?;

    Ok(models)
}

/// Where something is put, in millimetres. OrcaSlicer takes that as it is, also in files that count in inches.
fn place(tag: &Tag, scale: f32) -> Transform {
    let mut transform = tag.transform("transform");

    for row in &mut transform.0 {
        row[3] *= f64::from(scale);
    }

    transform
}

/// The same for all ways to write a path.
fn file_key(path: &str) -> String {
    path.trim_start_matches('/').to_lowercase()
}
