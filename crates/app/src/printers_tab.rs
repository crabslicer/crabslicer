// SPDX-License-Identifier: AGPL-3.0-only

//! The Printer tab: a list of printers at the left, and the one that is chosen beside it.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use crabprint::Info;
use eframe::egui::{
    self, Align, Align2, ComboBox, Key as Press, Layout, Rect, RichText, ScrollArea, Sense, TextEdit, TextStyle, Ui,
    pos2, vec2,
};

use crate::app::{OpenList, show_list};
use crate::choice::Profiles;
use crate::files::{self, Arrived};
use crate::printers::{Job, Key, Keychain, Keys, Kind, Machine, Way, from_text, keep, new_id, to_text};
use crate::theme::{self, Look};

/// Of the names before the fields, as in [`show_list`].
const NAMES: f32 = 56.0;
const EDITOR: f32 = 400.0;

type Answer = Result<Info, String>;

/// A test of the connection.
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

pub struct Printers {
    machines: Vec<Machine>,

    /// The id of the one that is shown.
    chosen: Option<String>,
    keys: Arc<dyn Keys>,

    /// The last test of each, by its id.
    checks: HashMap<String, Check>,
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
        let machines = from_text(kept);

        Self {
            chosen: machines.first().map(|machine| machine.id.clone()),
            machines,
            keys,
            checks: HashMap::new(),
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
        self.machines.iter().find(|machine| Some(&machine.id) == self.chosen.as_ref())
    }

    pub fn has_chosen(&self) -> bool {
        self.machine().is_some()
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

    pub fn test(&mut self, context: &egui::Context) {
        if let Some(machine) = self.machine().cloned() {
            self.checks.insert(machine.id.clone(), Check::start(context, &self.keys, Way::to(&machine)));
        }
    }

    pub fn ask_to_remove(&mut self) {
        self.removes = self.chosen.clone();
    }

    fn remove(&mut self, context: &egui::Context, id: &str) {
        let Some(index) = self.machines.iter().position(|machine| machine.id == id) else { return };
        let machine = self.machines.remove(index);

        if machine.has_key {
            self.removing.push(Job::start(context, &self.keys, move |keys| {
                keys.remove(&machine.id).map_err(|error| format!("The key of {} is still kept. {error}", machine.name))
            }));
        }

        self.checks.remove(id);
        self.chosen = self.machines.get(index).or(self.machines.last()).map(|machine| machine.id.clone());
        self.error = None;
        self.is_changed = true;
    }

    /// Takes what has come since the last picture.
    fn receive(&mut self, context: &egui::Context) {
        self.checks.values_mut().for_each(Check::receive);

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
            Some(Ok(())) => self.take_saved(context),
            Some(Err(error)) => {
                editor.saving = None;
                editor.error = Some(error);
            }
            None => {}
        }
    }

    fn take_saved(&mut self, context: &egui::Context) {
        let Some(mut editor) = self.editor.take() else { return };
        let is_tested = editor.answer().is_some();
        let Some((machine, _)) = editor.saving.take() else { return };

        // It need not be tested twice.
        let check = match editor.check.take() {
            Some((_, check)) if is_tested => check,
            _ => Check::start(context, &self.keys, Way::to(&machine)),
        };

        self.checks.insert(machine.id.clone(), check);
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
        brands: &[(String, String)],
        usual: [&str; 2],
    ) {
        let context = ui.ctx().clone();
        self.receive(&context);

        theme::panel(ui, look, "printers", side, vec2(12.0, 12.0), |ui| self.show_machines(ui, look));

        if let Some(machine) = self.machine().cloned() {
            let size = vec2(free.width().min(560.0), free.height().min(330.0));
            let rect = Rect::from_min_size(free.min, size);
            theme::panel(ui, look, "printer", rect, vec2(18.0, 14.0), |ui| self.show_machine(ui, look, &machine));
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

        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for machine in &self.machines {
                let (rect, row) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::click());
                let is_chosen = self.chosen.as_ref() == Some(&machine.id);
                let (color, state) = state(look, self.checks.get(&machine.id));
                let name = format!("{}, {state}", machine.name);

                row.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, is_chosen, &name));

                if is_chosen {
                    ui.painter().rect_filled(rect, 6.0, look.chosen);
                } else if row.hovered() {
                    ui.painter().rect_filled(rect, 6.0, look.hover);
                }

                ui.painter().circle_filled(rect.left_center() + vec2(15.0, 0.0), 4.5, color);

                let text = |style: TextStyle| style.resolve(ui.style());
                let clipped = ui.painter().with_clip_rect(rect.shrink2(vec2(8.0, 0.0)));
                let left = rect.left() + 30.0;
                let (upper, lower) = (pos2(left, rect.top() + 8.0), pos2(left, rect.bottom() - 7.0));
                clipped.text(upper, Align2::LEFT_TOP, &machine.name, text(TextStyle::Body), look.ink);
                clipped.text(lower, Align2::LEFT_BOTTOM, state, text(TextStyle::Small), look.dim);
                theme::focus_ring(ui, look, &row);

                if row.clicked() {
                    self.chosen = Some(machine.id.clone());
                }
            }
        });
    }

    fn show_machine(&self, ui: &mut Ui, look: &Look, machine: &Machine) {
        ui.add(egui::Label::new(RichText::new(&machine.name).heading().size(19.0)).truncate());
        ui.add_space(8.0);

        let key = if machine.has_key { "In the system's keychain" } else { "None" };
        let profile = if machine.profile.is_empty() { "None" } else { &machine.profile };

        for (name, value) in
            [("Type", machine.kind.name()), ("Address", &machine.address), ("Key", key), ("Profile", profile)]
        {
            row(ui, look, name, |ui| ui.add(egui::Label::new(value).truncate()));
        }

        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);

        match self.checks.get(&machine.id) {
            Some(check) => show_check(ui, look, check),
            None => {
                ui.label(RichText::new("Not tested since CrabSlicer was started.").color(look.dim));
            }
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

/// A window that the rest waits for.
fn window(context: &egui::Context, name: &str) -> egui::Modal {
    let frame = egui::Frame::popup(&context.global_style()).inner_margin(18.0);

    egui::Modal::new(egui::Id::unique(name)).frame(frame)
}

/// A row that starts at the right, and is no higher than it has to be.
fn buttons(ui: &mut Ui, height: f32, add: impl FnOnce(&mut Ui)) {
    let size = vec2(ui.available_width(), height);

    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), add);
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

fn row(ui: &mut Ui, look: &Look, name: &str, add: impl FnOnce(&mut Ui) -> egui::Response) {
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

fn state(look: &Look, check: Option<&Check>) -> (egui::Color32, &'static str) {
    match check {
        None => (look.dim, "Not tested"),
        Some(Check::Running(_)) => (look.accent, "Testing"),
        Some(Check::Done(Ok(info))) if info.ready => (theme::good(look), "Ready"),
        Some(Check::Done(Ok(_))) => (look.error, "Not ready"),
        Some(Check::Done(Err(_))) => (look.error, "No connection"),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use eframe::egui::{Theme, accesskit::Role};
    use egui_kittest::{Harness, kittest::Queryable};

    use super::*;
    use crate::printers::tests::{Pocket, machine, moonraker};

    type Window = Harness<'static, Printers>;

    fn window(kept: &[Machine], keys: Arc<Pocket>) -> Window {
        let printers = Printers::with_keys(&to_text(kept), keys);
        let brands = [(Profiles::GENERIC.to_owned(), Profiles::GENERIC.to_owned())];

        let show = move |ui: &mut Ui, printers: &mut Printers| {
            let whole = ui.max_rect();
            let (side, free) = whole.split_left_right_at_x(whole.left() + 320.0);

            printers.show(ui, Look::of(Theme::Dark), [side, free], &brands, [Profiles::GENERIC, ""]);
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

    fn click(window: &mut Window, button: &str) {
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

        let second = Machine { id: "printer-2".into(), name: "Second".into(), ..machine() };
        let mut window = window(&[machine(), second], keys.clone());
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
        assert!(window.state().has_chosen(), "the next one is shown");
    }

    #[test]
    fn says_when_a_key_stays_behind() {
        let mut window = window(&[machine()], Arc::new(Pocket { is_locked: true, ..Pocket::default() }));
        window.state_mut().ask_to_remove();
        window.step();
        window.step();
        click(&mut window, "Remove it");
        wait_for(&mut window, "is still kept");

        assert!(window.state().machines.is_empty());
    }
}
