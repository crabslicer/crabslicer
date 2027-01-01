// SPDX-License-Identifier: AGPL-3.0-only

//! The print as far as the printer is, from the G-code that the printer has.

use std::time::{Duration, Instant};

use crabprint::{State, Uploaded, blocking};
use crabslicer_gcode::Flavor;
use crabslicer_simulation::simulate;
use crabslicer_view::glam::{Vec2 as Flat, Vec3};
use crabslicer_view::{Camera, LineKind, Moment, Picture, Shown, View};
use eframe::egui::{
    Align2, Color32, Context, CornerRadius, FontId, Label, Rect, Response, Sense, Stroke, StrokeKind, TextureId, Ui,
    UiBuilder, epaint, pos2, vec2,
};
use eframe::egui_wgpu::RenderState;

use crate::app::{move_camera, show_sides, to_texture};
use crate::choice::{Choice, Profiles};
use crate::files;
use crate::follow::{Followed, Print};
use crate::playback::{At, ColorBy, Extras, Group, Playback, Scale};
use crate::printers::{Job, Kind, Machine, sentence};
use crate::theme::Look;

/// Of a file that is fetched, in bytes. The simulation of a larger one takes too much memory.
const LARGEST: usize = 256 << 20;

/// How long it takes to get most of the way to where the printer is, in seconds. It is asked about as often.
const GLIDE: f64 = 1.5;

/// It does not glide farther than this, in seconds of the print.
const FARTHEST: f64 = 120.0;

/// Between two pictures while it glides.
const FRAME: Duration = Duration::from_millis(33);

/// The lowest and the highest corner, in millimetres as the printer counts.
type Bed = [[f32; 2]; 2];

/// A print that can be shown as far as any place in its file.
struct Loaded {
    playback: Playback,
    scale: Scale,

    /// Where each line of the G-code ends, in bytes.
    ends: Vec<u32>,

    /// One when the G-code does not tell them apart.
    layers: usize,

    /// Its width and depth.
    bed: [f32; 2],

    /// The middle and the size of what is printed.
    bounds: [Vec3; 2],
}

impl Loaded {
    fn read(gcode: &[u8], kind: Kind, bed: Option<Bed>) -> Result<Self, String> {
        let plan = Profiles::generic().choose(&Choice::default())?.plan?;
        let mut printer = plan.printer();

        printer.flavor = match kind {
            Kind::Moonraker => Flavor::Klipper,
            Kind::OctoPrint => Flavor::Marlin,
        };

        let text = String::from_utf8_lossy(gcode);
        let simulation = simulate(&text, &printer, &|| false).map_err(|error| error.to_string())?;
        let layers = simulation.moves.iter().map(|step| step.layer as usize + 1).max().unwrap_or(0);
        let corners = simulation.moves.iter().filter(|step| step.filament > 0.0).map(|step| [step.to[0], step.to[1]]);
        let [low, high] = bed_in(&text).or(bed).unwrap_or_else(|| guess_bed(corners));
        let middle = [0, 1].map(|axis| (low[axis] + high[axis]) / 2.0);
        let playback = Playback::new(&simulation, layers, middle);
        let bounds = bounds(&playback).ok_or("there is nothing to show in the file")?;

        let ends = gcode.iter().enumerate().filter(|(_, byte)| **byte == b'\n').map(|(index, _)| index as u32 + 1);

        Ok(Self {
            scale: playback.scale(ColorBy::LineType),
            ends: ends.chain([gcode.len() as u32]).collect(),
            layers,
            bed: [high[0] - low[0], high[1] - low[1]],
            bounds,
            playback,
        })
    }

    /// Where the print is when the printer has read so many bytes.
    fn at(&self, position: u64) -> At {
        let lines = self.ends.partition_point(|end| u64::from(*end) <= position);

        At { done: self.playback.steps().partition_point(|step| step.line as usize <= lines), into: 0.0 }
    }

    /// For a printer that only tells which part is done.
    fn position(&self, print: &Print) -> u64 {
        let size = self.ends.last().copied().unwrap_or(0);

        print.position.unwrap_or((print.progress * f64::from(size)) as u64)
    }
}

/// What OrcaSlicer, PrusaSlicer and others write about the bed, among their settings.
fn bed_in(gcode: &str) -> Option<Bed> {
    let settings = ["; printable_area = ", "; bed_shape = "];
    let corners = gcode.lines().find_map(|line| settings.iter().find_map(|setting| line.strip_prefix(setting)))?;

    let corners = corners.split(',').map(|corner| {
        let (x, y) = corner.trim().split_once('x')?;

        Some([x.parse::<f32>().ok()?, y.parse::<f32>().ok()?])
    });

    let [low, high] = around(corners.collect::<Option<Vec<_>>>()?.into_iter())?;

    // A bed that can be drawn.
    (0..2).all(|axis| (1.0..10_000.0).contains(&(high[axis] - low[axis]))).then_some([low, high])
}

/// That of the profile that was chosen for the printer.
fn bed_of(machine: &Machine) -> Option<Bed> {
    let mut profiles = Profiles::generic();

    if machine.brand != Profiles::GENERIC {
        profiles.open(&machine.brand, &files::read_profiles(&machine.brand).ok()?).ok()?;
    }

    profiles.bed(&machine.profile)
}

/// A usual one, or larger when the print is.
fn guess_bed(corners: impl Iterator<Item = [f32; 2]>) -> Bed {
    let [low, high] = around(corners).unwrap_or_default();

    // Some printers count from the middle.
    if low.iter().any(|value| *value < -5.0) {
        let half = low.iter().chain(&high).fold(110.0_f32, |half, value| half.max(value.abs()));

        return [[-half; 2], [half; 2]];
    }

    [[0.0; 2], high.map(|value| value.max(220.0))]
}

fn around(corners: impl Iterator<Item = [f32; 2]>) -> Option<Bed> {
    corners.filter(|corner| corner.iter().all(|value| value.is_finite())).fold(None, |bed, [x, y]| {
        let [low, high] = bed.unwrap_or([[x, y]; 2]);

        Some([[low[0].min(x), low[1].min(y)], [high[0].max(x), high[1].max(y)]])
    })
}

/// Without a skirt and what is drawn beside the model, if there is more than that.
fn bounds(playback: &Playback) -> Option<[Vec3; 2]> {
    let of = |is_wanted: fn(LineKind) -> bool| {
        let steps = playback.steps().iter();
        let places = steps.filter(|step| matches!(step.group(), Group::Line(kind) if is_wanted(kind)));

        places.map(|step| Vec3::from(step.to)).fold(None, |bounds: Option<[Vec3; 2]>, place| {
            let [low, high] = bounds.unwrap_or([place; 2]);

            Some([low.min(place), high.max(place)])
        })
    };

    let [low, high] = of(|kind| kind != LineKind::Other).or_else(|| of(|_| true))?;

    Some([(low + high) / 2.0, high - low])
}

enum Scene {
    Loading(Job<Result<Loaded, String>>),
    Ready(Box<Loaded>),
    Failed(String),
}

/// Shows one printer at a time.
#[derive(Default)]
pub struct PrintView {
    view: Option<View>,
    texture: Option<TextureId>,
    camera: Option<Camera>,

    /// With the number of the print.
    scene: Option<(u64, Scene)>,

    /// What is shown, which glides to where the printer is.
    at: Option<At>,
    last: Option<Instant>,
}

impl PrintView {
    /// Gets the print that is to be shown, unless it is there.
    fn load(&mut self, context: &Context, machine: &Machine, followed: Option<&Followed>) {
        let wanted = followed.and_then(|followed| Some((followed.print.as_ref()?, followed.printer()?)));
        let number = wanted.as_ref().map(|(print, _)| print.number);

        if self.scene.as_ref().map(|(number, _)| *number) != number {
            self.at = None;
            self.camera = None;

            self.scene = wanted.map(|(print, printer)| {
                let (file, machine) = (print.file.clone(), machine.clone());
                let work = move || fetch(&printer, &file, &machine);

                (print.number, Scene::Loading(Job::run(context, work)))
            });
        }

        if let Some((_, scene)) = &mut self.scene
            && let Scene::Loading(job) = scene
            && let Some(result) = job.result()
        {
            *scene = match result {
                Ok(loaded) => Scene::Ready(Box::new(loaded)),
                Err(error) => Scene::Failed(sentence(&error)),
            };

            // The graphics card gets it when it is first drawn. Until then the camera looked at the whole bed.
            self.at = None;
            self.camera = None;
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        look: &Look,
        rect: Rect,
        graphics: Option<&RenderState>,
        machine: &Machine,
        followed: Option<&Followed>,
    ) {
        self.load(ui.ctx(), machine, followed);

        let response = ui.interact(rect, ui.scope_id().with("print view"), Sense::click_and_drag());
        ui.painter().rect_filled(rect, 9.0, look.backdrop[1]);

        if let Some(graphics) = graphics {
            self.draw(ui, look, rect, graphics, &response, followed);
        }

        ui.painter().rect_stroke(rect, 9.0, Stroke::new(1.0, look.rule), StrokeKind::Inside);

        match &self.scene {
            None => say(ui, look, look.dim, rect, "Nothing is printing"),
            Some((_, Scene::Loading(_))) => say(ui, look, look.dim, rect, "Getting the print from the printer…"),
            Some((_, Scene::Failed(error))) => say(ui, look, look.error, rect, &format!("No 3D view. {error}")),
            Some((_, Scene::Ready(loaded))) => {
                let text = place_in_words(loaded, self.at.unwrap_or_default());
                let corner = rect.min + vec2(16.0, 12.0);

                let line = Rect::from_min_size(corner, vec2(rect.width() - 32.0, 20.0));
                let inside = UiBuilder::new().id_salt("place").max_rect(line);

                ui.scope_builder(inside, |ui| ui.add(Label::new(text).truncate()));

                if let Some([turn, tilt]) = show_sides(ui, look, pos2(rect.center().x, rect.bottom() - 8.0)) {
                    self.camera = Some(Camera { turn, tilt, ..home(loaded) });
                }
            }
        }
    }

    fn draw(
        &mut self,
        ui: &mut Ui,
        look: &Look,
        rect: Rect,
        graphics: &RenderState,
        response: &Response,
        followed: Option<&Followed>,
    ) {
        let (device, queue) = (&graphics.device, &graphics.queue);
        let view = self.view.get_or_insert_with(|| View::new(device, [220.0; 2]));

        let (shown, usual) = match &self.scene {
            Some((_, Scene::Ready(loaded))) => {
                let wanted = followed.and_then(|followed| followed.print.as_ref());
                let target = wanted.map_or(At::default(), |print| loaded.at(loaded.position(print)));
                let passed = self.last.map_or(0.0, |last| last.elapsed().as_secs_f64());

                // The first time.
                if self.at.is_none() {
                    view.set_bed(device, loaded.bed);
                    view.set_print(device, Some(&loaded.playback.print(&loaded.scale)));
                }

                let is_moving = followed.and_then(Followed::status).is_some_and(|it| it.state == State::Printing);
                let at = self.at.filter(|_| is_moving).map_or(target, |at| glide(&loaded.playback, at, target, passed));
                self.at = Some(at);

                if at != target {
                    ui.ctx().request_repaint_after(FRAME);
                }

                let extras = Extras { nozzle: is_moving, ..Extras::default() };
                let moment = Moment { dot: 1.0, ..loaded.playback.moment(at, extras, &loaded.scale) };

                (Shown::Print { moment, shadow_above: None }, home(loaded))
            }
            _ => (Shown::Models, Camera::home(Vec3::ZERO, 130.0)),
        };

        self.last = Some(Instant::now());

        let camera = self.camera.get_or_insert(usual);
        move_camera(ui, response, camera, rect.height());

        let largest = device.limits().max_texture_dimension_2d as f32;
        let size = (rect.size() * ui.pixels_per_point()).round();

        let picture = Picture {
            size: [size.x.clamp(1.0, largest) as u32, size.y.clamp(1.0, largest) as u32],
            camera: *camera,
            shift: Flat::ZERO,
            palette: look.palette(),
            shown,
            models: Vec::new(),
        };

        let before = view.texture().map(|texture| texture.size());
        view.draw(device, queue, &picture);
        to_texture(graphics, view, before, &mut self.texture);

        if let Some(texture) = self.texture {
            let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            let shape = epaint::RectShape::filled(rect, CornerRadius::same(9), Color32::WHITE);

            ui.painter().add(shape.with_texture(texture, whole));
        }
    }
}

fn fetch(printer: &blocking::Printer, file: &str, machine: &Machine) -> Result<Loaded, String> {
    let gcode = printer.download(&Uploaded::at(file), LARGEST).map_err(|error| error.to_string())?;

    Loaded::read(&gcode, machine.kind, bed_of(machine))
}

/// So that all of the print is in view, also what is not there yet.
fn home(loaded: &Loaded) -> Camera {
    let [middle, size] = loaded.bounds;

    Camera::home(middle, (size.length() / 2.0).max(5.0) * 1.2)
}

/// A part of the way to where the printer is, for the seconds that have passed.
fn glide(playback: &Playback, at: At, target: At, passed: f64) -> At {
    let missing = playback.time_at(target) - playback.time_at(at);

    if at.done > target.done || !(0.02..FARTHEST).contains(&missing) {
        return target;
    }

    playback.later(at, missing * (1.0 - (-passed / GLIDE).exp()))
}

fn place_in_words(loaded: &Loaded, at: At) -> String {
    if at.done == 0 {
        return "Nothing is printed yet".into();
    }

    let layer = loaded.playback.layer_at(at) + 1;
    let height = loaded.playback.nozzle(at)[2];

    match loaded.layers {
        1 => format!("{height:.2} mm high"),
        layers => format!("Layer {layer} of {layers}"),
    }
}

fn say(ui: &Ui, look: &Look, color: Color32, rect: Rect, text: &str) {
    let text = ui.painter().layout(text.into(), FontId::proportional(15.0), color, rect.width() - 48.0);
    let place = Align2::CENTER_CENTER.align_size_within_rect(text.size(), rect);

    // It is over the bed.
    ui.painter().rect_filled(place.expand2(vec2(12.0, 7.0)), 7.0, look.panel);
    ui.painter().galley(place.min, text, color);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::{Model, Object, slice};

    fn cube() -> String {
        let model = Model::read("cube.obj", include_bytes!("../../../tests/data/20mm_cube.obj")).unwrap();
        let plan = Profiles::generic().choose(&Choice::default()).unwrap().plan.unwrap();
        let time = crabslicer_profiles::LocalTime { year: 2026, month: 3, day: 14, hour: 15, minute: 9, second: 26 };

        slice(&[Object::alone(model)], &plan, time, &|_| false).unwrap().gcode
    }

    #[test]
    fn a_place_in_the_file_is_a_place_in_the_print() {
        let gcode = cube();
        let loaded = Loaded::read(gcode.as_bytes(), Kind::Moonraker, None).unwrap();

        assert_eq!((loaded.layers, loaded.bed), (100, [220.0; 2]));
        assert!(loaded.bounds[0].truncate().length() < 1.0 && (loaded.bounds[1].z - 19.8).abs() < 0.01);

        let layers = gcode.match_indices(";LAYER_CHANGE").map(|(place, _)| place as u64);

        for (layer, place) in layers.enumerate().skip(1) {
            assert_eq!(loaded.playback.layer_at(loaded.at(place)), layer - 1);
        }

        assert_eq!(loaded.at(0), At::default());
        assert_eq!(loaded.at(u64::MAX).done, loaded.playback.steps().len());
        assert_eq!(place_in_words(&loaded, loaded.at(0)), "Nothing is printed yet");
        assert_eq!(place_in_words(&loaded, loaded.at(u64::MAX)), "Layer 100 of 100");
    }

    #[test]
    fn glides_to_the_printer_and_no_farther() {
        let loaded = Loaded::read(cube().as_bytes(), Kind::OctoPrint, None).unwrap();
        let playback = &loaded.playback;
        let target = At { done: playback.steps().len() / 2, into: 0.0 };
        let near = At { done: target.done - 20, into: 0.0 };
        let mut at = near;

        for _ in 0..1000 {
            let next = glide(playback, at, target, 0.05);

            assert!(playback.time_at(next) >= playback.time_at(at) && next.done <= target.done);

            at = next;
        }

        assert_eq!(at, target);
        assert!(glide(playback, near, target, 0.05).done < target.done);

        // Back for a new print, and at once when it is far.
        assert_eq!(glide(playback, target, near, 0.05), near);
        assert_eq!(glide(playback, At::default(), target, 0.05), target);
    }

    #[test]
    fn finds_the_bed() {
        let bed = bed_in("G28\n; printable_area = 0x0,256x0,256x250,0x250\n").unwrap();

        assert_eq!(bed, [[0.0; 2], [256.0, 250.0]]);
        assert_eq!(bed_in("; bed_shape = -60x-50,60x-50,60x50,-60x50").unwrap(), [[-60.0, -50.0], [60.0, 50.0]]);
        assert_eq!(bed_in("; bed_shape = 0x0,0x0"), None);
        assert_eq!(bed_in("; bed_shape = wide"), None);
        assert_eq!(guess_bed([[10.0, 300.0]].into_iter()), [[0.0; 2], [220.0, 300.0]]);
        assert_eq!(guess_bed([[-40.0, 30.0]].into_iter()), [[-110.0; 2], [110.0; 2]]);
    }

    #[test]
    fn says_when_there_is_nothing_to_show() {
        for gcode in [&b""[..], b"G28\n", b"\xff\xfe\x00GCDE\n"] {
            assert!(Loaded::read(gcode, Kind::Moonraker, None).is_err());
        }
    }
}
