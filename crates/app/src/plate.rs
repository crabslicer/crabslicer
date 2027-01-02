// SPDX-License-Identifier: AGPL-3.0-only

//! The models on the bed: which there are, where they stand, and which are selected. Each step can be undone.

use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

use crabslicer_mesh::{Brush, Color, Paint, TriangleMesh, face_neighbors};
use crabslicer_view::glam::{Vec2, Vec3};

use crate::ear::{self, Ear};
use crate::job::{Model, Object, Piece, Shape};
use crate::place::{self, Placement};
use crate::project::{Found, FoundShape};
use crate::settings::Changes;
use crate::zone::{Form, Frame, Kept, Purpose, Topic, Zone};

/// Between models, and around them on the bed, in millimetres.
const GAP: f32 = 5.0;

/// Places closer than this are the same, in millimetres.
const PRECISION: f32 = 0.01;

const MOST_STEPS: usize = 100;

/// How wide, deep and high a new shape is, in millimetres.
const NEW_ZONE: f32 = 10.0;

/// What can be painted: where supports should be, and where not.
const PAINTS: [Color; 2] = [Color::WANTED, Color::BLOCKED];

#[derive(Clone)]
pub struct Item {
    pub id: u64,

    /// The same for all copies of a model from a file.
    file: u64,

    /// As in the file, on the middle of the bed.
    original: Model,

    /// As large and turned as it is wanted, but still on the middle of the bed.
    pub model: Model,

    /// The same only if `model` is.
    pub shape: u64,

    /// Around the model as seen from above, counter-clockwise.
    outline: Vec<Vec2>,
    pub placement: Placement,

    /// For each of [`Topic::ALL`].
    painted: [Painted; 2],

    /// The triangles beside each, which are the same for all copies and sizes.
    neighbors: Arc<OnceLock<Vec<[Option<usize>; 3]>>>,

    /// Its solid parts, if it has several.
    pieces: Arc<Vec<Piece>>,

    /// Shapes around it. Later ones go over those before them, except that the first one for seams counts most.
    zones: Arc<Vec<Kept>>,

    /// What each of `zones` is drawn and sliced from, as `model` is.
    solids: Vec<Solid>,

    /// Discs of brim that were put at it.
    ears: Arc<Vec<Ear>>,

    /// What it is printed with that is not as in the settings of the print.
    settings: Arc<Changes>,

    /// The number of each of `ears` that is on the bed, where that is, and what it is drawn from.
    discs: Vec<(u64, Vec2, Solid)>,
}

/// What is painted on a model, such as where it should have supports and where not.
#[derive(Clone, Default)]
struct Painted {
    paint: Arc<Paint>,

    /// The same only if `paint` is. Zero if nothing is painted.
    strokes: u64,

    /// Shapes of what is painted, for each of [`PAINTS`] that there is any of.
    marks: [Option<u64>; 2],
}

#[derive(Clone)]
pub struct Solid {
    /// The same only if `mesh` is.
    pub shape: u64,
    pub mesh: Arc<TriangleMesh>,
}

impl PartialEq for Item {
    /// The rest follows from these.
    fn eq(&self, other: &Self) -> bool {
        (self.id, self.placement, self.strokes()) == (other.id, other.placement, other.strokes())
            && (&self.zones, &self.ears, &self.settings) == (&other.zones, &other.ears, &other.settings)
            && self.pieces == other.pieces
    }
}

impl Item {
    pub fn at(&self) -> Vec2 {
        self.placement.at.into()
    }

    /// Whether anything says where it should have this, or where not.
    pub fn is_marked(&self, topic: Topic) -> bool {
        self.painted[topic as usize].strokes != 0 || self.zones.iter().any(|zone| zone.purpose().topic() == Some(topic))
    }

    fn strokes(&self) -> [u64; 2] {
        [0, 1].map(|topic| self.painted[topic].strokes)
    }

    /// How many of its parts have settings of their own.
    pub fn changed_pieces(&self) -> usize {
        self.pieces.iter().filter(|piece| !piece.settings.is_empty()).count()
    }

    /// The shapes around it: the number of each, what it is for, and what it is drawn from.
    pub fn zones(&self) -> impl Iterator<Item = (u64, Purpose, &Solid)> {
        self.zones.iter().zip(&self.solids).map(|(zone, solid)| (zone.id, zone.purpose(), solid))
    }

    /// Its own, which go over those of the print.
    pub fn settings(&self) -> &Changes {
        &self.settings
    }

    pub fn has_ears(&self) -> bool {
        !self.ears.is_empty()
    }

    /// The ears that are on the bed: the number of each, and what it is drawn from.
    pub fn ears(&self) -> impl Iterator<Item = (u64, &Solid)> {
        self.discs.iter().map(|(id, _, solid)| (*id, solid))
    }

    /// From the model in its file to where it is on the bed.
    fn frame(&self) -> Frame {
        Frame::new(&self.placement, &self.original.mesh, &self.model.mesh)
    }

    /// The shapes of what is painted, each with the color of [`PAINTS`].
    pub fn marks(&self) -> impl Iterator<Item = (u64, Topic, Color)> {
        self.painted.iter().zip(Topic::ALL).flat_map(|(painted, topic)| {
            let marks = painted.marks.into_iter().zip(PAINTS);

            marks.filter_map(move |(shape, color)| Some((shape?, topic, color)))
        })
    }

    /// The corners of all triangles of a mark, which is just above the model so that it can be seen.
    pub fn mark_corners(&self, topic: Topic, color: Color) -> Vec<[f32; 3]> {
        /// In millimetres. What is painted for seams is above what is painted for supports.
        const ABOVE: [f32; 2] = [0.03, 0.05];

        let lifted =
            self.painted[topic as usize].paint.pieces(&self.model.mesh, color).into_iter().flat_map(|corners| {
                let [a, b, c] = corners.map(Vec3::from);
                let up = (b - a).cross(c - a).normalize_or_zero() * ABOVE[topic as usize];

                [a, b, c].map(|corner| (corner + up).to_array())
            });

        lifted.collect()
    }

    fn area(&self) -> Area {
        Area::around(self.at(), self.size())
    }

    fn size(&self) -> Vec2 {
        Vec3::from(self.model.size).truncate()
    }

    /// Whether the model may stand in the other's way. What is inside a dent counts too.
    fn overlaps(&self, other: &Self) -> bool {
        self.area().is_near(&other.area(), 0.0) && !has_line_between(self, other) && !has_line_between(other, self)
    }

    /// Whether a ray may meet the model.
    fn is_in_way(&self, origin: Vec3, direction: Vec3) -> bool {
        let half = self.size() / 2.0;
        let low = (self.at() - half).extend(self.model.lift);
        let high = (self.at() + half).extend(self.model.top());
        let (one, other) = ((low - origin) / direction, (high - origin) / direction);

        one.min(other).max_element() <= one.max(other).min_element() + PRECISION
    }
}

/// Whether a side of the first model's outline has all of the second on its other side.
fn has_line_between(first: &Item, second: &Item) -> bool {
    let apart = second.at() - first.at();

    (0..first.outline.len()).any(|index| {
        let from = first.outline[index];
        let side = first.outline[(index + 1) % first.outline.len()] - from;
        let length = side.length();

        second.outline.iter().all(|&point| side.perp_dot(point + apart - from) <= PRECISION * length)
    })
}

/// A rectangle on the bed.
#[derive(Clone, Copy)]
struct Area {
    low: Vec2,
    high: Vec2,
}

impl Area {
    fn around(middle: Vec2, size: Vec2) -> Self {
        Self { low: middle - size / 2.0, high: middle + size / 2.0 }
    }

    fn is_near(&self, other: &Self, gap: f32) -> bool {
        let gap = gap - PRECISION;
        self.low.cmplt(other.high + gap).all() && other.low.cmplt(self.high + gap).all()
    }

    fn is_on(&self, bed: Vec2) -> bool {
        let most = bed / 2.0 + PRECISION;
        self.low.cmpge(-most).all() && self.high.cmple(most).all()
    }

    fn with(self, other: Self) -> Self {
        Self { low: self.low.min(other.low), high: self.high.max(other.high) }
    }
}

/// Where models are put first.
#[derive(Clone, Copy)]
enum Start {
    Middle,

    /// The front left. More fits, as the middle stays free.
    Corner,
}

/// What a ray meets first.
pub struct Hit {
    pub id: u64,
    pub triangle: usize,

    /// On the bed.
    pub place: Vec3,
}

/// The file of a model, what is painted on it, where it stands, the shapes and the ears around it, its settings, and its
/// parts.
pub type Placed = (u64, [u64; 2], Placement, Arc<Vec<Kept>>, Arc<Vec<Ear>>, Arc<Changes>, Arc<Vec<Piece>>);

#[derive(Default)]
pub struct Plate {
    items: Vec<Item>,
    selected: BTreeSet<u64>,

    /// The model of the shape that is selected, and the shape.
    zone: Option<[u64; 2]>,

    /// The same for the ear that is selected.
    ear: Option<[u64; 2]>,

    /// Given to items, files, shapes and ears.
    last_number: u64,

    /// The models before each step that can be undone, and after each that was.
    past: Vec<Vec<Item>>,
    future: Vec<Vec<Item>>,

    /// The models after the last step.
    settled: Vec<Item>,
}

impl Plate {
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn is_selected(&self, id: u64) -> bool {
        self.selected.contains(&id)
    }

    pub fn selected(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|item| self.is_selected(item.id))
    }

    /// The one that is selected, if it is only one.
    pub fn only_selected(&self) -> Option<&Item> {
        let mut selected = self.selected();
        selected.next().filter(|_| selected.next().is_none())
    }

    /// Selects one model, or none. With `is_more` the others stay as they are, and this one changes.
    pub fn select(&mut self, id: Option<u64>, is_more: bool) {
        if !is_more {
            self.selected = id.into_iter().collect();
        } else if let Some(id) = id
            && !self.selected.remove(&id)
        {
            self.selected.insert(id);
        }

        self.tidy_selection();
    }

    pub fn select_all(&mut self) {
        self.selected = self.items.iter().map(|item| item.id).collect();
    }

    /// Without those that are gone. A model on its own is always selected.
    fn tidy_selection(&mut self) {
        let items = &self.items;
        self.selected.retain(|id| items.iter().any(|item| item.id == *id));

        if let [item] = &items[..] {
            self.selected = [item.id].into();
        }
    }

    fn next_number(&mut self) -> u64 {
        self.last_number += 1;
        self.last_number
    }

    /// Adds a model where there is room on a bed of this size, and selects it. Gives its number.
    pub fn add(&mut self, model: Model, bed: [f32; 2]) -> u64 {
        let item = self.item(model);
        let id = item.id;
        self.insert(vec![item], bed);

        id
    }

    /// Adds what is in a 3MF file, and selects it. With `middle`, which is that of the bed it was arranged on, all stay
    /// where they are in the file if that is on a bed of this size. Gives whether they did.
    pub fn add_found(&mut self, found: Vec<Found>, middle: Option<[f32; 2]>, bed: [f32; 2]) -> bool {
        let mut new = Vec::new();

        for Found { model, pieces, paint, seams, zones, ears, settings, placements } in found {
            let mut first = self.item(model);

            first.painted = [paint, seams].map(|paint| Painted {
                strokes: if paint.is_empty() { 0 } else { self.next_number() },
                paint: paint.into(),
                marks: [None; 2],
            });

            first.settings = settings.into();
            first.pieces = pieces.into();

            let zones = zones
                .into_iter()
                .map(|FoundShape { purpose, mesh, settings }| Kept::free(self.next_number(), purpose, &mesh, settings));

            first.zones = zones.collect::<Vec<_>>().into();

            let ears = ears.iter().map(|&(place, radius)| Ear::in_file(self.next_number(), place, radius));
            first.ears = ears.collect::<Vec<_>>().into();

            for placement in placements {
                let [x, y] = middle.unwrap_or_default();
                let at = [placement.at[0] - x, placement.at[1] - y];
                let mut item =
                    Item { id: self.next_number(), placement: Placement { at, ..placement }, ..first.clone() };

                // Copies that are as large and turned the same way share what is drawn.
                let is_same =
                    |other: &&Item| other.file == item.file && Placement { at, ..other.placement } == item.placement;

                if let Some(other) = new.iter().rev().find(is_same) {
                    item = Item { id: item.id, placement: item.placement, ..other.clone() };
                } else {
                    item.model = item.original.placed(&placement);
                    item.outline = outline(&item.model.mesh);
                    item.shape = self.next_number();
                    self.renew_marks_of(&mut item);
                    self.renew_zones_of(&mut item);
                    self.renew_ears_of(&mut item);
                }

                new.push(item);
            }
        }

        let stays = middle.is_some() && new.iter().all(|item| item.area().is_on(bed.into()));

        if stays {
            self.selected = new.iter().map(|item| item.id).collect();
            self.items.append(&mut new);
            self.tidy_selection();
        } else {
            self.insert(new, bed);
        }

        stays
    }

    /// As it is in its file, in the middle of the bed.
    fn item(&mut self, model: Model) -> Item {
        let [id, file, shape] = [(); 3].map(|()| self.next_number());
        let (original, outline) = (model.clone(), outline(&model.mesh));

        Item {
            id,
            file,
            original,
            model,
            shape,
            outline,
            placement: Placement::default(),
            painted: Default::default(),
            neighbors: Arc::default(),
            pieces: Arc::default(),
            zones: Arc::default(),
            solids: Vec::new(),
            ears: Arc::default(),
            settings: Arc::default(),
            discs: Vec::new(),
        }
    }

    /// Makes so many copies of each model that is selected, and selects them.
    pub fn copy_selected(&mut self, count: usize, bed: [f32; 2]) {
        let originals: Vec<Item> = self.selected().cloned().collect();
        let copies = (0..count).flat_map(|_| &originals);
        let copies = copies.map(|item| Item { id: self.next_number(), ..item.clone() }).collect();
        self.insert(copies, bed);
    }

    /// The others stay where they are if there is room beside them.
    fn insert(&mut self, mut new: Vec<Item>, bed: [f32; 2]) {
        if new.is_empty() {
            return;
        }

        let bed = Vec2::from(bed);
        let before = self.items.len();
        self.selected = new.iter().map(|item| item.id).collect();
        self.items.append(&mut new);

        let mut taken: Vec<Area> = self.items[..before].iter().map(Item::area).collect();
        let mut places = Vec::new();

        for item in &self.items[before..] {
            let place = free_place(&taken, item.size(), bed, Start::Middle);
            places.push(place);
            taken.push(Area::around(place, item.size()));
        }

        // If not, all are arranged, but only when that helps.
        if !taken[before..].iter().all(|area| area.is_on(bed))
            && let (arranged, true) = arranged(&self.items, bed)
        {
            self.put(0, &arranged);
        } else {
            self.put(before, &places);
        }
    }

    fn put(&mut self, first: usize, places: &[Vec2]) {
        for (item, place) in self.items[first..].iter_mut().zip(places) {
            item.placement.at = place.to_array();
        }
    }

    /// Spreads all models over the bed. Gives whether all fit; the others are beside it.
    pub fn arrange(&mut self, bed: [f32; 2]) -> bool {
        let (places, all_fit) = arranged(&self.items, bed.into());
        self.put(0, &places);

        all_fit
    }

    pub fn delete_selected(&mut self) {
        let selected = std::mem::take(&mut self.selected);
        self.items.retain(|item| !selected.contains(&item.id));
        self.tidy_selection();
    }

    pub fn delete(&mut self, id: u64) {
        self.items.retain(|item| item.id != id);
        self.tidy_selection();
    }

    pub fn place(&mut self, id: u64, placement: Placement) {
        let shape = self.last_number + 1;
        let Some(item) = self.items.iter_mut().find(|item| item.id == id) else { return };
        let before = std::mem::replace(&mut item.placement, placement);

        if (Placement { at: placement.at, ..before }) != placement {
            item.model = item.original.placed(&placement);
            item.outline = outline(&item.model.mesh);
            item.shape = shape;
            self.last_number = shape;
            self.renew_marks(id);
            self.renew_zones(id);
            self.renew_ears(id);
        }
    }

    /// Paints around a place on a model, which is in this triangle. `radius` is in millimetres.
    pub fn paint(&mut self, hit: &Hit, radius: f32, topic: Topic, color: Color) {
        let strokes = self.last_number + 1;
        let Some(item) = self.items.iter_mut().find(|item| item.id == hit.id) else { return };
        let mesh = &item.model.mesh;
        let neighbors = item.neighbors.get_or_init(|| face_neighbors(mesh));
        let brush = Brush { middle: (hit.place - item.at().extend(0.0)).to_array(), radius };
        let painted = &mut item.painted[topic as usize];

        if Arc::make_mut(&mut painted.paint).brush(mesh, neighbors, hit.triangle, &brush, color) {
            painted.strokes = if painted.paint.is_empty() { 0 } else { strokes };
            self.last_number = strokes;
            self.renew_marks(hit.id);
        }
    }

    /// Takes all that is said of this off the models that are selected: what is painted, and shapes.
    pub fn clear_marks(&mut self, topic: Topic) {
        let selected = &self.selected;

        for item in self.items.iter_mut().filter(|item| selected.contains(&item.id)) {
            item.painted[topic as usize] = Painted::default();
        }

        self.clear_zones(Some(topic));
    }

    /// Takes shapes of a topic away from the models that are selected, or those that cut and modify.
    pub fn clear_zones(&mut self, topic: Option<Topic>) {
        for id in self.selected.clone() {
            if let Some(item) = self.items.iter_mut().find(|item| item.id == id) {
                Arc::make_mut(&mut item.zones).retain(|kept| kept.purpose().topic() != topic);
                self.renew_zones(id);
            }
        }
    }

    /// Puts a new shape around a place on a model, and selects both.
    pub fn add_zone(&mut self, hit: &Hit, form: Form, purpose: Purpose) {
        let id = self.next_number();
        let Some(item) = self.items.iter_mut().find(|item| item.id == hit.id) else { return };
        let zone = Zone { form, purpose, middle: hit.place, size: [NEW_ZONE; 3], turn: 0.0 };
        let kept = Kept::new(id, zone, &item.frame());

        // As OrcaSlicer sorts them: a modifier changes what is left of the model.
        let is_after = |other: &Kept| match purpose {
            Purpose::Cut => other.purpose() == Purpose::Modify,
            // So that the last one that is added counts.
            Purpose::Seam(_) => other.purpose().topic() == Some(Topic::Seams),
            _ => false,
        };

        let place = item.zones.iter().position(is_after).unwrap_or(item.zones.len());

        Arc::make_mut(&mut item.zones).insert(place, kept);
        self.renew_zones(hit.id);
        self.select_zone(Some([hit.id, id]));
    }

    /// The model and the shape are given by their numbers.
    pub fn select_zone(&mut self, zone: Option<[u64; 2]>) {
        self.zone = zone;

        if let Some([item, _]) = zone {
            self.select(Some(item), false);
        }
    }

    /// The shape that is selected, and its model, by their numbers.
    pub fn selected_zone(&self) -> Option<[u64; 2]> {
        let [id, zone] = self.zone?;

        // It may be gone since, or another model selected.
        let item = self.only_selected().filter(|item| item.id == id)?;

        item.zones.iter().any(|kept| kept.id == zone).then_some([id, zone])
    }

    /// The shape that is selected, as it is on the bed.
    pub fn zone(&self) -> Option<Zone> {
        let [_, zone] = self.selected_zone()?;
        let item = self.only_selected()?;
        let kept = item.zones.iter().find(|kept| kept.id == zone)?;

        Some(kept.on_bed(&item.frame()))
    }

    /// Changes the shape that is selected.
    pub fn set_zone(&mut self, zone: Zone) {
        let Some([id, number]) = self.selected_zone() else { return };
        let Some(item) = self.items.iter_mut().find(|item| item.id == id) else { return };
        let frame = item.frame();

        if let Some(kept) = Arc::make_mut(&mut item.zones).iter_mut().find(|kept| kept.id == number) {
            kept.set(zone, &frame);
        }

        self.renew_zones(id);
    }

    /// What is printed otherwise inside the shape that is selected, if that is what it is for.
    pub fn zone_settings(&self) -> Option<&Changes> {
        let [_, zone] = self.selected_zone()?;
        let kept = self.only_selected()?.zones.iter().find(|kept| kept.id == zone)?;

        (kept.purpose() == Purpose::Modify).then_some(&kept.settings)
    }

    pub fn set_zone_settings(&mut self, settings: Changes) {
        let Some([id, number]) = self.selected_zone() else { return };
        let Some(item) = self.items.iter_mut().find(|item| item.id == id) else { return };

        if let Some(kept) = Arc::make_mut(&mut item.zones).iter_mut().find(|kept| kept.id == number) {
            kept.settings = settings.into();
        }
    }

    pub fn delete_zone(&mut self, [id, number]: [u64; 2]) {
        if let Some(item) = self.items.iter_mut().find(|item| item.id == id) {
            Arc::make_mut(&mut item.zones).retain(|kept| kept.id != number);
            self.renew_zones(id);
        }
    }

    /// The shape of this topic that a ray meets first, and where, if no model is before it.
    pub fn pick_zone(&self, topic: Topic, origin: Vec3, direction: Vec3) -> Option<([u64; 2], Vec3)> {
        let zone = self.pick_solid(origin, direction, |item| {
            let zones = item.zones().filter(|(_, purpose, _)| purpose.topic() == Some(topic));

            zones.map(|(zone, _, solid)| (zone, solid)).collect()
        });

        zone.filter(|(_, place)| !self.is_behind(*place, origin, direction))
    }

    /// The shape that cuts or modifies, also inside a model.
    pub fn pick_part(&self, origin: Vec3, direction: Vec3) -> Option<([u64; 2], Vec3)> {
        self.pick_solid(origin, direction, |item| {
            let zones = item.zones().filter(|(_, purpose, _)| purpose.topic().is_none());

            zones.map(|(zone, _, solid)| (zone, solid)).collect()
        })
    }

    /// Whether a ray meets a model before this place.
    fn is_behind(&self, place: Vec3, origin: Vec3, direction: Vec3) -> bool {
        self.pick(origin, direction).is_some_and(|hit| hit.place.distance(origin) < place.distance(origin))
    }

    /// What a ray meets first of anything that goes with a model and has a number.
    fn pick_solid(
        &self,
        origin: Vec3,
        direction: Vec3,
        solids: impl Fn(&Item) -> Vec<(u64, &Solid)>,
    ) -> Option<([u64; 2], Vec3)> {
        let hits = self.items.iter().flat_map(|item| {
            let at = item.at().extend(0.0);

            solids(item).into_iter().filter_map(move |(number, solid)| {
                let (_, place) = place::pick(&solid.mesh, origin - at, direction)?;

                Some(([item.id, number], place + at))
            })
        });

        hits.min_by(|(_, one), (_, other)| one.distance(origin).total_cmp(&other.distance(origin)))
    }

    /// Puts an ear under a place on a model, and selects it. `radius` is in millimetres.
    pub fn add_ear(&mut self, hit: &Hit, radius: f32) {
        let id = self.next_number();
        let Some(item) = self.items.iter_mut().find(|item| item.id == hit.id) else { return };
        let ear = Ear::new(id, hit.place.truncate(), radius.clamp(ear::LEAST, ear::MOST), &item.frame());

        Arc::make_mut(&mut item.ears).push(ear);
        self.renew_ears(hit.id);
        self.select_ear(Some([hit.id, id]));
    }

    /// The model and the ear are given by their numbers.
    pub fn select_ear(&mut self, ear: Option<[u64; 2]>) {
        self.ear = ear;

        if let Some([item, _]) = ear {
            self.select(Some(item), false);
        }
    }

    /// The ear that is selected, and its model, by their numbers.
    pub fn selected_ear(&self) -> Option<[u64; 2]> {
        let [id, ear] = self.ear?;

        // It may be gone since, or another model selected.
        let item = self.only_selected().filter(|item| item.id == id)?;

        item.ears.iter().any(|own| own.id == ear).then_some([id, ear])
    }

    /// Of the ear that is selected, in millimetres.
    pub fn ear_radius(&self) -> Option<f32> {
        let [_, ear] = self.selected_ear()?;

        self.only_selected()?.ears.iter().find(|own| own.id == ear).map(|own| own.radius)
    }

    /// Where the middle of the ear that is selected is on the bed.
    pub fn ear_place(&self) -> Option<Vec2> {
        let [_, ear] = self.selected_ear()?;
        let item = self.only_selected()?;

        item.discs.iter().find(|(number, ..)| *number == ear).map(|(_, at, _)| *at + item.at())
    }

    pub fn set_ear_radius(&mut self, radius: f32) {
        self.change_ear(|ear, _| ear.radius = radius.clamp(ear::LEAST, ear::MOST));
    }

    /// Puts the ear that is selected somewhere else on the bed.
    pub fn move_ear(&mut self, at: Vec2) {
        self.change_ear(|ear, frame| ear.move_to(at, frame));
    }

    fn change_ear(&mut self, change: impl FnOnce(&mut Ear, &Frame)) {
        let Some([id, number]) = self.selected_ear() else { return };
        let Some(item) = self.items.iter_mut().find(|item| item.id == id) else { return };
        let frame = item.frame();

        if let Some(ear) = Arc::make_mut(&mut item.ears).iter_mut().find(|ear| ear.id == number) {
            change(ear, &frame);
        }

        self.renew_ears(id);
    }

    pub fn delete_ear(&mut self, [id, number]: [u64; 2]) {
        if let Some(item) = self.items.iter_mut().find(|item| item.id == id) {
            Arc::make_mut(&mut item.ears).retain(|ear| ear.id != number);
            self.renew_ears(id);
        }
    }

    /// Changes settings of their own for all models that are selected.
    pub fn change_settings(&mut self, change: impl Fn(&mut Changes)) {
        let selected = &self.selected;

        for item in self.items.iter_mut().filter(|item| selected.contains(&item.id)) {
            change(Arc::make_mut(&mut item.settings));
        }
    }

    /// All parts of the models that are selected get the settings of their object.
    pub fn clear_pieces(&mut self) {
        let selected = &self.selected;

        for item in self.items.iter_mut().filter(|item| selected.contains(&item.id)) {
            Arc::make_mut(&mut item.pieces).iter_mut().for_each(|piece| piece.settings.clear());
        }
    }

    /// Takes all ears away from the models that are selected.
    pub fn clear_ears(&mut self) {
        let selected = &self.selected;

        for item in self.items.iter_mut().filter(|item| selected.contains(&item.id)) {
            item.ears = Arc::default();
            item.discs.clear();
        }
    }

    /// The ear that a ray meets first, and where, if no model is before it.
    pub fn pick_ear(&self, origin: Vec3, direction: Vec3) -> Option<([u64; 2], Vec3)> {
        let ear = self.pick_solid(origin, direction, |item| item.ears().collect());

        ear.filter(|(_, place)| !self.is_behind(*place, origin, direction))
    }

    fn renew_ears(&mut self, id: u64) {
        self.renew(id, Self::renew_ears_of);
    }

    fn renew_ears_of(&mut self, item: &mut Item) {
        // From the middle of the bed, as the model itself.
        let placement = Placement { at: [0.0; 2], ..item.placement };
        let frame = Frame::new(&placement, &item.original.mesh, &item.model.mesh);

        let disc = |ear: &Ear| {
            let at = ear.on_bed(&frame)?;

            Some((ear.id, at, Solid { shape: self.next_number(), mesh: ear::disc(at, ear.radius).into() }))
        };

        item.discs = item.ears.iter().filter_map(disc).collect();
    }

    /// The shapes around a model are not where they were.
    fn renew_zones(&mut self, id: u64) {
        self.renew(id, Self::renew_zones_of);
    }

    fn renew_zones_of(&mut self, item: &mut Item) {
        // From the middle of the bed, as the model itself.
        let placement = Placement { at: [0.0; 2], ..item.placement };
        let frame = Frame::new(&placement, &item.original.mesh, &item.model.mesh);
        let solid = |kept: &Kept| Solid { shape: self.next_number(), mesh: kept.mesh(&frame).into() };

        item.solids = item.zones.iter().map(solid).collect();
    }

    /// The shapes of what is painted are not what they were.
    fn renew_marks(&mut self, id: u64) {
        self.renew(id, Self::renew_marks_of);
    }

    fn renew_marks_of(&mut self, item: &mut Item) {
        for painted in &mut item.painted {
            painted.marks = PAINTS.map(|color| painted.paint.has(color).then(|| self.next_number()));
        }
    }

    fn renew(&mut self, id: u64, change: fn(&mut Self, &mut Item)) {
        let Some(index) = self.items.iter().position(|item| item.id == id) else { return };
        let mut item = self.items[index].clone();
        change(self, &mut item);
        self.items[index] = item;
    }

    /// Ends a step, if anything has changed since the last one.
    pub fn settle(&mut self) {
        if self.items != self.settled {
            self.past.push(std::mem::replace(&mut self.settled, self.items.clone()));
            self.future.clear();

            if self.past.len() > MOST_STEPS {
                self.past.remove(0);
            }
        }
    }

    /// What there is now cannot be undone.
    pub fn forget_steps(&mut self) {
        self.past.clear();
        self.future.clear();
        self.settled = self.items.clone();
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty() || self.items != self.settled
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty() && self.items == self.settled
    }

    pub fn undo(&mut self) {
        self.settle();

        if let Some(items) = self.past.pop() {
            let after = self.go_to(items);
            self.future.push(after);
        }
    }

    pub fn redo(&mut self) {
        self.settle();

        if let Some(items) = self.future.pop() {
            let before = self.go_to(items);
            self.past.push(before);
        }
    }

    /// Selects what is different. Gives what there was.
    fn go_to(&mut self, items: Vec<Item>) -> Vec<Item> {
        self.selected = items.iter().filter(|item| !self.items.contains(item)).map(|item| item.id).collect();
        self.items = items.clone();
        self.tidy_selection();

        std::mem::replace(&mut self.settled, items)
    }

    /// What a ray meets first.
    pub fn pick(&self, origin: Vec3, direction: Vec3) -> Option<Hit> {
        let hits = self.items.iter().filter(|item| item.is_in_way(origin, direction)).filter_map(|item| {
            let at = item.at().extend(0.0);
            let (triangle, place) = place::pick(&item.model.mesh, origin - at, direction)?;

            Some(Hit { id: item.id, triangle, place: place + at })
        });

        // The bed hides what is below it.
        let hits = hits.filter(|hit| hit.place.z >= -PRECISION || origin.z <= 0.0);

        hits.min_by(|one, other| one.place.distance(origin).total_cmp(&other.place.distance(origin)))
    }

    /// For each model, whether some of it is beside the bed.
    pub fn outside(&self, bed: [f32; 2]) -> Vec<bool> {
        self.items.iter().map(|item| !item.area().is_on(bed.into())).collect()
    }

    /// For each model, whether it may stand in another one's way.
    pub fn overlapping(&self) -> Vec<bool> {
        let mut found = vec![false; self.items.len()];

        for (index, item) in self.items.iter().enumerate() {
            for (other, _) in self.items[..index].iter().enumerate().filter(|(_, other)| item.overlaps(other)) {
                (found[index], found[other]) = (true, true);
            }
        }

        found
    }

    /// The middle and the size of what all models take up together.
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let area = self.items.iter().map(Item::area).reduce(Area::with)?;
        let high = self.items.iter().map(|item| item.model.top()).fold(0.0, f32::max);
        let low = self.items.iter().map(|item| item.model.lift).fold(0.0, f32::min);

        Some((((area.low + area.high) / 2.0).extend((low + high) / 2.0), (area.high - area.low).extend(high - low)))
    }

    /// The same for the same models in the same places.
    pub fn contents(&self) -> Vec<Placed> {
        let placed = |item: &Item| {
            let (zones, ears, settings) = (item.zones.clone(), item.ears.clone(), item.settings.clone());

            (item.file, item.strokes(), item.placement, zones, ears, settings, item.pieces.clone())
        };

        self.items.iter().map(placed).collect()
    }

    /// What is to be printed. Copies with the same size, rotation, paint, shapes, ears and settings are one
    /// object.
    pub fn objects(&self) -> Vec<Object> {
        let mut objects: Vec<(&Item, Object)> = Vec::new();

        for item in &self.items {
            let at = item.placement.at;

            let is_same = |other: &Item| {
                (other.file, other.strokes(), &other.zones, &other.ears, &other.settings, &other.pieces)
                    == (item.file, item.strokes(), &item.zones, &item.ears, &item.settings, &item.pieces)
                    && Placement { at, ..other.placement } == item.placement
            };

            match objects.iter_mut().find(|(other, _)| is_same(other)) {
                Some((_, object)) => object.places.push(at),
                None => {
                    let zones = item.zones.iter().zip(&item.solids).map(|(zone, solid)| Shape {
                        purpose: zone.purpose(),
                        mesh: solid.mesh.clone(),
                        settings: zone.settings.clone(),
                    });

                    let (model, pieces) = (item.model.clone(), item.pieces.clone());
                    let [paint, seams] = [0, 1].map(|topic: usize| item.painted[topic].paint.clone());

                    let on_bed = item.discs.iter().filter_map(|(number, at, _)| {
                        let ear = item.ears.iter().find(|ear| ear.id == *number)?;

                        Some(crabslicer_gcode::Ear { at: at.to_array(), radius: ear.radius })
                    });

                    let (zones, ears, settings) = (zones.collect(), on_bed.collect(), item.settings.clone());

                    objects
                        .push((item, Object { model, pieces, paint, seams, zones, ears, settings, places: vec![at] }));
                }
            }
        }

        objects.into_iter().map(|(_, object)| object).collect()
    }
}

/// The smallest shape without dents around a mesh, as seen from above.
fn outline(mesh: &TriangleMesh) -> Vec<Vec2> {
    let corners = mesh.triangles.iter().flatten().map(|&corner| Vec3::from(mesh.vertices[corner as usize]).truncate());
    let mut points: Vec<Vec2> = corners.collect();
    points.sort_by(|one, other| one.x.total_cmp(&other.x).then(one.y.total_cmp(&other.y)));
    points.dedup();

    let half = |points: &mut dyn Iterator<Item = &Vec2>| {
        let mut line: Vec<Vec2> = Vec::new();

        for &point in points {
            while let [.., before, last] = line[..]
                && (last - before).perp_dot(point - last) <= 0.0
            {
                line.pop();
            }

            line.push(point);
        }

        // The other half starts with it.
        line.pop();

        line
    };

    let mut outline = half(&mut points.iter());
    outline.extend(half(&mut points.iter().rev()));

    outline
}

/// Places for all items, and whether all are on the bed.
fn arranged(items: &[Item], bed: Vec2) -> (Vec<Vec2>, bool) {
    let mut order: Vec<usize> = (0..items.len()).collect();
    // The largest first. Those of the same size stay in order.
    order.sort_by(|&one, &other| items[other].size().element_product().total_cmp(&items[one].size().element_product()));

    let tries = [Start::Middle, Start::Corner].map(|from| {
        let mut taken: Vec<Area> = Vec::new();
        let mut places = vec![Vec2::ZERO; items.len()];

        for &index in &order {
            let size = items[index].size();
            places[index] = free_place(&taken, size, bed, from);
            taken.push(Area::around(places[index], size));
        }

        let outside = taken.iter().filter(|area| !area.is_on(bed)).count();

        // Together they stand in the middle.
        if outside == 0
            && let Some(all) = taken.into_iter().reduce(Area::with)
        {
            let middle = (all.low + all.high) / 2.0;
            places.iter_mut().for_each(|place| *place -= middle);
        }

        (places, outside)
    });

    let [middle, corner] = tries;
    let (places, outside) = if corner.1 < middle.1 { corner } else { middle };

    (places, outside == 0)
}

/// The best place for a model of this size, beside what is taken. It is on the bed if there is room, and with some room
/// left for a skirt if possible.
fn free_place(taken: &[Area], size: Vec2, bed: Vec2, from: Start) -> Vec2 {
    // In the middle, at the edges of the bed, and beside or in line with each other model.
    let along = |axis: usize| {
        let (half, edge) = (size[axis] / 2.0, bed[axis] / 2.0);
        let mut places = vec![0.0, GAP + half - edge, half - edge, edge - half - GAP, edge - half];

        for area in taken {
            let (low, high) = (area.low[axis], area.high[axis]);
            places.extend([low - GAP - half, low + half, (low + high) / 2.0, high - half, high + GAP + half]);
        }

        places.sort_by(f32::total_cmp);
        places.dedup_by(|one, other| (*one - *other).abs() < PRECISION);

        places
    };

    let (across, deep) = (along(0), along(1));

    for (bed, from) in [(bed - 2.0 * GAP, from), (bed, from), (Vec2::INFINITY, Start::Middle)] {
        let mut best: Option<(f32, Vec2)> = None;

        for place in across.iter().flat_map(|&x| deep.iter().map(move |&y| Vec2::new(x, y))) {
            let score = match from {
                Start::Middle => place.length(),
                // Row by row.
                Start::Corner => (place.y - size.y / 2.0) * 1000.0 + place.x,
            };

            // The cheapest question first.
            if best.is_none_or(|best| score < best.0) {
                let area = Area::around(place, size);

                if area.is_on(bed) && !taken.iter().any(|other| area.is_near(other, GAP)) {
                    best = Some((score, place));
                }
            }
        }

        if let Some((_, place)) = best {
            return place;
        }
    }

    // There is always room beyond the last one.
    Vec2::ZERO
}

#[cfg(test)]
mod tests {
    use crabslicer_gcode::SeamKind;

    use super::*;

    const BED: [f32; 2] = [220.0, 200.0];

    fn cube() -> Model {
        Model::read("Cube.obj", include_bytes!("../../../tests/data/20mm_cube.obj")).unwrap()
    }

    /// Of this width and depth, and 20 mm high.
    fn block(x: f32, y: f32) -> Model {
        let cube = cube();
        let vertices = cube.mesh.vertices.iter().map(|vertex| [vertex[0] * x / 20.0, vertex[1] * y / 20.0, vertex[2]]);
        let mesh = TriangleMesh::new(vertices.collect(), cube.mesh.triangles.clone());

        Model { name: "Block".into(), mesh: mesh.into(), size: [x, y, 20.0], lift: 0.0 }
    }

    fn places(plate: &Plate) -> Vec<[f32; 2]> {
        plate.items().iter().map(|item| item.placement.at).collect()
    }

    fn is_fine(plate: &Plate) -> bool {
        !plate.outside(BED).contains(&true) && !plate.overlapping().contains(&true)
    }

    fn move_to(plate: &mut Plate, index: usize, at: [f32; 2]) {
        let item = &plate.items()[index];
        plate.place(item.id, Placement { at, ..item.placement });
    }

    #[test]
    fn a_new_model_stands_beside_the_others() {
        let mut plate = Plate::default();
        plate.add(cube(), BED);

        assert_eq!(places(&plate), [[0.0; 2]]);

        move_to(&mut plate, 0, [3.0, 4.0]);
        plate.add(cube(), BED);

        // The first one stays where it was put.
        assert_eq!(places(&plate)[0], [3.0, 4.0]);
        assert!(is_fine(&plate));
        assert_eq!(plate.only_selected().unwrap().id, plate.items()[1].id);
    }

    #[test]
    fn models_can_be_sunk_into_the_bed_or_hang_above_it() {
        let bed = [200.0; 2];
        let mut plate = Plate::default();
        let id = plate.add(cube(), bed);
        let low = |plate: &Plate| plate.items()[0].model.mesh.vertices.iter().map(|at| at[2]).fold(f32::MAX, f32::min);
        let place = |plate: &Plate| plate.items()[0].placement;

        plate.place(id, place(&plate).lifted(20.0, -5.0));

        assert_eq!((low(&plate), plate.items()[0].model.top(), plate.objects()[0].model.lift), (-5.0, 15.0, -5.0));

        // The bed is in the way of what is below it.
        let beside = Vec3::new(50.0, 0.0, 1.0);

        assert!(plate.pick(beside, Vec3::new(-40.0, 0.0, 2.0)).is_some());
        assert!(plate.pick(beside, Vec3::new(-40.0, 0.0, -3.0)).is_none());

        // A quarter of it stays below, and its middle stays where it is when it is turned.
        plate.place(id, place(&plate).scaled(200.0));

        assert_eq!(low(&plate), -10.0);

        plate.place(id, place(&plate).turned(0, 90.0));

        assert!((low(&plate) + 10.0).abs() < 1e-3);

        plate.place(id, place(&plate).laid_on(Vec3::X));

        assert!(low(&plate).abs() < 1e-3 && place(&plate).middle.is_none());
    }

    #[test]
    fn copies_are_as_large_and_turned_as_the_model() {
        let mut plate = Plate::default();
        let id = plate.add(block(30.0, 10.0), BED);
        plate.place(id, Placement { scale: 200.0, ..Placement::default().turned(2, 90.0) });
        plate.copy_selected(5, BED);

        assert_eq!(plate.items().len(), 6);
        assert_eq!(plate.selected().count(), 5);
        assert!(!plate.is_selected(id) && is_fine(&plate));
        assert!(plate.items().iter().all(|item| item.model.size == [20.0, 60.0, 40.0]));
        // They are drawn from the same triangles, and sliced once.
        assert_eq!(plate.objects().iter().map(|object| object.places.len()).collect::<Vec<_>>(), [6]);
        assert!(plate.items().iter().all(|item| item.shape == plate.items()[0].shape));
    }

    #[test]
    fn all_are_arranged_when_there_is_no_room_otherwise() {
        let mut plate = Plate::default();
        plate.add(block(150.0, 80.0), BED);
        plate.add(block(150.0, 80.0), BED);

        assert!(is_fine(&plate) && places(&plate)[0] != [0.0; 2]);

        // A third one does not fit at all, and moves no other.
        let before = places(&plate);
        plate.add(block(150.0, 80.0), BED);

        assert_eq!(places(&plate)[..2], before);
        assert_eq!(plate.outside(BED), [false, false, true]);
        assert!(!plate.overlapping().contains(&true));
        assert!(!plate.arrange(BED));
    }

    #[test]
    fn a_full_bed_is_arranged_with_a_gap() {
        let mut plate = Plate::default();
        plate.add(cube(), BED);
        plate.copy_selected(55, BED);

        assert!(plate.arrange(BED) && is_fine(&plate));

        for (index, item) in plate.items().iter().enumerate() {
            assert!(!plate.items()[..index].iter().any(|other| item.area().is_near(&other.area(), GAP)));
        }

        // Together they are in the middle.
        assert!(plate.bounds().unwrap().0.truncate().length() < 0.01);
    }

    #[test]
    fn models_overlap_by_their_outlines() {
        let mut plate = Plate::default();
        plate.add(block(100.0, 2.0), BED);
        plate.add(block(100.0, 2.0), BED);
        let placement = Placement::default().turned(2, 45.0);

        // Side by side, though the rectangles around them overlap.
        for (index, at) in [[0.0, 0.0], [10.0, 0.0]].into_iter().enumerate() {
            plate.place(plate.items()[index].id, Placement { at, ..placement });
        }

        assert_eq!(plate.overlapping(), [false, false]);

        move_to(&mut plate, 1, [2.0, 0.0]);

        assert_eq!(plate.overlapping(), [true, true]);

        move_to(&mut plate, 1, [100.0, 0.0]);

        assert_eq!((plate.overlapping(), plate.outside(BED)), (vec![false; 2], vec![false, true]));
    }

    #[test]
    fn settings_go_with_a_model_and_can_be_undone() {
        let mut plate = Plate::default();
        let id = plate.add(cube(), BED);
        plate.change_settings(|own| _ = own.insert("wall_loops", "5".into()));
        plate.settle();
        plate.copy_selected(1, BED);
        plate.settle();

        let objects = |plate: &Plate| {
            let objects = plate.objects().into_iter();

            objects.map(|object| (object.places.len(), object.settings.get("wall_loops").cloned())).collect::<Vec<_>>()
        };

        assert_eq!(objects(&plate), [(2, Some("5".into()))]);

        let before = plate.contents();
        plate.select(Some(id), false);
        plate.change_settings(Changes::clear);
        plate.settle();

        assert_eq!(objects(&plate), [(1, None), (1, Some("5".into()))]);
        assert!(plate.contents() != before);

        plate.undo();

        assert!(plate.contents() == before);
    }

    #[test]
    fn steps_can_be_undone_and_redone() {
        let mut plate = Plate::default();
        let id = plate.add(cube(), BED);
        plate.forget_steps();

        assert!(!plate.can_undo());

        // Much of one drag is one step.
        move_to(&mut plate, 0, [1.0, 0.0]);
        move_to(&mut plate, 0, [9.0, 0.0]);
        plate.settle();
        plate.place(id, Placement { scale: 50.0, ..plate.items()[0].placement });
        plate.settle();
        plate.copy_selected(1, BED);
        plate.settle();
        plate.select_all();
        plate.delete_selected();

        assert!(plate.is_empty());

        plate.undo();

        assert_eq!((plate.items().len(), plate.selected().count()), (2, 2));

        plate.undo();

        assert_eq!((plate.items().len(), plate.items()[0].model.size), (1, [10.0; 3]));

        plate.undo();

        assert_eq!((plate.items()[0].model.size, places(&plate)), ([20.0; 3], vec![[9.0, 0.0]]));

        plate.undo();

        assert_eq!((places(&plate), plate.can_undo()), (vec![[0.0; 2]], false));

        plate.redo();

        assert_eq!(places(&plate), [[9.0, 0.0]]);

        // Another step instead of the ones that were undone.
        move_to(&mut plate, 0, [5.0, 5.0]);
        plate.settle();

        assert!(!plate.can_redo());
    }

    #[test]
    fn selects_one_or_more() {
        let mut plate = Plate::default();
        let first = plate.add(cube(), BED);
        plate.select(None, false);

        // On its own it is always selected.
        assert!(plate.is_selected(first));

        let second = plate.add(cube(), BED);
        plate.select(Some(first), true);

        assert_eq!(plate.selected().count(), 2);

        plate.select(Some(second), true);

        assert_eq!(plate.only_selected().unwrap().id, first);

        plate.select(None, false);

        assert_eq!(plate.selected().count(), 0);
    }

    #[test]
    fn finds_the_nearest_model_under_the_pointer() {
        let mut plate = Plate::default();
        plate.add(cube(), BED);
        plate.add(cube(), BED);
        move_to(&mut plate, 0, [-30.0, 0.0]);
        move_to(&mut plate, 1, [30.0, 0.0]);
        let from = |x: f32, direction| plate.pick(Vec3::new(x, 1.0, 5.0), direction);

        let hit = from(-100.0, Vec3::X).unwrap();

        assert!(hit.id == plate.items()[0].id && hit.place.abs_diff_eq(Vec3::new(-40.0, 1.0, 5.0), 1e-3));

        let hit = from(100.0, Vec3::NEG_X).unwrap();

        assert!(hit.id == plate.items()[1].id && hit.place.abs_diff_eq(Vec3::new(40.0, 1.0, 5.0), 1e-3));
        assert!(from(0.0, Vec3::NEG_Z).is_none());
    }

    /// On the top of a model.
    fn paint_top(plate: &mut Plate, index: usize, color: Color) {
        let above = plate.items()[index].at().extend(100.0);
        let hit = plate.pick(above, Vec3::NEG_Z).unwrap();

        plate.paint(&hit, 3.0, Topic::Supports, color);
    }

    #[test]
    fn paint_goes_with_a_model_and_can_be_undone() {
        let mut plate = Plate::default();
        plate.add(cube(), BED);
        plate.settle();

        let plain = plate.contents();

        paint_top(&mut plate, 0, Color::WANTED);
        plate.settle();

        let painted = plate.contents();
        let item = &plate.items()[0];
        let marks: Vec<(u64, Topic, Color)> = item.marks().collect();

        assert!(painted != plain && item.is_marked(Topic::Supports) && !item.is_marked(Topic::Seams));
        assert!(matches!(marks[..], [(_, Topic::Supports, Color::WANTED)]));

        // Just above the top, and no wider than the brush and a bit.
        let corners = item.mark_corners(Topic::Supports, Color::WANTED);

        assert!(corners.len() > 30);
        assert!(corners.iter().all(|&[x, y, z]| x.hypot(y) < 4.0 && (z - 20.03).abs() < 1e-3));

        // It is as large as the model, and is drawn anew.
        let id = item.id;
        plate.place(id, Placement { scale: 200.0, ..Placement::default() });

        let item = &plate.items()[0];
        let corners = item.mark_corners(Topic::Supports, Color::WANTED);
        let widest = corners.iter().map(|[x, y, _]| x.hypot(*y)).fold(0.0, f32::max);

        assert!(widest > 6.0 && widest < 8.0);
        assert!(item.marks().next() != marks.first().copied());

        // A copy has it too, and both are one object until one of them is painted again.
        plate.copy_selected(1, BED);

        assert_eq!(plate.objects().len(), 1);

        paint_top(&mut plate, 1, Color::BLOCKED);

        assert_eq!(plate.objects().len(), 2);
        assert_eq!([0, 1].map(|index| plate.items()[index].marks().count()), [1, 2]);

        plate.settle();
        plate.undo();
        plate.undo();

        assert_eq!(plate.contents(), plain);

        plate.redo();

        assert!(plate.contents()[0].1 == painted[0].1);

        // Without any paint it is the model that it was.
        plate.select_all();
        plate.clear_marks(Topic::Supports);

        assert!(plate.items().iter().all(|item| !item.is_marked(Topic::Supports) && item.marks().next().is_none()));
    }

    #[test]
    fn seams_and_supports_are_painted_apart() {
        let mut plate = Plate::default();
        let id = plate.add(cube(), BED);
        paint_top(&mut plate, 0, Color::BLOCKED);
        let hit = plate.pick(Vec3::new(5.0, 0.0, 100.0), Vec3::NEG_Z).unwrap();
        plate.paint(&hit, 2.0, Topic::Seams, Color::WANTED);

        let marks: Vec<_> = plate.items()[0].marks().map(|(_, topic, color)| (topic, color)).collect();

        assert_eq!(marks, [(Topic::Supports, Color::BLOCKED), (Topic::Seams, Color::WANTED)]);

        // The last shape that is added counts most, and that is the first one.
        plate.add_zone(&hit, Form::Box, Purpose::Wanted);
        plate.add_zone(&hit, Form::Box, Purpose::Seam(SeamKind::Left));
        plate.add_zone(&hit, Form::Sphere, Purpose::Seam(SeamKind::Blocked));

        let [object] = &plate.objects()[..] else { panic!("one model is one object") };
        let purposes: Vec<_> = object.zones.iter().map(|zone| zone.purpose).collect();

        assert_eq!(purposes, [Purpose::Wanted, Purpose::Seam(SeamKind::Blocked), Purpose::Seam(SeamKind::Left)]);
        assert!(
            object.paint.has(Color::BLOCKED) && object.seams.has(Color::WANTED) && !object.seams.has(Color::BLOCKED)
        );

        let chosen = plate.selected_zone().unwrap();
        let pick = |topic| plate.pick_zone(topic, Vec3::new(5.0, 0.0, 100.0), Vec3::NEG_Z).map(|(zone, _)| zone);

        assert!(pick(Topic::Seams).is_some() && pick(Topic::Supports).is_some_and(|zone| zone != chosen));

        plate.select(Some(id), false);
        plate.clear_marks(Topic::Seams);
        let item = &plate.items()[0];

        assert!(item.is_marked(Topic::Supports) && !item.is_marked(Topic::Seams));
        assert_eq!((item.marks().count(), item.zones().count()), (1, 1));
    }

    #[test]
    fn ears_go_with_a_model_and_can_be_undone() {
        let mut plate = Plate::default();
        let id = plate.add(cube(), BED);
        plate.settle();

        let plain = plate.contents();
        let hit = plate.pick(Vec3::new(9.0, 0.0, 100.0), Vec3::NEG_Z).unwrap();
        plate.add_ear(&hit, 4.0);
        plate.settle();

        let is_at =
            |plate: &Plate, x: f32, y: f32| plate.ear_place().is_some_and(|at| at.abs_diff_eq(Vec2::new(x, y), 1e-3));

        assert!(is_at(&plate, 9.0, 0.0) && plate.ear_radius() == Some(4.0));
        assert!(plate.contents() != plain);

        // What is beside the model can be picked, and what is under it not.
        let down = |x: f32| plate.pick_ear(Vec3::new(x, 0.0, 100.0), Vec3::NEG_Z);

        assert!(down(12.0).is_some() && down(8.0).is_none() && down(14.0).is_none());

        // It goes with the model, but is not larger when that is.
        plate.place(id, Placement { scale: 200.0, turn: [0.0, 0.0, 90.0], at: [30.0, 0.0], middle: None });

        assert!(is_at(&plate, 30.0, 18.0) && plate.ear_radius() == Some(4.0));

        let [object] = &plate.objects()[..] else { panic!("one model is one object") };

        assert!(Vec2::from(object.ears[0].at).abs_diff_eq(Vec2::new(0.0, 18.0), 1e-3));

        // On its side, it has the ear in the air, until it is turned back.
        plate.place(id, Placement { turn: [0.0, -90.0, 0.0], ..Placement::default() });

        assert!(plate.objects()[0].ears.is_empty() && plate.items()[0].has_ears());

        plate.place(id, Placement::default());
        plate.copy_selected(1, BED);

        assert_eq!(plate.objects().iter().map(|object| object.ears.len()).collect::<Vec<_>>(), [1]);

        let ear = [id, plate.items()[0].ears().next().unwrap().0];
        let at = plate.items()[0].at() + Vec2::new(-10.0, 0.0);
        plate.select_ear(Some(ear));
        plate.move_ear(at);
        plate.set_ear_radius(6.0);

        assert!(is_at(&plate, at.x, at.y) && plate.objects().len() == 2);

        plate.settle();
        plate.undo();
        plate.undo();

        assert!(plate.contents() == plain && plate.selected_ear().is_none());

        plate.redo();
        let ear = [id, plate.items()[0].ears().next().unwrap().0];
        plate.select_ear(Some(ear));
        plate.delete_ear(ear);

        assert_eq!(plate.contents(), plain);
    }

    #[test]
    fn shapes_go_with_a_model_and_can_be_undone() {
        let mut plate = Plate::default();
        let id = plate.add(cube(), BED);
        plate.settle();

        let plain = plate.contents();
        let hit = plate.pick(Vec3::new(5.0, 0.0, 100.0), Vec3::NEG_Z).unwrap();
        plate.add_zone(&hit, Form::Box, Purpose::Blocked);
        plate.settle();

        let zone = plate.zone().unwrap();

        assert!(zone.middle.abs_diff_eq(Vec3::new(5.0, 0.0, 20.0), 1e-3) && zone.size == [NEW_ZONE; 3]);
        assert!(plate.items()[0].is_marked(Topic::Supports) && plate.contents() != plain);

        // The upper half is above the model, and the rest inside it.
        let from = |x: f32, z: f32| plate.pick_zone(Topic::Supports, Vec3::new(x, 0.0, z), Vec3::NEG_X);

        assert!(from(100.0, 22.0).is_some_and(|(_, place)| (place.x - 10.0).abs() < 1e-3));
        assert!(from(100.0, 10.0).is_none() && from(100.0, 26.0).is_none());

        // It goes with the model: to another place, and as large as it gets.
        plate.place(id, Placement { scale: 200.0, at: [30.0, 0.0], ..Placement::default() });

        let zone = plate.zone().unwrap();

        assert!(zone.middle.abs_diff_eq(Vec3::new(40.0, 0.0, 40.0), 1e-3) && zone.size == [2.0 * NEW_ZONE; 3]);

        // A copy has it too, and both are one object until one of the shapes is changed.
        plate.copy_selected(1, BED);

        assert!(plate.zone().is_none());
        assert_eq!(plate.objects().iter().map(|object| object.zones.len()).collect::<Vec<_>>(), [1]);

        let first = [id, plate.items()[0].zones().next().unwrap().0];
        plate.select_zone(Some(first));
        plate.set_zone(Zone { size: [5.0; 3], ..zone });

        assert_eq!(plate.objects().len(), 2);

        plate.settle();
        plate.undo();

        assert!(plate.contents() != plain);

        plate.undo();

        assert!(plate.contents() == plain && plate.zone().is_none());

        // What is taken away comes back.
        plate.redo();
        let zone = [id, plate.items()[0].zones().next().unwrap().0];
        plate.delete_zone(zone);
        plate.settle();

        assert_eq!(plate.contents(), plain);

        plate.undo();
        plate.select_zone(Some(zone));

        assert!(plate.zone().is_some());

        plate.clear_marks(Topic::Supports);

        assert!(plate.zone().is_none() && !plate.items()[0].is_marked(Topic::Supports));
    }

    #[test]
    fn modifiers_are_inside_and_have_settings() {
        let mut plate = Plate::default();
        let id = plate.add(cube(), [200.0; 2]);
        let (above, down) = (Vec3::new(0.0, 0.0, 100.0), Vec3::NEG_Z);
        let hit = plate.pick(above, down).unwrap();
        plate.add_zone(&hit, Form::Box, Purpose::Modify);
        let modifier = plate.selected_zone().unwrap();

        // Well inside the cube.
        plate.set_zone(Zone { middle: Vec3::new(0.0, 0.0, 8.0), ..plate.zone().unwrap() });
        plate.settle();

        assert_eq!(plate.pick_part(above, down).map(|(zone, _)| zone), Some(modifier));
        assert!(plate.pick_zone(Topic::Supports, above, down).is_none());
        assert!(!plate.items()[0].is_marked(Topic::Supports));

        let own = Changes::from([("wall_loops", "5".to_owned())]);
        plate.set_zone_settings(own.clone());

        assert_eq!(plate.zone_settings(), Some(&own));
        assert_eq!(*plate.objects()[0].zones[0].settings, own);

        plate.undo();

        assert!(plate.objects()[0].zones[0].settings.is_empty());

        // A cut is made before, and has no settings.
        plate.add_zone(&hit, Form::Box, Purpose::Cut);

        assert!(plate.zone_settings().is_none());

        let purposes: Vec<_> = plate.items()[0].zones().map(|(_, purpose, _)| purpose).collect();

        assert_eq!(purposes, [Purpose::Cut, Purpose::Modify]);

        plate.select(Some(id), false);
        plate.clear_marks(Topic::Supports);

        assert_eq!(plate.items()[0].zones().count(), 2);

        plate.clear_zones(None);

        assert_eq!(plate.items()[0].zones().count(), 0);
    }
}
