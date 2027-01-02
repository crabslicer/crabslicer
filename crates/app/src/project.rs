// SPDX-License-Identifier: AGPL-3.0-only

//! From a 3MF file to models on the bed: what of it is used, and what is not.

use std::collections::BTreeSet;
use std::sync::Arc;

use crabslicer_gcode::SeamKind;
use crabslicer_mesh::{Paint, Transform, TriangleMesh};
use crabslicer_profiles::{Definition, Settings, definition};
use crabslicer_project::{Bed, BrimEar, Copy, MOST_PLATES, Object, Part, PartKind, Project, combined};
use crabslicer_view::glam::{Mat3, Vec3};

use crate::ear;
use crate::job::{Model, Piece};
use crate::place::Placement;
use crate::settings::Changes;
use crate::zone::Purpose;

/// Of all models together. A file that is small can have more than any computer could draw.
const MOST_TRIANGLES: usize = 10_000_000;

const MOST_MODELS: usize = 1000;

/// Of one object.
const MOST_EARS: usize = 1000;

const NOT_PRINTED: &str = "Models that are not to be printed";

/// What a turned and scaled model may be off by, where it is one unit long.
const PRECISION: f32 = 1e-4;

/// What a 3MF file has for the bed.
pub struct Opening {
    /// Also those without models, so that the others keep their numbers.
    pub plates: Vec<FoundPlate>,

    /// Of the printer, the process and the filament.
    pub settings: Option<Settings>,

    /// Whether the models were arranged on a bed. Otherwise their places say nothing.
    pub has_places: bool,

    /// What is in the file but not used, in words.
    pub unused: BTreeSet<String>,
}

pub struct FoundPlate {
    /// Empty for most.
    pub name: String,

    /// What it is printed with that is not as in the settings of the project.
    pub settings: Changes,
    pub models: Vec<Found>,
}

/// A model, and where its copies are.
pub struct Found {
    pub model: Model,
    pub paint: Paint,

    /// What is painted for seams.
    pub seams: Paint,

    /// The solid parts that `model` is put together from, if there are several.
    pub pieces: Vec<Piece>,

    /// Shapes around it, beside the model as it is in `model`.
    pub zones: Vec<FoundShape>,

    /// Discs of brim: where the middle of each is beside the model as it is in `model`, and its radius.
    pub ears: Vec<(Vec3, f32)>,

    /// What it is printed with that is not as in the settings of the project.
    pub settings: Changes,

    /// From the corner of the bed, unlike on a plate.
    pub placements: Vec<Placement>,
}

/// A part that is not printed itself.
pub struct FoundShape {
    pub purpose: Purpose,
    pub mesh: TriangleMesh,

    /// What is printed otherwise inside.
    pub settings: Changes,
}

impl Opening {
    /// `name` is that of the file, without its ending.
    pub fn read(name: &str, bytes: &[u8]) -> Result<Self, String> {
        let project = Project::read(bytes).map_err(|error| error.to_string())?;
        let mut unused = BTreeSet::new();

        let settings = match project.settings.as_deref().map(Settings::of_project).transpose() {
            Ok(Some((settings, unknown))) => {
                if settings.count("filament_diameter") > 1 {
                    unused.insert("All filaments but the first".into());
                }

                if !unknown.is_empty() {
                    unused.insert(format!("Settings that could not be understood: {}", unknown.join(", ")));
                }

                Some(settings)
            }
            Ok(None) => None,
            Err(error) => {
                unused.insert(format!("Its settings: {}", error.problem));

                None
            }
        };

        let bed = settings.as_ref().map(bed_of).filter(|bed| project.is_project && is_usable(bed));
        let plates = bed.map_or_else(|| project.listed_on_plates(), |bed| project.on_plates(&bed));
        let mut note = |is_there: bool, what: &str| is_there.then(|| unused.insert(what.to_owned()));
        let is_printed = |&&(object, copy): &&(usize, usize)| project.objects[object].copies[copy].is_printed;
        let on_plates: BTreeSet<&(usize, usize)> = plates.iter().flatten().filter(is_printed).collect();
        let printed = project.objects.iter().flat_map(|object| &object.copies).filter(|copy| copy.is_printed).count();

        note(project.plates.len() > MOST_PLATES, "Some plates, as there are too many");
        note(on_plates.len() < printed, "Models beside the plates");
        note(project.objects.iter().any(|object| object.copies.iter().any(|copy| !copy.is_printed)), NOT_PRINTED);

        for object in &project.objects {
            note(!object.parts.iter().any(is_solid), "Objects without a model in them");
            note(!has_usual_order(object), "The order of parts: a cut or a modifier is before a model in the file");
            let has_lost_seams = |part: &Part| part.kind == PartKind::Negative && !part.seams.is_empty();
            note(object.parts.iter().any(has_lost_seams), "Seams that are painted on what is cut out");
            note(object.parts.iter().any(|part| part.has_colors), "Colors");
            note(object.parts.iter().any(|part| part.has_fuzzy_skin), "Painted fuzzy skin");
        }

        let chosen = |&&(object, copy): &&(usize, usize)| {
            let object = &project.objects[object];

            object.copies[copy].is_printed && object.parts.iter().any(is_solid)
        };

        let triangles = |&(object, _): &(usize, usize)| -> usize {
            let used = project.objects[object].parts.iter().filter(|part| is_used(part));

            used.map(|part| part.mesh.triangles.len()).sum()
        };

        let all = || plates.iter().flatten().filter(chosen);

        if all().next().is_none() {
            return Err("there is nothing in it to print".into());
        }

        if all().count() > MOST_MODELS || all().map(triangles).sum::<usize>() > MOST_TRIANGLES {
            return Err("it has more in it than can be shown".into());
        }

        let mut found_plates = Vec::new();

        for (number, on_plate) in plates.iter().enumerate() {
            // The other beds are beside the first one, and not where the printer's is.
            let shift = bed.map_or([0.0; 2], |bed| project.plate_shift(number, &bed));
            let mut models = Vec::new();

            for (index, object) in project.objects.iter().enumerate() {
                let name = match &object.name[..] {
                    // The name of the file says more than that of the only model in it.
                    "" => name,
                    _ if !project.is_project && project.objects.len() == 1 => name,
                    own => own,
                };

                let copies = on_plate.iter().filter(chosen).filter(|(object, _)| *object == index);

                let copies: Vec<(&Copy, f64)> = copies
                    .map(|&(_, copy)| &object.copies[copy])
                    .map(|copy| (copy, project.rise(object, copy)))
                    .collect();

                let first = models.len();
                add(name, object, &copies, &mut models, &mut unused)?;

                for placement in models[first..].iter_mut().flat_map(|found| &mut found.placements) {
                    placement.at = [0, 1].map(|axis| (f64::from(placement.at[axis]) - shift[axis]) as f32);
                }
            }

            let (name, settings) = match project.plates.get(number) {
                Some(plate) => (plate.name.clone(), settings_of_plate(number, plate, settings.as_ref(), &mut unused)),
                None => Default::default(),
            };

            found_plates.push(FoundPlate { name, settings, models });
        }

        if let Some(settings) = &settings {
            let has_loose_ears = |found: &Found| {
                let brim = found.settings.get("brim_type").map_or(settings.choice("brim_type"), String::as_str);

                !found.ears.is_empty() && brim != "painted"
            };

            if found_plates.iter().flat_map(|plate| &plate.models).any(has_loose_ears) {
                unused.insert("Brim ears, as the brim is of another kind".into());
            }
        }

        Ok(Self { plates: found_plates, has_places: project.is_project, settings, unused })
    }
}

fn bed_of(settings: &Settings) -> Bed {
    let (low, high) = settings.bed();

    Bed { low, high, height: settings.number("printable_height", 0) }
}

fn is_usable(bed: &Bed) -> bool {
    (0..2).all(|axis| bed.high[axis] - bed.low[axis] >= 1.0) && bed.height > 0.0
}

/// What a plate has that is the same in the project says nothing.
fn settings_of_plate(
    number: usize,
    plate: &crabslicer_project::Plate,
    settings: Option<&Settings>,
    unused: &mut BTreeSet<String>,
) -> Changes {
    /// The bed of the project.
    const USUAL_BED: &str = "Default Plate";

    let mut own = Changes::new();

    for (key, text) in plate.settings.iter().filter(|(_, text)| text != USUAL_BED) {
        let (Some(definition), Some(settings)) = (definition(key), settings) else { continue };
        let mut changed = settings.clone();

        if changed.set(key, text).is_err() {
            unused.insert(format!("A setting of plate {} that could not be understood: {key}", number + 1));
        } else if changed.get(key) != settings.get(key) {
            own.insert(definition.key, text.clone());
        } else {
            own.remove(definition.key);
        }
    }

    own
}

fn is_solid(part: &Part) -> bool {
    part.kind == PartKind::Model && !part.mesh.triangles.is_empty()
}

/// Shapes go over all solid parts here. OrcaSlicer sorts parts like that too, but reads files as they are.
fn has_usual_order(object: &Object) -> bool {
    let mut others =
        object.parts.iter().skip_while(|part| !matches!(part.kind, PartKind::Negative | PartKind::Modifier));

    !others.any(is_solid)
}

fn purpose(part: &Part) -> Option<Purpose> {
    match part.kind {
        PartKind::SupportWanted => Some(Purpose::Wanted),
        PartKind::SupportBlocked => Some(Purpose::Blocked),
        PartKind::Negative => Some(Purpose::Cut),
        PartKind::Modifier => Some(Purpose::Modify),
        PartKind::Seam(kind) => Some(Purpose::Seam(seam_kind(kind))),
        PartKind::Model => None,
    }
}

fn seam_kind(kind: crabslicer_project::SeamKind) -> SeamKind {
    use crabslicer_project::SeamKind as Found;

    match kind {
        Found::Center => SeamKind::Center,
        Found::Left => SeamKind::Left,
        Found::Right => SeamKind::Right,
        Found::Wanted => SeamKind::Wanted,
        Found::Blocked => SeamKind::Blocked,
        Found::Neutral => SeamKind::Neutral,
    }
}

/// What an object and its parts are printed with that is not as in the settings of the project.
struct Own {
    object: Changes,

    /// Of each part, also of those that are not solid.
    parts: Vec<Changes>,
}

/// What all solid parts have is the object's.
fn own_settings(object: &Object, unused: &mut BTreeSet<String>) -> Own {
    let mut unknown = Vec::new();

    let mut usable = |texts: &[(String, String)], may_differ: fn(&Definition) -> bool| {
        let mut own = Changes::new();

        // What an object cannot have of its own says nothing in OrcaSlicer either.
        for (key, text) in texts {
            let Some(definition) = definition(key).filter(|definition| may_differ(definition)) else { continue };

            if Settings::default().set(key, text).is_ok() {
                own.insert(definition.key, text.clone());
            } else {
                unknown.push(key.clone());
            }
        }

        own
    };

    let mut own = usable(&object.settings, Definition::may_differ_per_object);
    let all = object.parts.iter();
    let mut parts: Vec<Changes> = all.map(|part| usable(&part.settings, Definition::may_differ_per_part)).collect();
    let solids: Vec<usize> = (0..parts.len()).filter(|&part| is_solid(&object.parts[part])).collect();

    if let [first, others @ ..] = &solids[..]
        && others.iter().all(|&other| parts[other] == parts[*first])
    {
        own.extend(parts[*first].clone());
        solids.iter().for_each(|&part| parts[part].clear());
    }

    if !unknown.is_empty() {
        unused.insert(format!("Settings of an object that could not be understood: {}", unknown.join(", ")));
    }

    Own { object: own, parts }
}

fn is_used(part: &Part) -> bool {
    is_solid(part) || purpose(part).is_some()
}

/// Copies that are only turned and scaled share a model. One that is mirrored or stretched gets its own. Each comes with
/// how far it is moved up.
fn add(
    name: &str,
    object: &Object,
    copies: &[(&Copy, f64)],
    found: &mut Vec<Found>,
    unused: &mut BTreeSet<String>,
) -> Result<(), String> {
    let mut shared: Option<Found> = None;

    for &(copy, rise) in copies {
        let turned = turned(&copy.transform);

        let (mut own, placement) = match turned {
            Some(placement) => {
                let own = match shared.take() {
                    Some(own) => own,
                    None => built(name, object, &Transform::IDENTITY, unused)?,
                };

                (own, placement)
            }
            None => (built(name, object, &copy.transform, unused)?, Placement::default()),
        };

        let solids = object.parts.iter().filter(|part| is_solid(part));
        let corners = solids.flat_map(|part| corners(part, &copy.transform));
        let (low, high) = corners.fold((Vec3::MAX, Vec3::MIN), |(low, high), at| (low.min(at), high.max(at)));
        let middle = (low + high) / 2.0;

        let placement = Placement { at: middle.truncate().into(), ..placement };

        own.placements.push(placement.lifted(high.z - low.z, low.z + rise as f32));

        if turned.is_some() {
            shared = Some(own);
        } else {
            found.push(own);
        }
    }

    found.extend(shared);

    Ok(())
}

/// All parts of an object as one model.
fn built(name: &str, object: &Object, transform: &Transform, unused: &mut BTreeSet<String>) -> Result<Found, String> {
    let mut whole = TriangleMesh::new(Vec::new(), Vec::new());
    let [mut paint, mut seams] = [Paint::default(), Paint::default()];
    let Own { object: settings, parts: mut own } = own_settings(object, unused);
    let mut pieces = Vec::new();

    for (part, own) in object.parts.iter().zip(&mut own).filter(|(part, _)| is_solid(part)) {
        let first = whole.triangles.len();
        pieces.push(Piece { triangles: part.mesh.triangles.len(), settings: std::mem::take(own) });

        if append(&mut whole, part, transform) {
            paint.mirror(first..whole.triangles.len());
            seams.mirror(first..whole.triangles.len());
        }

        for (paint, own) in [(&mut paint, &part.supports), (&mut seams, &part.seams)] {
            for (triangle, text) in own.texts() {
                paint.set_text(first + triangle, &text).map_err(|error| error.to_string())?;
            }
        }
    }

    let before = whole.vertices.first().copied();
    let model = Model::from_mesh(name, whole)?;
    let moved =
        before.zip(model.mesh.vertices.first()).map_or(Vec3::ZERO, |(from, to)| Vec3::from(*to) - Vec3::from(from));
    let mut zones = Vec::new();

    for (part, settings) in object.parts.iter().zip(own) {
        let Some(purpose) = purpose(part) else { continue };
        let mut mesh = TriangleMesh::new(Vec::new(), Vec::new());
        append(&mut mesh, part, transform);

        for vertex in &mut mesh.vertices {
            *vertex = (Vec3::from(*vertex) + moved).into();
        }

        if !mesh.triangles.is_empty() {
            zones.push(FoundShape { purpose, mesh, settings });
        }
    }

    let is_usable = |ear: &&BrimEar| ear.radius > 0.0 && ear.radius <= ear::MOST;
    let usable: Vec<&BrimEar> = object.brim_ears.iter().filter(is_usable).take(MOST_EARS).collect();

    if usable.len() < object.brim_ears.len() {
        unused.insert("Brim ears that are too small, too large or too many".into());
    }

    let ears = usable.into_iter().map(|ear| (placed(transform, ear.at) + moved, ear.radius)).collect();

    if pieces.len() < 2 {
        pieces.clear();
    }

    Ok(Found { model, pieces, paint, seams, zones, ears, settings, placements: Vec::new() })
}

/// Where the corners of a part are.
fn corners<'a>(part: &'a Part, transform: &Transform) -> impl Iterator<Item = Vec3> + 'a {
    let place = combined(transform, &part.transform).0;

    part.mesh.vertices.iter().map(move |&vertex| placed(&Transform(place), vertex))
}

fn placed(transform: &Transform, [x, y, z]: [f32; 3]) -> Vec3 {
    let at = transform.0.map(|[a, b, c, d]| a * f64::from(x) + b * f64::from(y) + c * f64::from(z) + d);

    Vec3::from(at.map(|value| value as f32))
}

/// Gives whether the part is mirrored. Its triangles still look outwards.
fn append(whole: &mut TriangleMesh, part: &Part, transform: &Transform) -> bool {
    let first = whole.vertices.len() as u32;
    let is_mirrored = linear(&combined(transform, &part.transform)).determinant() < 0.0;
    whole.vertices.extend(corners(part, transform).map(|corner| corner.to_array()));

    whole.triangles.extend(part.mesh.triangles.iter().map(|triangle| {
        let [a, b, c] = triangle.map(|corner| corner + first);

        if is_mirrored { [a, c, b] } else { [a, b, c] }
    }));

    is_mirrored
}

fn linear(transform: &Transform) -> Mat3 {
    let [x, y, z] = [0, 1, 2].map(|column| Vec3::from(transform.0.map(|row| row[column] as f32)));

    Mat3::from_cols(x, y, z)
}

/// How a model is turned and scaled, if that is all.
fn turned(transform: &Transform) -> Option<Placement> {
    let change = linear(transform);
    let scale = change.determinant().cbrt();

    if scale <= 0.0 || !scale.is_finite() {
        return None;
    }

    let rotation = change * (1.0 / scale);
    let is_rotation = (rotation.transpose() * rotation).abs_diff_eq(Mat3::IDENTITY, PRECISION);

    is_rotation.then(|| {
        // So that what is not scaled stays exactly that.
        let percent = scale * 100.0;
        let scale = if (percent - percent.round()).abs() < 1e-3 { percent.round() } else { percent };

        Placement { scale, ..Placement::default() }.with_rotation(rotation)
    })
}

/// The form of a zone of this mesh, with its middle and its size.
pub fn boxed(mesh: &TriangleMesh) -> (Arc<TriangleMesh>, Vec3, Vec3) {
    let corners = || mesh.vertices.iter().map(|&vertex| Vec3::from(vertex));
    let (low, high) = corners().fold((Vec3::MAX, Vec3::MIN), |(low, high), at| (low.min(at), high.max(at)));
    let (middle, size) = ((low + high) / 2.0, high - low);
    let half = (size / 2.0).max(Vec3::splat(f32::MIN_POSITIVE));
    let vertices = corners().map(|corner| ((corner - middle) / half).to_array()).collect();

    (TriangleMesh::new(vertices, mesh.triangles.clone()).into(), middle, size)
}

#[cfg(test)]
mod tests {
    use crabslicer_profiles::{LocalTime, Plan};

    use crate::choice::tests::example;
    use crate::job::slice;
    use crate::plate::Plate;

    use super::*;
    use crabslicer_view::glam::Vec2;

    const TIME: LocalTime = LocalTime { year: 2026, month: 3, day: 14, hour: 15, minute: 9, second: 26 };
    const WRITTEN: &[u8] = include_bytes!("../../../tests/data/project.3mf");
    const SEVERAL: &[u8] = include_bytes!("../../../tests/data/several_plates.3mf");

    fn cube() -> Arc<TriangleMesh> {
        let mut mesh = Model::read("a.obj", include_bytes!("../../../tests/data/20mm_cube.obj")).unwrap().mesh;

        for vertex in &mut Arc::make_mut(&mut mesh).vertices {
            vertex[2] -= 10.0;
        }

        mesh
    }

    fn part(kind: PartKind, at: [f64; 3]) -> Part {
        let mut transform = Transform::IDENTITY;

        for (row, value) in transform.0.iter_mut().zip(at) {
            row[3] = value;
        }

        Part {
            name: String::new(),
            kind,
            mesh: cube(),
            transform,
            supports: Paint::default(),
            settings: Vec::new(),
            seams: Paint::default(),
            has_colors: false,
            has_fuzzy_skin: false,
        }
    }

    fn object(parts: Vec<Part>) -> Object {
        Object {
            id: 1,
            name: "Thing".into(),
            parts,
            copies: Vec::new(),
            brim_ears: Vec::new(),
            settings: Vec::new(),
            keeps_height: false,
        }
    }

    fn copy(rows: [[f64; 4]; 3]) -> Copy {
        Copy { transform: Transform(rows), is_printed: true }
    }

    /// The object as it is added, and what of it is not used.
    fn added(object: &Object, copies: &[Copy]) -> (Vec<Found>, BTreeSet<String>) {
        let (mut found, mut unused) = (Vec::new(), BTreeSet::new());
        add("Thing", object, &copies.iter().map(|copy| (copy, 0.0)).collect::<Vec<_>>(), &mut found, &mut unused)
            .unwrap();

        (found, unused)
    }

    #[test]
    fn copies_stand_where_they_do_in_the_file() {
        let object = object(vec![part(PartKind::Model, [0.0, 0.0, 10.0]), part(PartKind::Model, [30.0, 0.0, 10.0])]);

        let copies = [
            copy([[1.0, 0.0, 0.0, 50.0], [0.0, 1.0, 0.0, 60.0], [0.0, 0.0, 1.0, 0.0]]),
            // Twice as large, and turned a quarter.
            copy([[0.0, -2.0, 0.0, 100.0], [2.0, 0.0, 0.0, 100.0], [0.0, 0.0, 2.0, 0.0]]),
            // Mirrored.
            copy([[-1.0, 0.0, 0.0, 150.0], [0.0, 1.0, 0.0, 60.0], [0.0, 0.0, 1.0, 0.0]]),
        ];

        let (found, unused) = added(&object, &copies);
        let mut plate = Plate::default();

        assert!(unused.is_empty());
        assert_eq!(found.iter().map(|found| found.placements.len()).collect::<Vec<_>>(), [1, 2]);
        assert!(plate.add_found(found, Some([100.0; 2]), [200.0; 2]));

        let stand: Vec<_> = plate.items().iter().map(|item| (item.at().to_array(), item.model.size)).collect();
        let expected = [
            ([35.0, -40.0], [50.0, 20.0, 20.0]),
            ([-35.0, -40.0], [50.0, 20.0, 20.0]),
            ([0.0, 30.0], [40.0, 100.0, 40.0]),
        ];

        for ((at, size), (expected_at, expected_size)) in stand.into_iter().zip(expected) {
            assert!(Vec3::from(size).abs_diff_eq(expected_size.into(), 1e-3), "{size:?}");
            assert!((0..2).all(|axis| (at[axis] - expected_at[axis]).abs() < 1e-3), "{at:?}");
        }
    }

    /// Its bottom is cut off, and another stays where it hangs.
    #[test]
    fn heights_are_those_of_the_file() {
        let at = |up: f64| copy([[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, up]]);
        let (found, unused) = added(&object(vec![part(PartKind::Model, [0.0; 3])]), &[at(5.0), at(10.0), at(25.0)]);
        let mut plate = Plate::default();
        plate.add_found(found, None, [200.0; 2]);
        let lifts: Vec<f32> = plate.items().iter().map(|item| item.model.lift).collect();

        assert!(unused.is_empty());
        assert!(
            lifts.iter().zip([-5.0, 0.0, 15.0]).all(|(lift, expected)| (lift - expected).abs() < 1e-3),
            "{lifts:?}"
        );

        let plan = example().plan.unwrap();
        let sliced = |index: usize, plan: &Plan| slice(&plate.objects()[index..=index], plan, TIME, &|_| false);
        let sunk = sliced(0, &plan).unwrap();

        assert!((sunk.layer_tops.last().unwrap() - 15.0).abs() < 0.2);

        let with = |supports: &str| {
            let changes = Changes::from([("enable_support", supports.to_owned())]);

            sliced(2, &crate::settings::change(&plan, &changes).unwrap())
        };

        assert!(with("0").is_err_and(|error| error.contains("nothing of Thing is on the bed")));

        let held = with("1").unwrap();

        assert!((held.layer_tops.last().unwrap() - 35.0).abs() < 0.2);
    }

    #[test]
    fn mirrored_models_are_not_inside_out() {
        let mirrored = copy([[-1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]);
        let mut painted = part(PartKind::Model, [0.0, 0.0, 10.0]);
        painted.supports.set(0, crabslicer_mesh::Color::WANTED);
        painted.seams.set(1, crabslicer_mesh::Color::BLOCKED);
        let (found, unused) = added(&object(vec![painted]), &[mirrored]);
        let mesh = &found[0].model.mesh;

        let volume: f32 = (0..mesh.triangles.len())
            .map(|triangle| crate::place::corners(mesh, triangle))
            .map(|[a, b, c]| a.dot(b.cross(c)) / 6.0)
            .sum();

        assert!((volume - 8000.0).abs() < 1.0, "{volume}");
        assert!(found[0].paint.has(crabslicer_mesh::Color::WANTED) && unused.is_empty());
        assert!(found[0].seams.has(crabslicer_mesh::Color::BLOCKED));
        assert!(found[0].paint.mirrored() == found[0].seams.mirrored() && found[0].seams.mirrored().len() == 1);
    }

    #[test]
    fn shapes_for_seams_stay_in_order() {
        use crabslicer_project::SeamKind as Kind;

        let kinds = [Kind::Blocked, Kind::Left, Kind::Wanted];
        let shapes = kinds.map(|kind| part(PartKind::Seam(kind), [10.0, 0.0, 10.0]));
        let mut cut = part(PartKind::Negative, [15.0, 0.0, 10.0]);
        cut.seams.set(0, crabslicer_mesh::Color::WANTED);

        let object = object([part(PartKind::Model, [0.0, 0.0, 10.0]), cut].into_iter().chain(shapes).collect());
        let (found, _) = added(&object, &[copy(Transform::IDENTITY.0)]);
        let purposes: Vec<Purpose> = found[0].zones.iter().map(|zone| zone.purpose).collect();
        let seams = [SeamKind::Blocked, SeamKind::Left, SeamKind::Wanted].map(Purpose::Seam);

        assert_eq!(purposes, [&[Purpose::Cut][..], &seams].concat());

        // What is cut out is no part of the model here.
        assert!(found[0].seams.is_empty());
    }

    #[test]
    fn support_shapes_go_with_their_model() {
        let object =
            object(vec![part(PartKind::Model, [5.0, 0.0, 10.0]), part(PartKind::SupportBlocked, [15.0, 0.0, 10.0])]);
        let (found, _) = added(&object, &[copy([[0.0, -1.0, 0.0, 90.0], [1.0, 0.0, 0.0, 90.0], [0.0, 0.0, 1.0, 0.0]])]);
        let mut plate = Plate::default();
        plate.add_found(found, Some([100.0; 2]), [200.0; 2]);
        let zones: Vec<_> = plate.items()[0].zones().collect();

        assert_eq!((zones.len(), zones[0].1), (1, Purpose::Blocked));

        // Turned with the model, so behind it now instead of to its right.
        let (low, high) = zones[0]
            .2
            .mesh
            .vertices
            .iter()
            .fold((Vec3::MAX, Vec3::MIN), |(low, high), &vertex| (low.min(vertex.into()), high.max(vertex.into())));

        assert!(low.abs_diff_eq(Vec3::new(-10.0, 0.0, 0.0), 1e-3), "{low}");
        assert!(high.abs_diff_eq(Vec3::new(10.0, 20.0, 20.0), 1e-3), "{high}");
    }

    #[test]
    fn brim_ears_go_with_their_model() {
        let mut object = object(vec![part(PartKind::Model, [5.0, 0.0, 10.0])]);
        object.brim_ears =
            vec![BrimEar { at: [15.0, 10.0, 0.0], radius: 4.0 }, BrimEar { at: [0.0, 0.0, 0.0], radius: -1.0 }];

        let copies = [
            copy([[0.0, -1.0, 0.0, 90.0], [1.0, 0.0, 0.0, 90.0], [0.0, 0.0, 1.0, 0.0]]),
            // Mirrored.
            copy([[-1.0, 0.0, 0.0, 50.0], [0.0, 1.0, 0.0, 50.0], [0.0, 0.0, 1.0, 0.0]]),
        ];

        let (found, unused) = added(&object, &copies);
        let mut plate = Plate::default();
        plate.add_found(found, Some([100.0; 2]), [200.0; 2]);
        let ears: Vec<_> = plate.objects().iter().flat_map(|object| object.ears.clone()).collect();

        // A quarter turn and the mirror both bring it to the corner on the other side.
        let is_there = |ear: &crabslicer_gcode::Ear| {
            Vec2::from(ear.at).abs_diff_eq(Vec2::new(-10.0, 10.0), 1e-3) && ear.radius == 4.0
        };

        assert_eq!((ears.len(), unused.len()), (2, 1));
        assert!(ears.iter().all(is_there), "{ears:?}");
    }

    /// Parts that reach into each other are one body, and not a hole.
    #[test]
    fn overlapping_parts_are_one() {
        let sliced = |parts: Vec<Part>| {
            let copies = [copy([[1.0, 0.0, 0.0, 100.0], [0.0, 1.0, 0.0, 100.0], [0.0, 0.0, 1.0, 0.0]])];
            let (found, _) = added(&object(parts), &copies);
            let mut plate = Plate::default();
            plate.add_found(found, None, [200.0; 2]);

            slice(&plate.objects(), &example().plan.unwrap(), TIME, &|_| false).unwrap().lines.len()
        };

        let at = |x| part(PartKind::Model, [x, 0.0, 10.0]);

        assert_eq!(sliced(vec![at(0.0), at(0.0)]), sliced(vec![at(0.0)]));
    }

    #[test]
    fn opens_what_orcaslicer_wrote() {
        let opening = Opening::read("project", WRITTEN).unwrap();
        let settings = opening.settings.unwrap();
        let plan = Plan::from_settings(settings).unwrap();

        assert!(opening.has_places);
        assert_eq!(opening.plates.len(), 1);

        let models = &opening.plates[0].models;

        // The other copy is beside the bed.
        assert_eq!(models.iter().map(|found| found.placements.len()).sum::<usize>(), 1);
        assert!(opening.unused.contains("Models beside the plates"));
        assert!(models.iter().any(|found| !found.ears.is_empty()));
        assert!(!opening.unused.contains("Brim ears"));
        assert!(plan.gcode.temperatures.nozzle > 0);
    }

    #[test]
    fn opens_all_plates() {
        let opening = Opening::read("project", SEVERAL).unwrap();
        let bed = bed_of(&opening.settings.unwrap());
        let found: Vec<usize> = opening.plates.iter().map(|plate| plate.models.len()).collect();
        let named = opening.plates.iter().filter(|plate| !plate.name.is_empty()).count();
        let with_settings = opening.plates.iter().filter(|plate| !plate.settings.is_empty()).count();

        assert_eq!((found, named, with_settings), (vec![1, 1, 0], 2, 3));
        assert_eq!(opening.plates[0].settings["print_sequence"], "by object");
        assert!(opening.unused.contains(NOT_PRINTED) && !opening.unused.contains("Models beside the plates"));

        // Each is at the bed of the printer, and not where its own was in the file.
        for placement in opening.plates.iter().flat_map(|plate| &plate.models).flat_map(|found| &found.placements) {
            for axis in 0..2 {
                let at = f64::from(placement.at[axis]);

                assert!((bed.low[axis] - 150.0..bed.high[axis] + 150.0).contains(&at), "{at}");
            }
        }
    }

    #[test]
    fn objects_keep_their_own_settings() {
        let texts = |texts: &[(&str, &str)]| -> Vec<(String, String)> {
            texts.iter().map(|(key, text)| (key.to_string(), text.to_string())).collect()
        };

        // The skirt is the print's, and no brim is that wide.
        let of_object = texts(&[("wall_loops", "5"), ("skirt_loops", "3"), ("extruder", "1"), ("brim_width", "wide")]);

        let used = |of_parts: &[&[(&str, &str)]]| {
            let part = |own: &&[(&str, &str)]| Part { settings: texts(own), ..part(PartKind::Model, [0.0; 3]) };
            let object = Object { settings: of_object.clone(), ..object(of_parts.iter().map(part).collect()) };
            let mut unused = BTreeSet::new();
            let own = own_settings(&object, &mut unused);

            (
                own.object.into_iter().map(|(key, text)| format!("{key} {text}")).collect::<Vec<_>>().join(", "),
                unused.len(),
            )
        };

        // A part has no brim of its own.
        let more: &[_] = &[("wall_loops", "1"), ("brim_width", "9")];

        assert_eq!(used(&[&[]]), ("wall_loops 5".into(), 1));
        assert_eq!(used(&[more]), ("wall_loops 1".into(), 1));
        assert_eq!(used(&[more, more]), ("wall_loops 1".into(), 1));
        assert_eq!(used(&[more, &[]]), ("wall_loops 5".into(), 1));
    }

    #[test]
    fn modifiers_cuts_and_parts_keep_what_they_have() {
        let with = |kind, loops: &str| Part {
            settings: vec![("wall_loops".into(), loops.into()), ("brim_width".into(), "9".into())],
            ..part(kind, [0.0, 0.0, 10.0])
        };

        let plain = copy([[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]);
        let (model, other) = (with(PartKind::Model, "4"), part(PartKind::Model, [30.0, 0.0, 10.0]));
        let (cut, modifier) = (with(PartKind::Negative, "5"), with(PartKind::Modifier, "6"));
        let (found, unused) = added(&object(vec![model, other, cut, modifier]), &[plain]);
        let loops = |settings: &Changes| settings.iter().map(|(key, text)| format!("{key} {text}")).collect::<String>();
        let pieces: Vec<_> = found[0].pieces.iter().map(|piece| loops(&piece.settings)).collect();
        let zones: Vec<_> = found[0].zones.iter().map(|zone| (zone.purpose, loops(&zone.settings))).collect();

        assert!(unused.is_empty(), "{unused:?}");
        assert!(found[0].settings.is_empty());
        assert_eq!(pieces, ["wall_loops 4", ""]);
        assert_eq!(zones, [(Purpose::Cut, "wall_loops 5".into()), (Purpose::Modify, "wall_loops 6".into())]);

        // That goes over the model too here, which it does not in OrcaSlicer.
        let object = object(vec![with(PartKind::Modifier, "6"), with(PartKind::Model, "4")]);

        assert!(!has_usual_order(&object));
    }

    #[test]
    fn says_what_is_wrong() {
        assert!(Opening::read("a", b"hello").is_err());
        assert!(Opening::read("a", &WRITTEN[..WRITTEN.len() / 2]).is_err());
    }
}
