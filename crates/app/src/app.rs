// SPDX-License-Identifier: AGPL-3.0-only

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use crabslicer_view::glam::{Vec2 as Flat, Vec3 as Place};
use crabslicer_view::{Camera, LineKind, Picture, Shown, View};
use eframe::egui::{
    self, Align, Align2, Color32, ComboBox, DragValue, FontId, Key, Layout, PointerButton, Rect, RichText, ScrollArea,
    Sense, Slider, TextEdit, TextStyle, TextureId, Theme, Ui, UiBuilder, pos2, vec2,
};
use eframe::egui_wgpu::RenderState;
use web_time::Instant;

use crate::files::{self, Opened};
use crate::job::{self, Model, Printer, Sliced};
use crate::settings::{Field, ROWS, Settings, Tab};
use crate::theme::{self, Icon, Look};

const EXAMPLE: &[u8] = include_bytes!("../../../tests/data/extruder_idler.obj");

/// Between panels, and around them.
const GAP: f32 = 8.0;
const SIDE: f32 = 320.0;

const PRINTERS: [(&str, [f32; 2]); 3] =
    [("Marlin, 220 × 220 mm", [220.0; 2]), ("Marlin, 256 × 256 mm", [256.0; 2]), ("Marlin, 300 × 300 mm", [300.0; 2])];

/// Name, nozzle and bed in degrees Celsius.
const FILAMENTS: [(&str, u32, u32); 2] = [("Generic PLA", 210, 60), ("Generic PETG", 240, 80)];

const PROCESSES: [(&str, f64); 3] = [("0.20 mm Standard", 0.2), ("0.12 mm Fine", 0.12), ("0.28 mm Draft", 0.28)];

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

/// All that G-code depends on.
#[derive(Clone, PartialEq)]
struct Wanted {
    /// Counts up with every file opened.
    file: usize,
    /// In percent.
    scale: f32,
    printer: usize,
    filament: usize,
    settings: Settings,
}

struct Running {
    wanted: Wanted,
    since: Instant,
    is_cancelled: Arc<AtomicBool>,
    result: Receiver<Result<Sliced, String>>,
    /// In a browser, which must show that it is busy before it is.
    #[cfg(target_arch = "wasm32")]
    start: Option<(u8, Box<dyn FnOnce()>)>,
}

struct Finished {
    wanted: Wanted,
    layers: usize,
    layer_height: f32,
    lines: usize,
    gcode: String,
    took: Duration,
}

pub struct App {
    graphics: RenderState,
    view: View,
    texture: Option<TextureId>,
    camera: Camera,
    opened: (Sender<Opened>, Receiver<Opened>),
    /// As in the file, and as large as it is wanted.
    model: Option<(Model, Model)>,
    wanted: Wanted,
    process: usize,
    running: Option<Running>,
    finished: Option<Finished>,
    error: Option<String>,
    mode: Mode,
    tab: Tab,
    search: String,
    layer: usize,
    /// When the layer shown last changed.
    playing: Option<Instant>,
    colors_speed: bool,
    shows_shadow: bool,
}

impl App {
    /// Opens the file, if there is one.
    pub fn new(context: &eframe::CreationContext<'_>, file: Option<Opened>) -> Result<Self, String> {
        let graphics = context.wgpu_render_state.clone().ok_or("there is no graphics card to draw with")?;
        let opened = channel();
        theme::install(&context.egui_ctx);

        if let Some(file) = file {
            let _ = opened.0.send(file);
        }

        Ok(Self {
            view: View::new(&graphics.device, PRINTERS[0].1),
            graphics,
            texture: None,
            camera: Camera::home(Place::ZERO, 90.0),
            opened,
            model: None,
            wanted: Wanted { file: 0, scale: 100.0, printer: 0, filament: 0, settings: Settings::default() },
            process: 0,
            running: None,
            finished: None,
            error: None,
            mode: Mode::Prepare,
            tab: Tab::Strength,
            search: String::new(),
            layer: 0,
            playing: None,
            colors_speed: false,
            shows_shadow: true,
        })
    }

    fn open(&mut self, file: Opened) {
        let model = file.and_then(|(name, bytes)| {
            Model::read(&name, &bytes).map_err(|error| format!("{name} could not be opened: {error}"))
        });

        match model {
            Ok(model) => {
                self.cancel();
                self.view.set_model(&self.graphics.device, &model.mesh.vertices, &model.mesh.triangles);
                self.wanted.file += 1;
                self.wanted.scale = 100.0;
                self.model = Some((model.clone(), model));
                self.finished = None;
                self.error = None;
                self.mode = Mode::Prepare;
                self.look_from(0.72, 0.56);
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn rescale(&mut self) {
        if let Some((original, model)) = &mut self.model {
            let before = model.size[2];
            *model = original.scaled(self.wanted.scale / 100.0);

            // The model looks as large as before, and the bed smaller or larger.
            if before > 0.0 {
                self.camera.target *= model.size[2] / before;
                self.camera.distance *= model.size[2] / before;
            }

            self.view.set_model(&self.graphics.device, &model.mesh.vertices, &model.mesh.triangles);
        }
    }

    /// Puts all of the model in view.
    fn look_from(&mut self, turn: f32, tilt: f32) {
        let size = self.model.as_ref().map_or([120.0, 120.0, 0.0], |(_, model)| model.size);
        let radius = Place::from(size).length() / 2.0;
        self.camera = Camera { turn, tilt, ..Camera::home(Place::new(0.0, 0.0, size[2] / 2.0), radius.max(5.0) * 1.2) };
    }

    fn slice(&mut self, context: &egui::Context) {
        let Some((_, model)) = &self.model else { return };
        let (model, wanted) = (model.clone(), self.wanted.clone());
        let (_, nozzle_temperature, bed_temperature) = FILAMENTS[wanted.filament];
        let printer = Printer { bed: PRINTERS[wanted.printer].1, nozzle_temperature, bed_temperature };
        let settings = wanted.settings.clone();
        let is_cancelled = Arc::new(AtomicBool::new(false));
        let (sender, result) = channel();
        let (cancelled, repaint) = (is_cancelled.clone(), context.clone());
        let work = move || {
            let _ = sender.send(job::slice(&model, &settings, &printer, &|| cancelled.load(Ordering::Relaxed)));
            repaint.request_repaint();
        };

        self.cancel();
        self.error = None;

        #[cfg(not(target_arch = "wasm32"))]
        std::thread::spawn(work);

        self.running = Some(Running {
            wanted,
            since: Instant::now(),
            is_cancelled,
            result,
            #[cfg(target_arch = "wasm32")]
            start: Some((2, Box::new(work))),
        });
    }

    fn cancel(&mut self) {
        if let Some(running) = self.running.take() {
            running.is_cancelled.store(true, Ordering::Relaxed);
        }
    }

    /// Takes what has been sent since the last picture.
    fn receive(&mut self, context: &egui::Context) {
        while let Ok(file) = self.opened.1.try_recv() {
            self.open(file);
        }

        for file in context.input_mut(|input| std::mem::take(&mut input.raw.dropped_files)) {
            files::read_dropped(context, file, self.opened.0.clone());
        }

        #[cfg(target_arch = "wasm32")]
        if let Some((pictures, work)) = self.running.as_mut().and_then(|running| running.start.take()) {
            if pictures == 0 {
                work();
            } else if let Some(running) = &mut self.running {
                running.start = Some((pictures - 1, work));
            }

            context.request_repaint();
        }

        let Some(Ok(result)) = self.running.as_ref().map(|running| running.result.try_recv()) else { return };
        let Some(running) = self.running.take() else { return };

        match result {
            Ok(sliced) => {
                let layers = sliced.lines.layer_count();
                let showed_all = self.finished.as_ref().is_none_or(|finished| self.layer >= finished.layers);

                self.layer = if showed_all { layers } else { self.layer.min(layers) };
                self.finished = Some(Finished {
                    wanted: running.wanted,
                    layers,
                    layer_height: sliced.layer_height,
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

        if self.layer >= finished.layers || self.mode != Mode::Preview {
            self.playing = None;
        } else if last.elapsed() >= STEP {
            self.layer += 1;
            self.playing = Some(Instant::now());
        }

        context.request_repaint_after(STEP);
    }

    fn speeds(&self) -> [f64; LineKind::ALL.len()] {
        let settings = self.finished.as_ref().map_or(&self.wanted.settings, |finished| &finished.wanted.settings);

        LineKind::ALL.map(|kind| match kind {
            LineKind::OuterWall | LineKind::Overhang => settings.outer_wall_speed,
            LineKind::InnerWall => settings.inner_wall_speed,
            LineKind::Sparse => settings.sparse_speed,
            LineKind::Solid | LineKind::Bottom => settings.solid_speed,
            LineKind::Top => settings.top_speed,
            // The slicer has its own for bridges.
            LineKind::Bridge => 25.0,
        })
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

    /// The 3D view, behind everything. The model is in the middle of `free`, where no panel is.
    fn show_view(&mut self, ui: &mut Ui, look: &Look, rect: Rect, free: Rect) {
        let response = ui.interact(rect, ui.scope_id().with("view"), Sense::click_and_drag());
        let moved = response.drag_delta();
        let moved = Flat::new(moved.x, moved.y);

        if response.dragged_by(PointerButton::Primary) && !ui.input(|input| input.modifiers.shift) {
            self.camera.orbit(moved);
        } else if response.dragged() {
            self.camera.pan(moved, rect.height());
        }

        if response.hovered() {
            let (scroll, pinch) = ui.input(|input| (input.smooth_scroll_delta().y, input.zoom_delta()));
            self.camera.zoom((scroll * 0.003).exp() * pinch);
        }

        let largest = self.graphics.device.limits().max_texture_dimension_2d as f32;
        let size = (rect.size() * ui.pixels_per_point()).round();
        let shift = (free.center() - rect.center()) / rect.size() * 2.0;
        let shown = match (self.mode, &self.finished) {
            (Mode::Preview, Some(finished)) => Shown::Lines {
                layers: self.layer,
                shadow_above: (self.shows_shadow && self.layer < finished.layers)
                    .then_some(self.layer as f32 * finished.layer_height),
            },
            _ => Shown::Model,
        };
        let picture = Picture {
            size: [size.x.clamp(1.0, largest) as u32, size.y.clamp(1.0, largest) as u32],
            camera: self.camera,
            shift: Flat::new(shift.x, -shift.y),
            palette: look.palette(self.line_colors()),
            shown,
        };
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

        if self.model.is_none() {
            let (text, font) = ("Open a model, or drop an STL or OBJ file here", FontId::proportional(17.0));
            ui.painter().text(free.center(), Align2::CENTER_CENTER, text, font, look.dim);
        }
    }

    fn show_bar(&mut self, ui: &mut Ui, look: &Look, rect: Rect) {
        ui.interact(rect, ui.scope_id().with("bar"), Sense::click_and_drag());
        ui.painter().rect_filled(rect, 0.0, look.bar);
        ui.scope_builder(UiBuilder::new().max_rect(rect.shrink2(vec2(14.0, 4.0))), |ui| {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.label(RichText::new("CrabSlicer").color(look.bar_accent).heading());
                ui.add_space(10.0);

                if let Some((model, _)) = &self.model {
                    ui.label(RichText::new(&model.name).color(look.bar_ink));
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let is_dark = ui.ctx().theme() == Theme::Dark;
                    let (name, other) = if is_dark { ("Light", Theme::Light) } else { ("Dark", Theme::Dark) };

                    if ui.button(name).on_hover_text("Change the colours").clicked() {
                        ui.ctx().set_theme(other);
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
                            files::open(ui.ctx(), self.opened.0.clone());
                        }

                        if theme::tool(ui, look, BOX, "Example", false, true).clicked() {
                            self.open(Ok(("Extruder idler.obj".into(), EXAMPLE.to_vec())));
                        }
                    });
                    group(ui, "Transform", &mut |ui| {
                        for (icon, name) in [(MOVE, "Move"), (ROTATE, "Rotate"), (LAY_FLAT, "Lay flat")] {
                            theme::tool(ui, look, icon, name, false, false);
                        }
                    });
                    group(ui, "Plate", &mut |ui| {
                        theme::tool(ui, look, ARRANGE, "Arrange", false, false);
                    });
                }
                Mode::Preview => {
                    group(ui, "Colour by", &mut |ui| {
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

    fn show_settings(&mut self, ui: &mut Ui, look: &Look, rect: Rect) {
        let mut usual = Settings { layer_height: PROCESSES[self.process].1, ..Settings::default() };
        let settings = &mut self.wanted.settings;
        let changes = ROWS.iter().filter(|row| row.is_changed(settings, &mut usual)).count();

        theme::panel(ui, look, "settings", rect, vec2(12.0, 10.0), |ui| {
            let preset = |ui: &mut Ui, kind: &str, chosen: &mut usize, names: &[&str]| {
                ui.horizontal(|ui| {
                    let (place, _) = ui.allocate_exact_size(vec2(56.0, 28.0), Sense::hover());
                    let font = TextStyle::Body.resolve(ui.style());
                    ui.painter().text(place.left_center(), Align2::LEFT_CENTER, kind, font, look.dim);
                    let before = *chosen;
                    ComboBox::from_id_salt(kind).width(ui.available_width()).show_index(
                        ui,
                        chosen,
                        names.len(),
                        |index| names[index],
                    );
                    before != *chosen
                })
                .inner
            };

            if preset(ui, "Printer", &mut self.wanted.printer, &PRINTERS.map(|printer| printer.0)) {
                self.view.set_bed(&self.graphics.device, PRINTERS[self.wanted.printer].1);
            }

            preset(ui, "Filament", &mut self.wanted.filament, &FILAMENTS.map(|filament| filament.0));

            if preset(ui, "Process", &mut self.process, &PROCESSES.map(|process| process.0)) {
                settings.layer_height = PROCESSES[self.process].1;
            }

            ui.separator();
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

            let footer = if changes > 0 { 42.0 } else { 0.0 };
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

                    let is_changed = row.is_changed(settings, &mut usual);
                    show_row(ui, look, row, settings, is_changed);
                }

                if last.is_none() {
                    ui.label(RichText::new("No setting has that name.").color(look.dim));
                }
            });

            if changes > 0 {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(format!("{changes} {} changed", if changes == 1 { "setting" } else { "settings" }));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Reset").clicked() {
                            *settings = usual;
                        }
                    });
                });
            }
        });
    }

    fn show_object(&mut self, ui: &mut Ui, look: &Look, corner: egui::Pos2) {
        let Some((_, model)) = &self.model else { return };
        let (name, size) = (model.name.clone(), model.size);
        let rect = Rect::from_min_size(corner - vec2(236.0, 0.0), vec2(236.0, 128.0));
        let mut is_rescaled = false;

        theme::panel(ui, look, "object", rect, vec2(12.0, 10.0), |ui| {
            ui.add(egui::Label::new(RichText::new(name).heading()).truncate());
            ui.horizontal(|ui| {
                ui.label(RichText::new("Size").color(look.dim));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(format!("{:.1} × {:.1} × {:.1} mm", size[0], size[1], size[2]));
                });
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Scale").color(look.dim));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let scale = DragValue::new(&mut self.wanted.scale).range(1.0..=2000.0).suffix(" %").speed(0.5);
                    is_rescaled = ui.add_sized([90.0, 28.0], scale).changed();
                });
            });
        });

        if is_rescaled {
            self.rescale();
        }
    }

    fn show_legend(&mut self, ui: &mut Ui, look: &Look, corner: egui::Pos2) {
        let Some(finished) = &self.finished else { return };
        let rect = Rect::from_min_size(corner - vec2(236.0, 0.0), vec2(236.0, 262.0));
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
            ui.heading(if self.colors_speed { "Speeds, as set" } else { "Line types" });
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
            let took = finished.took.as_secs_f32();
            let count = thousands(finished.lines);
            ui.label(RichText::new(format!("{count} lines, sliced in {took:.1} s")).color(look.dim).small());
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
                let is_fresh = self.finished.as_ref().is_some_and(|finished| finished.wanted == self.wanted);

                if self.running.is_some() {
                    // A browser is too busy to hear it.
                    if cfg!(not(target_arch = "wasm32")) && theme::main_button(ui, look, "Cancel").clicked() {
                        self.cancel();
                    }
                } else if self.model.is_some() {
                    if self.mode == Mode::Preview && is_fresh {
                        if theme::main_button(ui, look, "Save G-code").clicked() {
                            self.save();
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
                    let (layers, height) = (finished.layers, finished.layer_height);
                    self.show_layers(ui, look, layers, height);
                    return;
                }

                let (text, color) = match (&self.running, &self.error, &self.model) {
                    (Some(running), ..) => {
                        let seconds = running.since.elapsed().as_secs();
                        ui.ctx().request_repaint_after(Duration::from_millis(250));
                        (if seconds > 0 { format!("Slicing, {seconds} s") } else { "Slicing".into() }, look.ink)
                    }
                    (_, Some(error), _) => (error.clone(), look.error),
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
    fn show_layers(&mut self, ui: &mut Ui, look: &Look, layers: usize, layer_height: f32) {
        ui.add_sized(
            [170.0, 28.0],
            egui::Label::new(format!("Layer {} of {layers} ({:.2} mm)", self.layer, self.layer as f32 * layer_height)),
        );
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

    fn save(&mut self) {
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
            Mode::Preview => self.show_legend(ui, look, free.right_top()),
        }

        self.show_cameras(ui, look, free);
        self.show_footer(ui, look, footer);
    }
}

fn show_row(ui: &mut Ui, look: &Look, row: &crate::settings::Row, settings: &mut Settings, is_changed: bool) {
    ui.horizontal(|ui| {
        let (dot, _) = ui.allocate_exact_size(vec2(6.0, 28.0), Sense::hover());

        if is_changed {
            ui.painter().circle_filled(dot.center(), 3.0, look.accent);
        }

        let is_missing = matches!(row.field, Field::NotYet);
        ui.label(RichText::new(row.label).color(if is_missing { look.dim } else { look.ink }));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| match row.field {
            Field::Number { of, least, most, decimals, unit } => {
                let speed = (most - least) / 400.0;
                let number = DragValue::new(of(settings))
                    .range(least..=most)
                    .fixed_decimals(decimals)
                    .custom_parser(|text| text.trim().replace(',', ".").parse().ok())
                    .suffix(unit)
                    .speed(speed.min(0.5));
                let response = ui.add_sized([112.0, 28.0], number);

                // Whole numbers stay whole while they are dragged.
                if response.changed() && decimals == 0 {
                    let value = of(settings);
                    *value = value.round();
                }
            }
            Field::Pattern { of, choices } => {
                let value = of(settings);
                let name = choices.iter().find(|choice| choice.1 == *value).map_or("", |choice| choice.0);

                ComboBox::from_id_salt(row.label).width(134.0).selected_text(name).show_ui(ui, |ui| {
                    for (name, pattern) in choices {
                        ui.selectable_value(value, *pattern, *name);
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

    #[test]
    fn the_example_can_be_opened() {
        assert!(Model::read("Example.obj", EXAMPLE).is_ok());
    }

    #[test]
    fn the_first_process_is_the_usual_one() {
        assert_eq!(PROCESSES[0].1, Settings::default().layer_height);
    }
}
