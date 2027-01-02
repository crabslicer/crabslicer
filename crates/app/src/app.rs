// SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{BTreeSet, HashMap};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use crabslicer_gcode::SeamKind;
use crabslicer_mesh::Color;
use crabslicer_profiles::{Brand, Plan, Settings};
use crabslicer_view::glam::{Vec2 as Flat, Vec3 as Place};
use crabslicer_view::{Camera, LineKind, Moment, Picture, Shown, Standing, View};
use eframe::egui::{
    self, Align, Align2, Color32, ComboBox, CursorIcon, DragValue, FontId, Key, KeyboardShortcut, Layout, Modifiers,
    PointerButton, Pos2, Rect, RichText, ScrollArea, Sense, Slider, TextEdit, TextStyle, TextureId, Theme, Ui,
    UiBuilder, Vec2, pos2, vec2,
};
use eframe::egui_wgpu::RenderState;
use web_time::Instant;

use crate::choice::{self, Choice, Choices, Profiles, in_words};
use crate::ear;
use crate::explain::explain;
use crate::files::{self, Arrived, Opened};
use crate::job::{Model, middle_of_bed};
use crate::licences::Licences;
use crate::place::{self, Placement};
use crate::plate::{Hit, Item, Placed, Plate};
use crate::playback::{At, ColorBy, Extras, Group, Playback, Scale, Text, Total, clock};
#[cfg(not(target_arch = "wasm32"))]
use crate::printers_tab::Printers;
use crate::project::{FoundPlate, Opening};
use crate::reader::{Asked, Reader};
use crate::rings::{Rings, Screen, Turning};
#[cfg(not(target_arch = "wasm32"))]
use crate::send::Parcel;
use crate::settings::{self, Changes, Field, ROWS, Row, Tab};
use crate::sheets::{Sheet, Sheets};
use crate::task::Task;
use crate::theme::{self, Icon, Look};
#[cfg(not(target_arch = "wasm32"))]
use crate::update::Updates;
use crate::zone::{Form, Purpose, Topic, Zone};

/// How wide or deep a bed may be, in millimetres.
const MOST_BED: f64 = 10_000.0;

/// Between panels, and around them.
const GAP: f32 = 8.0;
const SIDE: f32 = 320.0;

/// How many models the list shows at once, and how high each is.
const MOST_NAMES: usize = 8;
const NAME_HEIGHT: f32 = 30.0;

const MOST_COPIES: usize = 100;

/// How high above the bed a model can be put, in millimetres.
const MOST_LIFT: f32 = 1000.0;

/// The height of a box that shows only its title.
const FOLDED: f32 = 48.0;

const CLONE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::D);

/// For firmware that is made for no brand in particular, among OrcaSlicer's.
const USUAL_BRAND: &str = "Custom";

/// Where the choice of profiles is kept for the next time.
const REMEMBERED: &str = "profiles";

/// The same for the printers.
#[cfg(not(target_arch = "wasm32"))]
const PRINTERS: &str = "printers";

/// And for what was chosen about new versions.
#[cfg(not(target_arch = "wasm32"))]
const UPDATES: &str = "updates";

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
const PAINT: Icon = &[
    &[[20.0, 4.0], [11.0, 11.0], [13.0, 13.0], [20.0, 4.0]],
    &[
        [10.5, 11.5],
        [7.5, 12.5],
        [6.5, 15.0],
        [6.0, 18.0],
        [3.5, 19.5],
        [8.0, 20.5],
        [11.5, 19.0],
        [13.0, 16.0],
        [12.5, 13.5],
    ],
];
/// A round wall with a line down its side.
const SEAM: Icon = &[
    &[[5.0, 7.0], [7.5, 5.0], [12.0, 4.0], [16.5, 5.0], [19.0, 7.0], [16.5, 9.0], [12.0, 10.0], [7.5, 9.0], [5.0, 7.0]],
    &[[5.0, 7.0], [5.0, 17.0], [7.5, 19.0], [12.0, 20.0], [16.5, 19.0], [19.0, 17.0], [19.0, 7.0]],
    &[[12.0, 10.0], [12.0, 12.0]],
    &[[12.0, 13.5], [12.0, 16.0]],
    &[[12.0, 17.5], [12.0, 20.0]],
];
const EARS: Icon = &[
    &[[7.0, 4.0], [17.0, 4.0], [17.0, 15.0], [7.0, 15.0], [7.0, 4.0]],
    &[[7.0, 12.0], [4.5, 12.7], [2.7, 14.5], [2.0, 17.0], [2.7, 19.5], [4.5, 21.3], [7.0, 22.0], [9.5, 21.3]],
    &[[9.5, 21.3], [11.3, 19.5], [12.0, 17.0], [11.5, 15.0]],
];
/// A box, and another one in the corner of it.
const MODIFY: Icon = &[
    &[[11.0, 19.0], [4.0, 19.0], [4.0, 4.0], [19.0, 4.0], [19.0, 11.0]],
    &[[11.0, 11.0], [21.0, 11.0], [21.0, 21.0], [11.0, 21.0], [11.0, 11.0]],
];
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
/// A frame, with a nozzle over what it prints.
#[cfg(not(target_arch = "wasm32"))]
const PRINTER: Icon = &[
    &[[4.0, 20.0], [4.0, 4.0], [20.0, 4.0], [20.0, 20.0], [4.0, 20.0]],
    &[[4.0, 8.0], [20.0, 8.0]],
    &[[10.0, 8.0], [10.0, 11.0], [12.0, 13.0], [14.0, 11.0], [14.0, 8.0]],
    &[[8.0, 17.0], [16.0, 17.0]],
];
#[cfg(not(target_arch = "wasm32"))]
const ADD: Icon = &[&[[12.0, 4.0], [12.0, 20.0]], &[[4.0, 12.0], [20.0, 12.0]]];
#[cfg(not(target_arch = "wasm32"))]
const CHANGE: Icon =
    &[&[[4.0, 20.0], [5.0, 15.0], [16.0, 4.0], [20.0, 8.0], [9.0, 19.0], [4.0, 20.0]], &[[13.5, 6.5], [17.5, 10.5]]];
#[cfg(not(target_arch = "wasm32"))]
const REMOVE: Icon = &[
    &[[4.0, 7.0], [20.0, 7.0]],
    &[[9.0, 7.0], [9.0, 4.0], [15.0, 4.0], [15.0, 7.0]],
    &[[6.0, 7.0], [7.0, 20.0], [17.0, 20.0], [18.0, 7.0]],
];
#[cfg(not(target_arch = "wasm32"))]
const RECONNECT: Icon = &[
    &[[19.5, 10.0], [17.5, 6.5], [14.0, 4.5], [10.0, 4.5], [6.5, 6.5], [4.5, 9.5]],
    &[[20.0, 4.5], [19.5, 10.0], [14.0, 9.5]],
    &[[4.5, 14.0], [6.5, 17.5], [10.0, 19.5], [14.0, 19.5], [17.5, 17.5], [19.5, 14.5]],
    &[[4.0, 19.5], [4.5, 14.0], [10.0, 14.5]],
];
const FOLD: Icon = &[&[[5.0, 15.0], [12.0, 8.0], [19.0, 15.0]]];
const UNFOLD: Icon = &[&[[5.0, 9.0], [12.0, 16.0], [19.0, 9.0]]];
const LINES: Icon = &[&[[4.0, 6.0], [20.0, 6.0]], &[[4.0, 12.0], [20.0, 12.0]], &[[4.0, 18.0], [14.0, 18.0]]];
const MORE: Icon = &[
    &[[4.0, 7.0], [20.0, 7.0]],
    &[[9.0, 4.0], [9.0, 10.0]],
    &[[4.0, 17.0], [20.0, 17.0]],
    &[[15.0, 14.0], [15.0, 20.0]],
];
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
const MARKERS: Icon = &[
    &[[4.0, 19.0], [7.0, 16.0]],
    &[[9.5, 13.5], [12.5, 10.5]],
    &[[15.0, 8.0], [20.0, 3.0]],
    &[[14.0, 3.0], [20.0, 3.0], [20.0, 9.0]],
];
/// Lines of text.
const FILE: Icon = &[
    &[[6.0, 3.0], [14.0, 3.0], [19.0, 8.0], [19.0, 21.0], [6.0, 21.0], [6.0, 3.0]],
    &[[9.0, 12.0], [16.0, 12.0]],
    &[[9.0, 16.0], [14.0, 16.0]],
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
const MOVE_HEIGHT: f32 = 184.0 + SAID;
/// Of what the line of G-code does, in words.
const SAID: f32 = 40.0;
/// Of the graph of speed.
const GRAPH: f32 = 62.0;

/// How wide the boxes at the right of Preview are.
const LEGEND: f32 = 286.0;

/// Of the name, the buttons and the text beside a slider of the footer.
const ROW: [f32; 3] = [50.0, 166.0, 176.0];

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Prepare,
    Preview,
    #[cfg(not(target_arch = "wasm32"))]
    Printer,
}

/// Shows a line with this name, and what is added to its right.
type AddRow<'a> = dyn Fn(&mut Ui, &str, &mut dyn FnMut(&mut Ui)) + 'a;

/// Shows a number with its unit, this wide. Gives whether it has changed.
type AddNumber<'a> = dyn Fn(&mut Ui, &mut f32, &str, f32) -> bool + 'a;

/// What shapes say of seams.
const SEAM_KINDS: [SeamKind; 6] =
    [SeamKind::Wanted, SeamKind::Center, SeamKind::Left, SeamKind::Right, SeamKind::Blocked, SeamKind::Neutral];

/// The name of each, and what it does.
fn words_for(kind: SeamKind) -> [&'static str; 2] {
    match kind {
        SeamKind::Wanted => ["Anywhere inside", "At the best place of each wall inside the shape"],
        SeamKind::Center => ["In the middle", "In the middle of what each wall has inside the shape"],
        SeamKind::Left => ["Left edge", "Where each wall comes into the shape, seen from outside"],
        SeamKind::Right => ["Right edge", "Where each wall leaves the shape, seen from outside"],
        SeamKind::Blocked => ["Not inside", "Seams are elsewhere, if they can be"],
        SeamKind::Neutral => ["As usual", "Takes away what is painted, and what other shapes say"],
    }
}

/// What a pointer on the model does.
#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Move,
    Rotate,
    LayFlat,
    Paint(Topic),
    Modify,
    Ears,
}

/// What the tools that paint do: in what color, and how wide in millimetres.
struct Brush {
    color: Color,
    radius: f32,

    /// What it puts around a model, if it does not paint.
    form: Option<Form>,

    /// What such a shape says of seams, if they are for those.
    seam: SeamKind,

    /// The shape that follows the pointer.
    carried: Option<Carried>,

    /// Where the pointer was last, while it paints.
    last: Option<Pos2>,

    /// Where it would paint, and how wide that is on the screen.
    spot: Option<(Pos2, f32)>,
}

/// What the Modify tool puts into a model.
struct Modifying {
    /// None if it takes them away.
    purpose: Option<Purpose>,
    form: Form,
}

/// What the Ears tool does.
struct EarTool {
    /// Of the next ear, in millimetres.
    radius: f32,

    /// From the pointer on the bed to the middle of the ear that follows it.
    carried: Option<Flat>,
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

/// The selected shape follows the pointer, in a plane.
struct Carried {
    /// Where it was taken.
    from: Place,

    /// The middle of the shape then.
    stood: Place,

    /// Of the plane.
    normal: Place,
}

/// The list of profiles that is open.
pub struct OpenList {
    kind: &'static str,
    search: String,

    /// Whether what is chosen has been brought into view.
    is_placed: bool,
}

/// All that G-code depends on.
#[derive(Clone, PartialEq)]
struct Wanted {
    plate: Vec<Placed>,
    choice: Choice,
    changes: Changes,
}

/// What turns cubic millimetres into metres and grams.
#[derive(Clone, Copy)]
struct Filament {
    /// In millimetres.
    diameter: f64,

    /// In grams a cubic centimetre, or zero where the profile does not say.
    density: f64,
}

impl Filament {
    fn metres(&self, volume: f64) -> String {
        let area = std::f64::consts::PI * (self.diameter / 2.0).powi(2);
        format!("{:.2} m", volume / area / 1000.0)
    }

    /// How heavy it is, or how long where that is not known.
    fn amount(&self, volume: f64) -> String {
        if self.density > 0.0 { format!("{:.2} g", volume * self.density / 1000.0) } else { self.metres(volume) }
    }
}

struct Running {
    wanted: Wanted,
    filament: Filament,
    since: Instant,
    task: Task,
}

struct Finished {
    wanted: Wanted,
    filament: Filament,
    layer_tops: Vec<f32>,
    lines: usize,
    gcode: String,
    took: Duration,
    playback: Playback,

    /// Of the G-code, once it is shown.
    text: Option<Text>,

    /// The values that the lines of the playback have in the view, once it has them.
    drawn: Option<Scale>,
}

pub struct App {
    graphics: RenderState,
    view: View,
    texture: Option<TextureId>,
    camera: Camera,
    arrived: (Sender<Arrived>, Receiver<Arrived>),

    /// What is on the bed.
    plate: Plate,
    sheets: Sheets,

    /// The model that the page starts with, which makes room for the first one of your own.
    starter: Option<u64>,
    choice: Choice,

    /// What was chosen before the settings of a project came in its place.
    before_project: Option<Choice>,

    /// What is in the last 3MF file and not used.
    unused: Vec<String>,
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

    /// Until the first model is there, which in a browser is the one that the page starts with.
    awaits_starter: bool,
    running: Option<Running>,
    finished: Option<Finished>,
    error: Option<String>,
    mode: Mode,
    bed: Bed,
    tool: Option<Tool>,
    grabbed: Option<Grabbed>,
    turning: Option<Turning>,
    brush: Brush,
    modifying: Modifying,
    ears: EarTool,
    tab: Tab,

    /// Whether the panel shows the settings of what is selected, and not those of all.
    is_for_selected: bool,

    /// Or of the shape that is selected, if it has any.
    is_for_shape: bool,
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
    color_by: ColorBy,
    shows_shadow: bool,
    shows_about: bool,
    licences: Licences,
    shows_help: bool,

    /// Whether the box over the 3D view shows only its title, and the same for the move below it.
    is_folded: bool,
    is_move_folded: bool,

    /// Whether the G-code is in place of the settings.
    reads: bool,
    reader: Reader,

    #[cfg(not(target_arch = "wasm32"))]
    printers: Printers,
    #[cfg(not(target_arch = "wasm32"))]
    updates: Updates,
}

/// Of the buttons to look from a side.
const SIDES: Vec2 = vec2(244.0, 38.0);

/// Buttons to look from a side, above a place. Gives the turn and the tilt of the camera, when one is clicked.
pub fn show_sides(ui: &mut Ui, look: &Look, bottom: Pos2) -> Option<[f32; 2]> {
    use std::f32::consts::FRAC_PI_2;

    let rect = Rect::from_center_size(bottom - vec2(0.0, SIDES.y / 2.0), SIDES);
    let mut clicked = None;

    theme::panel(ui, look, "cameras", rect, vec2(5.0, 5.0), |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;

            for (name, side) in
                [("Home", [0.72, 0.56]), ("Top", [0.0, FRAC_PI_2]), ("Front", [0.0, 0.0]), ("Right", [FRAC_PI_2, 0.0])]
            {
                if ui.add_sized([57.0, 28.0], egui::Button::new(name).frame_when_inactive(false)).clicked() {
                    clicked = Some(side);
                }
            }
        });
    });

    clicked
}

/// With the pointer over a 3D view of this height.
pub fn move_camera(ui: &Ui, response: &egui::Response, camera: &mut Camera, height: f32) {
    let moved = response.drag_delta();
    let moved = Flat::new(moved.x, moved.y);

    if response.dragged_by(PointerButton::Primary) && !ui.input(|input| input.modifiers.shift) {
        camera.orbit(moved);
    } else if response.dragged() {
        camera.pan(moved, height);
    }

    zoom_camera(ui, response, camera);
}

fn zoom_camera(ui: &Ui, response: &egui::Response, camera: &mut Camera) {
    if response.hovered() {
        let (scroll, pinch) = ui.input(|input| (input.smooth_scroll_delta().y, input.zoom_delta()));

        camera.zoom((scroll * 0.003).exp() * pinch);
    }
}

/// Makes what a view has drawn ready for the interface. `before` is the size of the last one.
pub fn to_texture(
    graphics: &RenderState,
    view: &View,
    before: Option<crabslicer_view::wgpu::Extent3d>,
    kept: &mut Option<TextureId>,
) {
    let Some(texture) = view.texture().filter(|texture| kept.is_none() || before != Some(texture.size())) else {
        return;
    };

    let part = texture.create_view(&Default::default());
    let filter = crabslicer_view::wgpu::FilterMode::Linear;
    let mut renderer = graphics.renderer.write();

    match *kept {
        Some(id) => renderer.update_egui_texture_from_wgpu_texture(&graphics.device, &part, filter, id),
        None => *kept = Some(renderer.register_native_texture(&graphics.device, &part, filter)),
    }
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
            sheets: Sheets::default(),
            starter: None,
            choice,
            before_project: None,
            unused: Vec::new(),
            changes: Changes::new(),
            copies: 1,
            profiles,
            brands: vec![(Profiles::GENERIC.into(), Profiles::GENERIC.into())],
            // Until the others are there, this is the only one.
            brand: if brand.is_empty() { Profiles::GENERIC.into() } else { brand },
            choices,
            arriving: Some(files::BRANDS.into()),
            awaits_starter: cfg!(target_arch = "wasm32"),
            running: None,
            finished: None,
            error: None,
            mode: Mode::Prepare,
            bed: Bed { middle: [110.0; 2], size: [220.0; 2] },
            tool: None,
            grabbed: None,
            turning: None,
            brush: Brush {
                color: Color::WANTED,
                radius: 2.0,
                form: None,
                seam: SeamKind::Wanted,
                carried: None,
                last: None,
                spot: None,
            },
            modifying: Modifying { purpose: Some(Purpose::Modify), form: Form::Box },
            ears: EarTool { radius: 5.0, carried: None },
            tab: Tab::Strength,
            is_for_selected: false,
            is_for_shape: true,
            search: String::new(),
            list: None,
            layer: 0,
            playing: None,
            simulates: false,
            at: At::default(),
            simulating: None,
            rate: 20,
            extras: Extras { travels: true, nozzle: true, ..Extras::default() },
            color_by: ColorBy::LineType,
            shows_shadow: true,
            shows_about: false,
            licences: Licences::default(),
            shows_help: false,
            is_folded: false,
            is_move_folded: false,
            reads: false,
            reader: Reader::default(),
            #[cfg(not(target_arch = "wasm32"))]
            printers: Printers::new(
                &context.storage.and_then(|storage| storage.get_string(PRINTERS)).unwrap_or_default(),
            ),
            #[cfg(not(target_arch = "wasm32"))]
            updates: Updates::new(&context.storage.and_then(|storage| storage.get_string(UPDATES)).unwrap_or_default()),
        })
    }

    fn open(&mut self, file: Opened, is_sample: bool) {
        let opening = file.and_then(|(name, bytes)| {
            let opening = match name.rsplit_once('.') {
                Some((stem, ending)) if ending.eq_ignore_ascii_case("3mf") => Opening::read(stem, &bytes).map(Ok),
                _ => Model::read(&name, &bytes).map(Err),
            };

            opening.map_err(|error| format!("{name} could not be opened: {error}"))
        });

        let opening = match opening {
            Ok(opening) => opening,
            Err(error) => {
                self.error = Some(error);

                // Where the error is shown.
                if self.is_at_printers() {
                    self.mode = Mode::Prepare;
                }

                return;
            }
        };

        // Only if nothing was done with it.
        if let (Some(starter), [item], false) = (self.starter, self.plate.items(), is_sample)
            && (item.id, item.placement, Topic::ALL.iter().any(|&topic| item.is_marked(topic)) || item.has_ears())
                == (starter, Placement::default(), false)
        {
            self.plate.delete(starter);
        }

        let is_first = self.plate.is_empty();
        self.error = None;

        let id = match opening {
            Ok(project) => {
                self.open_project(project);

                None
            }
            Err(model) => Some(self.plate.add(model, self.bed.size)),
        };

        self.running = None;
        self.grabbed = None;
        self.finished = None;
        self.mode = Mode::Prepare;

        if is_first {
            self.tool = None;
            self.look_from(0.72, 0.56);
        } else {
            self.look_at_all();
        }

        if std::mem::take(&mut self.awaits_starter) && is_sample && is_first {
            self.starter = id;
            self.plate.forget_steps();
        }
    }

    /// Its settings and places are only used if there is nothing yet on any plate. Otherwise the models of its first
    /// plate are added to those on the bed, and its other plates to the plates.
    fn open_project(&mut self, project: Opening) {
        let Opening { mut plates, settings, has_places, mut unused } = project;
        let has_settings = settings.is_some();
        let is_new = self.plate.is_empty() && self.sheets.are_others_empty();
        let mut middle = None;
        let mut uses_settings = false;

        if let (Some(settings), true) = (settings, is_new) {
            let (low, high) = settings.bed();
            middle = Some([0, 1].map(|axis| (high[axis] + low[axis]) as f32 / 2.0));

            match self.use_project(settings) {
                Ok(()) => uses_settings = true,
                Err(error) => {
                    unused.insert(format!("Its settings: {error}"));
                }
            }
        } else if has_settings {
            unused.insert("Its settings, as there were models on the plate".into());
        }

        if !uses_settings {
            for plate in &mut plates {
                plate.settings.clear();
            }
        }

        unused.extend(self.changed_for_objects(&plates));
        unused.extend(self.changed_for_plates(&plates));

        let middle = middle.filter(|_| has_places);
        let first = plates.iter().position(|plate| !plate.models.is_empty()).unwrap_or_default();

        // Without the empty ones it is still known which is which, as they go after those that are there.
        if !is_new {
            plates.retain(|plate| !plate.models.is_empty());
        }

        let mut stay = true;
        let mut sheets = Vec::new();

        for (index, FoundPlate { name, settings, models }) in plates.into_iter().enumerate() {
            let is_on_bed = if is_new { index == first } else { index == 0 };
            let mut waiting = Plate::default();

            if !models.is_empty() {
                let plate = if is_on_bed { &mut self.plate } else { &mut waiting };
                stay &= plate.add_found(models, middle, self.bed.size);
            }

            waiting.forget_steps();

            if is_new || !is_on_bed {
                sheets.push(Sheet { name, settings, plate: waiting });
            }
        }

        if is_new {
            self.sheets = Sheets::new(sheets, first);
        } else if !self.sheets.add(sheets) {
            unused.insert("Some plates, as there are too many".into());
        }

        if has_places && !stay {
            unused.insert("Where the models stand".into());
        }

        self.starter = None;
        self.unused = unused.into_iter().collect();
    }

    /// What is not done here of the settings that plates have of their own, in words.
    fn changed_for_plates(&self, plates: &[FoundPlate]) -> BTreeSet<String> {
        let Ok(plan) = &self.choices.plan else { return BTreeSet::new() };
        let mut words = BTreeSet::new();

        for (index, plate) in plates.iter().enumerate().filter(|(_, plate)| !plate.settings.is_empty()) {
            let name = format!("Of plate {}", index + 1);

            match settings::change(plan, &plate.settings) {
                Ok(own) => {
                    let more = own.changes.into_iter().filter(|change| !plan.changes.contains(change));
                    words.extend(more.map(|change| format!("{name}: {change}")));
                }
                Err(error) => {
                    words.insert(format!("{name}: {error}"));
                }
            }
        }

        words
    }

    /// Puts another plate on the bed. What was sliced goes, as only one plate is kept sliced.
    fn go_to_plate(&mut self, index: usize) {
        if index == self.sheets.index() {
            return;
        }

        self.plate.settle();
        self.sheets.go_to(index, &mut self.plate);

        // The same numbers stand for other shapes there.
        self.view.keep_shapes(|_| false);

        self.running = None;
        self.finished = None;
        self.grabbed = None;
        self.turning = None;
        self.brush.carried = None;
        self.brush.spot = None;
        self.ears.carried = None;
        self.playing = None;
        self.simulating = None;
        self.error = None;
        self.tool = None;
        self.mode = Mode::Prepare;
        self.look_at_all();
    }

    /// What the settings of the panel go over on this plate. None where they are those of the profiles.
    fn settings_of_plate(&self) -> Option<&Changes> {
        Some(&self.sheets.current().settings).filter(|own| !own.is_empty())
    }

    /// What is changed from the profiles for all that is on this plate. What is set here goes before what its file says.
    fn all_changes(&self) -> Changes {
        let mut changes = self.sheets.current().settings.clone();
        changes.extend(self.changes.clone());

        changes
    }

    /// For its file, without an ending.
    fn gcode_name(&self) -> Option<String> {
        let name = &self.plate.items().first()?.model.name;

        // The same model can be first on several plates.
        Some(match self.sheets.len() {
            1 => name.clone(),
            _ => format!("{name}_plate_{}", self.sheets.index() + 1),
        })
    }

    /// What is not done here of the settings that models have of their own, in words.
    fn changed_for_objects(&self, plates: &[FoundPlate]) -> BTreeSet<String> {
        let Ok(plan) = &self.choices.plan else { return BTreeSet::new() };
        let models = plates.iter().flat_map(|plate| &plate.models);
        let own: BTreeSet<&Changes> = models.map(|found| &found.settings).collect();

        let in_words = |own| match settings::own_plan(plan, own) {
            Ok(own) => {
                let more = own.changes.into_iter().filter(|change| !plan.changes.contains(change));

                more.map(|change| format!("Of one object: {change}")).collect()
            }
            Err(error) => vec![format!("Of one object: {error}")],
        };

        own.into_iter().filter(|own| !own.is_empty()).flat_map(in_words).collect()
    }

    /// Goes on with the settings of a project, until something else is chosen.
    fn use_project(&mut self, settings: Settings) -> Result<(), String> {
        let (low, high) = settings.bed();

        if !(0..2).all(|axis| (1.0..MOST_BED).contains(&(high[axis] - low[axis]))) {
            return Err("they have no bed to print on".into());
        }

        let plan = Plan::from_settings(settings).map_err(in_words)?;

        let name = |key| {
            let name = plan.settings.texts(key).next().filter(|name| !name.is_empty());

            name.unwrap_or("From the project").to_owned()
        };

        let chosen = Choice {
            printer: name("printer_settings_id"),
            process: name("print_settings_id"),
            filament: name("filament_settings_id"),
        };

        self.set_bed(&plan);
        self.changes.clear();
        self.choices.chosen = chosen.clone();
        self.choices.plan = Ok(plan);
        let before = std::mem::replace(&mut self.choice, chosen);
        self.before_project.get_or_insert(before);

        Ok(())
    }

    fn set_bed(&mut self, plan: &Plan) {
        let (low, high) = plan.settings.bed();
        let size = [0, 1].map(|axis| (high[axis] - low[axis]) as f32);
        self.bed = Bed { middle: middle_of_bed(plan), size };
        self.view.set_bed(&self.graphics.device, size);
    }

    fn place(&mut self, id: u64, placement: Placement) {
        let Some(item) = self.plate.items().iter().find(|item| item.id == id) else { return };
        let (before, middle) = (item.placement, item.model.middle());
        self.plate.place(id, placement);

        // Under a pointer that turns the model, nothing else moves.
        if self.turning.is_some() {
            return;
        }

        // The camera goes with a model that is on its own.
        let [item] = self.plate.items() else { return };

        if before.scale == placement.scale {
            self.camera.target.z += item.model.middle() - middle;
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
            if self.sheets.are_others_empty() {
                self.unused.clear();
            }

            self.running = None;
            self.finished = None;
            self.tool = None;
        }
    }

    /// Shortcuts for the models. Also ends a step that can be undone.
    fn use_model_keys(&mut self, context: &egui::Context) {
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
                    (Key::Delete | Key::Backspace, false, false) => match (self.shown_zone(), self.shown_ear()) {
                        (Some(zone), _) => self.plate.delete_zone(zone),
                        (None, Some(ear)) => self.plate.delete_ear(ear),
                        (None, None) => self.delete_selected(),
                    },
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
        let Ok(plan) = &self.choices.plan else { return };

        if self.plate.is_empty() {
            return;
        }

        match settings::change(plan, &self.all_changes()) {
            Ok(plan) => {
                let plan = plan.on_plate(self.sheets.plate_name());
                self.error = None;

                self.running = Some(Running {
                    wanted: self.wanted(),
                    filament: Filament { diameter: plan.printer().filament_diameter, density: plan.filament_density() },
                    since: Instant::now(),
                    task: Task::start(context, self.plate.objects(), &plan),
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

                let Some(before) = &self.before_project else {
                    self.choose(&self.choice.clone());

                    return Ok(None);
                };

                // The project stays as it is, but there may be something else to choose now.
                let choices = self.profiles.choose(before)?;
                self.before_project = Some(choices.chosen);

                self.choices = Choices {
                    chosen: self.choice.clone(),
                    plan: std::mem::replace(&mut self.choices.plan, Err(String::new())),
                    ..choices
                };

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

                // Those of its plates are not shown anywhere, and go with the rest of the project.
                if self.before_project.take().is_some() {
                    self.sheets.forget_settings();
                }

                match &choices.plan {
                    Ok(plan) => {
                        self.set_bed(plan);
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

        let Some(result) = self.running.as_ref().and_then(|running| running.task.result()) else { return };
        let Some(running) = self.running.take() else { return };

        match result {
            Ok(sliced) => {
                self.reader.restart();
                let layers = sliced.lines.layer_count();
                let showed_all = self.finished.as_ref().is_none_or(|finished| self.layer >= finished.layer_tops.len());

                let layer = if showed_all { layers } else { self.layer.min(layers) };

                self.finished = Some(Finished {
                    wanted: running.wanted,
                    filament: running.filament,
                    layer_tops: sliced.layer_tops,
                    lines: sliced.lines.len(),
                    gcode: sliced.gcode,
                    took: running.since.elapsed(),
                    playback: sliced.playback,
                    text: None,
                    drawn: None,
                });

                self.view.set_print(&self.graphics.device, None);
                self.show_layer(layer);
                self.playing = None;
                self.view.set_lines(&self.graphics.device, sliced.lines);

                // Who has gone on to the printers stays there.
                if !self.is_at_printers() {
                    self.mode = Mode::Preview;
                }
            }
            Err(error) => self.error = Some(format!("Could not slice: {error}")),
        }
    }

    /// Whether the printers are shown, in place of the models.
    fn is_at_printers(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.mode == Mode::Printer;

        #[cfg(target_arch = "wasm32")]
        false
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
        self.reads &= is_on;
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
    fn use_playback_keys(&mut self, context: &egui::Context) {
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
        let (Mode::Preview, Some(finished)) = (self.mode, &mut self.finished) else { return Shown::Models };
        let top = |layer: usize| layer.checked_sub(1).map_or(0.0, |last| finished.layer_tops[last]);

        // Of models that have been moved since, the rest does not go with the lines.
        let shadow_above = (self.shows_shadow
            && self.layer < finished.layer_tops.len()
            && finished.wanted.plate == self.plate.contents())
        .then(|| top(self.layer));

        let is_by_type = self.color_by == ColorBy::LineType;

        if !self.simulates && is_by_type {
            return Shown::Lines { layers: self.layer, shadow_above };
        }

        let drawn = finished.drawn.filter(|scale| scale.by == self.color_by);

        let scale = drawn.unwrap_or_else(|| {
            let scale = finished.playback.scale(self.color_by);
            self.view.set_print(&self.graphics.device, Some(&finished.playback.print(&scale)));

            scale
        });

        finished.drawn = Some(scale);

        let extras = if self.simulates { self.extras } else { Extras::default() };
        let pale_below = (top(self.layer) + top(self.layer.saturating_sub(1))) / 2.0;

        Shown::Print {
            moment: Moment {
                dot: 7.0 * pixels_per_point,
                pale_below: (self.simulates && is_by_type).then_some(pale_below),
                colors_value: !is_by_type,
                ..finished.playback.moment(self.at, extras, &scale)
            },
            shadow_above,
        }
    }

    /// For each model, its color and place. What is wrong shows, and what is selected stands out.
    fn standing(&self, look: &Look) -> Vec<Standing> {
        let is_preparing = self.mode == Mode::Prepare;
        let is_any_selected = is_preparing && self.plate.selected().next().is_some();
        let wrong = self.plate.outside(self.bed.size).into_iter().zip(self.plate.overlapping());

        let models = self.plate.items().iter().zip(wrong).map(|(item, (is_outside, overlaps))| {
            let color = if is_preparing && (is_outside || overlaps) { look.error } else { look.model };
            let is_dim = is_any_selected && !self.plate.is_selected(item.id);
            let color = if is_dim { color.lerp_to_gamma(look.bed, 0.45) } else { color };

            // So that shapes inside can be seen.
            let opacity = if is_preparing && self.tool == Some(Tool::Modify) { 0.45 } else { 1.0 };

            Standing { shape: item.shape, at: item.at(), color: theme::screen(color), opacity }
        });

        let marks = self.plate.items().iter().filter(|_| is_preparing).flat_map(|item| {
            // One of them would hide the other.
            let is_shown = |topic: Topic| !matches!(self.tool, Some(Tool::Paint(other)) if other != topic);

            item.marks().filter(move |(_, topic, _)| is_shown(*topic)).map(|(shape, topic, color)| {
                let colors = if topic == Topic::Seams { theme::SEAMS } else { theme::PAINTS };
                let color = colors[usize::from(color == Color::BLOCKED)];

                Standing { shape, at: item.at(), color: theme::screen(color), opacity: 1.0 }
            })
        });

        let chosen = self.shown_zone();

        let zones = self.plate.items().iter().filter(|_| is_preparing).flat_map(|item| {
            item.zones().map(move |(zone, purpose, solid)| {
                let color = match purpose {
                    Purpose::Wanted => theme::PAINTS[0],
                    Purpose::Blocked => theme::PAINTS[1],
                    Purpose::Cut => theme::PARTS[0],
                    Purpose::Modify => theme::PARTS[1],
                    Purpose::Seam(SeamKind::Blocked) => theme::SEAMS[1],
                    Purpose::Seam(SeamKind::Neutral) => theme::PARTS[0],
                    Purpose::Seam(_) => theme::SEAMS[0],
                };

                let opacity = if chosen == Some([item.id, zone]) { 0.65 } else { 0.35 };

                Standing { shape: solid.shape, at: item.at(), color: theme::screen(color), opacity }
            })
        });

        let chosen = self.shown_ear();
        let are_printed = self.has_painted_brim();

        let ears = self.plate.items().iter().filter(|_| is_preparing).flat_map(|item| {
            item.ears().map(move |(ear, solid)| {
                let color = if chosen == Some([item.id, ear]) { look.accent } else { theme::EARS };
                let opacity = if are_printed { 1.0 } else { 0.35 };

                Standing { shape: solid.shape, at: item.at(), color: theme::screen(color), opacity }
            })
        });

        models.chain(marks).chain(zones).chain(ears).collect()
    }

    /// The 3D view, behind everything. The models are in the middle of `free`, where no panel is.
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
            models: self.standing(look),
        };

        self.use_rings(ui, &response, rect, &picture);
        let face = self.use_tool(ui, &response, rect, &picture);

        let is_used = self.brush.last.is_some() || self.brush.carried.is_some() || self.ears.carried.is_some();

        if self.grabbed.is_some() || self.turning.is_some() || is_used {
            // The models move or are painted, and not the camera.
            zoom_camera(ui, &response, &mut self.camera);
        } else {
            move_camera(ui, &response, &mut self.camera, rect.height());
        }

        picture.camera = self.camera;
        picture.models = self.standing(look);

        for item in self.plate.items() {
            if !self.view.has_shape(item.shape) {
                let mesh = &item.model.mesh;
                self.view.set_shape(&self.graphics.device, item.shape, &mesh.vertices, &mesh.triangles);
            }
        }

        for item in self.plate.items() {
            for (shape, topic, color) in item.marks() {
                if self.view.has_shape(shape) {
                    continue;
                }

                let corners = item.mark_corners(topic, color);
                let triangles: Vec<[u32; 3]> =
                    (0..corners.len() as u32 / 3).map(|index| [0, 1, 2].map(|corner| 3 * index + corner)).collect();

                self.view.set_shape(&self.graphics.device, shape, &corners, &triangles);
            }
        }

        let of_zones = self.plate.items().iter().flat_map(Item::zones).map(|(_, _, solid)| solid);
        let of_ears = self.plate.items().iter().flat_map(Item::ears).map(|(_, solid)| solid);

        for solid in of_zones.chain(of_ears) {
            if !self.view.has_shape(solid.shape) {
                let mesh = &solid.mesh;
                self.view.set_shape(&self.graphics.device, solid.shape, &mesh.vertices, &mesh.triangles);
            }
        }

        self.view.keep_shapes(|shape| {
            self.plate.items().iter().any(|item| {
                item.shape == shape
                    || item.marks().any(|(mark, ..)| mark == shape)
                    || item.zones().any(|(_, _, solid)| solid.shape == shape)
                    || item.ears().any(|(_, solid)| solid.shape == shape)
            })
        });

        let before = self.view.texture().map(|texture| texture.size());
        self.view.draw(&self.graphics.device, &self.graphics.queue, &picture);

        to_texture(&self.graphics, &self.view, before, &mut self.texture);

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

        self.draw_rings(ui, look, &response, rect, &picture);

        if let Some((place, radius)) = self.brush.spot {
            ui.painter().circle_stroke(place, radius, egui::Stroke::new(1.5, look.ink));
        }

        if self.plate.is_empty() {
            let (text, font) = ("Open a model, or drop an STL or OBJ file here", FontId::proportional(17.0));
            ui.painter().text(free.center(), Align2::CENTER_CENTER, text, font, look.dim);
        }
    }

    /// Around the model that the Rotate tool turns.
    fn rings(&self) -> Option<Rings> {
        if self.mode != Mode::Prepare || self.tool != Some(Tool::Rotate) {
            return None;
        }

        let item = self.plate.only_selected()?;
        let turning = self.turning.as_ref().filter(|turning| turning.id == item.id);

        Some(turning.map_or_else(|| Rings::around(item.at(), &item.model), |turning| turning.rings))
    }

    /// Turns the model whose ring is dragged.
    fn use_rings(&mut self, ui: &Ui, response: &egui::Response, rect: Rect, picture: &Picture) {
        let (Some(rings), Some(item)) = (self.rings(), self.plate.only_selected()) else {
            self.turning = None;

            return;
        };

        let (id, placement) = (item.id, item.placement);
        let screen = screen(rect, picture);

        if response.drag_started_by(PointerButton::Primary) {
            let pressed = ui.input(|input| input.pointer.press_origin());

            self.turning =
                pressed.and_then(|pointer| Turning::start(id, placement, rings, screen, from_middle(rect, pointer)));
        } else if !response.dragged_by(PointerButton::Primary) {
            self.turning = None;
        }

        if let (Some(turning), Some(pointer)) = (&mut self.turning, response.interact_pointer_pos()) {
            let step = if ui.input(|input| input.modifiers.shift) { 1.0 } else { 5.0 };
            let turned = turning.turn(screen, from_middle(rect, pointer), step);

            if turned != placement {
                self.place(id, turned);
            }

            ui.ctx().request_repaint();
        }
    }

    fn draw_rings(&self, ui: &Ui, look: &Look, response: &egui::Response, rect: Rect, picture: &Picture) {
        let Some(rings) = self.rings() else { return };
        let screen = screen(rect, picture);

        let chosen = match &self.turning {
            Some(turning) => Some(turning.axis),
            // Not while the camera turns.
            None => response
                .hover_pos()
                .filter(|_| !response.dragged())
                .and_then(|pointer| rings.find(screen, from_middle(rect, pointer))),
        };

        let on_screen = |place: Flat| rect.center() + vec2(place.x, -place.y);

        for (axis, color) in theme::AXES.into_iter().enumerate() {
            let is_chosen = chosen == Some(axis);
            // While one is used, the others step back.
            let strength = if self.turning.is_some() && !is_chosen { 0.3 } else { 1.0 };

            for (line, is_near) in rings.lines(axis, screen) {
                let color = color.gamma_multiply(if is_near { strength } else { strength * 0.35 });
                let stroke = egui::Stroke::new(if is_chosen { 4.0 } else { 2.5 }, color);
                ui.painter().line_segment(line.map(on_screen), stroke);
            }
        }

        if chosen.is_some() {
            ui.set_cursor_icon(if self.turning.is_some() { CursorIcon::Grabbing } else { CursorIcon::Grab });
        }

        if let (Some(turning), Some(pointer)) = (&self.turning, response.interact_pointer_pos()) {
            let text = format!("{} {:.0}°", ["X", "Y", "Z"][turning.axis], turning.degrees);
            let text = ui.painter().layout_no_wrap(text, FontId::proportional(15.0), look.ink);
            let place = Rect::from_min_size(pointer + vec2(18.0, -34.0), text.size());
            ui.painter().rect_filled(place.expand2(vec2(8.0, 4.0)), 6.0, look.panel);
            ui.painter().galley(place.min, text, look.ink);
        }
    }

    /// Paints the model under the pointer.
    fn use_brush(&mut self, ui: &Ui, response: &egui::Response, rect: Rect, picture: &Picture, topic: Topic) {
        /// Between two places where it paints, of its radius.
        const STEP: f32 = 0.5;

        /// In one picture, so that a fast pointer does not make the window wait.
        const MOST_STEPS: f32 = 16.0;

        let pick = |plate: &Plate, pointer| {
            let (eye, direction) = picture.ray(from_middle(rect, pointer) / half_of(rect));

            plate.pick(eye, direction).map(|hit| (hit, direction))
        };

        // How wide the brush is there, on the screen.
        let width = |hit: &Hit, direction: Place, radius: f32| {
            let beside = hit.place + direction.any_orthonormal_vector() * radius;
            let way = picture.find(beside)? - picture.find(hit.place)?;

            Some((way * half_of(rect)).length())
        };

        let (is_down, is_pressed, moves_camera) =
            ui.input(|input| (input.pointer.primary_down(), input.pointer.primary_pressed(), input.modifiers.shift));

        let Some(pointer) = response.interact_pointer_pos().or(response.hover_pos()) else {
            self.brush.last = None;

            return;
        };

        let found = pick(&self.plate, pointer);

        // The camera turns when the pointer was pressed beside the models.
        let begins = is_pressed && !moves_camera && response.contains_pointer() && found.is_some();
        let from = self.brush.last.filter(|_| is_down).or(begins.then_some(pointer));
        let radius = self.brush.radius;

        let spot = found.as_ref().and_then(|(hit, direction)| width(hit, *direction, radius));
        self.brush.spot = spot.filter(|_| from.is_some() || !response.dragged()).map(|width| (pointer, width));
        self.brush.last = from.map(|_| pointer).filter(|_| is_down);

        let Some(from) = from else { return };

        if begins && let Some((hit, _)) = &found {
            self.plate.select(Some(hit.id), false);
        }

        let way = pointer - from;
        let steps = (way.length() / (STEP * spot.unwrap_or(f32::INFINITY)).max(1.0)).ceil().clamp(1.0, MOST_STEPS);

        for step in 1..=steps as usize {
            if let Some((hit, _)) = pick(&self.plate, from + way * (step as f32 / steps)) {
                self.plate.paint(&hit, radius, topic, self.brush.color);
            }
        }

        ui.ctx().request_repaint();
    }

    /// The selected shape, while shapes are what the tool is for.
    fn shown_zone(&self) -> Option<[u64; 2]> {
        let topic = self.plate.zone()?.purpose.topic();

        let is_for_it = match self.tool {
            Some(Tool::Paint(own)) => topic == Some(own) && self.brush.form.is_some(),
            Some(Tool::Modify) => topic.is_none(),
            _ => false,
        };

        self.plate.selected_zone().filter(|_| self.mode == Mode::Prepare && is_for_it)
    }

    /// What the next shape is for. None if it takes them away.
    fn purpose(&self) -> Option<Purpose> {
        match (self.tool, self.brush.color) {
            (Some(Tool::Modify), _) => self.modifying.purpose,
            // It erases.
            (_, Color::NONE) => None,
            (Some(Tool::Paint(Topic::Seams)), _) => Some(Purpose::Seam(self.brush.seam)),
            (_, Color::BLOCKED) => Some(Purpose::Blocked),
            _ => Some(Purpose::Wanted),
        }
    }

    /// The shape under the pointer that the tool is for.
    fn pick_shape(&self, eye: Place, direction: Place) -> Option<([u64; 2], Place)> {
        match self.tool {
            Some(Tool::Paint(topic)) => self.plate.pick_zone(topic, eye, direction),
            _ => self.plate.pick_part(eye, direction),
        }
    }

    /// Puts shapes around models, selects them, moves them, or takes them away.
    fn use_shapes(&mut self, ui: &Ui, response: &egui::Response, rect: Rect, picture: &Picture, form: Form) {
        /// How far the camera looks down, in radians, for shapes to move over the bed and not up and down.
        const STEEP: f32 = 0.35;

        let ray = |pointer| picture.ray(from_middle(rect, pointer) / half_of(rect));

        let purpose = self.purpose();

        if response.clicked()
            && let Some(pointer) = response.interact_pointer_pos()
        {
            let (eye, direction) = ray(pointer);

            match (self.pick_shape(eye, direction), purpose) {
                (Some((zone, _)), Some(_)) => self.select_zone(zone),
                (Some((zone, _)), None) => self.plate.delete_zone(zone),
                (None, _) => {
                    let hit = self.plate.pick(eye, direction);
                    self.plate.select_zone(None);
                    self.plate.select(hit.as_ref().map(|hit| hit.id), false);

                    if let (Some(hit), Some(purpose)) = (hit, purpose) {
                        self.plate.add_zone(&hit, form, purpose);
                        self.is_for_shape = true;
                    }
                }
            }
        }

        let moves_camera = purpose.is_none() || ui.input(|input| input.modifiers.shift);

        if response.drag_started_by(PointerButton::Primary) && !moves_camera {
            let pressed = ui.input(|input| input.pointer.press_origin());

            let found = pressed.and_then(|pointer| {
                let (eye, direction) = ray(pointer);

                self.pick_shape(eye, direction)
            });

            if let Some((zone, from)) = found {
                self.select_zone(zone);
                let (_, ahead) = picture.ray(Flat::ZERO);
                let is_steep = self.camera.tilt.abs() > STEEP;
                let normal = if is_steep { Place::Z } else { ahead.with_z(0.0).normalize_or(Place::Y) };

                self.brush.carried = self.plate.zone().map(|zone| Carried { from, stood: zone.middle, normal });
            }
        } else if !response.dragged_by(PointerButton::Primary) {
            self.brush.carried = None;
        }

        if let (Some(carried), Some(pointer)) = (&self.brush.carried, response.interact_pointer_pos()) {
            ui.set_cursor_icon(CursorIcon::Grabbing);
            let (eye, direction) = ray(pointer);
            let distance = (carried.from - eye).dot(carried.normal) / direction.dot(carried.normal);

            // Not towards the sky.
            if distance.is_finite()
                && distance > 0.0
                && let Some(zone) = self.plate.zone()
            {
                let middle = carried.stood + eye + direction * distance - carried.from;
                self.set_zone(Zone { middle, ..zone });
            }

            ui.ctx().request_repaint();
        } else if let Some(pointer) = response.hover_pos().filter(|_| !response.dragged()) {
            let (eye, direction) = ray(pointer);

            if self.pick_shape(eye, direction).is_some() {
                ui.set_cursor_icon(if purpose.is_some() { CursorIcon::Grab } else { CursorIcon::PointingHand });
            } else if purpose.is_some() && self.plate.pick(eye, direction).is_some() {
                ui.set_cursor_icon(CursorIcon::Crosshair);
            }
        }
    }

    /// Selects a shape. The tool is then for more of the same kind.
    fn select_zone(&mut self, zone: [u64; 2]) {
        self.plate.select_zone(Some(zone));

        self.is_for_shape = true;

        let Some(Zone { form, purpose, .. }) = self.plate.zone() else { return };

        match purpose {
            Purpose::Wanted | Purpose::Blocked => {
                self.brush.form = Some(form);
                self.brush.color = if purpose == Purpose::Wanted { Color::WANTED } else { Color::BLOCKED };
            }
            Purpose::Seam(kind) => {
                self.brush.form = Some(form);
                self.set_seam(kind);
            }
            Purpose::Cut | Purpose::Modify => self.modifying = Modifying { purpose: Some(purpose), form },
        }
    }

    /// What the next shape says of seams.
    fn set_seam(&mut self, kind: SeamKind) {
        self.brush.seam = kind;
        self.brush.color = if kind == SeamKind::Blocked { Color::BLOCKED } else { Color::WANTED };
    }

    /// Changes the selected shape, and keeps it near the bed.
    fn set_zone(&mut self, zone: Zone) {
        let [width, depth] = self.bed.size;
        let most = Place::new(width, depth, width.max(depth));
        let middle = zone.middle.clamp(-most.with_z(0.0), most);

        self.plate.set_zone(Zone { middle, ..zone });
    }

    /// The selected ear, while the tool is for ears.
    fn shown_ear(&self) -> Option<[u64; 2]> {
        let is_for_ears = self.mode == Mode::Prepare && self.tool == Some(Tool::Ears);

        self.plate.selected_ear().filter(|_| is_for_ears)
    }

    /// Whether the ears are printed.
    fn has_painted_brim(&self) -> bool {
        let Ok(plan) = &self.choices.plan else { return false };

        self.is_for_shown(|own| {
            let usual = || settings::choice("brim_type", &plan.settings, &self.changes);

            own.get("brim_type").map_or_else(usual, String::as_str) == "painted"
        })
    }

    /// Puts ears under models, selects them, or moves them.
    fn use_ears(&mut self, ui: &Ui, response: &egui::Response, rect: Rect, picture: &Picture) {
        let ray = |pointer| picture.ray(from_middle(rect, pointer) / half_of(rect));

        let on_bed = |pointer| {
            let (eye, direction) = ray(pointer);
            let distance = -eye.z / direction.z;

            // Not towards the sky.
            (distance.is_finite() && distance > 0.0).then(|| (eye + direction * distance).truncate())
        };

        if response.clicked()
            && let Some(pointer) = response.interact_pointer_pos()
        {
            let (eye, direction) = ray(pointer);

            if let Some((ear, _)) = self.plate.pick_ear(eye, direction) {
                self.plate.select_ear(Some(ear));
            } else {
                let hit = self.plate.pick(eye, direction);
                self.plate.select_ear(None);
                self.plate.select(hit.as_ref().map(|hit| hit.id), false);

                if let Some(hit) = hit {
                    self.plate.add_ear(&hit, self.ears.radius);
                }
            }
        }

        if response.drag_started_by(PointerButton::Primary) && !ui.input(|input| input.modifiers.shift) {
            let pressed = ui.input(|input| input.pointer.press_origin());

            let found = pressed.and_then(|pointer| {
                let (eye, direction) = ray(pointer);

                Some((self.plate.pick_ear(eye, direction)?.0, on_bed(pointer)?))
            });

            if let Some((ear, from)) = found {
                self.plate.select_ear(Some(ear));
                self.ears.carried = self.plate.ear_place().map(|at| at - from);
            }
        } else if !response.dragged_by(PointerButton::Primary) {
            self.ears.carried = None;
        }

        if let (Some(way), Some(pointer)) = (self.ears.carried, response.interact_pointer_pos()) {
            ui.set_cursor_icon(CursorIcon::Grabbing);

            if let Some(at) = on_bed(pointer) {
                let most = Flat::from(self.bed.size);
                self.plate.move_ear((at + way).clamp(-most, most));
            }

            ui.ctx().request_repaint();
        } else if let Some(pointer) = response.hover_pos().filter(|_| !response.dragged()) {
            let (eye, direction) = ray(pointer);

            if self.plate.pick_ear(eye, direction).is_some() {
                ui.set_cursor_icon(CursorIcon::Grab);
            } else if self.plate.pick(eye, direction).is_some() {
                ui.set_cursor_icon(CursorIcon::Crosshair);
            }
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
        self.brush.spot = None;

        if self.mode != Mode::Prepare || self.plate.is_empty() {
            self.grabbed = None;
            self.brush.last = None;
            self.brush.carried = None;
            self.ears.carried = None;

            return None;
        }

        if self.tool == Some(Tool::Ears) {
            self.grabbed = None;
            self.brush.last = None;
            self.brush.carried = None;
            self.use_ears(ui, response, rect, picture);

            return None;
        }

        self.ears.carried = None;

        if let Some(Tool::Paint(topic)) = self.tool {
            self.grabbed = None;

            match self.brush.form {
                Some(form) => {
                    self.brush.last = None;
                    self.use_shapes(ui, response, rect, picture, form);
                }
                None => {
                    self.brush.carried = None;
                    self.use_brush(ui, response, rect, picture, topic);
                }
            }

            return None;
        }

        self.brush.last = None;

        if self.tool == Some(Tool::Modify) {
            self.grabbed = None;
            self.use_shapes(ui, response, rect, picture, self.modifying.form);

            return None;
        }

        self.brush.carried = None;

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
            let pointer = response.interact_pointer_pos();

            let is_on_ring = pointer.is_some_and(|pointer| {
                let rings = self.rings();

                rings.is_some_and(|rings| rings.find(screen(rect, picture), from_middle(rect, pointer)).is_some())
            });

            // A ring may be beside the model that it is for.
            if !is_on_ring {
                let found = pointer.and_then(|pointer| pick(&self.plate, pointer));
                self.plate.select(found.map(|(hit, _)| hit.id), is_more);
            }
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

                // Before the name, so that they stay where they are when another is chosen.
                self.show_plates(ui, look);

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let is_dark = ui.ctx().theme() == Theme::Dark;
                    let (name, other) = if is_dark { ("Light", Theme::Light) } else { ("Dark", Theme::Dark) };

                    if ui.button(name).on_hover_text("Change the colors").clicked() {
                        ui.ctx().set_theme(other);
                    }

                    if ui.button("About").clicked() {
                        self.shows_about ^= true;
                    }

                    if ui.button("Help").on_hover_text("Mouse and keyboard (F1)").clicked() {
                        self.shows_help ^= true;
                    }

                    #[cfg(not(target_arch = "wasm32"))]
                    self.updates.show_notice(ui, look);

                    if let Some(item) = self.plate.items().first() {
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let name = RichText::new(&item.model.name).color(look.bar_ink);
                            ui.add(egui::Label::new(name).truncate());
                        });
                    }
                });
            });
        });
    }

    /// A button for each, if there are several.
    fn show_plates(&mut self, ui: &mut Ui, look: &Look) {
        /// For the name of the model, and the buttons at the other end of the bar.
        const OTHERS: f32 = 340.0;

        if self.sheets.len() == 1 || self.is_at_printers() {
            return;
        }

        let current = self.sheets.index();
        let mut wanted = current;
        let room = (ui.available_width() - OTHERS).max(80.0);

        // So that a wheel reaches those that have no room.
        ui.style_mut().always_scroll_the_only_direction = true;

        egui::ScrollArea::horizontal().max_width(room).show(ui, |ui| {
            for (index, (name, hint)) in self.sheets.labels(&self.plate).into_iter().enumerate() {
                let is_chosen = index == current;
                let text = RichText::new(name).color(if is_chosen { look.bar } else { look.bar_ink });
                let fill = if is_chosen { look.bar_accent } else { look.bar };
                let button = ui.add(egui::Button::new(text).fill(fill).selected(false)).on_hover_text(&hint);

                button.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, is_chosen, &hint));

                if button.clicked() {
                    wanted = index;
                }
            }
        });

        ui.add_space(10.0);
        self.go_to_plate(wanted);
    }

    fn show_modes(&mut self, ui: &mut Ui, look: &Look, rect: Rect) {
        theme::panel(ui, look, "modes", rect, vec2(6.0, 6.0), |ui| {
            let whole = ui.max_rect();

            let modes = [
                (Mode::Prepare, BOX, "Prepare"),
                (Mode::Preview, LAYERS, "Preview"),
                #[cfg(not(target_arch = "wasm32"))]
                (Mode::Printer, PRINTER, "Printer"),
            ];

            let width = (whole.width() - 6.0 * (modes.len() - 1) as f32) / modes.len() as f32;

            for (index, (mode, icon, name)) in modes.into_iter().enumerate() {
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

                // Makes room for how far a print is.
                #[cfg(not(target_arch = "wasm32"))]
                let lift = if mode == Mode::Printer && self.printers.progress().is_some() { 6.0 } else { 0.0 };

                #[cfg(target_arch = "wasm32")]
                let lift = 0.0;

                theme::draw_icon(ui, icon, rect.center() - vec2(0.0, 12.0 + lift), 25.0, look.ink);
                let place = rect.center() + vec2(0.0, 18.0 - lift);
                ui.painter().text(place, Align2::CENTER_CENTER, name, FontId::proportional(15.0), look.ink);
                theme::focus_ring(ui, look, &response);

                #[cfg(not(target_arch = "wasm32"))]
                if mode == Mode::Printer {
                    self.show_progress(ui, look, rect, &response);
                }

                if response.clicked() {
                    if mode != Mode::Preview || self.finished.is_some() {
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
            // So that all of them fit in a small window.
            if rect.width() < 720.0 {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.spacing_mut().button_padding.x = theme::NARROW / 2.0;
            }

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

                    group(ui, "Parts", &mut |ui| {
                        let is_chosen = self.tool == Some(Tool::Modify);
                        let modify = theme::tool(ui, look, MODIFY, "Modify", is_chosen, !self.plate.is_empty());
                        let hint = "Put shapes with other settings inside, or that cut something out";

                        if modify.on_hover_text(hint).clicked() {
                            self.tool = (!is_chosen).then_some(Tool::Modify);
                        }
                    });

                    for (topic, title, icon, hint) in [
                        (
                            Topic::Supports,
                            "Supports",
                            PAINT,
                            "Paint or put shapes where supports should be, and where not",
                        ),
                        (Topic::Seams, "Seams", SEAM, "Paint or put shapes where seams should be, and where not"),
                    ] {
                        group(ui, title, &mut |ui| {
                            let is_chosen = self.tool == Some(Tool::Paint(topic));
                            let paint = theme::tool(ui, look, icon, "Paint", is_chosen, !self.plate.is_empty());

                            if paint.on_hover_text(hint).clicked() {
                                self.tool = (!is_chosen).then_some(Tool::Paint(topic));
                                // It is for the other tool.
                                self.plate.select_zone(None);
                            }
                        });
                    }

                    group(ui, "Brim", &mut |ui| {
                        let is_chosen = self.tool == Some(Tool::Ears);
                        let ears = theme::tool(ui, look, EARS, "Ears", is_chosen, !self.plate.is_empty());

                        if ears.on_hover_text("Put discs of brim where the model could come off the bed").clicked() {
                            self.tool = (!is_chosen).then_some(Tool::Ears);
                        }
                    });

                    group(ui, "Plate", &mut |ui| {
                        if theme::tool(ui, look, ARRANGE, "Arrange", false, !self.plate.is_empty()).clicked() {
                            self.arrange();
                        }

                        // In a narrow window there are only the shortcuts.
                        if ui.available_width() > 52.0
                            && theme::tool(ui, look, UNDO_ICON, "Undo", false, self.plate.can_undo()).clicked()
                        {
                            self.undo();
                        }

                        if ui.available_width() > 52.0
                            && theme::tool(ui, look, REDO_ICON, "Redo", false, self.plate.can_redo()).clicked()
                        {
                            self.redo();
                        }
                    });
                }
                Mode::Preview => {
                    group(ui, "Color by", &mut |ui| {
                        // With the tools of the simulation, a small window has no room for speed but in the menu.
                        let has_speed = !self.simulates || rect.width() > 720.0;
                        let mut is_in_menu = true;

                        for (icon, by, is_shown) in
                            [(LINES, ColorBy::LineType, true), (SPEED, ColorBy::Speed, has_speed)]
                        {
                            if is_shown {
                                let is_chosen = self.color_by == by;
                                is_in_menu &= !is_chosen;

                                if theme::tool(ui, look, icon, by.name(), is_chosen, true).clicked() {
                                    self.color_by = by;
                                }
                            }
                        }

                        let more = theme::tool(ui, look, MORE, "More", is_in_menu, true);

                        egui::Popup::menu(&more).show(|ui| {
                            for by in ColorBy::VALUES.into_iter().filter(|by| *by != ColorBy::Speed || !has_speed) {
                                let choice = ui.selectable_label(self.color_by == by, by.name());

                                let choice =
                                    if by.hint().is_empty() { choice } else { choice.on_hover_text(by.hint()) };

                                if choice.clicked() {
                                    self.color_by = by;
                                }
                            }
                        });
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
                            let Extras { travels, wipes, retractions, seams, nozzle } = &mut self.extras;
                            let markers = theme::tool(ui, look, MARKERS, "Markers", false, true);
                            let menu = egui::Popup::menu(&markers);

                            // It stays open, to choose more than one.
                            menu.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                                // Else the empty boxes can hardly be seen.
                                ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::new(1.0, look.dim);

                                for (name, hint, is_shown) in [
                                    ("Travel", "Moves without a line, in this layer", travels),
                                    ("Wipes", "Goes back over a line with the filament pulled back", wipes),
                                    (
                                        "Retractions and restarts",
                                        "Where the filament is pulled back, and pushed forward again",
                                        retractions,
                                    ),
                                    ("Seams", "Where outer walls begin and end, in all layers so far", seams),
                                    ("Nozzle", "", nozzle),
                                ] {
                                    let choice = ui.checkbox(is_shown, name);

                                    if !hint.is_empty() {
                                        choice.on_hover_text(hint);
                                    }
                                }
                            });
                        }

                        let file = theme::tool(ui, look, FILE, "File", self.reads, true);

                        if file.on_hover_text("Read the whole G-code, with what each line does").clicked() {
                            self.reads ^= true;

                            if self.reads && !self.simulates {
                                self.simulate(true);
                                self.reads = true;
                            }
                        }
                    });
                }
                #[cfg(not(target_arch = "wasm32"))]
                Mode::Printer => group(ui, "Printers", &mut |ui| {
                    let is_chosen = self.printers.has_chosen();

                    if theme::tool(ui, look, ADD, "Add", false, true).clicked() {
                        self.printers.add(ui.ctx(), &self.brand, &self.choice.printer);
                    }

                    if theme::tool(ui, look, RECONNECT, "Reconnect", false, is_chosen).clicked() {
                        self.printers.reconnect();
                    }

                    if theme::tool(ui, look, CHANGE, "Change", false, is_chosen).clicked() {
                        self.printers.change(ui.ctx());
                    }

                    if theme::tool(ui, look, REMOVE, "Remove", false, is_chosen).clicked() {
                        self.printers.ask_to_remove();
                    }
                }),
            });
        });
    }

    /// On the tab of the printers, to see from the others.
    #[cfg(not(target_arch = "wasm32"))]
    fn show_progress(&self, ui: &Ui, look: &Look, rect: Rect, tab: &egui::Response) {
        let font = TextStyle::Small.resolve(ui.style());

        if let Some(progress) = self.printers.progress() {
            let place = rect.center_bottom() - vec2(0.0, 5.0);
            ui.painter().text(place, Align2::CENTER_BOTTOM, progress, font, look.dim);
        }

        if self.printers.needs_help() {
            ui.painter().circle_filled(rect.center() + vec2(18.0, -22.0), 4.5, look.error);
        }

        let summary = self.printers.summary(look);

        if !summary.is_empty() {
            tab.clone().on_hover_text(summary);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn show_printers(&mut self, ui: &mut Ui, look: &Look, side: Rect, free: Rect, frame: &mut eframe::Frame) {
        self.printers.show(
            ui,
            look,
            [side, free],
            Some(&self.graphics),
            &self.brands,
            [&self.brand, &self.choice.printer],
        );

        // At once, as the keychain already has the key.
        if let (Some(printers), Some(storage)) = (self.printers.take_changed(), frame.storage_mut()) {
            storage.set_string(PRINTERS, printers);
            storage.flush();
        }
    }

    /// The brand, and what it has. Something else may have to go with a new choice.
    fn show_profiles(&mut self, ui: &mut Ui, look: &Look) {
        let brands: Vec<String> = self.brands.iter().map(|brand| brand.1.clone()).collect();
        let brand = self.brands.iter().find(|brand| brand.0 == self.brand).map_or("", |brand| &brand.1);

        if let Some(index) = show_list(ui, look, &mut self.list, "Brand", brand, &brands) {
            self.brand = self.brands[index].0.clone();

            if let Some(before) = self.before_project.take() {
                self.choice = before;
            }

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
            // What only the project has cannot be chosen again.
            if let Some(before) = &self.before_project {
                for (names, wanted, before) in [
                    (&self.choices.printers, &mut wanted.printer, &before.printer),
                    (&self.choices.processes, &mut wanted.process, &before.process),
                    (&self.choices.filaments, &mut wanted.filament, &before.filament),
                ] {
                    if !names.contains(wanted) {
                        wanted.clone_from(before);
                    }
                }
            }

            self.choose(&wanted);
        }

        if self.before_project.is_some() {
            let text = "These settings are the project's own, until you choose another here.";
            ui.label(RichText::new(text).color(look.dim));
        }

        if !self.unused.is_empty() {
            let title = format!("In the file, but not used ({})", self.unused.len());

            egui::CollapsingHeader::new(title).default_open(true).show(ui, |ui| {
                for what in &self.unused {
                    ui.label(RichText::new(what).color(look.dim));
                }
            });
        }
    }

    /// In place of the settings, and wider.
    fn show_reader(&mut self, ui: &mut Ui, look: &Look, rect: Rect) {
        let Some(finished) = &mut self.finished else { return };
        let text = finished.text.get_or_insert_with(|| Text::new(&finished.gcode));
        let mut asked = None;

        theme::panel(ui, look, "reader", rect, vec2(12.0, 10.0), |ui| {
            asked = self.reader.show(ui, look, (&finished.gcode, text), &finished.playback, self.at);
        });

        match asked {
            Some(Asked::Close) => self.reads = false,
            Some(Asked::Show(at)) => self.show_moves(at.done),
            None => {}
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

            let selected = self.plate.selected().count();
            let of_shape = self.shown_zone().and_then(|_| self.plate.zone_settings().cloned());
            let is_of_shape = of_shape.is_some() && self.is_for_shape;
            let is_own = (self.is_for_selected && selected > 0) || is_of_shape;

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;

                if theme::tab(ui, look, "All objects", !is_own).clicked() {
                    self.is_for_selected = false;
                    self.is_for_shape = false;
                }

                let name = match selected {
                    _ if of_shape.is_some() => "Object".to_owned(),
                    0 | 1 => "Selected object".to_owned(),
                    _ => format!("{selected} selected"),
                };

                ui.add_enabled_ui(selected > 0, |ui| {
                    let hint = "Settings that go over those of all objects";

                    if theme::tab(ui, look, &name, is_own && !is_of_shape).on_hover_text(hint).clicked() {
                        self.is_for_selected = true;
                        self.is_for_shape = false;
                    }
                });

                if of_shape.is_some() {
                    let hint = "Settings of what of the object is inside the shape";

                    if theme::tab(ui, look, "Shape", is_of_shape).on_hover_text(hint).clicked() {
                        self.is_for_shape = true;
                    }
                }
            });

            // Those of all are what those of one object go over.
            let mut beneath = if is_own { self.all_changes() } else { self.sheets.current().settings.clone() };

            if let Some(item) = self.plate.only_selected().filter(|_| is_of_shape) {
                beneath.extend(item.settings().clone());
            }

            let goes_over = is_own || self.settings_of_plate().is_some();
            let with_changes = goes_over.then(|| settings::changed(plan, &beneath));
            let usual = with_changes.as_ref().unwrap_or(&plan.settings);

            let before = match (of_shape.filter(|_| is_of_shape), self.plate.selected().next()) {
                (Some(own), _) => own,
                (None, Some(item)) if is_own => item.settings().clone(),
                _ => self.changes.clone(),
            };

            let mut after = before.clone();
            let changes = &mut after;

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

            let changed = self.plate.selected().map(Item::changed_pieces).sum::<usize>();

            if is_own && !is_of_shape && changed > 0 {
                ui.horizontal(|ui| {
                    let text = match changed {
                        1 => "One part has settings of its own".to_owned(),
                        _ => format!("{changed} parts have settings of their own"),
                    };

                    ui.label(RichText::new(text).color(look.dim));

                    if ui.button("Reset").on_hover_text("All parts get the settings of the object").clicked() {
                        self.plate.clear_pieces();
                    }
                });

                ui.separator();
            }

            let may_differ = if is_of_shape { settings::may_differ_in_part } else { settings::may_differ };
            let footer = if changes.is_empty() { 0.0 } else { 42.0 };
            let height = ui.available_height() - footer;

            ScrollArea::vertical().max_height(height).min_scrolled_height(height).auto_shrink(false).show(ui, |ui| {
                let rows = ROWS
                    .iter()
                    .filter(|row| !is_own || row.key().is_some_and(may_differ))
                    .filter(|row| if search.is_empty() { row.tab == self.tab } else { row.matches(&search) });

                let mut last = None;

                for row in rows {
                    if last != Some((row.tab, row.group)) {
                        let tab = if search.is_empty() { String::new() } else { format!("{}: ", row.tab.name()) };
                        ui.add_space(if last.is_some() { 8.0 } else { 0.0 });
                        ui.heading(format!("{tab}{}", row.group));
                        last = Some((row.tab, row.group));
                    }

                    show_row(ui, look, row, usual, changes);
                }

                if last.is_none() {
                    let text = if is_of_shape && search.is_empty() {
                        "All of these are the same for the whole object."
                    } else if is_own && search.is_empty() {
                        "All of these are the same for the whole print."
                    } else {
                        "No setting has that name."
                    };

                    ui.label(RichText::new(text).color(look.dim));
                }

                // A project may have more than can be changed here.
                let others = changes.iter().filter(|(key, _)| !ROWS.iter().any(|row| row.key() == Some(**key)));

                for (index, (key, text)) in others.enumerate() {
                    if index == 0 {
                        ui.add_space(8.0);
                        ui.heading("Others from the project");
                    }

                    ui.label(RichText::new(format!("{key}: {text}")).color(look.dim));
                }

                if search.is_empty() && !is_own && !plan.changes.is_empty() {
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

            if !is_own {
                self.changes = after;
            } else if is_of_shape && after != before {
                self.plate.set_zone_settings(after);
            } else if after != before {
                // Of several models, only what was changed becomes the same.
                self.plate.change_settings(|own| {
                    own.retain(|key, _| after.contains_key(key) || !before.contains_key(key));
                    let changed = after.iter().filter(|(key, text)| before.get(*key) != Some(*text));
                    own.extend(changed.map(|(key, text)| (*key, text.clone())));
                });
            }
        });
    }

    /// The size and the place of a shape.
    fn show_zone(&mut self, ui: &mut Ui, before: Zone, row: &AddRow, number: &AddNumber) {
        let mut zone = before;
        let [x, y] = self.bed.middle;
        // As the printer counts.
        let corner = Place::new(x, y, 0.0);
        let mut at = (zone.middle + corner).to_array();

        for (name, values, hint) in [
            ("Sides", &mut zone.size, "Width, depth and height in millimetres"),
            ("At", &mut at, "X, Y and Z of the middle in millimetres"),
        ] {
            row(ui, name, &mut |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;

                // From the right.
                for value in values.iter_mut().rev() {
                    ui.scope(|ui| number(ui, value, "", 52.0)).response.on_hover_text(hint);
                }
            });
        }

        row(ui, "Turn", &mut |ui| {
            if ui.add_sized([62.0, 28.0], egui::Button::new("Remove")).clicked()
                && let Some(zone) = self.plate.selected_zone()
            {
                self.plate.delete_zone(zone);
            }

            number(ui, &mut zone.turn, "°", 72.0);
        });

        let at = Place::from(at) - corner;

        // Back and forth, a place is not exactly what it was.
        if !at.abs_diff_eq(before.middle, 1e-3) {
            zone.middle = at;
        }

        if zone != before {
            self.set_zone(zone);
        }
    }

    fn show_object(&mut self, ui: &mut Ui, look: &Look, free: Rect) {
        let count = self.plate.items().len();

        if count == 0 {
            return;
        }

        let only = self.plate.only_selected().map(|item| (item.id, item.model.clone(), item.placement));
        let selected = self.plate.selected().count();

        let has_supports = self.has_supports();
        let zone = self.shown_zone().and_then(|_| self.plate.zone());
        let has_painted_brim = self.has_painted_brim();

        let rows = match (self.tool, &only) {
            (Some(Tool::Paint(topic)), _) => {
                let own = match self.brush.form {
                    // How wide it is, and to erase all.
                    None => 2,
                    // The same with one line of help.
                    Some(_) if zone.is_none() => 2,
                    // Its size, its place, and how it is turned.
                    Some(_) => 3,
                };

                2 + own
                    + match topic {
                        Topic::Supports => usize::from(!has_supports),
                        // What a shape says.
                        Topic::Seams => usize::from(self.purpose().is_some() && self.brush.form.is_some()),
                    }
            }
            // What they are for and their form, and then the same as above.
            (Some(Tool::Modify), _) => {
                if zone.is_some() {
                    5
                } else {
                    4
                }
            }
            // How wide they are, a line of help, and to take them away.
            (Some(Tool::Ears), _) => 3 + usize::from(!has_painted_brim),
            (None, _) | (_, None) => 0,
            (Some(Tool::Move), _) => 4,
            (Some(Tool::Rotate), _) => 4,
            (Some(Tool::LayFlat), _) => 1,
        };

        // Size and scale, or how many are selected.
        let rows = rows + if only.is_some() { 2 } else { 1 };
        // With the title, the copies, and the button to delete.
        let others = if count > 1 { 114.0 } else { 106.0 } + 36.0 * rows as f32;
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

            if show_title(ui, look, None, &title, &mut self.is_folded) {
                return;
            }

            if count > 1 {
                self.show_names(ui, list);
            }

            if let Some((id, model, before)) = only {
                let (mut placement, size) = (before, model.size);

                row(ui, "Size", &mut |ui| {
                    ui.label(format!("{:.1} × {:.1} × {:.1} mm", size[0], size[1], size[2]));
                });

                row(ui, "Scale", &mut |ui| {
                    let mut scale = placement.scale;

                    if number(ui, &mut scale, " %", 90.0) {
                        placement = placement.scaled(scale.clamp(1.0, 2000.0));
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

                        row(ui, "Above bed", &mut |ui| {
                            let mut lift = model.lift;

                            if number(ui, &mut lift, " mm", 90.0) {
                                placement = placement.lifted(size[2], lift.clamp(-size[2], MOST_LIFT));
                            }
                        });

                        row(ui, "", &mut |ui| {
                            if ui.add_sized([90.0, 28.0], egui::Button::new("Center")).clicked() {
                                placement.at = [0.0; 2];
                            }

                            let on_bed = egui::Button::new("On bed");

                            if ui
                                .add_enabled_ui(placement.middle.is_some(), |ui| ui.add_sized([90.0, 28.0], on_bed))
                                .inner
                                .clicked()
                            {
                                placement.middle = None;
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
                    // For more than one model too.
                    Some(Tool::Paint(_) | Tool::Modify | Tool::Ears) => {}
                }

                if placement != before {
                    self.place(id, placement);
                }
            } else {
                let text = match (selected, self.tool) {
                    (0, _) => "Click a model to select it".into(),
                    (_, Some(Tool::Rotate)) => "Select one model to rotate it".into(),
                    _ => format!("{selected} selected"),
                };

                row(ui, &text, &mut |_| {});
            }

            if self.tool == Some(Tool::Ears) {
                let chosen = self.shown_ear();
                let has_ears = self.plate.selected().any(Item::has_ears);

                row(ui, "Width", &mut |ui| {
                    let mut width = 2.0 * self.plate.ear_radius().unwrap_or(self.ears.radius);

                    if number(ui, &mut width, " mm", 90.0) {
                        self.ears.radius = (width / 2.0).clamp(ear::LEAST, ear::MOST);
                        self.plate.set_ear_radius(self.ears.radius);
                    }
                });

                let text = if chosen.is_some() { "Drag the ear to move it" } else { "Click a model near the bed" };
                row(ui, text, &mut |_| {});

                row(ui, "", &mut |ui| {
                    ui.add_enabled_ui(has_ears, |ui| {
                        if ui.add_sized([90.0, 28.0], egui::Button::new("Remove all")).clicked() {
                            self.plate.clear_ears();
                        }
                    });

                    ui.add_enabled_ui(chosen.is_some(), |ui| {
                        if ui.add_sized([76.0, 28.0], egui::Button::new("Remove")).clicked()
                            && let Some(ear) = chosen
                        {
                            self.plate.delete_ear(ear);
                        }
                    });
                });

                if !has_painted_brim {
                    row(ui, "Ears are off", &mut |ui| {
                        if ui.add_sized([90.0, 28.0], egui::Button::new("Turn on")).clicked()
                            && let Ok(plan) = &self.choices.plan
                        {
                            settings::choose("brim_type", "painted", &plan.settings, &mut self.changes);
                            self.plate.change_settings(|own| _ = own.remove("brim_type"));
                        }
                    });
                }
            }

            if self.tool == Some(Tool::Modify) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;

                    for (name, purpose, hint) in [
                        ("Settings", Some(Purpose::Modify), "The model has other settings inside"),
                        ("Cut out", Some(Purpose::Cut), "Is taken out of the model"),
                        ("Erase", None, "Take away what is there"),
                    ] {
                        let button = egui::Button::selectable(self.modifying.purpose == purpose, name);

                        if ui.add_sized([68.0, 28.0], button).on_hover_text(hint).clicked() {
                            self.modifying.purpose = purpose;
                            // It is for the next shape.
                            self.plate.select_zone(None);
                        }
                    }
                });

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;

                    for form in Form::ALL {
                        let button = egui::Button::selectable(self.modifying.form == form, form.name());

                        if ui.add_sized([68.0, 28.0], button).clicked() {
                            self.modifying.form = form;
                            self.plate.select_zone(None);
                        }
                    }
                });

                if let Some(zone) = zone {
                    self.show_zone(ui, zone, &row, &number);
                } else {
                    let text = match self.modifying.purpose {
                        None => "Click a shape to take it away",
                        Some(_) => "Click a model to put one there",
                    };

                    let has_parts =
                        self.plate.selected().flat_map(Item::zones).any(|(_, purpose, _)| purpose.topic().is_none());

                    row(ui, text, &mut |_| {});

                    row(ui, "", &mut |ui| {
                        ui.add_enabled_ui(has_parts, |ui| {
                            if ui.add_sized([90.0, 28.0], egui::Button::new("Erase all")).clicked() {
                                self.plate.clear_zones(None);
                            }
                        });
                    });
                }
            }

            if let Some(Tool::Paint(topic)) = self.tool {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;

                    let (wanted, hints) = match topic {
                        Topic::Supports => ("Support", ["Supports should be here", "No supports should be here"]),
                        Topic::Seams => ("Seam", ["Seams should be here", "No seams should be here"]),
                    };

                    for (name, color, hint) in [
                        (wanted, Color::WANTED, hints[0]),
                        ("Block", Color::BLOCKED, hints[1]),
                        ("Erase", Color::NONE, "Take away what is there"),
                    ] {
                        let button = egui::Button::selectable(self.brush.color == color, name);

                        if ui.add_sized([68.0, 28.0], button).on_hover_text(hint).clicked() {
                            self.brush.color = color;
                            self.brush.seam =
                                if color == Color::BLOCKED { SeamKind::Blocked } else { SeamKind::Wanted };
                            // It is for the next shape.
                            self.plate.select_zone(None);
                        }
                    }
                });

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    ui.spacing_mut().button_padding.x = 2.0;

                    let forms = Form::ALL.into_iter().map(Some).zip([40.0, 64.0, 54.0]);

                    for (form, width) in std::iter::once((None, 48.0)).chain(forms) {
                        let name = form.map_or("Brush", Form::name);
                        let button = egui::Button::selectable(self.brush.form == form, name);

                        if ui.add_sized([width, 28.0], button).clicked() {
                            self.brush.form = form;
                            self.plate.select_zone(None);
                        }
                    }
                });

                if topic == Topic::Seams
                    && self.brush.form.is_some()
                    && let Some(Purpose::Seam(before)) = self.purpose()
                {
                    row(ui, "Place", &mut |ui| {
                        let chosen = ComboBox::from_id_salt("seam").width(130.0).selected_text(words_for(before)[0]);

                        chosen.show_ui(ui, |ui| {
                            for kind in SEAM_KINDS {
                                let [name, hint] = words_for(kind);

                                if ui.selectable_label(kind == before, name).on_hover_text(hint).clicked() {
                                    self.set_seam(kind);

                                    if let Some(zone) = zone {
                                        self.plate.set_zone(Zone { purpose: Purpose::Seam(kind), ..zone });
                                    }
                                }
                            }
                        });
                    });
                }

                let is_marked = self.plate.selected().any(|item| item.is_marked(topic));

                let clear = |ui: &mut Ui, plate: &mut Plate| {
                    let button = egui::Button::new("Erase all");

                    ui.add_enabled_ui(is_marked, |ui| {
                        if ui.add_sized([90.0, 28.0], button).clicked() {
                            plate.clear_marks(topic);
                        }
                    });
                };

                match (self.brush.form, zone) {
                    (None, _) => {
                        row(ui, "Width", &mut |ui| {
                            let mut width = 2.0 * self.brush.radius;
                            number(ui, &mut width, " mm", 90.0);
                            self.brush.radius = (width / 2.0).clamp(0.1, 50.0);
                        });

                        row(ui, "", &mut |ui| clear(ui, &mut self.plate));
                    }
                    (Some(_), None) => {
                        let text = match self.brush.color {
                            Color::NONE => "Click a shape to take it away",
                            _ => "Click a model to put one there",
                        };

                        row(ui, text, &mut |_| {});
                        row(ui, "", &mut |ui| clear(ui, &mut self.plate));
                    }
                    (Some(_), Some(before)) => self.show_zone(ui, before, &row, &number),
                }

                if topic == Topic::Supports && !has_supports {
                    row(ui, "Supports are off", &mut |ui| {
                        if ui.add_sized([90.0, 28.0], egui::Button::new("Turn on")).clicked()
                            && let Ok(plan) = &self.choices.plan
                        {
                            settings::switch("enable_support", true, &plan.settings, &mut self.changes);
                            self.plate.change_settings(|own| _ = own.remove("enable_support"));
                        }
                    });
                }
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

    /// Whether the settings say that there are any.
    fn has_supports(&self) -> bool {
        let Ok(plan) = &self.choices.plan else { return false };

        self.is_for_shown(|own| {
            own.get("enable_support")
                .map_or_else(|| settings::is_on("enable_support", &plan.settings, &self.changes), |text| text == "1")
        })
    }

    /// Whether it is so for the own settings of all models that are selected, or for those without any if none is.
    fn is_for_shown(&self, is_so: impl Fn(&Changes) -> bool) -> bool {
        let mut selected = self.plate.selected().peekable();

        if selected.peek().is_none() { is_so(&Changes::new()) } else { selected.all(|item| is_so(item.settings())) }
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

    /// Gives where it ends, which is at `lowest` or above. What there is no room for can be scrolled to.
    fn show_legend(&mut self, ui: &mut Ui, look: &Look, corner: egui::Pos2, lowest: f32) -> f32 {
        let Some(finished) = &self.finished else { return corner.y };
        let (totals, filament) = (&finished.playback.totals, finished.filament);
        let all = totals.all();
        let is_by_type = self.color_by == ColorBy::LineType;

        let kinds = [
            (LineKind::OuterWall, "Outer wall"),
            (LineKind::InnerWall, "Inner wall"),
            (LineKind::Overhang, "Overhang wall"),
            (LineKind::Sparse, "Sparse infill"),
            (LineKind::Solid, "Internal solid infill"),
            (LineKind::Top, "Top surface"),
            (LineKind::Bottom, "Bottom surface"),
            (LineKind::Bridge, "Bridge"),
            (LineKind::Support, "Support"),
            (LineKind::SupportInterface, "Support interface"),
            (LineKind::Other, "Skirt, brim, other"),
        ];

        // What is not drawn has no color.
        let extras = if self.simulates { self.extras } else { Extras::default() };
        let path = |is_shown: bool, color| is_shown.then_some((color, vec2(14.0, 3.0)));
        let mark = |is_shown: bool, color| is_shown.then_some((color, vec2(8.0, 8.0)));

        let others = [
            (path(extras.travels, look.travel), "Travel", totals.travel),
            (path(extras.wipes, look.wipe), "Wipe", totals.wipe),
            (mark(extras.retractions, look.error), "Retraction", totals.retraction),
            (mark(extras.retractions, look.restart), "Restart", totals.restart),
            (None, "Loading filament", totals.other),
            (mark(extras.seams, look.seam), "Seam", Total::default()),
        ];

        let mut rows: Vec<(_, &str, Total)> = Vec::new();

        if is_by_type {
            for (kind, name) in kinds {
                let total = totals.lines[kind as usize];

                if total != Total::default() {
                    rows.push((Some((theme::line_color(kind), vec2(14.0, 14.0))), name, total));
                }
            }
        }

        for (swatch, name, total) in others {
            if swatch.is_some() || is_by_type && total.time > 0.0 {
                rows.push((swatch, name, total));
            }
        }

        let heads = if is_by_type || !rows.is_empty() { 24.0 } else { 0.0 };
        let height = 146.0 + heads + 26.0 * rows.len() as f32 + if is_by_type { 0.0 } else { 52.0 };
        let height = if self.is_folded { FOLDED } else { height };
        let rect = Rect::from_min_size(corner - vec2(LEGEND, 0.0), vec2(LEGEND, height.min(lowest - corner.y)));

        // Columns of the same width, from the right.
        let cells = |ui: &mut Ui, texts: [RichText; 2], add: &mut dyn FnMut(&mut Ui)| {
            let row = ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;

                    for (text, width) in texts.into_iter().zip([58.0, 54.0]) {
                        ui.allocate_ui_with_layout(vec2(width, 18.0), Layout::right_to_left(Align::Center), |ui| {
                            ui.set_min_width(width);
                            ui.label(text);
                        });
                    }

                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        add(ui);
                    });
                });
            });

            row.response
        };

        theme::panel(ui, look, "legend", rect, vec2(14.0, 10.0), |ui| {
            ui.style_mut().interaction.selectable_labels = false;

            let title = if is_by_type { "Line types" } else { self.color_by.name() };

            if show_title(ui, look, None, title, &mut self.is_folded) {
                return;
            }

            ScrollArea::vertical().show(ui, |ui| {
                ui.spacing_mut().interact_size.y = 18.0;
                let dim = |text: String| RichText::new(text).color(look.dim);

                if let Some(scale) = finished.drawn.filter(|scale| scale.by == self.color_by && !is_by_type) {
                    show_scale(ui, look, &scale);
                }

                if is_by_type || !rows.is_empty() {
                    let heads = [dim("Filament".into()).small(), dim("Time".into()).small()];
                    cells(ui, heads, &mut |_| {});
                }

                for (swatch, name, total) in rows {
                    let used = if total.volume > 0.0 { filament.amount(total.volume) } else { String::new() };
                    // It is only a place.
                    let is_seam = name == "Seam";
                    let is_none = total == Total::default();
                    let time = if is_none { "None".into() } else { clock(total.time) };
                    let time = if is_seam { String::new() } else { time };

                    let row = cells(ui, [dim(used), dim(time)], &mut |ui| {
                        let (place, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());

                        if let Some((color, size)) = swatch {
                            ui.painter().rect_filled(Rect::from_center_size(place.center(), size), 4.0, color);
                        }

                        ui.label(name);
                    });

                    if is_none {
                        continue;
                    }

                    let part = 100.0 * total.time / all.time.max(f64::MIN_POSITIVE);
                    let length = filament.metres(total.volume);
                    let used = if total.volume > 0.0 { format!(", and {length} of filament") } else { String::new() };
                    let row = ui.interact(row.rect, ui.scope_id().with(name), Sense::hover());
                    row.on_hover_text(format!("{part:.1} % of the time{used}"));
                }

                ui.separator();

                cells(ui, [filament.amount(all.volume).into(), clock(all.time).into()], &mut |ui| {
                    ui.label("Whole print");
                });

                let took = finished.took.as_secs_f32();
                let count = thousands(finished.lines);
                let length = filament.metres(all.volume);

                for text in [
                    format!("Without heating up. {length} of filament."),
                    format!("{count} lines, sliced in {took:.1} s"),
                    "Not tried on a printer yet. Look through the G-code first.".into(),
                ] {
                    ui.label(dim(text).small());
                }
            });
        });

        rect.bottom()
    }

    /// Of what is told about a move, without its G-code.
    fn move_height(&self, free: f32) -> f32 {
        // In a small window the legend needs the room of the graph.
        let graph = if free >= 560.0 { GRAPH } else { 0.0 };
        MOVE_HEIGHT + graph + if is_extra(self.color_by) { 22.0 } else { 0.0 }
    }

    /// The move that the printer is on, and its place in the G-code.
    fn show_move(&mut self, ui: &mut Ui, look: &Look, rect: Rect) {
        /// Below the G-code.
        const MARGIN: f32 = 10.0;

        const LINE: f32 = 17.0;
        let least = self.move_height(0.0);
        let has_graph = rect.height() >= least + GRAPH;
        let most = if has_graph { least + GRAPH } else { least };
        let Some(finished) = &mut self.finished else { return };
        let text = finished.text.get_or_insert_with(|| Text::new(&finished.gcode));
        let playback = &finished.playback;
        let step = playback.step(self.at);
        let line = step.line as usize;
        let raw = line.checked_sub(1).and_then(|line| text.lines(&finished.gcode, line).next());

        let said =
            raw.map_or("The print has not begun".into(), |raw| explain(raw, playback.deed_of_line(line).as_ref()));

        let speed = match playback.speed_now(self.at) {
            Some(now) => format!("{now:.0} of {:.0} mm/s", step.speed),
            None => format!("{:.0} mm/s", step.speed),
        };

        let layer = playback.layer(playback.layer_at(self.at));
        let [x, y, z] = playback.printer_place(playback.nozzle(self.at));
        let value = is_extra(self.color_by).then(|| playback.value_at(self.at, self.color_by)).flatten();
        let number = self.at.done + usize::from(self.at.into > 0.0);

        let (size, flow) = match step.line_size() {
            Some(([width, height], flow)) => (format!("{width:.2} × {height:.2} mm"), format!("{flow:.1} mm³/s")),
            None => ("None".into(), "None".into()),
        };

        let color = group_color(look, step.group());
        // As many lines as there is room for, unless they are beside it already.
        let count = ((rect.height() - most - MARGIN) / LINE).floor().clamp(0.0, if self.reads { 0.0 } else { 6.0 });
        let height = if count > 0.0 { most + MARGIN + count * LINE } else { most.min(rect.height()) };
        let height = if self.is_move_folded { FOLDED } else { height };
        let rect = Rect::from_min_size(rect.min, vec2(rect.width(), height));

        if height < 40.0 {
            return;
        }

        theme::panel(ui, look, "move", rect, vec2(14.0, 10.0), |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.spacing_mut().interact_size.y = 18.0;

            if show_title(ui, look, Some(color), step.name(), &mut self.is_move_folded) {
                return;
            }

            // Room for two rows, so that nothing below moves.
            ui.allocate_ui(vec2(ui.available_width(), SAID - 4.0), |ui| {
                ui.set_min_height(SAID - 4.0);
                ui.label(RichText::new(said).color(look.ink));
            });

            if has_graph {
                show_graph(ui, look, playback, self.at);
            }

            for (name, value) in [
                ("Speed", speed),
                ("Flow", flow),
                ("Line", size),
                ("Fan", format!("{} %", step.fan)),
                ("X, Y, Z", format!("{x:.1}, {y:.1}, {z:.1}")),
                ("Move", format!("{} of {}", thousands(number.saturating_sub(layer.start)), thousands(layer.len()))),
            ]
            .into_iter()
            .chain(value.map(|value| (self.color_by.name(), self.color_by.text(value))))
            {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(name).color(look.dim));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(value));
                });
            }

            if count == 0.0 {
                return;
            }

            ui.separator();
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
        // Beside the legend and the move, which may reach as far down.
        let most = free.right() - if self.mode == Mode::Preview { LEGEND + GAP } else { 0.0 };
        let middle = free.center().x.min(most - SIDES.x / 2.0);

        if let Some([turn, tilt]) = show_sides(ui, look, pos2(middle, free.bottom())) {
            self.look_from(turn, tilt);
        }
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
                        #[cfg(not(target_arch = "wasm32"))]
                        let prints = !self.printers.is_empty();

                        #[cfg(target_arch = "wasm32")]
                        let prints = false;

                        #[cfg(not(target_arch = "wasm32"))]
                        if prints && theme::main_button(ui, look, "Print").clicked() {
                            self.ask_to_print();
                        }

                        let saves = if prints {
                            ui.add_sized([104.0, 42.0], egui::Button::new("Save G-code")).clicked()
                        } else {
                            theme::main_button(ui, look, "Save G-code").clicked()
                        };

                        if saves {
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

                if let Some(running) = &self.running {
                    let (done, seconds) = (running.task.done(), running.since.elapsed().as_secs());
                    ui.ctx().request_repaint_after(Duration::from_millis(50));

                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Spinner::new().size(20.0).color(look.accent));
                        // So that the bar does not move with the number.
                        let text = egui::Label::new(format!("Slicing, {done} %")).halign(Align::LEFT);
                        ui.add_sized([96.0, 28.0], text).on_hover_text(format!("{seconds} s"));
                        let bar = egui::ProgressBar::new(f32::from(done) / 100.0).desired_height(8.0);
                        ui.add(bar.desired_width(ui.available_width() - 14.0).fill(look.accent));
                    });

                    return;
                }

                let (text, color) = match (&self.error, self.plate.items().len()) {
                    (Some(error), _) => (error.clone(), look.error),
                    (_, count) if self.plate.outside(self.bed.size).contains(&true) => {
                        let which = if count == 1 { "the model" } else { "a model" };

                        (format!("Part of {which} is outside the bed"), look.error)
                    }
                    _ if self.plate.overlapping().contains(&true) => ("Some models may overlap".into(), look.error),
                    (_, 0) => ("Nothing on the plate".into(), look.dim),
                    (_, 1) => ("One object on the plate".into(), look.dim),
                    (_, count) => (format!("{count} objects on the plate"), look.dim),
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

    /// Everything that the mouse and the keyboard do in the 3D view.
    fn show_help(&mut self, context: &egui::Context, look: &Look) {
        let opens = |input: &egui::InputState| input.key_pressed(Key::F1) || input.key_pressed(Key::Questionmark);

        if !context.text_edit_focused() && context.input(opens) {
            self.shows_help ^= true;
        }

        if context.input(|input| input.key_pressed(Key::Escape)) {
            self.shows_help = false;
        }

        let command = |key| context.format_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, key));
        let redo = context.format_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z));
        let more = if context.os().is_mac() { "Shift or Cmd + click" } else { "Shift or Ctrl + click" };

        let groups: [(&str, &[(String, &str)]); 3] = [
            (
                "View",
                &[
                    ("Drag".into(), "Turn the camera"),
                    ("Shift + drag, or right-drag".into(), "Move the camera"),
                    ("Scroll or pinch".into(), "Zoom"),
                ],
            ),
            (
                "Prepare",
                &[
                    ("Click".into(), "Select a model"),
                    (more.into(), "Select more, or one less"),
                    (command(Key::A), "Select all"),
                    ("Drag, with Move chosen".into(), "Move what is selected"),
                    ("Drag a ring, with Rotate chosen".into(), "Rotate in steps of 5°, or 1° with Shift"),
                    ("Drag on a model, with Paint chosen".into(), "Paint where supports should be, or not"),
                    ("Click a model, with a shape chosen".into(), "Put one there; drag it to move it"),
                    ("Click a model, with Ears chosen".into(), "Put a disc of brim there; drag it to move it"),
                    (command(Key::D), "Clone"),
                    ("Delete or Backspace".into(), "Delete"),
                    (command(Key::Z), "Undo"),
                    (format!("{redo} or {}", command(Key::Y)), "Redo"),
                ],
            ),
            (
                "Preview",
                &[
                    ("Space".into(), "Play or pause"),
                    ("Left and right arrow".into(), "One move back or on, in the simulation"),
                    ("Up and down arrow".into(), "One line back or on, in the file of G-code"),
                ],
            ),
        ];

        egui::Window::new("Mouse and keyboard")
            .open(&mut self.shows_help)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(context, |ui| {
                ui.spacing_mut().interact_size.y = 20.0;

                egui::Grid::new("help").num_columns(2).spacing(vec2(24.0, 4.0)).show(ui, |ui| {
                    for (index, (name, rows)) in groups.into_iter().enumerate() {
                        if index > 0 {
                            ui.add_space(6.0);
                            ui.end_row();
                        }

                        ui.heading(name);
                        ui.end_row();

                        for (keys, effect) in rows {
                            ui.label(keys);
                            ui.label(RichText::new(*effect).color(look.dim));
                            ui.end_row();
                        }
                    }
                });
            });
    }

    fn show_about(&mut self, context: &egui::Context, look: &Look) {
        let mut wants_licences = false;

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

                ui.label("The G-code is made as OrcaSlicer makes it. Look through it first, and stay with the print.");

                ui.add_space(6.0);

                ui.label(
                    "Free software under the AGPL-3.0. An independent project, not made or endorsed by the OrcaSlicer \
                     project, whose profiles of printers, processes and filaments it uses.",
                );

                ui.horizontal(|ui| {
                    ui.hyperlink_to("Get the source", "https://github.com/crabslicer/crabslicer");
                    ui.add_space(8.0);
                    wants_licences = ui.link("Licences").clicked();
                });

                #[cfg(not(target_arch = "wasm32"))]
                {
                    ui.add_space(6.0);
                    self.updates.show_settings(ui);
                }
            });

        // In the place of this window, as both are in the middle.
        if wants_licences {
            self.shows_about = false;
            self.licences.open();
        }

        self.licences.show(context, look);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn ask_to_print(&mut self) {
        let (Some(finished), Some(name)) = (&self.finished, self.gcode_name()) else { return };
        let volume = finished.playback.totals.all().volume;
        let (length, amount) = (finished.filament.metres(volume), finished.filament.amount(volume));

        self.printers.ask_to_print(Parcel {
            name,
            gcode: finished.gcode.clone(),
            time: clock(finished.playback.time()),
            filament: if length == amount { length } else { format!("{length}, {amount}") },
            profile: finished.wanted.choice.printer.clone(),
        });
    }

    fn save_gcode(&mut self) {
        let (Some(finished), Some(name)) = (&self.finished, self.gcode_name()) else { return };

        if let Err(error) = files::save(&format!("{name}.gcode"), &finished.gcode) {
            self.error = Some(error);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let context = ui.ctx().clone();
        let look = Look::of(context.theme());
        self.receive(&context);

        #[cfg(not(target_arch = "wasm32"))]
        {
            self.printers.follow(&context);
            self.updates.follow(&context);
            self.updates.show_window(&context, look);
        }

        self.use_playback_keys(&context);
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
        let reads = self.reads && self.mode == Mode::Preview && self.finished.is_some();
        let side = if reads { (whole.width() * 0.42).clamp(430.0, 620.0) } else { SIDE };

        let free = Rect::from_min_max(
            pos2(inside.left() + side + GAP, modes.bottom() + GAP),
            pos2(inside.right(), footer.top() - GAP),
        );

        self.use_model_keys(&context);

        #[cfg(not(target_arch = "wasm32"))]
        if self.mode == Mode::Printer {
            ui.painter().rect_filled(below, 0.0, look.backdrop[0]);
            self.show_bar(ui, look, bar);
            self.show_modes(ui, look, modes);

            let top = Rect::from_min_max(pos2(modes.right() + GAP, modes.top()), pos2(free.right(), modes.bottom()));
            self.show_tools(ui, look, top);

            let side = Rect::from_min_max(pos2(inside.left(), free.top()), pos2(modes.right(), inside.bottom()));
            self.show_printers(ui, look, side, free.with_max_y(inside.bottom()), _frame);
            self.show_about(&context, look);
            self.show_help(&context, look);

            return;
        }

        // With less room, the models are kept away from the legend too.
        let covered = if reads { LEGEND + GAP } else { 0.0 };
        self.show_view(ui, look, below, free.with_max_x(free.right() - covered));
        self.show_bar(ui, look, bar);
        self.show_modes(ui, look, modes);

        self.show_tools(
            ui,
            look,
            Rect::from_min_max(pos2(modes.right() + GAP, modes.top()), pos2(free.right(), modes.bottom())),
        );

        let beside = Rect::from_min_max(pos2(inside.left(), free.top()), pos2(inside.left() + side, free.bottom()));

        if reads {
            self.show_reader(ui, look, beside);
        } else {
            self.show_settings(ui, look, beside);
        }

        match self.mode {
            Mode::Prepare => self.show_object(ui, look, free),
            #[cfg(not(target_arch = "wasm32"))]
            Mode::Printer => {}
            Mode::Preview => {
                let lowest = free.bottom() - if self.simulates { self.move_height(free.height()) + GAP } else { 0.0 };
                let bottom = self.show_legend(ui, look, free.right_top(), lowest);

                if self.simulates {
                    let corner = pos2(free.right() - LEGEND, bottom + GAP);
                    self.show_move(ui, look, Rect::from_min_max(corner, free.max));
                }
            }
        }

        self.show_cameras(ui, look, free);
        self.show_footer(ui, look, footer);

        // Goes where the print is followed.
        #[cfg(not(target_arch = "wasm32"))]
        if self.printers.show_print_window(&context, look) {
            self.mode = Mode::Printer;
        }

        self.show_about(&context, look);
        self.show_help(&context, look);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        #[cfg(not(target_arch = "wasm32"))]
        storage.set_string(UPDATES, self.updates.kept());

        // Not before the profiles of the last time are open.
        if self.arriving.is_none() {
            let Choice { printer, process, filament } = self.before_project.as_ref().unwrap_or(&self.choice);
            storage.set_string(REMEMBERED, [&self.brand, printer, process, filament].map(|name| &name[..]).join("\n"));
        }
    }
}

fn screen(rect: Rect, picture: &Picture) -> Screen<'_> {
    Screen { picture, size: Flat::new(rect.width(), rect.height()) }
}

/// Of half the view, which is 1 in a picture.
fn half_of(rect: Rect) -> Flat {
    Flat::new(rect.width(), rect.height()) / 2.0
}

/// To the right and up.
fn from_middle(rect: Rect, place: egui::Pos2) -> Flat {
    let place = place - rect.center();
    Flat::new(place.x, -place.y)
}

fn pressed_keys(events: &[egui::Event]) -> Vec<(Key, Modifiers)> {
    let keys = events.iter().filter_map(|event| match event {
        egui::Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)),
        _ => None,
    });

    keys.collect()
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

/// The real speed around a moment. What the G-code asks for is the thin line.
fn show_graph(ui: &mut Ui, look: &Look, playback: &Playback, at: At) {
    /// On each side, in seconds.
    const AROUND: f32 = 2.0;

    /// The top of the graph is one of these, so that it does not change all the time.
    const TOPS: [f32; 7] = [25.0, 50.0, 100.0, 200.0, 300.0, 500.0, 1000.0];

    let (place, graph) = ui.allocate_exact_size(vec2(ui.available_width(), GRAPH - 4.0), Sense::hover());
    let pieces = playback.graph(at, AROUND);
    let highest = pieces.iter().flat_map(|piece| piece.points).fold(0.0_f32, |highest, [_, speed]| highest.max(speed));
    let top = TOPS.into_iter().find(|top| *top >= highest).unwrap_or(highest);
    let plot = Rect::from_min_max(place.min + vec2(0.0, 2.0), place.max - vec2(0.0, 2.0));
    let painter = ui.painter().with_clip_rect(plot.intersect(ui.clip_rect()));

    let to_screen = |[time, speed]: [f32; 2]| {
        pos2(
            plot.center().x + time.clamp(-AROUND, AROUND) / AROUND * plot.width() / 2.0,
            plot.bottom() - 1.0 - speed.min(top) / top * (plot.height() - 16.0),
        )
    };

    painter.rect_filled(plot, 4.0, look.field);

    for piece in &pieces {
        let color = group_color(look, piece.group);

        for points in piece.points.windows(2) {
            let (from, to) = (cut(points, -AROUND), cut(points, AROUND));

            if points[1][0] < -AROUND || points[0][0] > AROUND {
                continue;
            }

            let from = if points[0][0] < -AROUND { from } else { points[0] };
            let to = if points[1][0] > AROUND { to } else { points[1] };
            let [from, to] = [from, to].map(to_screen);

            if to.x > from.x {
                let floor = plot.bottom() - 1.0;
                let corners = vec![from, to, pos2(to.x, floor), pos2(from.x, floor)];
                painter.add(egui::Shape::convex_polygon(corners, color.gamma_multiply(0.35), egui::Stroke::NONE));
            }

            painter.line_segment([from, to], egui::Stroke::new(1.5, color));
        }

        let [start, end] = [piece.points[0][0], piece.points[5][0]].map(|time| to_screen([time, piece.wanted]));

        if end.x > start.x && piece.wanted > 0.0 {
            painter.line_segment([start, end], egui::Stroke::new(1.0, look.dim.gamma_multiply(0.7)));
        }
    }

    let now = to_screen([0.0, 0.0]).x;
    painter.line_segment([pos2(now, plot.top()), pos2(now, plot.bottom())], egui::Stroke::new(1.5, look.accent));
    let font = FontId::proportional(11.0);
    painter.text(plot.min + vec2(5.0, 2.0), Align2::LEFT_TOP, format!("{top:.0} mm/s"), font, look.ink);
    graph.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Real speed around this moment"));

    graph.on_hover_text(format!(
        "The real speed, from {AROUND} s before this moment to {AROUND} s after. The thin line is the speed in the G-code."
    ));
}

/// Where a line between two points of time and speed is at a time.
fn cut(points: &[[f32; 2]], time: f32) -> [f32; 2] {
    let ([from, low], [to, high]) = (points[0], points[1]);
    let part = if to > from { ((time - from) / (to - from)).clamp(0.0, 1.0) } else { 0.0 };

    [time, low + (high - low) * part]
}

fn group_color(look: &Look, group: Group) -> Color32 {
    match group {
        Group::Line(kind) => theme::line_color(kind),
        Group::Travel => look.travel,
        Group::Wipe => look.wipe,
        Group::Retraction => look.error,
        Group::Restart => look.restart,
        Group::Still => look.dim,
    }
}

/// The colors of the values, and what they stand for.
fn show_scale(ui: &mut Ui, look: &Look, scale: &Scale) {
    let label = |value: f32| RichText::new(scale.by.text(value)).color(look.dim);

    if scale.is_flat() {
        ui.horizontal(|ui| {
            let (swatch, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
            ui.painter().rect_filled(swatch, 4.0, theme::SCALE[1]);
            ui.label("All lines");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(label(scale.low)));
        });

        return;
    }

    let (colors, _) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
    theme::color_scale(ui, colors);

    ui.columns(3, |columns| {
        columns[0].label(label(scale.low));
        columns[1].vertical_centered(|ui| ui.label(label(scale.middle())));
        columns[2].with_layout(Layout::right_to_left(Align::Min), |ui| ui.label(label(scale.high)));
    });
}

/// Whether a move has this value only while the lines are colored by it.
fn is_extra(by: ColorBy) -> bool {
    !matches!(
        by,
        ColorBy::LineType | ColorBy::Speed | ColorBy::Flow | ColorBy::LineWidth | ColorBy::LineHeight | ColorBy::Fan
    )
}

/// The title of a box that can be folded. Gives whether it is, as nothing else fits then.
fn show_title(ui: &mut Ui, look: &Look, color: Option<Color32>, title: &str, is_folded: &mut bool) -> bool {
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
                if let Some(color) = color {
                    let (swatch, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                    ui.painter().rect_filled(swatch, 4.0, color);
                }

                ui.add(egui::Label::new(RichText::new(title).heading()).truncate());
            });
        });
    });

    *is_folded
}

/// A list to search in. Gives the number of the name that was chosen, if it is another one.
pub fn show_list(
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
            Field::Switch { key } => {
                let mut is_on = settings::is_on(key, profile, changes);

                if ui.checkbox(&mut is_on, "").changed() {
                    settings::switch(key, is_on, profile, changes);
                }
            }
            Field::NotYet => {
                ui.label(RichText::new("Not yet").color(look.dim));
            }
        });
    });
}

/// With a space between every three digits.
pub fn thousands(number: usize) -> String {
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
