// SPDX-License-Identifier: AGPL-3.0-only

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use crabslicer_gcode::Speeds;
use crabslicer_profiles::{Brand, Settings};
use crabslicer_view::glam::{Vec2 as Flat, Vec3 as Place};
use crabslicer_view::{Camera, LineKind, Moment, Picture, Shown, View};
use eframe::egui::{
    self, Align, Align2, Color32, ComboBox, CursorIcon, DragValue, FontId, Key, Layout, PointerButton, Rect, RichText,
    ScrollArea, Sense, Slider, TextEdit, TextStyle, TextureId, Theme, Ui, UiBuilder, pos2, vec2,
};
use eframe::egui_wgpu::RenderState;
use web_time::Instant;

use crate::choice::{self, Choice, Choices, Profiles};
use crate::files::{self, Arrived, Opened};
use crate::job::Model;
use crate::place::{self, Placement};
use crate::playback::{At, Extras, Group, Playback, Text, clock};
use crate::settings::{self, Changes, Field, ROWS, Row, Tab};
use crate::task::Task;
use crate::theme::{self, Icon, Look};

/// Between panels, and around them.
const GAP: f32 = 8.0;
const SIDE: f32 = 320.0;

/// For firmware that is made for no brand in particular, among OrcaSlicer's.
const USUAL_BRAND: &str = "Custom";

/// Where the choice of profiles is kept for the next time.
const REMEMBERED: &str = "profiles";

const BOX: Icon = &[
    &[[12.0, 3.0], [20.0, 7.5], [20.0, 16.5], [12.0, 21.0], [4.0, 16.5], [4.0, 7.5], [12.0, 3.0]],
    &[[4.0, 7.5], [12.0, 12.0], [20.0, 7.5]],
    &[[12.0, 12.0], [12.0, 21.0]],
];
const LAYERS: Icon = &[
    &[[4.0, 8.0], [12.0, 4.0], [20.0, 8.0], [12.0, 12.0], [4.0, 8.0]],
    &[[4.0, 12.0], [12.0, 16.0], [20.0, 12.0]],
    &[[4.0, 16.0], [12.0, 20.0], [20.0, 16.0]],
];
const OPEN: Icon = &[
    &[[3.0, 19.0], [3.0, 5.0], [9.0, 5.0], [11.0, 8.0], [19.0, 8.0], [19.0, 11.0]],
    &[[3.0, 19.0], [6.5, 11.0], [22.0, 11.0], [18.5, 19.0], [3.0, 19.0]],
];
const MOVE: Icon = &[
    &[[12.0, 3.0], [12.0, 21.0]],
    &[[3.0, 12.0], [21.0, 12.0]],
    &[[9.0, 6.0], [12.0, 3.0], [15.0, 6.0]],
    &[[9.0, 18.0], [12.0, 21.0], [15.0, 18.0]],
    &[[6.0, 9.0], [3.0, 12.0], [6.0, 15.0]],
    &[[18.0, 9.0], [21.0, 12.0], [18.0, 15.0]],
];
const ROTATE: Icon = &[
    &[
        [19.0, 8.0],
        [16.5, 5.3],
        [13.0, 4.1],
        [9.0, 4.6],
        [5.8, 7.0],
        [4.1, 10.7],
        [4.6, 15.0],
        [7.0, 18.2],
        [10.7, 19.9],
        [15.0, 19.4],
        [18.2, 17.0],
        [19.8, 13.5],
    ],
    &[[19.5, 3.0], [19.0, 8.0], [14.0, 8.0]],
];
const LAY_FLAT: Icon =
    &[&[[3.0, 20.0], [21.0, 20.0]], &[[7.0, 16.0], [10.0, 5.0], [19.0, 8.0], [17.0, 16.0], [7.0, 16.0]]];
const ARRANGE: Icon = &[
    &[[4.0, 4.0], [11.0, 4.0], [11.0, 11.0], [4.0, 11.0], [4.0, 4.0]],
    &[[14.0, 4.0], [20.0, 4.0], [20.0, 10.0], [14.0, 10.0], [14.0, 4.0]],
    &[[4.0, 14.0], [10.0, 14.0], [10.0, 20.0], [4.0, 20.0], [4.0, 14.0]],
    &[[13.0, 13.0], [20.0, 13.0], [20.0, 20.0], [13.0, 20.0], [13.0, 13.0]],
];
const LINES: Icon = &[&[[4.0, 6.0], [20.0, 6.0]], &[[4.0, 12.0], [20.0, 12.0]], &[[4.0, 18.0], [14.0, 18.0]]];
const SPEED: Icon = &[
    &[
        [4.0, 18.0],
        [3.1, 14.0],
        [4.0, 10.0],
        [6.6, 6.7],
        [10.0, 5.1],
        [14.0, 5.1],
        [17.4, 6.7],
        [20.0, 10.0],
        [20.9, 14.0],
        [20.0, 18.0],
    ],
    &[[12.0, 14.0], [16.0, 9.0]],
];

const SIMULATION: Icon = &[
    &[
        [21.0, 12.0],
        [19.8, 16.5],
        [16.5, 19.8],
        [12.0, 21.0],
        [7.5, 19.8],
        [4.2, 16.5],
        [3.0, 12.0],
        [4.2, 7.5],
        [7.5, 4.2],
        [12.0, 3.0],
        [16.5, 4.2],
        [19.8, 7.5],
        [21.0, 12.0],
    ],
    &[[10.0, 8.0], [16.0, 12.0], [10.0, 16.0], [10.0, 8.0]],
];
const TRAVEL: Icon = &[
    &[[4.0, 19.0], [7.0, 16.0]],
    &[[9.5, 13.5], [12.5, 10.5]],
    &[[15.0, 8.0], [20.0, 3.0]],
    &[[14.0, 3.0], [20.0, 3.0], [20.0, 9.0]],
];
const RETRACTION: Icon =
    &[&[[12.0, 21.0], [12.0, 8.0]], &[[7.0, 13.0], [12.0, 8.0], [17.0, 13.0]], &[[5.0, 4.0], [19.0, 4.0]]];
const NOZZLE: Icon = &[
    &[
        [6.0, 3.0],
        [18.0, 3.0],
        [18.0, 10.0],
        [14.0, 16.0],
        [14.0, 19.0],
        [10.0, 19.0],
        [10.0, 16.0],
        [6.0, 10.0],
        [6.0, 3.0],
    ],
    &[[6.0, 10.0], [18.0, 10.0]],
    &[[12.0, 21.0], [12.0, 23.0]],
];

const FIRST: theme::Solid =
    &[&[[4.0, 5.0], [7.0, 5.0], [7.0, 19.0], [4.0, 19.0]], &[[20.0, 5.0], [20.0, 19.0], [9.0, 12.0]]];
const BACK: theme::Solid =
    &[&[[13.0, 7.0], [13.0, 17.0], [6.0, 12.0]], &[[15.0, 7.0], [18.0, 7.0], [18.0, 17.0], [15.0, 17.0]]];
const PLAY: theme::Solid = &[&[[6.0, 4.0], [20.0, 12.0], [6.0, 20.0]]];
const PAUSE: theme::Solid =
    &[&[[6.0, 4.0], [10.0, 4.0], [10.0, 20.0], [6.0, 20.0]], &[[14.0, 4.0], [18.0, 4.0], [18.0, 20.0], [14.0, 20.0]]];
const NEXT: theme::Solid =
    &[&[[6.0, 7.0], [9.0, 7.0], [9.0, 17.0], [6.0, 17.0]], &[[11.0, 7.0], [18.0, 12.0], [11.0, 17.0]]];
const LAST: theme::Solid =
    &[&[[4.0, 5.0], [15.0, 12.0], [4.0, 19.0]], &[[17.0, 5.0], [20.0, 5.0], [20.0, 19.0], [17.0, 19.0]]];

/// Times as fast as the printer.
const RATES: [u32; 4] = [1, 5, 20, 100];

/// How high what is told about a move is, without its G-code.
const MOVE_HEIGHT: f32 = 174.0;

/// Of the name, the buttons and the text beside a slider of the footer.
const ROW: [f32; 3] = [50.0, 166.0, 176.0];

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Prepare,
    Preview,
}

/// What a pointer on the model does.
#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Move,
    Rotate,
    LayFlat,
}

/// In millimetres, as the printer counts.
struct Bed {
    middle: [f32; 2],
    size: [f32; 2],
}

/// The model follows the pointer.
struct Grabbed {
    /// How high above the bed it was taken.
    height: f32,
    /// From there to the model's middle.
    to_middle: Flat,
}

/// The list of profiles that is open.
struct OpenList {
    kind: &'static str,
    search: String,
    /// Whether what is chosen has been brought into view.
    is_placed: bool,
}

/// All that G-code depends on.
#[derive(Clone, PartialEq)]
struct Wanted {
    /// Counts up with every file opened.
    file: usize,
    placement: Placement,
    choice: Choice,
    changes: Changes,
}

struct Running {
    wanted: Wanted,
    speeds: Speeds,
    since: Instant,
    task: Task,
}

struct Finished {
    wanted: Wanted,
    speeds: Speeds,
    layer_tops: Vec<f32>,
    lines: usize,
    gcode: String,
    took: Duration,
    playback: Playback,
    /// Of the G-code, once it is shown.
    text: Option<Text>,
    /// Whether the view has the lines of the playback.
    is_drawn: bool,
}

pub struct App {
    graphics: RenderState,
    view: View,
    texture: Option<TextureId>,
    camera: Camera,
    arrived: (Sender<Arrived>, Receiver<Arrived>),
    /// As in the file, and as large and turned as it is wanted. Both are on the middle of the bed.
    model: Option<(Model, Model)>,
    wanted: Wanted,
    profiles: Profiles,
    /// The names of the files, and of the brands.
    brands: Vec<(String, String)>,
    brand: String,
    choices: Choices,
    /// The file of profiles that is on its way.
    arriving: Option<String>,
    /// As soon as there are a model and profiles.
    slices_soon: bool,
    running: Option<Running>,
    finished: Option<Finished>,
    error: Option<String>,
    mode: Mode,
    bed: Bed,
    tool: Option<Tool>,
    grabbed: Option<Grabbed>,
    tab: Tab,
    search: String,
    list: Option<OpenList>,
    layer: usize,
    /// When the layer shown last changed.
    playing: Option<Instant>,
    /// Whether the G-code is shown move by move. Then the layer is that of the moment.
    simulates: bool,
    at: At,
    /// Up to when the moves have been played.
    simulating: Option<Instant>,
    rate: u32,
    extras: Extras,
    colors_speed: bool,
    shows_shadow: bool,
    shows_about: bool,
}

impl App {
    /// Opens the file, if there is one.
    pub fn new(context: &eframe::CreationContext<'_>, file: Option<Opened>) -> Result<Self, String> {
        let graphics = context.wgpu_render_state.clone().ok_or("there is no graphics card to draw with")?;
        let arrived = channel();
        theme::install(&context.egui_ctx);

        if let Some(file) = file {
            let _ = arrived.0.send(Arrived::Model(file));
        } else if cfg!(target_arch = "wasm32") {
            files::sample(&context.egui_ctx, &files::SAMPLES[0], arrived.0.clone());
        }

        let remembered = context.storage.and_then(|storage| storage.get_string(REMEMBERED)).unwrap_or_default();
        let mut remembered = remembered.lines().map(str::to_owned);
        let brand = remembered.next().unwrap_or_default();
        let [printer, process, filament] = [(); 3].map(|()| remembered.next().unwrap_or_default());
        let choice = Choice { printer, process, filament };
        let profiles = Profiles::generic();
        let choices = profiles.choose(&choice)?;
        files::load_profiles(&context.egui_ctx, files::BRANDS.into(), arrived.0.clone());

        Ok(Self {
            view: View::new(&graphics.device, [220.0; 2]),
            graphics,
            texture: None,
            camera: Camera::home(Place::ZERO, 90.0),
            arrived,
            model: None,
            wanted: Wanted { file: 0, placement: Placement::default(), choice, changes: Changes::new() },
            profiles,
            brands: vec![(Profiles::GENERIC.into(), Profiles::GENERIC.into())],
            // Until the others are there, this is the only one.
            brand: if brand.is_empty() { Profiles::GENERIC.into() } else { brand },
            choices,
            arriving: Some(files::BRANDS.into()),
            slices_soon: cfg!(target_arch = "wasm32"),
            running: None,
            finished: None,
            error: None,
            mode: Mode::Prepare,
            bed: Bed { middle: [110.0; 2], size: [220.0; 2] },
            tool: None,
            grabbed: None,
            tab: Tab::Strength,
            search: String::new(),
            list: None,
            layer: 0,
            playing: None,
            simulates: false,
            at: At::default(),
            simulating: None,
            rate: 20,
            extras: Extras { travels: true, retractions: false, nozzle: true },
            colors_speed: false,
            shows_shadow: true,
            shows_about: false,
        })
    }

    fn open(&mut self, file: Opened) {
        let model = file.and_then(|(name, bytes)| {
            Model::read(&name, &bytes).map_err(|error| format!("{name} could not be opened: {error}"))
        });

        match model {
            Ok(model) => {
                self.running = None;
                self.view.set_model(&self.graphics.device, &model.mesh.vertices, &model.mesh.triangles);
                self.wanted.file += 1;
                self.wanted.placement = Placement::default();
                self.tool = None;
                self.grabbed = None;
                self.model = Some((model.clone(), model));
                self.finished = None;
                self.error = None;
                self.mode = Mode::Prepare;
                self.look_from(0.72, 0.56);
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn place(&mut self, placement: Placement) {
        let before = std::mem::replace(&mut self.wanted.placement, placement);
        let Some((original, model)) = &mut self.model else { return };

        if (before.scale, before.turn) == (placement.scale, placement.turn) {
            return;
        }

        let height = model.size[2];
        *model = original.placed(&placement);

        if before.scale == placement.scale {
            self.camera.target.z += (model.size[2] - height) / 2.0;
        } else {
            // The model looks as large as before, and the bed smaller or larger.
            let change = placement.scale / before.scale;
            let at = Flat::from(placement.at).extend(0.0);
            self.camera.target = at + (self.camera.target - at) * change;
            self.camera.distance *= change;
        }

        self.view.set_model(&self.graphics.device, &model.mesh.vertices, &model.mesh.triangles);
    }

    /// Puts all of the model in view.
    fn look_from(&mut self, turn: f32, tilt: f32) {
        let size = self.model.as_ref().map_or([120.0, 120.0, 0.0], |(_, model)| model.size);
        let radius = Place::from(size).length() / 2.0;
        let [x, y] = self.wanted.placement.at;
        self.camera = Camera { turn, tilt, ..Camera::home(Place::new(x, y, size[2] / 2.0), radius.max(5.0) * 1.2) };
    }

    fn slice(&mut self, context: &egui::Context) {
        let (Some((_, model)), Ok(plan)) = (&self.model, &self.choices.plan) else { return };

        match settings::change(plan, &self.wanted.changes) {
            Ok(plan) => {
                self.error = None;
                self.running = Some(Running {
                    wanted: self.wanted.clone(),
                    speeds: plan.gcode.speeds,
                    since: Instant::now(),
                    task: Task::start(context, model.moved(self.wanted.placement.at), &plan),
                });
            }
            Err(error) => self.error = Some(format!("Could not slice: {error}")),
        }
    }

    /// Asks for a file of profiles.
    fn load(&mut self, context: &egui::Context, name: String) {
        self.arriving = Some(name.clone());
        files::load_profiles(context, name, self.arrived.0.clone());
    }

    /// First comes the list of brands, then the filaments that they share, and then the brand that is wanted.
    fn open_profiles(&mut self, context: &egui::Context, name: &str, bytes: Result<Vec<u8>, String>) {
        // Something else has been chosen since.
        if self.arriving.as_deref() != Some(name) {
            return;
        }

        self.arriving = None;
        let opened = bytes.and_then(|bytes| match name {
            files::BRANDS => {
                self.brands = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
                Ok(Some(Brand::FILAMENT_LIBRARY.into()))
            }
            Brand::FILAMENT_LIBRARY => {
                self.profiles.open_library(&bytes)?;
                let is_there = |id: &str| self.brands.iter().any(|brand| brand.0 == id);

                if !is_there(&self.brand) {
                    self.brand = if is_there(USUAL_BRAND) { USUAL_BRAND } else { &self.brands[0].0 }.into();
                }

                Ok(Some(self.brand.clone()))
            }
            _ => {
                self.profiles.open(name, &bytes)?;
                self.choose(&self.wanted.choice.clone());
                Ok(None)
            }
        });

        match opened {
            Ok(Some(next)) => self.load(context, next),
            Ok(None) => {}
            // On a computer they may just not be there.
            Err(_) if name == files::BRANDS && cfg!(not(target_arch = "wasm32")) => {}
            Err(error) => self.error = Some(format!("Could not open the profiles: {error}")),
        }
    }

    fn choose(&mut self, wanted: &Choice) {
        match self.profiles.choose(wanted) {
            Ok(choices) => {
                // What was changed was in another process.
                if choices.chosen.process != self.choices.chosen.process {
                    self.wanted.changes.clear();
                }

                match &choices.plan {
                    Ok(plan) => {
                        let (low, high) = plan.settings.bed();
                        let size = [0, 1].map(|axis| (high[axis] - low[axis]) as f32);
                        let middle = [0, 1].map(|axis| (high[axis] + low[axis]) as f32 / 2.0);
                        self.bed = Bed { middle, size };
                        self.view.set_bed(&self.graphics.device, size);
                        self.error = None;
                    }
                    Err(error) => self.error = Some(format!("Could not use these profiles: {error}")),
                }

                self.wanted.choice = choices.chosen.clone();
                self.choices = choices;
            }
            Err(error) => self.error = Some(format!("Could not use these profiles: {error}")),
        }
    }

    /// Takes what has been sent since the last picture.
    fn receive(&mut self, context: &egui::Context) {
        while let Ok(arrived) = self.arrived.1.try_recv() {
            match arrived {
                Arrived::Model(file) => self.open(file),
                Arrived::Profiles(name, bytes) => self.open_profiles(context, &name, bytes),
            }
        }

        for file in context.input_mut(|input| std::mem::take(&mut input.raw.dropped_files)) {
            files::read_dropped(context, file, self.arrived.0.clone());
        }

        if self.slices_soon && self.model.is_some() && self.arriving.is_none() {
            self.slices_soon = false;

            // Slicing would hide what went wrong.
            if self.error.is_none() {
                self.slice(context);
            }
        }

        let Some(result) = self.running.as_ref().and_then(|running| running.task.result()) else { return };
        let Some(running) = self.running.take() else { return };

        match result {
            Ok(sliced) => {
                let layers = sliced.lines.layer_count();
                let showed_all = self.finished.as_ref().is_none_or(|finished| self.layer >= finished.layer_tops.len());

                let layer = if showed_all { layers } else { self.layer.min(layers) };
                self.finished = Some(Finished {
                    wanted: running.wanted,
                    speeds: running.speeds,
                    layer_tops: sliced.layer_tops,
                    lines: sliced.lines.len(),
                    gcode: sliced.gcode,
                    took: running.since.elapsed(),
                    playback: sliced.playback,
                    text: None,
                    is_drawn: false,
                });
                self.view.set_print(&self.graphics.device, None);
                self.show_layer(layer);
                self.playing = None;
                self.view.set_lines(&self.graphics.device, sliced.lines);
                self.mode = Mode::Preview;
            }
            Err(error) => self.error = Some(format!("Could not slice: {error}")),
        }
    }

    /// All of it, and nothing above.
    fn show_layer(&mut self, layer: usize) {
        self.layer = layer;
        self.simulating = None;

        if let (Some(finished), Some(index)) = (&self.finished, layer.checked_sub(1)) {
            self.at = At { done: finished.playback.layer(index).end, into: 0.0 };
        }
    }

    /// To just after so many moves of the print.
    fn show_moves(&mut self, done: usize) {
        let most = self.finished.as_ref().map_or(0, |finished| finished.playback.steps().len());
        self.at = At { done: done.min(most), into: 0.0 };
        self.playing = None;
        self.simulating = None;
    }

    fn step_back(&mut self) {
        // What has begun is undone first.
        self.show_moves(if self.at.into > 0.0 { self.at.done } else { self.at.done.saturating_sub(1) });
    }

    fn simulate(&mut self, is_on: bool) {
        self.simulates = is_on;
        self.playing = None;
        // Without the simulation, a layer is always whole.
        self.show_layer(self.layer.max(1));
    }

    fn play_or_pause(&mut self) {
        let Some(finished) = &self.finished else { return };

        if self.simulating.take().is_none() {
            self.playing = None;
            self.simulating = Some(Instant::now());

            if self.at.done >= finished.playback.steps().len() {
                self.at = At::default();
            }
        }
    }

    fn play_or_pause_layers(&mut self) {
        let Some(finished) = &self.finished else { return };
        let layers = finished.layer_tops.len();

        if self.playing.take().is_none() {
            self.show_layer(if self.layer >= layers { 1 } else { self.layer });
            self.playing = Some(Instant::now());
        }
    }

    /// Space plays, and the arrows go from move to move, unless something else has the keyboard.
    fn use_keys(&mut self, context: &egui::Context) {
        if self.mode != Mode::Preview || self.finished.is_none() || context.memory(|memory| memory.focused().is_some())
        {
            return;
        }

        let pressed = |key| context.input(|input| input.key_pressed(key));

        match (pressed(Key::Space), self.simulates) {
            (true, true) => self.play_or_pause(),
            (true, false) => self.play_or_pause_layers(),
            _ => {}
        }

        if self.simulates && pressed(Key::ArrowLeft) {
            self.step_back();
        }

        if self.simulates && pressed(Key::ArrowRight) {
            self.show_moves(self.at.done + 1);
        }
    }

    fn play(&mut self, context: &egui::Context) {
        const STEP: Duration = Duration::from_millis(50);
        /// A page that was hidden goes on from where it was.
        const LONGEST: f64 = 0.25;

        if self.mode != Mode::Preview {
            (self.playing, self.simulating) = (None, None);
        }

        let Some(finished) = &self.finished else { return };

        if let Some(last) = self.simulating {
            let seconds = last.elapsed().as_secs_f64().min(LONGEST) * f64::from(self.rate);
            self.at = finished.playback.later(self.at, seconds);
            self.simulating = (self.at.done < finished.playback.steps().len()).then(Instant::now);
            context.request_repaint();
        }

        if let Some(last) = self.playing {
            if self.layer >= finished.layer_tops.len() {
                self.playing = None;
            } else if last.elapsed() >= STEP {
                self.show_layer(self.layer + 1);
                self.playing = Some(Instant::now());
            }

            context.request_repaint_after(STEP);
        }

        if let (true, Some(finished)) = (self.simulates, &self.finished) {
            self.layer = finished.playback.layer_at(self.at) + 1;
        }
    }

    /// What the view shows, which may have to get the lines of the G-code first.
    fn shown(&mut self, pixels_per_point: f32) -> Shown {
        let (Mode::Preview, Some(finished)) = (self.mode, &mut self.finished) else { return Shown::Model };
        let top = |layer: usize| layer.checked_sub(1).map_or(0.0, |last| finished.layer_tops[last]);
        // Of a model that has been turned since, the rest does not go with the lines.
        let shadow_above = (self.shows_shadow
            && self.layer < finished.layer_tops.len()
            && finished.wanted.placement == self.wanted.placement)
            .then(|| top(self.layer));

        if !self.simulates && !self.colors_speed {
            return Shown::Lines { layers: self.layer, shadow_above };
        }

        if !finished.is_drawn {
            self.view.set_print(&self.graphics.device, Some(&finished.playback.print()));
            finished.is_drawn = true;
        }

        let extras =
            if self.simulates { self.extras } else { Extras { travels: false, retractions: false, nozzle: false } };
        let pale_below = (top(self.layer) + top(self.layer.saturating_sub(1))) / 2.0;

        Shown::Print {
            moment: Moment {
                dot: 7.0 * pixels_per_point,
                pale_below: (self.simulates && !self.colors_speed).then_some(pale_below),
                colors_speed: self.colors_speed,
                ..finished.playback.moment(self.at, extras)
            },
            shadow_above,
        }
    }

    /// The 3D view, behind everything. The model is in the middle of `free`, where no panel is.
    fn show_view(&mut self, ui: &mut Ui, look: &Look, rect: Rect, free: Rect) {
        let response = ui.interact(rect, ui.scope_id().with("view"), Sense::click_and_drag());
        let largest = self.graphics.device.limits().max_texture_dimension_2d as f32;
        let size = (rect.size() * ui.pixels_per_point()).round();
        let shift = (free.center() - rect.center()) / rect.size() * 2.0;
        let shown = self.shown(ui.pixels_per_point());
        let mut picture = Picture {
            size: [size.x.clamp(1.0, largest) as u32, size.y.clamp(1.0, largest) as u32],
            camera: self.camera,
            shift: Flat::new(shift.x, -shift.y),
            palette: look.palette(),
            shown,
            model_at: self.wanted.placement.at.into(),
        };
        let face = self.use_tool(ui, &response, rect, &picture);

        let moved = response.drag_delta();
        let moved = Flat::new(moved.x, moved.y);

        if self.grabbed.is_some() {
            // The model moves, and not the camera.
        } else if response.dragged_by(PointerButton::Primary) && !ui.input(|input| input.modifiers.shift) {
            self.camera.orbit(moved);
        } else if response.dragged() {
            self.camera.pan(moved, rect.height());
        }

        if response.hovered() {
            let (scroll, pinch) = ui.input(|input| (input.smooth_scroll_delta().y, input.zoom_delta()));
            self.camera.zoom((scroll * 0.003).exp() * pinch);
        }

        picture.camera = self.camera;
        picture.model_at = self.wanted.placement.at.into();
        let before = self.view.texture().map(|texture| texture.size());
        self.view.draw(&self.graphics.device, &self.graphics.queue, &picture);

        let Some(texture) = self.view.texture() else { return };

        if self.texture.is_none() || before != Some(texture.size()) {
            let part = texture.create_view(&Default::default());
            let filter = crabslicer_view::wgpu::FilterMode::Linear;
            let mut renderer = self.graphics.renderer.write();

            match self.texture {
                Some(id) => {
                    renderer.update_egui_texture_from_wgpu_texture(&self.graphics.device, &part, filter, id);
                }
                None => self.texture = Some(renderer.register_native_texture(&self.graphics.device, &part, filter)),
            }
        }

        if let Some(texture) = self.texture {
            let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter().image(texture, rect, whole, Color32::WHITE);
        }

        if let (Some(face), Some((_, model))) = (face, &self.model) {
            let mut mesh = egui::Mesh::default();
            let corners = face.triangles.iter().flat_map(|&triangle| place::corners(&model.mesh, triangle));

            for corner in corners {
                let found = picture.find(corner + picture.model_at.extend(0.0)).unwrap_or(Flat::ZERO);
                mesh.indices.push(mesh.vertices.len() as u32);
                mesh.colored_vertex(
                    rect.center() + vec2(found.x, -found.y) * rect.size() / 2.0,
                    look.accent.gamma_multiply(0.6),
                );
            }

            ui.painter().add(mesh);
        }

        if self.model.is_none() {
            let (text, font) = ("Open a model, or drop an STL or OBJ file here", FontId::proportional(17.0));
            ui.painter().text(free.center(), Align2::CENTER_CENTER, text, font, look.dim);
        }
    }

    /// Moves the model, or lays it flat. Gives the side under the pointer that it can be laid on.
    fn use_tool(&mut self, ui: &Ui, response: &egui::Response, rect: Rect, picture: &Picture) -> Option<place::Face> {
        let tool = self.tool.filter(|_| self.mode == Mode::Prepare);
        let model = self.model.as_ref().map(|(_, model)| model.clone());
        let (Some(tool @ (Tool::Move | Tool::LayFlat)), Some(model)) = (tool, model) else {
            self.grabbed = None;
            return None;
        };
        let at = Flat::from(self.wanted.placement.at);
        let ray = |pointer: egui::Pos2| {
            let place = (pointer - rect.center()) / rect.size() * 2.0;
            picture.ray(Flat::new(place.x, -place.y))
        };
        let pick = |pointer| {
            let (eye, direction) = ray(pointer);
            let (triangle, found) = place::pick(&model.mesh, eye - at.extend(0.0), direction)?;
            Some((triangle, found, direction))
        };

        if tool == Tool::LayFlat {
            // Not while the camera turns.
            let pointer = response.hover_pos().filter(|_| !response.dragged())?;
            let (triangle, _, direction) = pick(pointer)?;
            let face = place::face(&model.mesh, triangle, direction);
            ui.set_cursor_icon(if face.is_some() { CursorIcon::PointingHand } else { CursorIcon::NotAllowed });

            if response.clicked() {
                match face {
                    Some(face) => {
                        self.error = None;
                        self.place(self.wanted.placement.laid_on(face.normal));
                    }
                    None => {
                        self.error = Some("The model cannot lie on that side: another part sticks out further".into())
                    }
                }

                return None;
            }

            return face;
        }

        if response.drag_started_by(PointerButton::Primary) {
            let found = ui.input(|input| input.pointer.press_origin()).and_then(pick);
            self.grabbed = found.map(|(_, found, _)| Grabbed { height: found.z, to_middle: -found.truncate() });
        } else if !response.dragged() {
            self.grabbed = None;
        }

        if let Some(grabbed) = &self.grabbed {
            ui.set_cursor_icon(CursorIcon::Grabbing);
            let (eye, direction) = ray(response.interact_pointer_pos()?);
            let distance = (grabbed.height - eye.z) / direction.z;

            // Not towards the sky.
            if distance.is_finite() && distance > 0.0 {
                let most = Flat::from(self.bed.size);
                let to = (eye + direction * distance).truncate() + grabbed.to_middle;
                let at = to.clamp(-most, most).to_array();
                self.place(Placement { at, ..self.wanted.placement });
                ui.ctx().request_repaint();
            }
        } else if response.hover_pos().and_then(pick).is_some() {
            ui.set_cursor_icon(CursorIcon::Grab);
        }

        None
    }

    /// Whether some of the model is beside the bed.
    fn is_outside(&self) -> bool {
        self.model.as_ref().is_some_and(|(_, model)| {
            (0..2).any(|axis| {
                self.wanted.placement.at[axis].abs() + model.size[axis] / 2.0 > self.bed.size[axis] / 2.0 + 0.01
            })
        })
    }

    fn show_bar(&mut self, ui: &mut Ui, look: &Look, rect: Rect) {
        ui.interact(rect, ui.scope_id().with("bar"), Sense::click_and_drag());
        ui.painter().rect_filled(rect, 0.0, look.bar);
        ui.scope_builder(UiBuilder::new().max_rect(rect.shrink2(vec2(14.0, 4.0))), |ui| {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                theme::logo(ui, 20.0);
                ui.label(RichText::new("CrabSlicer").color(look.bar_accent).heading());
                ui.add_space(10.0);

                if let Some((model, _)) = &self.model {
                    ui.label(RichText::new(&model.name).color(look.bar_ink));
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let is_dark = ui.ctx().theme() == Theme::Dark;
                    let (name, other) = if is_dark { ("Light", Theme::Light) } else { ("Dark", Theme::Dark) };

                    if ui.button(name).on_hover_text("Change the colors").clicked() {
                        ui.ctx().set_theme(other);
                    }

                    if ui.button("About").clicked() {
                        self.shows_about ^= true;
                    }
                });
            });
        });
    }

    fn show_modes(&mut self, ui: &mut Ui, look: &Look, rect: Rect) {
        theme::panel(ui, look, "modes", rect, vec2(6.0, 6.0), |ui| {
            let whole = ui.max_rect();
            let width = (whole.width() - 6.0) / 2.0;

            for (index, (mode, icon, name)) in
                [(Mode::Prepare, BOX, "Prepare"), (Mode::Preview, LAYERS, "Preview")].into_iter().enumerate()
            {
                let corner = whole.min + vec2(index as f32 * (width + 6.0), 0.0);
                let rect = Rect::from_min_size(corner, vec2(width, whole.height()));
                let response = ui.interact(rect, ui.scope_id().with(name), Sense::click());
                let is_chosen = self.mode == mode;

                response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, is_chosen, name));

                if is_chosen {
                    ui.painter().rect_filled(rect, 6.0, look.chosen);
                    let line = Rect::from_min_size(rect.min + vec2(6.0, 0.0), vec2(width - 12.0, 3.0));
                    ui.painter().rect_filled(line, 1.5, look.accent);
                } else if response.hovered() {
                    ui.painter().rect_filled(rect, 6.0, look.hover);
                }

                theme::draw_icon(ui, icon, rect.center() - vec2(0.0, 12.0), 25.0, look.ink);
                let place = rect.center() + vec2(0.0, 18.0);
                ui.painter().text(place, Align2::CENTER_CENTER, name, FontId::proportional(15.0), look.ink);
                theme::focus_ring(ui, look, &response);

                if response.clicked() {
                    if mode == Mode::Prepare || self.finished.is_some() {
                        self.mode = mode;
                    } else if self.running.is_none() {
                        self.slice(ui.ctx());
                    }
                }
            }
        });
    }

    fn show_tools(&mut self, ui: &mut Ui, look: &Look, rect: Rect) {
        let group = |ui: &mut Ui, name: &str, add: &mut dyn FnMut(&mut Ui)| {
            ui.vertical(|ui| {
                let tools = ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    add(ui);
                });
                let place = pos2(tools.response.rect.center().x, ui.max_rect().bottom());
                let font = TextStyle::Small.resolve(ui.style());
                ui.painter().text(place, Align2::CENTER_BOTTOM, name, font, look.dim);
            });
            ui.separator();
        };

        theme::panel(ui, look, "tools", rect, vec2(10.0, 6.0), |ui| {
            ui.horizontal_top(|ui| match self.mode {
                Mode::Prepare => {
                    group(ui, "Model", &mut |ui| {
                        if theme::tool(ui, look, OPEN, "Open", false, true).clicked() {
                            files::open(ui.ctx(), self.arrived.0.clone());
                        }

                        let samples = theme::tool(ui, look, BOX, "Samples", false, true);

                        egui::Popup::menu(&samples).show(|ui| {
                            for sample in &files::SAMPLES {
                                if ui.button(sample.name).clicked() {
                                    files::sample(ui.ctx(), sample, self.arrived.0.clone());
                                }
                            }
                        });
                    });
                    group(ui, "Transform", &mut |ui| {
                        for (tool, icon, name) in [
                            (Tool::Move, MOVE, "Move"),
                            (Tool::Rotate, ROTATE, "Rotate"),
                            (Tool::LayFlat, LAY_FLAT, "Lay flat"),
                        ] {
                            let is_chosen = self.tool == Some(tool);

                            if theme::tool(ui, look, icon, name, is_chosen, self.model.is_some()).clicked() {
                                self.tool = (!is_chosen).then_some(tool);
                            }
                        }
                    });
                    group(ui, "Plate", &mut |ui| {
                        theme::tool(ui, look, ARRANGE, "Arrange", false, false).on_hover_text("Not yet");
                    });
                }
                Mode::Preview => {
                    group(ui, "Color by", &mut |ui| {
                        if theme::tool(ui, look, LINES, "Line type", !self.colors_speed, true).clicked() {
                            self.colors_speed = false;
                        }

                        if theme::tool(ui, look, SPEED, "Speed", self.colors_speed, true).clicked() {
                            self.colors_speed = true;
                        }
                    });
                    group(ui, "Show", &mut |ui| {
                        if theme::tool(ui, look, BOX, "Whole model", self.shows_shadow, true).clicked() {
                            self.shows_shadow ^= true;
                        }
                    });
                    group(ui, "G-code", &mut |ui| {
                        let simulation = theme::tool(ui, look, SIMULATION, "Simulation", self.simulates, true);

                        if simulation.on_hover_text("Play the G-code move by move").clicked() {
                            self.simulate(!self.simulates);
                        }

                        if self.simulates {
                            for (icon, name, is_shown) in [
                                (TRAVEL, "Travel", &mut self.extras.travels),
                                (RETRACTION, "Retractions", &mut self.extras.retractions),
                                (NOZZLE, "Nozzle", &mut self.extras.nozzle),
                            ] {
                                if theme::tool(ui, look, icon, name, *is_shown, true).clicked() {
                                    *is_shown ^= true;
                                }
                            }
                        }
                    });
                }
            });
        });
    }

    /// The brand, and what it has. Something else may have to go with a new choice.
    fn show_profiles(&mut self, ui: &mut Ui, look: &Look) {
        let brands: Vec<String> = self.brands.iter().map(|brand| brand.1.clone()).collect();
        let brand = self.brands.iter().find(|brand| brand.0 == self.brand).map_or("", |brand| &brand.1);

        if let Some(index) = show_list(ui, look, &mut self.list, "Brand", brand, &brands) {
            self.brand = self.brands[index].0.clone();
            self.load(ui.ctx(), self.brand.clone());
        }

        let Choices { printers, processes, filaments, chosen, .. } = &self.choices;
        let mut wanted = chosen.clone();

        for (kind, names, chosen) in [
            ("Printer", printers, &mut wanted.printer),
            ("Process", processes, &mut wanted.process),
            ("Filament", filaments, &mut wanted.filament),
        ] {
            if let Some(index) = show_list(ui, look, &mut self.list, kind, chosen, names) {
                *chosen = names[index].clone();
            }
        }

        if wanted != self.choices.chosen {
            self.choose(&wanted);
        }
    }

    fn show_settings(&mut self, ui: &mut Ui, look: &Look, rect: Rect) {
        theme::panel(ui, look, "settings", rect, vec2(12.0, 10.0), |ui| {
            self.show_profiles(ui, look);
            ui.separator();

            let Ok(plan) = &self.choices.plan else {
                ui.label(RichText::new("There is no printing with these profiles yet.").color(look.dim));
                return;
            };
            let changes = &mut self.wanted.changes;

            ui.add(TextEdit::singleline(&mut self.search).hint_text("Search settings").desired_width(f32::INFINITY));
            let search = self.search.trim().to_lowercase();

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;

                for tab in Tab::ALL {
                    if theme::tab(ui, look, tab.name(), search.is_empty() && self.tab == tab).clicked() {
                        self.tab = tab;
                        self.search.clear();
                    }
                }
            });
            ui.separator();

            let footer = if changes.is_empty() { 0.0 } else { 42.0 };
            let height = ui.available_height() - footer;

            ScrollArea::vertical().max_height(height).min_scrolled_height(height).auto_shrink(false).show(ui, |ui| {
                let rows = ROWS
                    .iter()
                    .filter(|row| if search.is_empty() { row.tab == self.tab } else { row.matches(&search) });
                let mut last = None;

                for row in rows {
                    if last != Some((row.tab, row.group)) {
                        let tab = if search.is_empty() { String::new() } else { format!("{}: ", row.tab.name()) };
                        ui.add_space(if last.is_some() { 8.0 } else { 0.0 });
                        ui.heading(format!("{tab}{}", row.group));
                        last = Some((row.tab, row.group));
                    }

                    show_row(ui, look, row, &plan.settings, changes);
                }

                if last.is_none() {
                    ui.label(RichText::new("No setting has that name.").color(look.dim));
                }

                if search.is_empty() && !plan.changes.is_empty() {
                    ui.add_space(8.0);
                    ui.separator();
                    egui::CollapsingHeader::new(format!("Not as the profile says ({})", plan.changes.len())).show(
                        ui,
                        |ui| {
                            for change in &plan.changes {
                                ui.label(RichText::new(*change).color(look.dim));
                            }
                        },
                    );
                }
            });

            let count = changes.len();

            if count > 0 {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(format!("{count} {} changed", if count == 1 { "setting" } else { "settings" }));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Reset").clicked() {
                            changes.clear();
                        }
                    });
                });
            }
        });
    }

    fn show_object(&mut self, ui: &mut Ui, look: &Look, corner: egui::Pos2) {
        let Some((_, model)) = &self.model else { return };
        let (name, size) = (model.name.clone(), model.size);
        let rows = match self.tool {
            None => 0,
            Some(Tool::Move) => 3,
            Some(Tool::Rotate) => 4,
            Some(Tool::LayFlat) => 1,
        };
        let rect = Rect::from_min_size(corner - vec2(236.0, 0.0), vec2(236.0, 128.0 + 36.0 * rows as f32));
        let mut placement = self.wanted.placement;
        let number = |ui: &mut Ui, value: &mut f32, unit: &str, width: f32| {
            let least = usize::from(unit == " mm");
            let number = DragValue::new(value).suffix(unit).speed(0.5).min_decimals(least).max_decimals(1);
            let number = number.custom_parser(|text| text.trim().replace(',', ".").parse().ok());
            ui.add_sized([width, 28.0], number).changed()
        };
        let row = |ui: &mut Ui, name: &str, add: &mut dyn FnMut(&mut Ui)| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(name).color(look.dim));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| add(ui));
            });
        };

        theme::panel(ui, look, "object", rect, vec2(12.0, 10.0), |ui| {
            ui.add(egui::Label::new(RichText::new(name).heading()).truncate());
            row(ui, "Size", &mut |ui| {
                ui.label(format!("{:.1} × {:.1} × {:.1} mm", size[0], size[1], size[2]));
            });
            row(ui, "Scale", &mut |ui| {
                if number(ui, &mut placement.scale, " %", 90.0) {
                    placement.scale = placement.scale.clamp(1.0, 2000.0);
                }
            });

            match self.tool {
                None => {}
                Some(Tool::Move) => {
                    // As the printer counts, and not from the middle.
                    for (axis, name) in ["X", "Y"].into_iter().enumerate() {
                        row(ui, name, &mut |ui| {
                            let mut value = placement.at[axis] + self.bed.middle[axis];

                            if number(ui, &mut value, " mm", 90.0) {
                                placement.at[axis] = value - self.bed.middle[axis];
                            }
                        });
                    }

                    row(ui, "", &mut |ui| {
                        if ui.add_sized([90.0, 28.0], egui::Button::new("Center")).clicked() {
                            placement.at = [0.0; 2];
                        }
                    });
                }
                Some(Tool::Rotate) => {
                    for (axis, name) in ["X", "Y", "Z"].into_iter().enumerate() {
                        row(ui, name, &mut |ui| {
                            number(ui, &mut placement.turn[axis], "°", 72.0);

                            for (text, degrees) in [("+90", 90.0), ("-90", -90.0)] {
                                if ui.add_sized([44.0, 28.0], egui::Button::new(text)).clicked() {
                                    placement = placement.turned(axis, degrees);
                                }
                            }
                        });
                    }

                    row(ui, "", &mut |ui| {
                        if ui.add_sized([90.0, 28.0], egui::Button::new("Reset")).clicked() {
                            placement.turn = [0.0; 3];
                        }
                    });
                }
                Some(Tool::LayFlat) => {
                    ui.label(RichText::new("Click the side to put on the bed").color(look.dim));
                }
            }
        });

        if placement != self.wanted.placement {
            self.place(placement);
        }
    }

    /// Gives where it ends, which is at `lowest` or above. What there is no room for can be scrolled to.
    fn show_legend(&mut self, ui: &mut Ui, look: &Look, corner: egui::Pos2, lowest: f32) -> f32 {
        let Some(finished) = &self.finished else { return corner.y };
        let extras = self.extras;
        let rows = [
            (self.simulates && extras.travels, look.travel, "Travel"),
            (self.simulates && extras.retractions, look.error, "Retraction"),
        ];
        let rows: Vec<_> = rows.into_iter().filter(|row| row.0).collect();
        let height = if self.colors_speed { 168.0 } else { 322.0 } + 24.0 * rows.len() as f32;
        let rect = Rect::from_min_size(corner - vec2(236.0, 0.0), vec2(236.0, height.min(lowest - corner.y)));
        let speeds = &finished.speeds;
        let kinds = [
            (LineKind::OuterWall, "Outer wall", speeds.outer_wall),
            (LineKind::InnerWall, "Inner wall", speeds.inner_wall),
            (LineKind::Overhang, "Overhang wall", speeds.outer_wall),
            (LineKind::Sparse, "Sparse infill", speeds.sparse),
            (LineKind::Solid, "Internal solid infill", speeds.solid),
            (LineKind::Top, "Top surface", speeds.top),
            (LineKind::Bottom, "Bottom surface", speeds.solid),
            (LineKind::Bridge, "Bridge", speeds.bridge),
        ];
        let show = |ui: &mut Ui, color, size: egui::Vec2, name: &str, speed: Option<f64>| {
            ui.horizontal(|ui| {
                let (swatch, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                ui.painter().rect_filled(Rect::from_center_size(swatch.center(), size), 4.0, color);
                ui.label(name);

                if let Some(speed) = speed {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(format!("{speed:.0} mm/s")).color(look.dim));
                    });
                }
            });
        };

        theme::panel(ui, look, "legend", rect, vec2(14.0, 10.0), |ui| {
            ScrollArea::vertical().show(ui, |ui| {
                ui.heading(if self.colors_speed { "Speeds in the G-code" } else { "Line types" });
                ui.spacing_mut().interact_size.y = 18.0;

                if self.colors_speed {
                    let (scale, _) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
                    theme::speed_scale(ui, scale);
                    let fastest = finished.playback.fastest;

                    ui.columns(3, |columns| {
                        let label = |text: String| RichText::new(text).color(look.dim);
                        columns[0].label(label("0".into()));
                        columns[1].vertical_centered(|ui| ui.label(label(format!("{:.0}", fastest / 2.0))));
                        columns[2].with_layout(Layout::right_to_left(Align::Min), |ui| {
                            ui.label(label(format!("{fastest:.0} mm/s")));
                        });
                    });
                } else {
                    for (kind, name, speed) in kinds {
                        show(ui, theme::line_color(kind), vec2(14.0, 14.0), name, Some(speed));
                    }
                }

                for (_, color, name) in rows {
                    let is_travel = name == "Travel";
                    let size = if is_travel { vec2(14.0, 3.0) } else { vec2(8.0, 8.0) };
                    show(ui, color, size, name, is_travel.then_some(speeds.travel));
                }

                ui.separator();
                let took = finished.took.as_secs_f32();
                let count = thousands(finished.lines);

                for text in [
                    format!("Print time {}, without heating up", clock(finished.playback.time())),
                    format!("{count} lines, sliced in {took:.1} s"),
                    "Not tried on a printer yet. Look through the G-code first.".into(),
                ] {
                    ui.label(RichText::new(text).color(look.dim).small());
                }
            });
        });

        rect.bottom()
    }

    /// The move that the printer is on, and its place in the G-code.
    fn show_move(&mut self, ui: &mut Ui, look: &Look, rect: Rect) {
        /// Below the G-code.
        const MARGIN: f32 = 10.0;
        const LINE: f32 = 17.0;
        let Some(finished) = &mut self.finished else { return };
        let playback = &finished.playback;
        let step = playback.step(self.at);
        let layer = playback.layer(playback.layer_at(self.at));
        let [x, y, z] = playback.printer_place(playback.nozzle(self.at));
        let number = self.at.done + usize::from(self.at.into > 0.0);
        let (size, flow) = match step.line_size() {
            Some(([width, height], flow)) => (format!("{width:.2} × {height:.2} mm"), format!("{flow:.1} mm³/s")),
            None => ("None".into(), "None".into()),
        };
        let color = match step.group() {
            Group::Line(kind) => theme::line_color(kind),
            Group::Travel => look.travel,
            Group::Retraction => look.error,
            Group::Still => look.dim,
        };
        // As many lines as there is room for.
        let count = ((rect.height() - MOVE_HEIGHT - MARGIN) / LINE).floor().clamp(0.0, 6.0);
        let height = if count > 0.0 { MOVE_HEIGHT + MARGIN + count * LINE } else { MOVE_HEIGHT.min(rect.height()) };
        let rect = Rect::from_min_size(rect.min, vec2(rect.width(), height));

        if height < 40.0 {
            return;
        }

        theme::panel(ui, look, "move", rect, vec2(14.0, 10.0), |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.spacing_mut().interact_size.y = 18.0;
            ui.horizontal(|ui| {
                let (swatch, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                ui.painter().rect_filled(swatch, 4.0, color);
                ui.heading(step.name());
            });

            for (name, value) in [
                ("Speed", format!("{:.0} mm/s", step.speed)),
                ("Flow", flow),
                ("Line", size),
                ("Fan", format!("{} %", step.fan)),
                ("X, Y, Z", format!("{x:.1}, {y:.1}, {z:.1}")),
                ("Move", format!("{} of {}", thousands(number.saturating_sub(layer.start)), thousands(layer.len()))),
            ] {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(name).color(look.dim));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(value));
                });
            }

            if count == 0.0 {
                return;
            }

            ui.separator();
            let text = finished.text.get_or_insert_with(|| Text::new(&finished.gcode));
            let current = (step.line as usize).saturating_sub(1);
            let first = current.saturating_sub((count as usize / 2).min(2));
            let (place, _) = ui.allocate_exact_size(vec2(ui.available_width(), count * LINE), Sense::hover());

            for (index, line) in text.lines(&finished.gcode, first).take(count as usize).enumerate() {
                let corner = place.min + vec2(-6.0, index as f32 * LINE);
                let row = Rect::from_min_size(corner, vec2(place.width() + 12.0, LINE));
                let is_current = step.line > 0 && first + index == current;

                if is_current {
                    ui.painter().rect_filled(row, 4.0, look.chosen);
                }

                let color = if is_current { look.ink } else { look.dim };
                let painter = ui.painter().with_clip_rect(row.shrink2(vec2(6.0, 0.0)));
                painter.text(
                    row.left_center() + vec2(6.0, 0.0),
                    Align2::LEFT_CENTER,
                    line,
                    FontId::monospace(11.0),
                    color,
                );
            }
        });
    }

    fn show_cameras(&mut self, ui: &mut Ui, look: &Look, free: Rect) {
        use std::f32::consts::FRAC_PI_2;
        let size = vec2(244.0, 38.0);
        // Beside the move, where that reaches as far down.
        let most = free.right() - if self.mode == Mode::Preview && self.simulates { 236.0 + GAP } else { 0.0 };
        let middle = free.center().x.min(most - size.x / 2.0);
        let rect = Rect::from_center_size(pos2(middle, free.bottom() - size.y / 2.0), size);

        theme::panel(ui, look, "cameras", rect, vec2(5.0, 5.0), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;

                for (name, turn, tilt) in
                    [("Home", 0.72, 0.56), ("Top", 0.0, FRAC_PI_2), ("Front", 0.0, 0.0), ("Right", FRAC_PI_2, 0.0)]
                {
                    if ui.add_sized([57.0, 28.0], egui::Button::new(name).frame_when_inactive(false)).clicked() {
                        self.look_from(turn, tilt);
                    }
                }
            });
        });
    }

    fn show_footer(&mut self, ui: &mut Ui, look: &Look, rect: Rect) {
        theme::panel(ui, look, "footer", rect, vec2(14.0, 8.0), |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let is_fresh = self.finished.as_ref().is_some_and(|finished| finished.wanted == self.wanted);

                if self.running.is_some() {
                    if theme::main_button(ui, look, "Cancel").clicked() {
                        self.running = None;
                    }
                } else if self.model.is_some() {
                    if self.mode == Mode::Preview && is_fresh {
                        if theme::main_button(ui, look, "Save G-code").clicked() {
                            self.save_gcode();
                        }
                    } else {
                        let text = if self.mode == Mode::Preview { "Slice again" } else { "Slice plate" };

                        if theme::main_button(ui, look, text).clicked() {
                            self.slice(ui.ctx());
                        }
                    }
                }

                let is_quiet = self.running.is_none() && self.error.is_none();

                if let (Mode::Preview, Some(finished), true) = (self.mode, &self.finished, is_quiet) {
                    let layers = finished.layer_tops.len();
                    let top = self.layer.checked_sub(1).map_or(0.0, |last| finished.layer_tops[last]);

                    if !self.simulates {
                        self.show_layers(ui, look, layers, top);
                        return;
                    }

                    let whole = ui.available_rect_before_wrap();
                    let (upper, lower) = whole.split_top_bottom_at_fraction(0.5);
                    let row = |rect| UiBuilder::new().max_rect(rect).layout(Layout::right_to_left(Align::Center));
                    ui.scope_builder(row(upper), |ui| self.show_layers(ui, look, layers, top));
                    ui.scope_builder(row(lower), |ui| self.show_playback(ui, look));
                    return;
                }

                let (text, color) = match (&self.running, &self.error, &self.model) {
                    (Some(running), ..) => {
                        let seconds = running.since.elapsed().as_secs();
                        ui.ctx().request_repaint_after(Duration::from_millis(250));
                        (if seconds > 0 { format!("Slicing, {seconds} s") } else { "Slicing".into() }, look.ink)
                    }
                    (_, Some(error), _) => (error.clone(), look.error),
                    _ if self.is_outside() => ("Part of the model is outside the bed".into(), look.error),
                    (_, _, Some(_)) => ("One object on the plate".into(), look.dim),
                    _ => ("Nothing on the plate".into(), look.dim),
                };

                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(text).color(color)).truncate());
                });
            });
        });
    }

    /// From right to left.
    fn show_layers(&mut self, ui: &mut Ui, look: &Look, layers: usize, top: f32) {
        let text = format!("Layer {} of {layers} ({top:.2} mm)", self.layer);
        ui.add_sized([ROW[2], 28.0], egui::Label::new(text));
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            row_name(ui, "Layers");

            if step_button(ui, look, FIRST, "First layer") {
                self.playing = None;
                self.show_layer(1);
            }

            if step_button(ui, look, BACK, "Previous layer") {
                self.playing = None;
                self.show_layer(self.layer.saturating_sub(1).max(1));
            }

            let (shape, name) = if self.playing.is_none() { (PLAY, "Play (space)") } else { (PAUSE, "Pause (space)") };

            // The simulation plays the moves instead.
            if !self.simulates && step_button(ui, look, shape, name) {
                self.play_or_pause_layers();
            }

            if step_button(ui, look, NEXT, "Next layer") {
                self.playing = None;
                self.show_layer((self.layer + 1).min(layers));
            }

            if step_button(ui, look, LAST, "Last layer") {
                self.playing = None;
                self.show_layer(layers);
            }

            if self.simulates {
                // So that both sliders begin at the same place.
                ui.add_space(34.0);
            }

            if let Some(layer) = row_slider(ui, look, self.layer, layers, "Layer") {
                self.playing = None;
                self.show_layer(layer);
            }
        });
    }

    /// From right to left, and as wide as the layers above it.
    fn show_playback(&mut self, ui: &mut Ui, look: &Look) {
        let Some(finished) = &self.finished else { return };
        let playback = &finished.playback;
        let layer = playback.layer(playback.layer_at(self.at));
        let time = format!("{} of {}", clock(playback.time_at(self.at)), clock(playback.time()));
        ui.add_sized([ROW[2], 28.0], egui::Label::new(time)).on_hover_text("Without heating up");
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            row_name(ui, "Moves");

            if step_button(ui, look, BACK, "Previous move (left arrow)") {
                self.step_back();
            }

            let (shape, name) =
                if self.simulating.is_none() { (PLAY, "Play (space)") } else { (PAUSE, "Pause (space)") };

            if step_button(ui, look, shape, name) {
                self.play_or_pause();
            }

            if step_button(ui, look, NEXT, "Next move (right arrow)") {
                self.show_moves(self.at.done + 1);
            }

            let width = ROW[1] - 3.0 * 34.0;
            let rates = ComboBox::from_id_salt("rate").width(width).selected_text(format!("{}×", self.rate));
            let shown = rates.show_ui(ui, |ui| {
                for rate in RATES {
                    ui.selectable_value(&mut self.rate, rate, format!("{rate}×"));
                }
            });
            shown.response.on_hover_text("Times as fast as the printer");

            let number = (self.at.done + usize::from(self.at.into > 0.0)).saturating_sub(layer.start).max(1);

            if let Some(number) = row_slider(ui, look, number, layer.len().max(1), "Move in this layer") {
                self.show_moves((layer.start + number).min(layer.end));
            }
        });
    }

    fn show_about(&mut self, context: &egui::Context) {
        egui::Window::new("About CrabSlicer")
            .open(&mut self.shows_about)
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(context, |ui| {
                ui.vertical_centered(|ui| theme::logo(ui, 72.0));
                ui.add_space(6.0);
                ui.label("OrcaSlicer's slicing engine, ported to Rust. Your model never leaves your computer.");
                ui.add_space(6.0);
                ui.strong("Not tried on a printer yet.");
                ui.label(
                    "The G-code is made as OrcaSlicer makes it, but without supports or a brim. Look through it first, \
                     and stay with the print.",
                );
                ui.add_space(6.0);
                ui.label(
                    "Free software under the AGPL-3.0. An independent project, not made or endorsed by the OrcaSlicer \
                     project, whose profiles of printers, processes and filaments it uses.",
                );
                ui.hyperlink_to("Get the source", "https://github.com/srs/crabslicer");
            });
    }

    fn save_gcode(&mut self) {
        let (Some(finished), Some((model, _))) = (&self.finished, &self.model) else { return };

        if let Err(error) = files::save(&format!("{}.gcode", model.name), &finished.gcode) {
            self.error = Some(error);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let context = ui.ctx().clone();
        let look = Look::of(context.theme());
        self.receive(&context);
        self.use_keys(&context);
        self.play(&context);

        // An error is read once.
        if self.error.is_some() && context.input(|input| input.key_pressed(Key::Escape)) {
            self.error = None;
        }

        let whole = ui.max_rect();
        let bar = Rect::from_min_size(whole.min, vec2(whole.width(), 36.0));
        let below = Rect::from_min_max(pos2(whole.left(), bar.bottom()), whole.max);
        let inside = below.shrink(GAP);
        let modes = Rect::from_min_size(inside.min, vec2(SIDE, 92.0));
        // Two rows, for the layers and for the moves.
        let footer = if self.mode == Mode::Preview && self.simulates { 96.0 } else { 60.0 };
        let footer = Rect::from_min_max(pos2(inside.left(), inside.bottom() - footer), inside.max);
        let free = Rect::from_min_max(
            pos2(modes.right() + GAP, modes.bottom() + GAP),
            pos2(inside.right(), footer.top() - GAP),
        );

        self.show_view(ui, look, below, free);
        self.show_bar(ui, look, bar);
        self.show_modes(ui, look, modes);
        self.show_tools(
            ui,
            look,
            Rect::from_min_max(pos2(free.left(), modes.top()), pos2(free.right(), modes.bottom())),
        );
        let settings = Rect::from_min_max(pos2(inside.left(), free.top()), pos2(modes.right(), free.bottom()));
        self.show_settings(ui, look, settings);

        match self.mode {
            Mode::Prepare => self.show_object(ui, look, free.right_top()),
            Mode::Preview => {
                let lowest = free.bottom() - if self.simulates { MOVE_HEIGHT + GAP } else { 0.0 };
                let bottom = self.show_legend(ui, look, free.right_top(), lowest);

                if self.simulates {
                    let corner = pos2(free.right() - 236.0, bottom + GAP);
                    self.show_move(ui, look, Rect::from_min_max(corner, free.max));
                }
            }
        }

        self.show_cameras(ui, look, free);
        self.show_footer(ui, look, footer);
        self.show_about(&context);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        // Not before the profiles of the last time are open.
        if self.arriving.is_none() {
            let Choice { printer, process, filament } = &self.wanted.choice;
            storage.set_string(REMEMBERED, [&self.brand, printer, process, filament].map(|name| &name[..]).join("\n"));
        }
    }
}

/// What a row of the footer is for.
fn row_name(ui: &mut Ui, name: &str) {
    let (place, _) = ui.allocate_exact_size(vec2(ROW[0], 28.0), Sense::hover());
    let (font, color) = (TextStyle::Heading.resolve(ui.style()), ui.visuals().text_color());
    ui.painter().text(place.left_center(), Align2::LEFT_CENTER, name, font, color);
}

fn step_button(ui: &mut Ui, look: &Look, shape: theme::Solid, name: &str) -> bool {
    let button = ui.add_sized([30.0, 30.0], egui::Button::new(""));
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    theme::draw_solid(ui, shape, button.rect.center(), 16.0, look.ink);
    button.on_hover_text(name).clicked()
}

/// From one to `most`, in the rest of the row. Gives where it was moved to.
fn row_slider(ui: &mut Ui, look: &Look, value: usize, most: usize, name: &str) -> Option<usize> {
    let mut value = value;
    ui.add_space(8.0);
    ui.spacing_mut().slider_width = ui.available_width() - 12.0;
    ui.visuals_mut().selection.bg_fill = look.accent;
    let slider = ui.add(Slider::new(&mut value, 1..=most).show_value(false));
    slider.widget_info(|| egui::WidgetInfo::slider(true, value as f64, name));
    theme::focus_ring(ui, look, &slider);
    slider.changed().then_some(value)
}

/// A list to search in. Gives the number of the name that was chosen, if it is another one.
fn show_list(
    ui: &mut Ui,
    look: &Look,
    open: &mut Option<OpenList>,
    kind: &'static str,
    chosen: &str,
    names: &[String],
) -> Option<usize> {
    ui.horizontal(|ui| {
        let (place, _) = ui.allocate_exact_size(vec2(56.0, 28.0), Sense::hover());
        let font = TextStyle::Body.resolve(ui.style());
        ui.painter().text(place.left_center(), Align2::LEFT_CENTER, kind, font, look.dim);

        let list = ComboBox::from_id_salt(kind)
            .width(ui.available_width())
            .height(480.0)
            .truncate()
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .selected_text(chosen);
        let shown = list.show_ui(ui, |ui| {
            let was_open = open.as_ref().is_some_and(|list| list.kind == kind);

            if !was_open {
                *open = Some(OpenList { kind, search: String::new(), is_placed: false });
            }

            let OpenList { search, is_placed, .. } = open.as_mut()?;
            let field = ui.add(TextEdit::singleline(search).hint_text("Search").desired_width(f32::INFINITY));

            if !was_open {
                field.request_focus();
            }

            let mut found = names.iter().enumerate().filter(|(_, name)| choice::matches(name, search)).peekable();
            // Enter takes the first.
            let mut clicked = (field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)))
                .then(|| found.peek().map(|found| found.0))
                .flatten();

            if found.peek().is_none() {
                ui.label(RichText::new("Nothing has that name.").color(look.dim));
            }

            // What is found is shown from the top, wherever the list was before.
            ScrollArea::vertical().id_salt(&*search).max_height(400.0).show(ui, |ui| {
                for (index, name) in found {
                    let is_chosen = name == chosen;
                    let label = ui.selectable_label(is_chosen, name);

                    // At first egui only measures the list.
                    if is_chosen && !*is_placed && !ui.is_sizing_pass() {
                        label.scroll_to_me_animation(Some(Align::Center), egui::style::ScrollAnimation::none());
                        *is_placed = true;
                    }

                    if label.clicked() {
                        clicked = Some(index);
                    }
                }
            });

            if clicked.is_some() {
                ui.close();
            }

            clicked
        });

        if shown.inner.is_none() && open.as_ref().is_some_and(|list| list.kind == kind) {
            *open = None;
        }

        shown.inner.flatten().filter(|&index| names[index] != chosen)
    })
    .inner
}

fn show_row(ui: &mut Ui, look: &Look, row: &Row, profile: &Settings, changes: &mut Changes) {
    ui.horizontal(|ui| {
        let (dot, _) = ui.allocate_exact_size(vec2(6.0, 28.0), Sense::hover());

        if row.is_changed(changes) {
            ui.painter().circle_filled(dot.center(), 3.0, look.accent);
        }

        let is_missing = matches!(row.field, Field::NotYet);
        ui.label(RichText::new(row.label).color(if is_missing { look.dim } else { look.ink }));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| match row.field {
            Field::Number { key, least, most, decimals, unit } => {
                let mut value = settings::number(key, profile, changes);
                let speed = (most - least) / 400.0;
                // Some profiles are more precise than usual.
                let is_whole = |decimals: &usize| (value * 10_f64.powi(*decimals as i32)).fract().abs() < 1e-6;
                let shown = (decimals..3).find(is_whole).unwrap_or(3);
                let number = DragValue::new(&mut value)
                    .range(least..=most)
                    .clamp_existing_to_range(false)
                    .fixed_decimals(shown)
                    .custom_parser(|text| text.trim().replace(',', ".").parse().ok())
                    .suffix(unit)
                    .speed(speed.min(0.5));
                let response = ui.add_sized([112.0, 28.0], number);

                if response.changed() {
                    // Whole numbers stay whole while they are dragged.
                    let value = if decimals == 0 { value.round() } else { value };
                    settings::set_number(key, value, profile, changes);
                }
            }
            Field::Choice { key, names } => {
                let chosen = settings::choice(key, profile, changes).to_owned();
                let shown = names.iter().find(|name| name.1 == chosen).map_or(&chosen[..], |name| name.0);

                ComboBox::from_id_salt(row.label).width(134.0).selected_text(shown).show_ui(ui, |ui| {
                    for (shown, name) in names {
                        if ui.selectable_label(*name == chosen, *shown).clicked() {
                            settings::choose(key, name, profile, changes);
                        }
                    }
                });
            }
            Field::NotYet => {
                ui.label(RichText::new("Not yet").color(look.dim));
            }
        });
    });
}

/// With a space between every three digits.
fn thousands(number: usize) -> String {
    let digits = number.to_string();
    let mut text = String::new();

    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push('\u{202f}');
        }

        text.push(digit);
    }

    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_numbers_can_be_read() {
        assert_eq!(thousands(7), "7");
        assert_eq!(thousands(1234567), "1\u{202f}234\u{202f}567");
        assert_eq!(thousands(123456), "123\u{202f}456");
    }
}
