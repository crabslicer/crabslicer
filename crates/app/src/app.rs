// SPDX-License-Identifier: AGPL-3.0-only

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use crabslicer_profiles::{Brand, Settings};
use crabslicer_view::glam::{Vec2 as Flat, Vec3 as Place};
use crabslicer_view::{Camera, LineKind, Picture, Shown, Standing, View};
use eframe::egui::{
    self, Align, Align2, Color32, ComboBox, CursorIcon, DragValue, FontId, Key, KeyboardShortcut, Layout, Modifiers,
    PointerButton, Rect, RichText, ScrollArea, Sense, Slider, TextEdit, TextStyle, TextureId, Theme, Ui, UiBuilder,
    pos2, vec2,
};
use eframe::egui_wgpu::RenderState;
use web_time::Instant;

use crate::choice::{self, Choice, Choices, Profiles};
use crate::files::{self, Arrived, Opened};
use crate::job::Model;
use crate::place::{self, Placement};
use crate::plate::{Hit, Plate};
use crate::settings::{self, Changes, Field, ROWS, Row, Tab};
use crate::task::Task;
use crate::theme::{self, Icon, Look};

/// Between panels, and around them.
const GAP: f32 = 8.0;
const SIDE: f32 = 320.0;

/// How many models the list shows at once, and how high each is.
const MOST_NAMES: usize = 8;
const NAME_HEIGHT: f32 = 26.0;

const MOST_COPIES: usize = 100;

/// The height of a box that shows only its title.
const FOLDED: f32 = 48.0;

const CLONE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::D);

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
const UNDO_ICON: Icon = &[
    &[[9.0, 5.0], [4.0, 10.0], [9.0, 15.0]],
    &[[4.0, 10.0], [14.5, 10.0], [18.0, 11.5], [19.5, 14.5], [18.0, 17.5], [14.5, 19.0], [9.0, 19.0]],
];
const REDO_ICON: Icon = &[
    &[[15.0, 5.0], [20.0, 10.0], [15.0, 15.0]],
    &[[20.0, 10.0], [9.5, 10.0], [6.0, 11.5], [4.5, 14.5], [6.0, 17.5], [9.5, 19.0], [15.0, 19.0]],
];
const FOLD: Icon = &[&[[5.0, 15.0], [12.0, 8.0], [19.0, 15.0]]];
const UNFOLD: Icon = &[&[[5.0, 9.0], [12.0, 16.0], [19.0, 9.0]]];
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

/// The selected models follow the pointer.
struct Grabbed {
    /// Where the first one was taken.
    from: Place,
    /// Where each stood then.
    stood: Vec<(u64, Flat)>,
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
    plate: Vec<(u64, Placement)>,
    choice: Choice,
    changes: Changes,
}

struct Running {
    wanted: Wanted,
    speeds: [f64; LineKind::ALL.len()],
    since: Instant,
    task: Task,
}

struct Finished {
    wanted: Wanted,
    speeds: [f64; LineKind::ALL.len()],
    layer_tops: Vec<f32>,
    lines: usize,
    gcode: String,
    took: Duration,
}

pub struct App {
    graphics: RenderState,
    view: View,
    texture: Option<TextureId>,
    camera: Camera,
    arrived: (Sender<Arrived>, Receiver<Arrived>),
    plate: Plate,
    /// The model that the page starts with, which makes room for the first one of your own.
    starter: Option<u64>,
    choice: Choice,
    changes: Changes,
    /// How many copies to make at once.
    copies: usize,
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
    colors_speed: bool,
    shows_shadow: bool,
    shows_about: bool,
    /// Whether the box over the 3D view shows only its title.
    is_folded: bool,
}

impl App {
    /// Opens the files.
    pub fn new(context: &eframe::CreationContext<'_>, files: Vec<Opened>) -> Result<Self, String> {
        let graphics = context.wgpu_render_state.clone().ok_or("there is no graphics card to draw with")?;
        let arrived = channel();
        theme::install(&context.egui_ctx);

        if cfg!(target_arch = "wasm32") {
            files::sample(&context.egui_ctx, &files::SAMPLES[0], arrived.0.clone());
        }

        for file in files {
            let _ = arrived.0.send(Arrived::Model(file));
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
            plate: Plate::default(),
            starter: None,
            choice,
            changes: Changes::new(),
            copies: 1,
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
            colors_speed: false,
            shows_shadow: true,
            shows_about: false,
            is_folded: false,
        })
    }

    fn open(&mut self, file: Opened, is_sample: bool) {
        let model = file.and_then(|(name, bytes)| {
            Model::read(&name, &bytes).map_err(|error| format!("{name} could not be opened: {error}"))
        });
        let model = match model {
            Ok(model) => model,
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };

        // Only if nothing was done with it.
        if let (Some(starter), [item], false) = (self.starter, self.plate.items(), is_sample)
            && (item.id, item.placement) == (starter, Placement::default())
        {
            self.plate.delete(starter);
        }

        let is_first = self.plate.is_empty();
        let id = self.plate.add(model, self.bed.size);
        self.running = None;
        self.grabbed = None;
        self.finished = None;
        self.error = None;
        self.mode = Mode::Prepare;

        if is_first {
            self.tool = None;
            self.look_from(0.72, 0.56);
        } else {
            self.look_at_all();
        }

        if self.slices_soon && is_sample && is_first {
            self.starter = Some(id);
            self.plate.forget_steps();
        }
    }

    fn place(&mut self, id: u64, placement: Placement) {
        let Some(item) = self.plate.items().iter().find(|item| item.id == id) else { return };
        let (before, height) = (item.placement, item.model.size[2]);
        self.plate.place(id, placement);

        // The camera goes with a model that is on its own.
        let [item] = self.plate.items() else { return };

        if before.scale == placement.scale {
            self.camera.target.z += (item.model.size[2] - height) / 2.0;
        } else {
            // The model looks as large as before, and the bed smaller or larger.
            let change = placement.scale / before.scale;
            let at = item.at().extend(0.0);
            self.camera.target = at + (self.camera.target - at) * change;
            self.camera.distance *= change;
        }
    }

    /// Puts all of the models in view.
    fn look_from(&mut self, turn: f32, tilt: f32) {
        let (middle, size) = self.plate.bounds().unwrap_or((Place::ZERO, Place::new(120.0, 120.0, 0.0)));
        let radius = size.length() / 2.0;
        self.camera = Camera { turn, tilt, ..Camera::home(middle, radius.max(5.0) * 1.2) };
    }

    /// From the same side as before.
    fn look_at_all(&mut self) {
        self.look_from(self.camera.turn, self.camera.tilt);
    }

    fn copy_selected(&mut self, count: usize) {
        self.plate.copy_selected(count, self.bed.size);
        self.look_at_all();
    }

    fn delete_selected(&mut self) {
        self.plate.delete_selected();
        self.after_change();
    }

    fn arrange(&mut self) {
        self.error = (!self.plate.arrange(self.bed.size)).then(|| "There is no room on the bed for all models".into());
        self.look_at_all();
    }

    fn undo(&mut self) {
        self.plate.undo();
        self.after_change();
    }

    fn redo(&mut self) {
        self.plate.redo();
        self.after_change();
    }

    /// With nothing on the bed there is nothing to slice or show.
    fn after_change(&mut self) {
        self.grabbed = None;

        if self.plate.is_empty() {
            self.running = None;
            self.finished = None;
            self.tool = None;
        }
    }

    /// Shortcuts for the models. Also ends a step that can be undone.
    fn use_keyboard(&mut self, context: &egui::Context) {
        // Keys belong to a text that is being written.
        if context.text_edit_focused() {
            return;
        }

        if self.mode == Mode::Prepare {
            // In the order they were pressed, as more than one may have come since the last picture.
            for (key, modifiers) in context.input(|input| pressed_keys(&input.events)) {
                match (key, modifiers.command, modifiers.shift) {
                    (Key::Z, true, false) => self.undo(),
                    (Key::Z, true, true) | (Key::Y, true, false) => self.redo(),
                    (Key::D, true, false) => self.copy_selected(1),
                    (Key::A, true, false) => self.plate.select_all(),
                    (Key::Delete | Key::Backspace, false, false) => self.delete_selected(),
                    _ => {}
                }
                // Each is a step of its own.
                self.plate.settle();
            }
        }

        // A drag is one step, and not one for each picture.
        if !context.input(|input| input.pointer.any_down()) {
            self.plate.settle();
        }
    }

    fn wanted(&self) -> Wanted {
        Wanted { plate: self.plate.contents(), choice: self.choice.clone(), changes: self.changes.clone() }
    }

    fn slice(&mut self, context: &egui::Context) {
        let (Some(model), Ok(plan)) = (self.plate.joined(), &self.choices.plan) else { return };

        match settings::change(plan, &self.changes) {
            Ok(plan) => {
                self.error = None;
                self.running = Some(Running {
                    wanted: self.wanted(),
                    speeds: speeds(&plan.gcode.speeds),
                    since: Instant::now(),
                    task: Task::start(context, model, &plan),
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
                self.choose(&self.choice.clone());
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
                    self.changes.clear();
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

                self.choice = choices.chosen.clone();
                self.choices = choices;
            }
            Err(error) => self.error = Some(format!("Could not use these profiles: {error}")),
        }
    }

    /// Takes what has been sent since the last picture.
    fn receive(&mut self, context: &egui::Context) {
        while let Ok(arrived) = self.arrived.1.try_recv() {
            match arrived {
                Arrived::Model(file) => self.open(file, false),
                Arrived::Sample(file) => self.open(file, true),
                Arrived::Profiles(name, bytes) => self.open_profiles(context, &name, bytes),
            }
        }

        for file in context.input_mut(|input| std::mem::take(&mut input.raw.dropped_files)) {
            files::read_dropped(context, file, self.arrived.0.clone());
        }

        if self.slices_soon && !self.plate.is_empty() && self.arriving.is_none() {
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

                self.layer = if showed_all { layers } else { self.layer.min(layers) };
                self.finished = Some(Finished {
                    wanted: running.wanted,
                    speeds: running.speeds,
                    layer_tops: sliced.layer_tops,
                    lines: sliced.lines.len(),
                    gcode: sliced.gcode,
                    took: running.since.elapsed(),
                });
                self.view.set_lines(&self.graphics.device, sliced.lines);
                self.mode = Mode::Preview;
            }
            Err(error) => self.error = Some(format!("Could not slice: {error}")),
        }
    }

    fn play(&mut self, context: &egui::Context) {
        const STEP: Duration = Duration::from_millis(50);
        let (Some(last), Some(finished)) = (self.playing, &self.finished) else { return };

        if self.layer >= finished.layer_tops.len() || self.mode != Mode::Preview {
            self.playing = None;
        } else if last.elapsed() >= STEP {
            self.layer += 1;
            self.playing = Some(Instant::now());
        }

        context.request_repaint_after(STEP);
    }

    fn speeds(&self) -> [f64; LineKind::ALL.len()] {
        self.finished.as_ref().map_or([0.0; _], |finished| finished.speeds)
    }

    fn line_colors(&self) -> [Color32; LineKind::ALL.len()] {
        if !self.colors_speed {
            return LineKind::ALL.map(theme::line_color);
        }

        let speeds = self.speeds();
        let least = speeds.into_iter().fold(f64::MAX, f64::min);
        let most = speeds.into_iter().fold(f64::MIN, f64::max);

        speeds.map(|speed| theme::speed_color(((speed - least) / (most - least).max(1e-9)) as f32))
    }

    /// For each model, its color and place. What is wrong shows, and what is selected stands out.
    fn standing(&self, look: &Look) -> Vec<Standing> {
        let is_preparing = self.mode == Mode::Prepare;
        let is_any_selected = is_preparing && self.plate.selected().next().is_some();
        let wrong = self.plate.outside(self.bed.size).into_iter().zip(self.plate.overlapping());

        self.plate
            .items()
            .iter()
            .zip(wrong)
            .map(|(item, (is_outside, overlaps))| {
                let color = if is_preparing && (is_outside || overlaps) { look.error } else { look.model };
                let is_dim = is_any_selected && !self.plate.is_selected(item.id);
                let color = if is_dim { color.lerp_to_gamma(look.bed, 0.45) } else { color };
                Standing { shape: item.shape, at: item.at(), color: theme::screen(color) }
            })
            .collect()
    }

    /// The 3D view, behind everything. The models are in the middle of `free`, where no panel is.
    fn show_view(&mut self, ui: &mut Ui, look: &Look, rect: Rect, free: Rect) {
        let response = ui.interact(rect, ui.scope_id().with("view"), Sense::click_and_drag());
        let largest = self.graphics.device.limits().max_texture_dimension_2d as f32;
        let size = (rect.size() * ui.pixels_per_point()).round();
        let shift = (free.center() - rect.center()) / rect.size() * 2.0;
        let shown = match (self.mode, &self.finished) {
            (Mode::Preview, Some(finished)) => Shown::Lines {
                layers: self.layer,
                // Of models that have been moved since, the rest does not go with the lines.
                shadow_above: (self.shows_shadow
                    && self.layer < finished.layer_tops.len()
                    && finished.wanted.plate == self.plate.contents())
                .then(|| self.layer.checked_sub(1).map_or(0.0, |last| finished.layer_tops[last])),
            },
            _ => Shown::Models,
        };
        let mut picture = Picture {
            size: [size.x.clamp(1.0, largest) as u32, size.y.clamp(1.0, largest) as u32],
            camera: self.camera,
            shift: Flat::new(shift.x, -shift.y),
            palette: look.palette(self.line_colors()),
            shown,
            models: self.standing(look),
        };
        let face = self.use_tool(ui, &response, rect, &picture);

        let moved = response.drag_delta();
        let moved = Flat::new(moved.x, moved.y);

        if self.grabbed.is_some() {
            // The models move, and not the camera.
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
        picture.models = self.standing(look);

        for item in self.plate.items() {
            if !self.view.has_shape(item.shape) {
                let mesh = &item.model.mesh;
                self.view.set_shape(&self.graphics.device, item.shape, &mesh.vertices, &mesh.triangles);
            }
        }

        self.view.keep_shapes(|shape| self.plate.items().iter().any(|item| item.shape == shape));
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

        if let Some((id, face)) = face
            && let Some(item) = self.plate.items().iter().find(|item| item.id == id)
        {
            let mut mesh = egui::Mesh::default();
            let corners = face.triangles.iter().flat_map(|&triangle| place::corners(&item.model.mesh, triangle));

            for corner in corners {
                let found = picture.find(corner + item.at().extend(0.0)).unwrap_or(Flat::ZERO);
                mesh.indices.push(mesh.vertices.len() as u32);
                mesh.colored_vertex(
                    rect.center() + vec2(found.x, -found.y) * rect.size() / 2.0,
                    look.accent.gamma_multiply(0.6),
                );
            }

            ui.painter().add(mesh);
        }

        if self.plate.is_empty() {
            let (text, font) = ("Open a model, or drop an STL or OBJ file here", FontId::proportional(17.0));
            ui.painter().text(free.center(), Align2::CENTER_CENTER, text, font, look.dim);
        }
    }

    /// Selects models, moves them, or lays one flat. Gives the side under the pointer that a model can be laid on.
    fn use_tool(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        rect: Rect,
        picture: &Picture,
    ) -> Option<(u64, place::Face)> {
        if self.mode != Mode::Prepare || self.plate.is_empty() {
            self.grabbed = None;
            return None;
        }

        let ray = |pointer: egui::Pos2| {
            let place = (pointer - rect.center()) / rect.size() * 2.0;
            picture.ray(Flat::new(place.x, -place.y))
        };
        let pick = |plate: &Plate, pointer| {
            let (eye, direction) = ray(pointer);
            plate.pick(eye, direction).map(|hit| (hit, direction))
        };

        if self.tool == Some(Tool::LayFlat) {
            self.grabbed = None;
            // Not while the camera turns.
            let pointer = response.hover_pos().filter(|_| !response.dragged())?;
            let (Hit { id, triangle, .. }, direction) = pick(&self.plate, pointer)?;
            let item = self.plate.items().iter().find(|item| item.id == id)?;
            let (placement, face) = (item.placement, place::face(&item.model.mesh, triangle, direction));
            ui.set_cursor_icon(if face.is_some() { CursorIcon::PointingHand } else { CursorIcon::NotAllowed });

            if response.clicked() {
                self.plate.select(Some(id), false);

                match face {
                    Some(face) => {
                        self.error = None;
                        self.place(id, placement.laid_on(face.normal));
                    }
                    None => {
                        self.error = Some("The model cannot lie on that side: another part sticks out further".into())
                    }
                }

                return None;
            }

            return face.map(|face| (id, face));
        }

        let is_more = ui.input(|input| input.modifiers.shift || input.modifiers.command);

        if response.clicked() {
            let found = response.interact_pointer_pos().and_then(|pointer| pick(&self.plate, pointer));
            self.plate.select(found.map(|(hit, _)| hit.id), is_more);
        }

        if self.tool != Some(Tool::Move) {
            self.grabbed = None;
            return None;
        }

        if response.drag_started_by(PointerButton::Primary) {
            let pressed = ui.input(|input| input.pointer.press_origin());
            self.grabbed = pressed.and_then(|pointer| pick(&self.plate, pointer)).map(|(hit, _)| {
                if !self.plate.is_selected(hit.id) {
                    self.plate.select(Some(hit.id), is_more);
                }

                let stood = self.plate.selected().map(|item| (item.id, item.at())).collect();
                Grabbed { from: hit.place, stood }
            });
        } else if !response.dragged() {
            self.grabbed = None;
        }

        if let Some(grabbed) = &self.grabbed {
            ui.set_cursor_icon(CursorIcon::Grabbing);
            let (eye, direction) = ray(response.interact_pointer_pos()?);
            let distance = (grabbed.from.z - eye.z) / direction.z;

            // Not towards the sky.
            if distance.is_finite() && distance > 0.0 {
                let most = Flat::from(self.bed.size);
                let mut change = (eye + direction * distance - grabbed.from).truncate();

                // Together they stay as they are.
                for (_, stood) in &grabbed.stood {
                    change = (*stood + change).min(most).max(-most) - *stood;
                }

                let stood: HashMap<u64, Flat> = grabbed.stood.iter().copied().collect();
                let moved: Vec<(u64, Placement)> = self
                    .plate
                    .selected()
                    .filter_map(|item| {
                        let at = (*stood.get(&item.id)? + change).to_array();
                        Some((item.id, Placement { at, ..item.placement }))
                    })
                    .collect();

                for (id, placement) in moved {
                    self.place(id, placement);
                }

                ui.ctx().request_repaint();
            }
        } else if response.hover_pos().and_then(|pointer| pick(&self.plate, pointer)).is_some() {
            ui.set_cursor_icon(CursorIcon::Grab);
        }

        None
    }

    fn show_bar(&mut self, ui: &mut Ui, look: &Look, rect: Rect) {
        ui.interact(rect, ui.scope_id().with("bar"), Sense::click_and_drag());
        ui.painter().rect_filled(rect, 0.0, look.bar);
        ui.scope_builder(UiBuilder::new().max_rect(rect.shrink2(vec2(14.0, 4.0))), |ui| {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                theme::logo(ui, 20.0);
                ui.label(RichText::new("CrabSlicer").color(look.bar_accent).heading());
                ui.add_space(10.0);

                if let Some(item) = self.plate.items().first() {
                    ui.label(RichText::new(&item.model.name).color(look.bar_ink));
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

                            if theme::tool(ui, look, icon, name, is_chosen, !self.plate.is_empty()).clicked() {
                                self.tool = (!is_chosen).then_some(tool);
                            }
                        }
                    });
                    group(ui, "Plate", &mut |ui| {
                        if theme::tool(ui, look, ARRANGE, "Arrange", false, !self.plate.is_empty()).clicked() {
                            self.arrange();
                        }

                        if theme::tool(ui, look, UNDO_ICON, "Undo", false, self.plate.can_undo()).clicked() {
                            self.undo();
                        }

                        // In a narrow window there is only the shortcut.
                        if ui.available_width() > 76.0
                            && theme::tool(ui, look, REDO_ICON, "Redo", false, self.plate.can_redo()).clicked()
                        {
                            self.redo();
                        }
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
            let changes = &mut self.changes;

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

    fn show_object(&mut self, ui: &mut Ui, look: &Look, free: Rect) {
        let count = self.plate.items().len();

        if count == 0 {
            return;
        }

        let only = self.plate.only_selected().map(|item| (item.id, item.model.clone(), item.placement));
        let selected = self.plate.selected().count();
        let rows = match (self.tool, &only) {
            (None, _) | (_, None) => 0,
            (Some(Tool::Move), _) => 3,
            (Some(Tool::Rotate), _) => 4,
            (Some(Tool::LayFlat), _) => 1,
        };
        // Size and scale, or how many are selected.
        let rows = rows + if only.is_some() { 2 } else { 1 };
        // With the title, the copies, and the button to delete.
        let others = 106.0 + 36.0 * rows as f32;
        // Above the buttons for the camera.
        let room = ((free.height() - 46.0 - others) / NAME_HEIGHT).max(2.0);
        let list = if count > 1 { room.min(count.min(MOST_NAMES) as f32) * NAME_HEIGHT } else { 0.0 };
        let height = if self.is_folded { FOLDED } else { others + list };
        let rect = Rect::from_min_size(free.right_top() - vec2(236.0, 0.0), vec2(236.0, height));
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
            let title = match self.plate.items() {
                [item] => item.model.name.clone(),
                _ => format!("{count} objects"),
            };

            if show_title(ui, look, &title, &mut self.is_folded) {
                return;
            }

            if count > 1 {
                self.show_names(ui, list - 8.0);
            }

            if let Some((id, model, before)) = only {
                let (mut placement, size) = (before, model.size);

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

                if placement != before {
                    self.place(id, placement);
                }
            } else {
                let text =
                    if selected == 0 { "Click a model to select it".into() } else { format!("{selected} selected") };
                row(ui, &text, &mut |_| {});
            }

            ui.separator();
            ui.add_enabled_ui(selected > 0, |ui| {
                ui.horizontal(|ui| {
                    let clone = ui.add_sized([62.0, 28.0], egui::Button::new("Clone"));
                    let hint = format!("Also {}", ui.ctx().format_shortcut(&CLONE));

                    if clone.on_hover_text(hint).clicked() {
                        self.copy_selected(self.copies);
                    }

                    let copies = DragValue::new(&mut self.copies).range(1..=MOST_COPIES).prefix("× ").speed(0.1);
                    ui.add_sized([56.0, 28.0], copies).on_hover_text("How many copies to make");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add_sized([62.0, 28.0], egui::Button::new("Delete")).clicked() {
                            self.delete_selected();
                        }
                    });
                });
            });
        });
    }

    /// The models by name. Those with the same name are numbered.
    fn show_names(&mut self, ui: &mut Ui, height: f32) {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        let names: Vec<(u64, String)> = self
            .plate
            .items()
            .iter()
            .map(|item| {
                let name = &item.model.name;
                let count = counts.entry(name).or_default();
                *count += 1;
                (item.id, if *count == 1 { name.clone() } else { format!("{name} ({count})") })
            })
            .collect();
        let is_more = ui.input(|input| input.modifiers.shift || input.modifiers.command);

        ScrollArea::vertical().max_height(height).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;

            for (id, name) in names {
                let size = vec2(ui.available_width(), NAME_HEIGHT - 2.0);
                let label = egui::Button::selectable(self.plate.is_selected(id), name).truncate().min_size(size);

                if ui.add(label.right_text("")).clicked() {
                    self.plate.select(Some(id), is_more);
                }
            }
        });
        ui.add_space(2.0);
    }

    fn show_legend(&mut self, ui: &mut Ui, look: &Look, corner: egui::Pos2) {
        let Some(finished) = &self.finished else { return };
        let (took, lines) = (finished.took.as_secs_f32(), finished.lines);
        let rect =
            Rect::from_min_size(corner - vec2(236.0, 0.0), vec2(236.0, if self.is_folded { FOLDED } else { 312.0 }));
        let names = [
            "Outer wall",
            "Inner wall",
            "Overhang wall",
            "Sparse infill",
            "Internal solid infill",
            "Top surface",
            "Bottom surface",
            "Bridge",
        ];

        theme::panel(ui, look, "legend", rect, vec2(14.0, 10.0), |ui| {
            let title = if self.colors_speed { "Speeds, as set" } else { "Line types" };

            if show_title(ui, look, title, &mut self.is_folded) {
                return;
            }

            ui.spacing_mut().interact_size.y = 18.0;

            for ((name, color), speed) in names.into_iter().zip(self.line_colors()).zip(self.speeds()) {
                ui.horizontal(|ui| {
                    let (swatch, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                    ui.painter().rect_filled(swatch, 4.0, color);
                    ui.label(name);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(format!("{speed:.0} mm/s")).color(look.dim));
                    });
                });
            }

            ui.separator();
            let count = thousands(lines);
            ui.label(RichText::new(format!("{count} lines, sliced in {took:.1} s")).color(look.dim).small());
            ui.label(
                RichText::new("Not tried on a printer yet. Look through the G-code first.").color(look.dim).small(),
            );
        });
    }

    fn show_cameras(&mut self, ui: &mut Ui, look: &Look, free: Rect) {
        use std::f32::consts::FRAC_PI_2;
        let size = vec2(244.0, 38.0);
        let rect = Rect::from_center_size(pos2(free.center().x, free.bottom() - size.y / 2.0), size);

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
                let is_fresh = self.finished.as_ref().is_some_and(|finished| finished.wanted == self.wanted());

                if self.running.is_some() {
                    if theme::main_button(ui, look, "Cancel").clicked() {
                        self.running = None;
                    }
                } else if !self.plate.is_empty() {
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
                    self.show_layers(ui, look, layers, top);
                    return;
                }

                let (text, color) = match (&self.running, &self.error, self.plate.items().len()) {
                    (Some(running), ..) => {
                        let seconds = running.since.elapsed().as_secs();
                        ui.ctx().request_repaint_after(Duration::from_millis(250));
                        (if seconds > 0 { format!("Slicing, {seconds} s") } else { "Slicing".into() }, look.ink)
                    }
                    (_, Some(error), _) => (error.clone(), look.error),
                    (_, _, count) if self.plate.outside(self.bed.size).contains(&true) => {
                        let which = if count == 1 { "the model" } else { "a model" };
                        (format!("Part of {which} is outside the bed"), look.error)
                    }
                    _ if self.plate.overlapping().contains(&true) => ("Some models may overlap".into(), look.error),
                    (_, _, 0) => ("Nothing on the plate".into(), look.dim),
                    (_, _, 1) => ("One object on the plate".into(), look.dim),
                    (_, _, count) => (format!("{count} objects on the plate"), look.dim),
                };

                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(text).color(color)).truncate());
                });
            });
        });
    }

    /// From right to left.
    fn show_layers(&mut self, ui: &mut Ui, look: &Look, layers: usize, top: f32) {
        ui.add_sized([170.0, 28.0], egui::Label::new(format!("Layer {} of {layers} ({top:.2} mm)", self.layer)));
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.heading("Layers");
            let before = self.layer;
            let step = |ui: &mut Ui, shape: theme::Solid, name: &str| {
                let button = ui.add_sized([30.0, 30.0], egui::Button::new(""));
                button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
                theme::draw_solid(ui, shape, button.rect.center(), 16.0, look.ink);
                button.on_hover_text(name).clicked()
            };

            ui.spacing_mut().item_spacing.x = 4.0;

            if step(ui, FIRST, "First layer") {
                self.layer = 1;
            }

            if step(ui, BACK, "Previous layer") {
                self.layer = self.layer.saturating_sub(1).max(1);
            }

            let has_stopped = self.playing.is_none();

            if step(ui, if has_stopped { PLAY } else { PAUSE }, if has_stopped { "Play" } else { "Pause" }) {
                self.playing = has_stopped.then(Instant::now);

                if has_stopped && self.layer >= layers {
                    self.layer = 1;
                }
            } else if self.layer != before {
                self.playing = None;
            }

            if step(ui, NEXT, "Next layer") {
                self.layer = (self.layer + 1).min(layers);
                self.playing = None;
            }

            if step(ui, LAST, "Last layer") {
                self.layer = layers;
                self.playing = None;
            }

            ui.add_space(8.0);
            ui.spacing_mut().slider_width = ui.available_width() - 12.0;
            ui.visuals_mut().selection.bg_fill = look.accent;
            let slider = ui.add(Slider::new(&mut self.layer, 1..=layers).show_value(false));
            slider.widget_info(|| egui::WidgetInfo::slider(true, self.layer as f64, "Layer"));
            theme::focus_ring(ui, look, &slider);

            if slider.changed() {
                self.playing = None;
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
        let (Some(finished), Some(item)) = (&self.finished, self.plate.items().first()) else { return };

        if let Err(error) = files::save(&format!("{}.gcode", item.model.name), &finished.gcode) {
            self.error = Some(error);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let context = ui.ctx().clone();
        let look = Look::of(context.theme());
        self.receive(&context);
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
        let footer = Rect::from_min_max(pos2(inside.left(), inside.bottom() - 60.0), inside.max);
        let free = Rect::from_min_max(
            pos2(modes.right() + GAP, modes.bottom() + GAP),
            pos2(inside.right(), footer.top() - GAP),
        );

        self.use_keyboard(&context);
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
            Mode::Prepare => self.show_object(ui, look, free),
            Mode::Preview => self.show_legend(ui, look, free.right_top()),
        }

        self.show_cameras(ui, look, free);
        self.show_footer(ui, look, footer);
        self.show_about(&context);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        // Not before the profiles of the last time are open.
        if self.arriving.is_none() {
            let Choice { printer, process, filament } = &self.choice;
            storage.set_string(REMEMBERED, [&self.brand, printer, process, filament].map(|name| &name[..]).join("\n"));
        }
    }
}

fn pressed_keys(events: &[egui::Event]) -> Vec<(Key, Modifiers)> {
    let keys = events.iter().filter_map(|event| match event {
        egui::Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)),
        _ => None,
    });
    keys.collect()
}

/// In the order of the kinds of lines.
fn speeds(speeds: &crabslicer_gcode::Speeds) -> [f64; LineKind::ALL.len()] {
    LineKind::ALL.map(|kind| match kind {
        LineKind::OuterWall | LineKind::Overhang => speeds.outer_wall,
        LineKind::InnerWall => speeds.inner_wall,
        LineKind::Sparse => speeds.sparse,
        LineKind::Solid | LineKind::Bottom => speeds.solid,
        LineKind::Top => speeds.top,
        LineKind::Bridge => speeds.bridge,
    })
}

/// The title of a box that can be folded. Gives whether it is, as nothing else fits then.
fn show_title(ui: &mut Ui, look: &Look, title: &str, is_folded: &mut bool) -> bool {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (icon, name) = if *is_folded { (UNFOLD, "Show more") } else { (FOLD, "Show less") };
            let button = ui.add_sized([28.0, 28.0], egui::Button::new("").frame_when_inactive(false));
            button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
            theme::draw_icon(ui, icon, button.rect.center(), 16.0, look.ink);

            if button.on_hover_text(name).clicked() {
                *is_folded ^= true;
            }

            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(title).heading()).truncate());
            });
        });
    });

    *is_folded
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
    fn keys_stay_in_order() {
        let key =
            |key, pressed, modifiers| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
        let redo = Modifiers::COMMAND | Modifiers::SHIFT;
        let events = [
            key(Key::Z, true, Modifiers::COMMAND),
            key(Key::Z, false, Modifiers::COMMAND),
            egui::Event::PointerGone,
            key(Key::Z, true, redo),
        ];
        assert_eq!(pressed_keys(&events), [(Key::Z, Modifiers::COMMAND), (Key::Z, redo)]);
    }

    #[test]
    fn long_numbers_can_be_read() {
        assert_eq!(thousands(7), "7");
        assert_eq!(thousands(1234567), "1\u{202f}234\u{202f}567");
        assert_eq!(thousands(123456), "123\u{202f}456");
    }
}
