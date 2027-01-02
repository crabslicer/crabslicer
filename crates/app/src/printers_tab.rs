// SPDX-License-Identifier: AGPL-3.0-only

//! The Printer tab: a list of printers at the left, and the one that is chosen beside it.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crabprint::{Error, Info, State, blocking};
use eframe::egui::{
    self, Align, Align2, ComboBox, Key as Press, Layout, Rect, RichText, ScrollArea, Sense, TextEdit, TextStyle, Ui,
    pos2, vec2,
};
use eframe::egui_wgpu::RenderState;

use crate::app::{OpenList, show_list};
use crate::choice::Profiles;
use crate::files::{self, Arrived};
use crate::follow::{EVERY, Followed};
use crate::live;
use crate::print_view::PrintView;
use crate::printers::{Job, Key, Keychain, Keys, Kind, Machine, Way, from_text, keep, new_id, sentence, to_text};
use crate::send::{Parcel, Sender as Post};
use crate::theme::{self, Look};

/// Of the names before the fields, as in [`show_list`].
const NAMES: f32 = 56.0;
const EDITOR: f32 = 400.0;

/// Between the boxes.
const GAP: f32 = 8.0;

/// How high the boxes are that say how the print goes, and how the printer is reached.
const PRINT: f32 = 176.0;
const CONNECTION: f32 = 204.0;

/// Of the line at the bottom, while there is something to tell about a file.
const FOOTER: f32 = 60.0;

/// After this it says why a printer may take its time.
const SLOW: Duration = Duration::from_secs(3);

type Answer = Result<Info, String>;

/// A test of a connection that is not kept yet.
enum Check {
    Running(Job<Answer>),
    Done(Answer),
}

impl Check {
    fn start(context: &egui::Context, keys: &Arc<dyn Keys>, way: Way) -> Self {
        Self::Running(Job::start(context, keys, move |keys| way.test(keys)))
    }

    /// Takes the answer, if it has come.
    fn receive(&mut self) {
        if let Self::Running(job) = self
            && let Some(answer) = job.result()
        {
            *self = Self::Done(answer);
        }
    }
}

/// The window to add a printer, or to change one.
struct Editor {
    /// As it was, or nothing for a new one.
    old: Option<Machine>,
    name: String,
    kind: Kind,
    address: String,

    /// What is typed. Empty goes on with the key there was, unless that is to be forgotten.
    key: String,
    forgets: bool,
    brand: String,
    profile: String,

    /// The printers of the brand.
    profiles: Vec<String>,
    list: Option<OpenList>,

    /// Of what was filled in then.
    check: Option<(Way, Check)>,
    saving: Option<(Machine, Job<Result<(), String>>)>,
    error: Option<String>,
}

impl Editor {
    fn new(context: &egui::Context, old: Option<Machine>, brand: &str, profile: &str) -> Self {
        let mut editor = Self {
            name: old.as_ref().map_or_else(String::new, |old| old.name.clone()),
            kind: old.as_ref().map_or(Kind::Moonraker, |old| old.kind),
            address: old.as_ref().map_or_else(String::new, |old| old.address.clone()),
            key: String::new(),
            forgets: false,
            brand: old.as_ref().map_or(brand, |old| &old.brand).into(),
            profile: old.as_ref().map_or(profile, |old| &old.profile).into(),
            profiles: Vec::new(),
            list: None,
            check: None,
            saving: None,
            error: None,
            old,
        };

        editor.load_profiles(context);

        editor
    }

    fn load_profiles(&mut self, context: &egui::Context) {
        let mut profiles = Profiles::generic();

        if self.brand != Profiles::GENERIC {
            let (sender, arrived): (Sender<Arrived>, Receiver<Arrived>) = channel();
            files::load_profiles(context, self.brand.clone(), sender);

            // On a computer they are there at once.
            let opened = match arrived.try_recv() {
                Ok(Arrived::Profiles(name, bytes)) => bytes.and_then(|bytes| profiles.open(&name, &bytes)),
                _ => Err("they did not arrive".into()),
            };

            if let Err(error) = opened {
                // What was chosen earlier stays, for the profiles may be back the next time.
                self.error = Some(format!("Could not open the profiles: {error}"));
                self.profiles = Vec::from_iter((!self.profile.is_empty()).then(|| self.profile.clone()));

                return;
            }
        }

        self.profiles = profiles.printers();

        // One that was chosen earlier is only replaced by hand, also when the brand no longer has it.
        if self.profile.is_empty() {
            self.profile = self.profiles.first().cloned().unwrap_or_default();
        }
    }

    fn has_kept_key(&self) -> bool {
        !self.forgets && self.old.as_ref().is_some_and(|old| old.has_key)
    }

    fn way(&self) -> Way {
        let key = match (self.key.trim(), &self.old) {
            ("", Some(old)) if self.has_kept_key() => Key::Kept(old.id.clone()),
            ("", _) => Key::None,
            (key, _) => Key::Typed(key.into()),
        };

        Way { kind: self.kind, address: self.address.trim().into(), key }
    }

    /// The test, if nothing has been changed since.
    fn answer(&self) -> Option<&Answer> {
        match &self.check {
            Some((way, Check::Done(answer))) if *way == self.way() => Some(answer),
            _ => None,
        }
    }

    /// The name that is typed, or else what the printer calls itself, or else its address.
    fn full_name(&self) -> String {
        let own = self.answer().and_then(|answer| answer.as_ref().ok()?.name.clone()).unwrap_or_default();
        let names = [self.name.trim(), own.trim(), self.address.trim()];

        names.into_iter().find(|name| !name.is_empty()).unwrap_or_default().into()
    }

    fn save(&mut self, context: &egui::Context, keys: &Arc<dyn Keys>) {
        let way = self.way();
        let had_key = self.old.as_ref().is_some_and(|old| old.has_key);

        let machine = Machine {
            id: self.old.as_ref().map_or_else(new_id, |old| old.id.clone()),
            name: self.full_name(),
            kind: way.kind,
            address: way.address.clone(),
            has_key: way.key != Key::None,
            brand: self.brand.clone(),
            profile: self.profile.clone(),
        };

        let id = machine.id.clone();

        self.error = None;
        self.saving = Some((machine, Job::start(context, keys, move |keys| keep(&way, &id, had_key, keys))));
    }
}

/// What a window wants.
enum Wish {
    Close,
    Test,
    Save,
}

/// What a printer can be told about its print.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Order {
    Pause,
    Resume,
    Cancel,
}

impl Order {
    /// Only once, for the printer may have done it without an answer.
    fn give(self, printer: &blocking::Printer) -> Result<(), String> {
        let answer = match self {
            Self::Pause => printer.pause(),
            Self::Resume => printer.resume(),
            Self::Cancel => printer.cancel(),
        };

        answer.map_err(|error| match error {
            Error::NoAnswer(_) => {
                "The printer did not answer. It may still do it, for instance when it is warm.".into()
            }
            error => sentence(&error.to_string()),
        })
    }

    fn doing(self) -> &'static str {
        match self {
            Self::Pause => "Pausing",
            Self::Resume => "Resuming",
            Self::Cancel => "Canceling",
        }
    }
}

/// An order that has no answer yet.
struct Given {
    order: Order,
    since: Instant,
    job: Job<Result<(), String>>,
}

pub struct Printers {
    machines: Vec<Machine>,

    /// The id of the one that is shown. None shows all of them, if there are more.
    chosen: Option<String>,
    keys: Arc<dyn Keys>,

    /// What each is doing, by its id.
    followed: HashMap<String, Followed>,

    print_view: PrintView,
    post: Post,

    /// What they were told and have not answered yet, by their ids.
    orders: HashMap<String, Given>,

    /// Why one did not do it, which is shown for as long as it stays in that state.
    refusals: HashMap<String, (State, String)>,

    /// The printer and the number of the print that may be canceled, once that is confirmed.
    cancels: Option<(String, u64)>,

    /// How often each is looked at.
    every: Duration,
    editor: Option<Editor>,

    /// The id of the one that may be removed, once that is confirmed.
    removes: Option<String>,

    /// Keys on their way out of the keychain.
    removing: Vec<Job<Result<(), String>>>,
    error: Option<String>,

    /// Whether the list is to be kept anew.
    is_changed: bool,
}

impl Printers {
    /// Goes on with what [`Self::take_changed`] gave the last time.
    pub fn new(kept: &str) -> Self {
        Self::with_keys(kept, Arc::new(Keychain))
    }

    fn with_keys(kept: &str, keys: Arc<dyn Keys>) -> Self {
        Self {
            chosen: None,
            machines: from_text(kept),
            keys,
            followed: HashMap::new(),
            print_view: PrintView::default(),
            post: Post::default(),
            orders: HashMap::new(),
            refusals: HashMap::new(),
            cancels: None,
            every: EVERY,
            editor: None,
            removes: None,
            removing: Vec::new(),
            error: None,
            is_changed: false,
        }
    }

    /// The list, when it has changed since the last time.
    pub fn take_changed(&mut self) -> Option<String> {
        std::mem::take(&mut self.is_changed).then(|| to_text(&self.machines))
    }

    fn machine(&self) -> Option<&Machine> {
        match &self.machines[..] {
            [only] => Some(only),
            machines => machines.iter().find(|machine| Some(&machine.id) == self.chosen.as_ref()),
        }
    }

    pub fn has_chosen(&self) -> bool {
        self.machine().is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.machines.is_empty()
    }

    /// Opens the window to print it.
    pub fn ask_to_print(&mut self, parcel: Parcel) {
        let chosen = self.machine().cloned();

        self.post.ask(parcel, &self.machines, chosen.as_ref());
    }

    /// The window before something is sent, over any tab. Gives whether it is on its way now.
    pub fn show_print_window(&mut self, context: &egui::Context, look: &Look) -> bool {
        let to = self.post.show_ask(context, look, &self.machines, &self.followed);
        let is_sent = to.is_some();

        // To follow it there.
        self.chosen = to.or(self.chosen.take());

        is_sent
    }

    /// The brand and the profile are those to start with.
    pub fn add(&mut self, context: &egui::Context, brand: &str, profile: &str) {
        self.error = None;
        self.editor = Some(Editor::new(context, None, brand, profile));
    }

    pub fn change(&mut self, context: &egui::Context) {
        if let Some(machine) = self.machine().cloned() {
            self.error = None;
            self.editor = Some(Editor::new(context, Some(machine), "", ""));
        }
    }

    /// Starts to follow the chosen one anew, which also reads its key again.
    pub fn reconnect(&mut self) {
        if let Some(id) = self.machine().map(|machine| machine.id.clone()) {
            self.followed.remove(&id);
        }
    }

    pub fn ask_to_remove(&mut self) {
        self.removes = self.machine().map(|machine| machine.id.clone());
    }

    /// Goes on following all printers, also while another tab is shown.
    pub fn follow(&mut self, context: &egui::Context) {
        self.receive();

        for machine in &self.machines {
            let start = || Followed::start(context, &self.keys, Way::to(machine), self.every);

            self.followed.entry(machine.id.clone()).or_insert_with(start).receive();
        }

        self.post.receive(context, &self.followed);
        self.take_answers();
    }

    fn take_answers(&mut self) {
        let (followed, refusals) = (&self.followed, &mut self.refusals);
        let state = |id: &str| Some(followed.get(id)?.status()?.state);

        self.orders.retain(|id, given| {
            let Some(answer) = given.job.result() else { return true };

            if let (Err(error), Some(state)) = (answer, state(id)) {
                refusals.insert(id.clone(), (state, error));
            }

            followed.get(id).into_iter().for_each(Followed::look);

            false
        });

        refusals.retain(|id, (then, _)| state(id).is_none_or(|now| now == *then));
    }

    fn give(&mut self, context: &egui::Context, id: &str, order: Order) {
        let Some(printer) = self.followed.get(id).and_then(Followed::printer) else { return };

        self.refusals.remove(id);

        self.orders.entry(id.into()).or_insert_with(|| Given {
            order,
            since: Instant::now(),
            job: Job::run(context, move || order.give(&printer)),
        });
    }

    /// How far the print is, or how many there are, also those that are paused. None when nothing prints.
    pub fn progress(&self) -> Option<String> {
        if self.post.is_sending() {
            return Some("Sending".into());
        }

        let mut busy = self.followed.values().filter_map(Followed::percent);

        match (busy.next(), busy.count()) {
            (None, _) => None,
            (Some(percent), 0) => Some(format!("{percent} %")),
            (Some(_), more) => Some(format!("{} prints", more + 1)),
        }
    }

    /// Whether somebody should go and look at a printer.
    pub fn needs_help(&self) -> bool {
        self.followed.values().any(Followed::needs_help)
    }

    /// A line for each printer.
    pub fn summary(&self, look: &Look) -> String {
        let line =
            |machine: &Machine| format!("{}: {}", machine.name, live::summary(look, self.followed.get(&machine.id)).1);

        self.machines.iter().map(line).collect::<Vec<_>>().join("\n")
    }

    fn remove(&mut self, context: &egui::Context, id: &str) {
        let Some(index) = self.machines.iter().position(|machine| machine.id == id) else { return };
        let machine = self.machines.remove(index);

        if machine.has_key {
            self.removing.push(Job::start(context, &self.keys, move |keys| {
                keys.remove(&machine.id).map_err(|error| format!("The key of {} is still kept. {error}", machine.name))
            }));
        }

        self.followed.remove(id);
        self.orders.remove(id);
        self.refusals.remove(id);
        self.chosen = None;
        self.error = None;
        self.is_changed = true;
    }

    /// Takes what has come since the last picture.
    fn receive(&mut self) {
        self.removing.retain(|job| match job.result() {
            Some(Err(error)) => {
                self.error = Some(error);

                false
            }
            result => result.is_none(),
        });

        let Some(editor) = &mut self.editor else { return };

        if let Some((_, check)) = &mut editor.check {
            check.receive();
        }

        match editor.saving.as_ref().and_then(|(_, job)| job.result()) {
            Some(Ok(())) => self.take_saved(),
            Some(Err(error)) => {
                editor.saving = None;
                editor.error = Some(error);
            }
            None => {}
        }
    }

    fn take_saved(&mut self) {
        let Some((machine, _)) = self.editor.take().and_then(|editor| editor.saving) else { return };

        // It may have another address or key now.
        self.followed.remove(&machine.id);
        self.chosen = Some(machine.id.clone());
        self.is_changed = true;

        match self.machines.iter_mut().find(|old| old.id == machine.id) {
            Some(old) => *old = machine,
            None => self.machines.push(machine),
        }
    }

    /// The list goes in `side`, and the printer in `free`. The brands are the names of their files, and their own.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        look: &Look,
        [side, free]: [Rect; 2],
        graphics: Option<&RenderState>,
        brands: &[(String, String)],
        usual: [&str; 2],
    ) {
        let context = ui.ctx().clone();
        let (mut side, mut free) = (side, free);

        if self.post.has_footer() {
            let whole = side.union(free);
            let footer = whole.with_min_y(whole.bottom() - FOOTER);
            self.post.show_footer(ui, look, footer, &self.followed);
            side.max.y = footer.top() - GAP;
            free.max.y = footer.top() - GAP;
        }

        theme::panel(ui, look, "printers", side, vec2(12.0, 12.0), |ui| self.show_machines(ui, look));

        if let Some(machine) = self.machine().cloned() {
            self.show_machine(ui, look, free, graphics, &machine);
        } else if !self.machines.is_empty() {
            let printers = self.machines.iter().map(|machine| (machine, self.followed.get(&machine.id)));

            let clicked = ui
                .scope_builder(egui::UiBuilder::new().id_salt("overview").max_rect(free), |ui| {
                    ScrollArea::vertical().show(ui, |ui| live::show_overview(ui, look, printers)).inner
                })
                .inner;

            self.chosen = clicked.or(self.chosen.take());
        } else {
            let size = vec2(420.0, 160.0);
            let rect = Align2::CENTER_CENTER.align_size_within_rect(size, free);

            let is_wanted = theme::panel(ui, look, "no printers", rect, vec2(20.0, 20.0), |ui| {
                ui.vertical_centered(|ui| {
                    ui.heading("No printers yet");
                    ui.add_space(4.0);

                    ui.label(
                        RichText::new("Add a printer on your network that runs Klipper with Moonraker, or OctoPrint.")
                            .color(look.dim),
                    );

                    ui.add_space(12.0);

                    theme::main_button(ui, look, "Add a printer").clicked()
                })
                .inner
            });

            if is_wanted {
                self.add(&context, usual[0], usual[1]);
            }
        }

        self.show_editor(&context, look, brands);
        self.show_removal(&context, look);
        self.show_cancel(&context, look);
    }

    fn show_machines(&mut self, ui: &mut Ui, look: &Look) {
        ui.heading("Printers");
        ui.add_space(4.0);

        if self.machines.is_empty() {
            ui.label(RichText::new("None yet").color(look.dim));
        }

        // At the top, where it is not missed.
        if let Some(error) = &self.error {
            ui.label(RichText::new(error).color(look.error));
            ui.add_space(4.0);
        }

        let chosen = self.machine().map(|machine| machine.id.clone());
        let mut clicked = None;

        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if self.machines.len() > 1 && show_entry(ui, look, chosen.is_none(), "All printers", None) {
                clicked = Some(None);
            }

            for machine in &self.machines {
                let state = live::summary(look, self.followed.get(&machine.id));

                if show_entry(ui, look, chosen.as_ref() == Some(&machine.id), &machine.name, Some(state)) {
                    clicked = Some(Some(machine.id.clone()));
                }
            }
        });

        if let Some(clicked) = clicked {
            self.chosen = clicked;
        }
    }

    fn show_machine(
        &mut self,
        ui: &mut Ui,
        look: &Look,
        free: Rect,
        graphics: Option<&RenderState>,
        machine: &Machine,
    ) {
        let followed = self.followed.get(&machine.id);
        let margin = vec2(18.0, 14.0);
        let width = (free.width() * 0.32).clamp(270.0, 420.0);
        let (left, right) = free.split_left_right_at_x(free.right() - width - GAP);
        let right = right.with_min_x(right.left() + GAP);
        let (upper, lower) = left.split_top_bottom_at_y(left.bottom() - PRINT - GAP);
        let (warm, connection) = right.split_top_bottom_at_y(right.bottom() - CONNECTION - GAP);

        let given = self.orders.get(&machine.id);
        let mut wish = None;

        self.print_view.show(ui, look, upper, graphics, machine, followed);

        theme::panel(ui, look, "print", lower.with_min_y(lower.top() + GAP), margin, |ui| {
            buttons(ui, 30.0, |ui| {
                wish = show_orders(ui, followed, given.map(|given| given.order));

                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&machine.name).heading().size(19.0)).truncate());
                });
            });

            ui.add_space(2.0);

            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                if let Some((_, refusal)) = self.refusals.get(&machine.id) {
                    ui.label(RichText::new(refusal).color(look.error));
                }

                // Klipper does nothing else while it heats up.
                if given.is_some_and(|given| given.since.elapsed() > SLOW) {
                    ui.label("The printer may do this only when it is warm, or done with its current move.");
                }

                live::show_status(ui, look, followed);
            });
        });

        theme::panel(ui, look, "temperatures", warm, margin, |ui| live::show_temperatures(ui, look, followed));

        let connection = connection.with_min_y(connection.top() + GAP);
        theme::panel(ui, look, "connection", connection, margin, |ui| show_connection(ui, look, machine));

        match wish {
            // That can't be undone.
            Some(Order::Cancel) => {
                let print = followed.and_then(|followed| followed.print.as_ref());
                self.cancels = print.map(|print| (machine.id.clone(), print.number));
            }
            Some(order) => self.give(ui.ctx(), &machine.id, order),
            None => {}
        }
    }

    fn show_cancel(&mut self, context: &egui::Context, look: &Look) {
        let Some((id, number)) = self.cancels.clone() else { return };
        let machine = self.machines.iter().find(|machine| machine.id == id);

        // It may be over by now, and another one may have begun.
        let is_same = |followed: &&Followed| {
            let is_busy = followed.status().is_none_or(|status| status.state.is_busy());

            is_busy && followed.print.as_ref().is_some_and(|print| print.number == number)
        };

        let print = self.followed.get(&id).filter(is_same).and_then(|followed| followed.print.as_ref());

        let (Some(machine), Some(print)) = (machine, print) else {
            self.cancels = None;

            return;
        };

        let mut cancels = None;

        let modal = window(context, "print cancel").show(context, |ui| {
            ui.set_width(360.0);
            ui.heading(format!("Cancel the print on {}?", machine.name));
            ui.add_space(4.0);
            ui.label(RichText::new(format!("{} can't go on after that.", print.file)).color(look.dim));
            ui.add_space(8.0);

            buttons(ui, 32.0, |ui| {
                if ui.add_sized([104.0, 32.0], egui::Button::new("Cancel it")).clicked() {
                    cancels = Some(true);
                }

                if ui.add_sized([104.0, 32.0], egui::Button::new("Keep printing")).clicked() {
                    cancels = Some(false);
                }
            });
        });

        if cancels == Some(true) {
            self.give(context, &id, Order::Cancel);
        }

        if cancels.is_some() || modal.should_close() {
            self.cancels = None;
        }
    }

    fn show_editor(&mut self, context: &egui::Context, look: &Look, brands: &[(String, String)]) {
        let Some(editor) = &mut self.editor else { return };
        let is_saving = editor.saving.is_some();

        // Escape first closes an open list.
        let escapes = !egui::Popup::is_any_open(context) && context.input(|input| input.key_pressed(Press::Escape));
        let mut wish = (escapes && !is_saving).then_some(Wish::Close);

        window(context, "printer editor").show(context, |ui| {
            ui.set_width(EDITOR);
            ui.heading(if editor.old.is_some() { "Change printer" } else { "Add printer" });
            ui.add_space(6.0);
            ui.add_enabled_ui(!is_saving, |ui| show_fields(ui, look, editor, brands));
            ui.add_space(4.0);

            if let Some((_, check)) = editor.check.as_ref().filter(|(way, _)| *way == editor.way()) {
                show_check(ui, look, check);
            }

            if let Some(error) = &editor.error {
                ui.label(RichText::new(error).color(look.error));
            }

            ui.add_space(6.0);

            ui.add_enabled_ui(!is_saving, |ui| {
                buttons(ui, 42.0, |ui| {
                    let text = if editor.old.is_some() { "Save" } else { "Add" };

                    if theme::main_button(ui, look, text).clicked() {
                        wish = Some(Wish::Save);
                    }

                    if ui.add_sized([76.0, 42.0], egui::Button::new("Cancel")).clicked() {
                        wish = Some(Wish::Close);
                    }

                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        if ui.add_sized([76.0, 42.0], egui::Button::new("Test")).clicked() {
                            wish = Some(Wish::Test);
                        }
                    });
                });
            });
        });

        match wish {
            Some(Wish::Close) => self.editor = None,
            Some(Wish::Test) => {
                let way = editor.way();
                editor.error = None;
                editor.check = Some((way.clone(), Check::start(context, &self.keys, way)));
            }
            Some(Wish::Save) => editor.save(context, &self.keys),
            None => {}
        }
    }

    fn show_removal(&mut self, context: &egui::Context, look: &Look) {
        let Some(id) = self.removes.clone() else { return };
        let Some(machine) = self.machines.iter().find(|machine| machine.id == id) else { return };
        let mut removes = None;

        let modal = window(context, "printer removal").show(context, |ui| {
            ui.set_width(340.0);
            ui.heading(format!("Remove {}?", machine.name));
            ui.add_space(4.0);

            ui.label(
                RichText::new("CrabSlicer forgets its address and key. Nothing changes at the printer.")
                    .color(look.dim),
            );

            ui.add_space(8.0);

            buttons(ui, 32.0, |ui| {
                if ui.add_sized([84.0, 32.0], egui::Button::new("Remove it")).clicked() {
                    removes = Some(true);
                }

                if ui.add_sized([84.0, 32.0], egui::Button::new("Keep it")).clicked() {
                    removes = Some(false);
                }
            });
        });

        if removes == Some(true) {
            self.remove(context, &id);
        }

        if removes.is_some() || modal.should_close() {
            self.removes = None;
        }
    }
}

/// From right to left. Gives the one that is clicked.
fn show_orders(ui: &mut Ui, followed: Option<&Followed>, given: Option<Order>) -> Option<Order> {
    if let Some(order) = given {
        ui.label(order.doing());
        ui.add(egui::Spinner::new().size(16.0));

        return None;
    }

    let other = match followed?.status()?.state {
        State::Printing => (Order::Pause, "Pause"),
        State::Paused => (Order::Resume, "Resume"),
        _ => return None,
    };

    let mut clicked = None;

    for (order, text) in [(Order::Cancel, "Cancel print"), other] {
        if ui.add_sized([if order == Order::Cancel { 104.0 } else { 84.0 }, 30.0], egui::Button::new(text)).clicked() {
            clicked = Some(order);
        }
    }

    clicked
}

/// A line of the list, with its state if it has one. Gives whether it was clicked.
fn show_entry(ui: &mut Ui, look: &Look, is_chosen: bool, name: &str, state: Option<(egui::Color32, String)>) -> bool {
    let height = if state.is_some() { 50.0 } else { 34.0 };
    let (rect, row) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let text = state.as_ref().map_or_else(|| name.to_owned(), |(_, state)| format!("{name}, {state}"));

    row.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, is_chosen, &text));

    if is_chosen {
        ui.painter().rect_filled(rect, 6.0, look.chosen);
    } else if row.hovered() {
        ui.painter().rect_filled(rect, 6.0, look.hover);
    }

    let font = |style: TextStyle| style.resolve(ui.style());
    let clipped = ui.painter().with_clip_rect(rect.shrink2(vec2(8.0, 0.0)).intersect(ui.clip_rect()));
    let left = rect.left() + 30.0;

    match state {
        Some((color, state)) => {
            clipped.circle_filled(rect.left_center() + vec2(15.0, 0.0), 4.5, color);
            clipped.text(pos2(left, rect.top() + 8.0), Align2::LEFT_TOP, name, font(TextStyle::Body), look.ink);
            let lower = pos2(left, rect.bottom() - 7.0);
            clipped.text(lower, Align2::LEFT_BOTTOM, state, font(TextStyle::Small), look.dim);
        }
        None => {
            let middle = pos2(rect.left() + 10.0, rect.center().y);
            clipped.text(middle, Align2::LEFT_CENTER, name, font(TextStyle::Body), look.ink);
        }
    }

    theme::focus_ring(ui, look, &row);

    row.clicked()
}

fn show_connection(ui: &mut Ui, look: &Look, machine: &Machine) {
    let key = if machine.has_key { "In the system's keychain" } else { "None" };
    let profile = if machine.profile.is_empty() { "None" } else { &machine.profile };

    for (name, value) in
        [("Type", machine.kind.name()), ("Address", &machine.address), ("Key", key), ("Profile", profile)]
    {
        row(ui, look, name, |ui| ui.add(egui::Label::new(value).truncate()));
    }

    if let Some(page) = machine.page() {
        ui.add_space(4.0);
        ui.hyperlink_to("Open the printer's own page", page);
    }
}

/// A window that the rest waits for.
pub fn window(context: &egui::Context, name: &str) -> egui::Modal {
    let frame = egui::Frame::popup(&context.global_style()).inner_margin(18.0);

    egui::Modal::new(egui::Id::unique(name)).frame(frame)
}

/// A row that starts at the right, and is no higher than it has to be.
/// Once in each window or panel. They keep their ids when something appears before them, as in [`theme::panel`].
pub fn buttons(ui: &mut Ui, height: f32, add: impl FnOnce(&mut Ui)) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let id = ui.scope_id().with("buttons");
    let layout = Layout::right_to_left(Align::Center);

    ui.scope_builder(egui::UiBuilder::new().scope_id(id).max_rect(rect).layout(layout), add);
}

fn show_fields(ui: &mut Ui, look: &Look, editor: &mut Editor, brands: &[(String, String)]) {
    row(ui, look, "Type", |ui| {
        let list = ComboBox::from_id_salt("kind").width(ui.available_width()).selected_text(editor.kind.name());

        list.show_ui(ui, |ui| {
            for kind in Kind::ALL {
                ui.selectable_value(&mut editor.kind, kind, kind.name());
            }
        })
        .response
    });

    let example = match editor.kind {
        Kind::Moonraker => "voron.local, or 192.168.1.20",
        Kind::OctoPrint => "octopi.local, or 192.168.1.20",
    };

    let key = match (editor.has_kept_key(), editor.kind) {
        (true, _) => "The one in the keychain",
        (false, Kind::Moonraker) => "Only if it asks for one",
        (false, Kind::OctoPrint) => "An application key from its settings",
    };

    field(ui, look, "Address", &mut editor.address, example, false);
    field(ui, look, "Key", &mut editor.key, key, true);

    if editor.old.as_ref().is_some_and(|old| old.has_key) && editor.key.trim().is_empty() {
        row(ui, look, "", |ui| ui.checkbox(&mut editor.forgets, "Forget the key in the keychain"));
    }

    let name = editor.full_name();
    let name = if name.is_empty() { "What you call it".into() } else { name };
    field(ui, look, "Name", &mut editor.name, &name, false);
    ui.add_space(6.0);
    ui.label(RichText::new("Sliced with the profiles of").color(look.dim));

    let names: Vec<String> = brands.iter().map(|brand| brand.1.clone()).collect();
    let brand = brands.iter().find(|brand| brand.0 == editor.brand).map_or(&*editor.brand, |brand| &brand.1);

    if let Some(index) = show_list(ui, look, &mut editor.list, "Brand", brand, &names) {
        editor.brand = brands[index].0.clone();
        editor.profile.clear();
        editor.error = None;
        editor.load_profiles(ui.ctx());
    }

    if let Some(index) = show_list(ui, look, &mut editor.list, "Printer", &editor.profile, &editor.profiles) {
        editor.profile = editor.profiles[index].clone();
    }
}

pub fn row(ui: &mut Ui, look: &Look, name: &str, add: impl FnOnce(&mut Ui) -> egui::Response) {
    ui.horizontal(|ui| {
        let size = vec2(NAMES, ui.spacing().interact_size.y);
        let layout = Layout::left_to_right(Align::Center);

        let label = ui.allocate_ui_with_layout(size, layout, |ui| {
            ui.set_min_size(size);

            ui.label(RichText::new(name).color(look.dim))
        });

        add(ui).labelled_by(label.inner.id);
    });
}

fn field(ui: &mut Ui, look: &Look, name: &str, text: &mut String, hint: &str, is_secret: bool) {
    let field = TextEdit::singleline(text).hint_text(hint).password(is_secret).desired_width(f32::INFINITY);

    row(ui, look, name, |ui| ui.add(field));
}

fn show_check(ui: &mut Ui, look: &Look, check: &Check) {
    match check {
        Check::Running(_) => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(16.0).color(look.accent));
                ui.label("Asking the printer");
            });
        }
        Check::Done(Ok(info)) => {
            let name = info.name.as_ref().map(|name| format!("It calls itself {name}."));
            let version = info.version.as_ref().map(|version| format!("Version {version}."));
            let more = Vec::from_iter([name, version].into_iter().flatten()).join(" ");
            let ready = if info.ready { "ready to print" } else { "but not ready to print" };

            ui.label(RichText::new(format!("Connected, {ready}.")).color(theme::good(look)));

            if !more.is_empty() {
                ui.label(RichText::new(more).color(look.dim));
            }
        }
        Check::Done(Err(error)) => {
            ui.label(RichText::new(error).color(look.error));
        }
    }
}

#[cfg(test)]
mod tests {

    use eframe::egui::{Theme, accesskit::Role};
    use egui_kittest::{Harness, kittest::Queryable};

    use super::*;
    use crate::printers::tests::{Pocket, Stand, machine, moonraker, stand};

    type Window = Harness<'static, Printers>;

    fn window(kept: &[Machine], keys: Arc<Pocket>) -> Window {
        let mut printers = Printers::with_keys(&to_text(kept), keys);
        printers.every = Duration::from_millis(20);
        let brands = [(Profiles::GENERIC.to_owned(), Profiles::GENERIC.to_owned())];

        let show = move |ui: &mut Ui, printers: &mut Printers| {
            let whole = ui.max_rect();
            let (side, free) = whole.split_left_right_at_x(whole.left() + 320.0);

            printers.follow(ui.ctx());
            printers.show_print_window(ui.ctx(), Look::of(Theme::Dark));
            printers.show(ui, Look::of(Theme::Dark), [side, free], None, &brands, [Profiles::GENERIC, ""]);
        };

        let mut window = Harness::builder().with_size([1200.0, 800.0]).build_ui_state(show, printers);
        theme::install(&window.ctx);
        window.step();

        window
    }

    /// Goes on until the text is there, which another thread may have to find out.
    fn wait_for(window: &mut Window, text: &str) {
        let start = Instant::now();

        while window.query_all_by_label_contains(text).next().is_none() {
            assert!(start.elapsed() < Duration::from_secs(10), "no {text:?}");
            std::thread::sleep(Duration::from_millis(10));
            window.step();
        }
    }

    /// The window closes then.
    fn wait_until_saved(window: &mut Window) {
        let start = Instant::now();

        while window.state().editor.is_some() {
            assert!(start.elapsed() < Duration::from_secs(10), "it is not saved");
            std::thread::sleep(Duration::from_millis(10));
            window.step();
        }
    }

    /// Once the button stands still. A window that has grown is only put in the middle again in the next frame.
    fn click(window: &mut Window, button: &str) {
        let place = |window: &Window| window.get_by_role_and_label(Role::Button, button).rect();
        let start = Instant::now();
        let mut last = place(window);

        loop {
            window.step();
            let now = place(window);

            if now == last {
                break;
            }

            assert!(start.elapsed() < Duration::from_secs(10), "{button:?} does not stand still");
            last = now;
        }

        window.get_by_role_and_label(Role::Button, button).click();
        window.step();
        window.step();
    }

    fn write(window: &mut Window, field: &str, text: &str) {
        let role = if field == "Key" { Role::PasswordInput } else { Role::TextInput };
        let node = window.get_by_role_and_label(role, field);
        node.focus();
        node.type_text(text);
        window.step();
        window.step();
    }

    #[test]
    fn adds_a_printer_that_was_tested() {
        let keys = Arc::new(Pocket::default());
        let mut window = window(&[], keys.clone());
        click(&mut window, "Add a printer");
        write(&mut window, "Address", &moonraker("s3cret"));
        click(&mut window, "Test");
        wait_for(&mut window, "wants a key");
        write(&mut window, "Key", " s3cret ");

        assert!(window.query_by_label_contains("wants a key").is_none(), "that was with another key");

        click(&mut window, "Test");
        wait_for(&mut window, "Connected, ready to print.");
        click(&mut window, "Add");
        wait_for(&mut window, "voron, Ready");

        let kept = window.state_mut().take_changed().unwrap();
        let machines = from_text(&kept);

        assert_eq!((machines[0].name.as_str(), machines[0].has_key), ("voron", true));
        assert!(!machines[0].profile.is_empty());
        assert!(!kept.contains("s3cret"));
        assert_eq!(keys.get(&machines[0].id).unwrap(), "s3cret");
        assert_eq!(window.state_mut().take_changed(), None, "nothing has changed since");
    }

    #[test]
    fn says_why_a_printer_can_not_be_added() {
        let mut window = window(&[], Arc::new(Pocket { is_locked: true, ..Pocket::default() }));
        click(&mut window, "Add a printer");
        click(&mut window, "Add");
        wait_for(&mut window, "address can't be used");

        assert!(window.state().machines.is_empty());

        write(&mut window, "Address", "voron.local");
        write(&mut window, "Key", "s3cret");
        click(&mut window, "Add");
        wait_for(&mut window, "keychain can't be used");

        assert!(window.state().machines.is_empty());
        assert_eq!(window.state().editor.as_ref().unwrap().key, "s3cret", "what was typed is still there");

        window.key_press(Press::Escape);
        window.step();
        window.step();

        assert!(window.state().editor.is_none());
    }

    #[test]
    fn changes_a_printer_and_keeps_its_key() {
        let keys = Arc::new(Pocket::default());
        keys.set("printer-1", "s3cret").unwrap();

        let old = Machine { kind: Kind::Moonraker, address: moonraker("s3cret"), ..machine() };
        let mut window = window(std::slice::from_ref(&old), keys.clone());
        let context = window.ctx.clone();
        window.state_mut().change(&context);
        window.step();
        window.step();
        write(&mut window, "Name", " 2");
        click(&mut window, "Save");

        // The printer as it was can be ready before the change is kept.
        wait_until_saved(&mut window);
        wait_for(&mut window, ", Ready");

        let machines = window.state().machines.clone();

        assert_eq!(machines.len(), 1);
        assert!(machines[0].name.contains('2') && machines[0].name.contains("Voron"));
        assert_eq!((&machines[0].id, &machines[0].profile, machines[0].has_key), (&old.id, &old.profile, true));
        assert_eq!(keys.get("printer-1").unwrap(), "s3cret");
    }

    #[test]
    fn removes_a_printer_with_its_key() {
        let keys = Arc::new(Pocket::default());
        keys.set("printer-1", "s3cret").unwrap();
        keys.set("printer-2", "other").unwrap();

        let first = Machine { address: "127.0.0.1:9".into(), ..machine() };
        let second = Machine { id: "printer-2".into(), name: "Second".into(), ..first.clone() };
        let mut window = window(&[first, second], keys.clone());
        window.state_mut().chosen = Some("printer-1".into());
        window.state_mut().ask_to_remove();
        window.step();
        window.step();
        click(&mut window, "Keep it");

        assert_eq!(window.state().machines.len(), 2);

        window.state_mut().ask_to_remove();
        window.step();
        window.step();
        click(&mut window, "Remove it");

        while !window.state().removing.is_empty() {
            window.step();
        }

        assert!(keys.get("printer-1").is_err() && keys.get("printer-2").is_ok());
        assert_eq!(from_text(&window.state_mut().take_changed().unwrap())[0].name, "Second");
        assert!(window.state().has_chosen(), "the only one is shown");
    }

    #[test]
    fn says_when_a_key_stays_behind() {
        let old = Machine { address: "127.0.0.1:9".into(), ..machine() };
        let mut window = window(&[old], Arc::new(Pocket { is_locked: true, ..Pocket::default() }));
        window.state_mut().ask_to_remove();
        window.step();
        window.step();
        click(&mut window, "Remove it");
        wait_for(&mut window, "is still kept");

        assert!(window.state().machines.is_empty());
    }

    #[test]
    fn shows_all_printers_and_then_one() {
        let (address, shelf) = stand("");
        *shelf.lock().unwrap() = Stand { state: "printing", progress: 0.42, ..Stand::default() };

        let printing = Machine { kind: Kind::Moonraker, name: "Voron".into(), address, has_key: false, ..machine() };
        let (address, other) = stand("");
        let second = Machine { id: "printer-2".into(), name: "Second".into(), address, ..printing.clone() };
        let mut window = window(&[printing, second], Arc::new(Pocket::default()));
        wait_for(&mut window, "Show Voron, Printing, 42 %");
        wait_for(&mut window, "Show Second, Ready");

        assert!(!window.state().has_chosen());
        assert_eq!(window.state().progress().as_deref(), Some("42 %"));
        assert!(window.state().summary(Look::of(Theme::Dark)).contains("Voron: Printing, 42 %\nSecond: Ready"));

        window.get_by_label_contains("Show Voron").click();
        wait_for(&mut window, "About 28 min left");
        wait_for(&mut window, "22 of 210 °C");
        wait_for(&mut window, "60 °C, off");

        assert!(window.state().has_chosen() && window.query_by_label_contains("Show Second").is_none());

        *other.lock().unwrap() = Stand { state: "printing", ..Stand::default() };
        click(&mut window, "All printers");
        wait_for(&mut window, "Show Second, Printing, 0 %");

        assert_eq!(window.state().progress().as_deref(), Some("2 prints"));
        assert!(!window.state().needs_help());

        *other.lock().unwrap() = Stand { state: "error", ..Stand::default() };
        wait_for(&mut window, "Show Second, Failed");
        wait_for(&mut window, "Move out of range");

        assert!(window.state().needs_help());
    }

    fn parcel(profile: &str) -> Parcel {
        Parcel {
            name: "crab".into(),
            gcode: "G28\n".into(),
            time: "0:21:33".into(),
            filament: "3.21 m".into(),
            profile: profile.into(),
        }
    }

    fn with_stand() -> (Window, Arc<std::sync::Mutex<Stand>>) {
        let (address, shelf) = stand("");
        let machine = Machine { kind: Kind::Moonraker, name: "Voron".into(), address, has_key: false, ..machine() };
        let mut window = window(&[machine], Arc::new(Pocket::default()));
        wait_for(&mut window, "Voron, Ready");

        (window, shelf)
    }

    #[test]
    fn prints_pauses_resumes_and_cancels() {
        let (mut window, shelf) = with_stand();
        window.state_mut().ask_to_print(parcel("Voron 2.4 0.4 nozzle"));
        window.step();
        window.step();

        assert!(window.query_by_label_contains("This was sliced for").is_none());

        click(&mut window, "Print");
        wait_for(&mut window, "Voron has started crab.gcode");
        wait_for(&mut window, "Voron, Printing");
        click(&mut window, "Pause");
        wait_for(&mut window, "Voron, Paused");
        click(&mut window, "Resume");
        wait_for(&mut window, "Voron, Printing");
        click(&mut window, "Cancel print");
        click(&mut window, "Keep printing");

        assert_eq!(shelf.lock().unwrap().commands, ["upload", "start", "pause", "resume"]);

        click(&mut window, "Cancel print");
        click(&mut window, "Cancel it");
        wait_for(&mut window, "Voron, Canceled");

        assert_eq!(shelf.lock().unwrap().commands, ["upload", "start", "pause", "resume", "cancel"]);
    }

    /// As when the 3D view arrives while a button is held down.
    #[test]
    fn a_click_counts_when_something_appears_meanwhile() {
        let draw = |ui: &mut Ui, (is_more, clicks): &mut (bool, [u32; 2])| {
            if *is_more {
                ui.painter().text(
                    pos2(0.0, 0.0),
                    Align2::LEFT_TOP,
                    "",
                    egui::FontId::default(),
                    ui.visuals().text_color(),
                );

                ui.allocate_exact_size(vec2(0.0, 0.0), Sense::hover());
            }

            let look = Look::of(Theme::Dark);
            let whole = Rect::from_min_size(pos2(20.0, 20.0), vec2(300.0, 60.0));

            theme::panel(ui, look, "panel", whole, vec2(8.0, 8.0), |ui| {
                clicks[0] += u32::from(ui.button("In a panel").clicked());
            });

            theme::panel(ui, look, "row", whole.translate(vec2(0.0, 80.0)), vec2(8.0, 8.0), |ui| {
                if *is_more {
                    ui.allocate_exact_size(vec2(0.0, 0.0), Sense::hover());
                }

                buttons(ui, 30.0, |ui| clicks[1] += u32::from(ui.button("In a row").clicked()));
            });
        };

        for (which, name) in ["In a panel", "In a row"].into_iter().enumerate() {
            let mut window = Harness::builder().build_ui_state(draw, (false, [0; 2]));
            let pos = window.get_by_label(name).rect().center();
            window.event(egui::Event::PointerMoved(pos));
            window.step();

            for pressed in [true, false] {
                let (button, modifiers) = (egui::PointerButton::Primary, egui::Modifiers::NONE);
                window.event(egui::Event::PointerButton { pos, button, pressed, modifiers });
                window.step();
                window.state_mut().0 = true;
            }

            assert_eq!(window.state().1[which], 1, "{name}");
        }
    }

    #[test]
    fn sends_first_and_starts_later() {
        let (mut window, shelf) = with_stand();
        window.state_mut().ask_to_print(parcel("Another printer"));
        window.step();
        window.step();

        assert!(window.query_by_label_contains("This was sliced for Another printer").is_some());

        window.get_by_label_contains("Start printing when").click();
        window.step();
        click(&mut window, "Send");
        wait_for(&mut window, "crab.gcode is on Voron");

        assert_eq!(shelf.lock().unwrap().commands, ["upload"]);

        click(&mut window, "Start it");
        wait_for(&mut window, "Voron, Printing");

        assert_eq!(shelf.lock().unwrap().commands, ["upload", "start"]);
    }

    #[test]
    fn sends_nothing_to_a_printer_that_is_printing() {
        let (mut window, shelf) = with_stand();
        shelf.lock().unwrap().state = "printing";
        wait_for(&mut window, "Voron, Printing");
        window.state_mut().ask_to_print(parcel(""));
        window.step();
        window.step();

        assert!(window.query_by_label_contains("It is already printing.").is_some());

        click(&mut window, "Print");

        assert!(!window.state().post.is_sending() && shelf.lock().unwrap().commands.is_empty());
    }

    #[test]
    fn does_not_cancel_the_next_print() {
        let (mut window, shelf) = with_stand();
        shelf.lock().unwrap().state = "printing";
        wait_for(&mut window, "Voron, Printing");
        click(&mut window, "Cancel print");

        assert!(window.state().cancels.is_some());

        shelf.lock().unwrap().state = "complete";
        wait_for(&mut window, "Voron, Finished");
        window.step();

        assert!(window.state().cancels.is_none() && window.query_by_label("Cancel it").is_none());
    }
}
