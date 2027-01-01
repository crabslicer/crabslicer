// SPDX-License-Identifier: AGPL-3.0-only

//! Sends what was sliced to a printer, and starts it there.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crabprint::{Error, State, Status, Upload, Uploaded};
use eframe::egui::{
    self, Align, Button, ComboBox, Context, Key as Press, Label, Layout, ProgressBar, Rect, RichText, Sense, TextEdit,
    Ui, vec2,
};
use tokio::runtime::Builder;
use tokio::sync::oneshot;

use crate::follow::Followed;
use crate::live;
use crate::printers::{Job, Line, Machine, sentence};
use crate::printers_tab::{buttons, row, window};
use crate::theme::{self, Look};

const WINDOW: f32 = 420.0;

/// How long it says that a print has started.
const GOOD_NEWS: Duration = Duration::from_secs(8);

/// After a start without an answer: how often the printer is looked at, and how long it waits in between.
const LOOKS: u32 = 5;
const BETWEEN: Duration = Duration::from_secs(2);

/// What was sliced, and what there is to know about it before it is printed.
#[derive(Clone)]
pub struct Parcel {
    /// Of the first model.
    pub name: String,
    pub gcode: String,
    pub time: String,
    pub filament: String,

    /// The printer that it was sliced for.
    pub profile: String,
}

/// What came of it.
#[derive(Debug, PartialEq)]
enum Outcome {
    /// It is on the printer, which was not to start it.
    Sent(Uploaded),
    Started,

    /// On time, so that nothing was started.
    Canceled,
    Failed(String),

    /// It may have started, and may not.
    Unsure,
}

/// The steps of a delivery. Only while it sends can it be canceled, and it never starts after that.
const SENDS: u8 = 0;
const STARTS: u8 = 1;
const CANCELED: u8 = 2;

/// What the thread tells while it works.
#[derive(Default)]
struct Told {
    sent: AtomicU64,
    step: AtomicU8,
}

impl Told {
    /// Whether it went on from sending to another step.
    fn go_to(&self, step: u8) -> bool {
        self.step.compare_exchange(SENDS, step, Ordering::SeqCst, Ordering::SeqCst).is_ok()
    }
}

struct Delivery {
    machine: Machine,
    file: String,
    size: u64,
    told: Arc<Told>,

    /// The upload stops once this is used or dropped.
    stop: Option<oneshot::Sender<()>>,
    job: Job<Outcome>,
}

impl Delivery {
    fn send(context: &Context, line: Line, machine: Machine, file: String, gcode: String, starts: bool) -> Self {
        let told = Arc::<Told>::default();
        let (stop, stopped) = oneshot::channel();
        let size = gcode.len() as u64;
        let (shared, window, name) = (told.clone(), context.clone(), file.clone());

        let upload = Upload::bytes(name, gcode).on_progress({
            let told = told.clone();

            move |sent, _| {
                told.sent.store(sent, Ordering::Relaxed);
                window.request_repaint();
            }
        });

        let job = Job::run(context, move || deliver(&line, upload, starts, &shared, stopped));

        Self { machine, file, size, told, stop: Some(stop), job }
    }

    /// Starts a file that was sent before.
    fn start(context: &Context, line: Line, machine: Machine, file: Uploaded) -> Self {
        let told = Arc::new(Told { step: AtomicU8::new(STARTS), ..Told::default() });
        let name = file.path().to_owned();
        let job = Job::run(context, move || start(&line, &file, BETWEEN));

        Self { machine, file: name, size: 0, told, stop: None, job }
    }

    fn step(&self) -> u8 {
        self.told.step.load(Ordering::SeqCst)
    }

    fn cancel(&mut self) {
        if self.told.go_to(CANCELED) {
            self.stop = None;
        }
    }
}

fn deliver(line: &Line, upload: Upload, starts: bool, told: &Told, stopped: oneshot::Receiver<()>) -> Outcome {
    if starts {
        // Rather now than after a long upload.
        match line.calls.status() {
            Ok(status) => {
                if let Some(why) = why_not(Some(&status)) {
                    return Outcome::Failed(why.into());
                }
            }
            Err(error) => return Outcome::Failed(sentence(&error.to_string())),
        }
    }

    let runtime = match Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => return Outcome::Failed(sentence(&error.to_string())),
    };

    let sent = runtime.block_on(async {
        tokio::select! {
            biased;
            _ = stopped => None,
            sent = line.uploads.upload(upload) => Some(sent),
        }
    });

    let file = match sent {
        None => return Outcome::Canceled,
        Some(Ok(file)) => file,
        Some(Err(Error::NoAnswer(why))) => {
            return Outcome::Failed(format!(
                "The printer did not say that it has the file: {why}. Nothing was started."
            ));
        }
        Some(Err(error)) => return Outcome::Failed(sentence(&error.to_string())),
    };

    if !starts {
        return Outcome::Sent(file);
    }

    if told.go_to(STARTS) { start(line, &file, BETWEEN) } else { Outcome::Canceled }
}

/// Asks once. Without an answer it only looks, for a second start could ruin a print.
fn start(line: &Line, file: &Uploaded, between: Duration) -> Outcome {
    match line.calls.start(file) {
        Ok(()) => return Outcome::Started,
        Err(Error::NoAnswer(_)) => {}
        Err(error) => {
            return Outcome::Failed(format!("The file is there, but did not start. {}", sentence(&error.to_string())));
        }
    }

    for look in 0..LOOKS {
        if look > 0 {
            std::thread::sleep(between);
        }

        // It was free before, so this is the one.
        if line.calls.status().is_ok_and(|it| it.state.is_busy() && it.file.as_deref() == Some(file.path())) {
            return Outcome::Started;
        }
    }

    Outcome::Unsure
}

/// Why nothing can be started now.
fn why_not(status: Option<&Status>) -> Option<&'static str> {
    match status.map(|status| status.state) {
        None => Some("There is no connection to the printer."),
        Some(State::Printing | State::Paused) => Some("It is already printing."),
        Some(State::Starting) => Some("It is still starting."),
        Some(State::Occupied) => Some("It is busy with something else."),
        Some(State::NeedsAttention) => Some("It needs attention first."),
        Some(_) => None,
    }
}

/// A name that a printer takes, from what is typed.
fn file_name(typed: &str) -> Result<String, &'static str> {
    let typed = typed.trim();
    let is_bad = |letter: char| letter.is_control() || "/\\\"".contains(letter);

    if typed.is_empty() {
        return Err("The file needs a name.");
    }

    if typed.starts_with('.') || typed.contains(is_bad) {
        return Err("A name can't start with a dot, or have a slash or a quotation mark.");
    }

    let has_ending = typed.to_ascii_lowercase().ends_with(".gcode");

    Ok(if has_ending { typed.into() } else { format!("{typed}.gcode") })
}

/// The name of a model, as far as it can be that of a file.
fn usual_name(model: &str) -> String {
    let name = model.replace(|letter: char| letter.is_control() || "/\\\"".contains(letter), "_");
    let name = name.trim().trim_start_matches('.');

    format!("{}.gcode", if name.is_empty() { "print" } else { name })
}

/// The window before it is sent.
struct Ask {
    parcel: Parcel,

    /// The id of the printer.
    to: String,
    name: String,
    starts: bool,
}

struct Notice {
    text: String,
    is_good: bool,

    /// Of good news that needs nothing more.
    ends: Option<Instant>,

    /// What can be started now.
    waits: Option<(Machine, Uploaded)>,
}

/// One file at a time.
#[derive(Default)]
pub struct Sender {
    ask: Option<Ask>,
    delivery: Option<Delivery>,
    notice: Option<Notice>,
}

type Lines = HashMap<String, Followed>;

impl Sender {
    /// Opens the window, with the chosen printer or else the one that it was sliced for.
    pub fn ask(&mut self, parcel: Parcel, machines: &[Machine], chosen: Option<&Machine>) {
        let fitting = machines.iter().find(|machine| machine.profile == parcel.profile);
        let Some(machine) = chosen.or(fitting).or(machines.first()) else { return };

        self.ask = Some(Ask { name: usual_name(&parcel.name), to: machine.id.clone(), starts: true, parcel });
    }

    pub fn is_sending(&self) -> bool {
        self.delivery.is_some()
    }

    pub fn has_footer(&self) -> bool {
        self.delivery.is_some() || self.notice.is_some()
    }

    /// Takes what has come since the last picture.
    pub fn receive(&mut self, context: &Context, followed: &Lines) {
        if let Some(ends) = self.notice.as_ref().and_then(|notice| notice.ends) {
            match ends.checked_duration_since(Instant::now()) {
                Some(rest) => context.request_repaint_after(rest),
                None => self.notice = None,
            }
        }

        let Some(outcome) = self.delivery.as_ref().and_then(|delivery| delivery.job.result()) else { return };
        let Some(Delivery { machine, file, .. }) = self.delivery.take() else { return };

        // To see at once what it does now.
        if let Some(followed) = followed.get(&machine.id) {
            followed.look();
        }

        let name = &machine.name;
        let notice = |text: String, is_good| Notice { text, is_good, ends: None, waits: None };

        self.notice = Some(match outcome {
            Outcome::Sent(sent) => {
                let text = format!("{} is on {name}", sent.path());

                Notice { waits: Some((machine, sent)), ..notice(text, true) }
            }
            Outcome::Started => {
                let ends = Some(Instant::now() + GOOD_NEWS);

                Notice { ends, ..notice(format!("{name} has started {file}"), true) }
            }
            Outcome::Canceled => notice(format!("Canceled. {name} has not started {file}"), true),
            Outcome::Failed(why) => notice(format!("{file} is not printing on {name}. {why}"), false),
            Outcome::Unsure => notice(
                format!(
                    "{name} did not answer, and may have started {file} or not. Look at the printer before you try again."
                ),
                false,
            ),
        });
    }

    /// Gives the id of the printer when something is on its way to it.
    pub fn show_ask(
        &mut self,
        context: &Context,
        look: &Look,
        machines: &[Machine],
        followed: &Lines,
    ) -> Option<String> {
        let is_sending = self.is_sending();
        let ask = self.ask.as_mut()?;
        let machine = machines.iter().find(|machine| machine.id == ask.to).or(machines.first())?.clone();
        let followed = followed.get(&machine.id);
        let status = followed.and_then(Followed::status);
        let name = file_name(&ask.name);

        // Without a start, it may be at something else.
        let why_not = if is_sending {
            Some("Another file is on its way.")
        } else if ask.starts || status.is_none() {
            why_not(status)
        } else {
            None
        };

        let escapes = !egui::Popup::is_any_open(context) && context.input(|input| input.key_pressed(Press::Escape));
        let (mut closes, mut sends) = (escapes, false);

        window(context, "print window").show(context, |ui| {
            ui.set_width(WINDOW);
            ui.heading("Print");
            ui.add_space(6.0);

            row(ui, look, "Printer", |ui| {
                let list = ComboBox::from_id_salt("to").width(ui.available_width()).selected_text(&machine.name);

                list.show_ui(ui, |ui| {
                    for machine in machines {
                        ui.selectable_value(&mut ask.to, machine.id.clone(), &machine.name);
                    }
                })
                .response
            });

            row(ui, look, "", |ui| {
                let (color, state) = live::summary(look, followed);
                let (dot, _) = ui.allocate_exact_size(vec2(10.0, 20.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.5, color);

                ui.label(state)
            });

            row(ui, look, "File", |ui| ui.add(TextEdit::singleline(&mut ask.name).desired_width(f32::INFINITY)));
            row(ui, look, "Time", |ui| ui.label(&ask.parcel.time));
            row(ui, look, "Filament", |ui| ui.label(&ask.parcel.filament));
            ui.add_space(4.0);
            ui.checkbox(&mut ask.starts, "Start printing when it is sent");
            ui.add_space(4.0);

            for problem in [why_not, name.as_ref().err().copied()].into_iter().flatten() {
                ui.label(RichText::new(problem).color(look.error));
            }

            if !machine.profile.is_empty() && machine.profile != ask.parcel.profile {
                let text = format!(
                    "This was sliced for {}, and {} is set up as {}. It may not fit.",
                    ask.parcel.profile, machine.name, machine.profile
                );

                ui.label(RichText::new(text).color(look.error));
            }

            if ask.starts && status.is_some_and(|status| status.state != State::Idle) && why_not.is_none() {
                ui.label("The last print may still be on the bed.");
            }

            let note = "A file with the same name on the printer is replaced. Printing from CrabSlicer has only been tried \
                        on simulated printers so far, so stay near yours.";

            ui.label(RichText::new(note).color(look.dim));
            ui.add_space(6.0);

            buttons(ui, 42.0, |ui| {
                let can_send = why_not.is_none() && name.is_ok();
                let text = if ask.starts { "Print" } else { "Send" };

                ui.add_enabled_ui(can_send, |ui| sends = theme::main_button(ui, look, text).clicked());
                closes |= ui.add_sized([76.0, 42.0], Button::new("Cancel")).clicked();
            });
        });

        if closes {
            self.ask = None;

            return None;
        }

        let line = followed.and_then(Followed::line).filter(|_| sends)?;
        let (ask, file) = (self.ask.take()?, name.ok()?);
        let id = machine.id.clone();
        self.notice = None;
        self.delivery = Some(Delivery::send(context, line, machine, file, ask.parcel.gcode, ask.starts));

        Some(id)
    }

    pub fn show_footer(&mut self, ui: &mut Ui, look: &Look, rect: Rect, followed: &Lines) {
        let (mut closes, mut starts) = (false, false);

        theme::panel(ui, look, "sending", rect, vec2(14.0, 8.0), |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(delivery) = &mut self.delivery {
                    show_delivery(ui, look, delivery);
                } else if let Some(notice) = &self.notice {
                    closes = ui.add_sized([76.0, 42.0], Button::new("Close")).clicked();
                    starts = notice.waits.is_some() && theme::main_button(ui, look, "Start it").clicked();

                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let color = if notice.is_good { look.ink } else { look.error };
                        ui.add(Label::new(RichText::new(&notice.text).color(color)).wrap());
                    });
                }
            });
        });

        if starts
            && let Some((machine, file)) = self.notice.as_mut().and_then(|notice| notice.waits.take())
            && let Some(line) = followed.get(&machine.id).and_then(Followed::line)
        {
            self.delivery = Some(Delivery::start(ui.ctx(), line, machine, file));
        }

        if closes || starts {
            self.notice = None;
        }
    }
}

fn show_delivery(ui: &mut Ui, look: &Look, delivery: &mut Delivery) {
    let step = delivery.step();

    if step == SENDS && theme::main_button(ui, look, "Cancel").clicked() {
        delivery.cancel();
    }

    let (file, name) = (&delivery.file, &delivery.machine.name);
    let part = delivery.told.sent.load(Ordering::Relaxed) as f32 / delivery.size.max(1) as f32;

    let text = match step {
        STARTS => format!("Starting {file} on {name}"),
        CANCELED => "Canceling".into(),
        // It reads through the file at the end.
        _ if part >= 1.0 => format!("{name} is taking in {file}"),
        _ => format!("Sending {file} to {name}, {} %", (part * 100.0) as u32),
    };

    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
        ui.add(egui::Spinner::new().size(20.0).color(look.accent));

        ui.vertical(|ui| {
            ui.add_space(if step == SENDS { 4.0 } else { 11.0 });
            ui.add(Label::new(text).truncate());

            if step == SENDS {
                let bar = ProgressBar::new(part).desired_height(8.0).fill(look.accent);
                ui.add(bar.desired_width(ui.available_width() - 14.0));
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::printers::tests::{Pocket, Stand, stand};
    use crate::printers::{Key, Kind, Way};

    const QUICK: Duration = Duration::from_millis(5);

    fn line(address: String) -> Line {
        Way { kind: Kind::Moonraker, address, key: Key::None }.line(&Pocket::default()).unwrap()
    }

    fn deliver_to(address: String, starts: bool) -> Outcome {
        let (_stop, stopped) = oneshot::channel();

        deliver(&line(address), Upload::bytes("crab.gcode", "G28\n"), starts, &Told::default(), stopped)
    }

    #[test]
    fn sends_and_starts() {
        let (address, shelf) = stand("");

        assert_eq!(deliver_to(address.clone(), false), Outcome::Sent(Uploaded::at("crab.gcode")));
        assert_eq!(shelf.lock().unwrap().commands, ["upload"]);
        assert_eq!(deliver_to(address, true), Outcome::Started);
        assert_eq!(shelf.lock().unwrap().commands, ["upload", "upload", "start"]);
    }

    #[test]
    fn sends_nothing_that_can_not_start() {
        let (address, shelf) = stand("");
        shelf.lock().unwrap().state = "printing";

        assert_eq!(deliver_to(address, true), Outcome::Failed("It is already printing.".into()));
        assert!(shelf.lock().unwrap().commands.is_empty());
        assert!(matches!(deliver_to("127.0.0.1:9".into(), true), Outcome::Failed(_)));
    }

    #[test]
    fn a_start_without_an_answer_is_looked_at_and_not_repeated() {
        for (starts_anyway, expected) in [(true, Outcome::Started), (false, Outcome::Unsure)] {
            let (address, shelf) = stand("");
            *shelf.lock().unwrap() = Stand { is_silent: true, starts_anyway, ..Stand::default() };

            assert_eq!(start(&line(address), &Uploaded::at("crab.gcode"), QUICK), expected);
            assert_eq!(shelf.lock().unwrap().commands, ["start"]);
        }
    }

    #[test]
    fn nothing_starts_once_it_is_canceled() {
        let (address, shelf) = stand("");
        shelf.lock().unwrap().is_slow = true;
        let (context, machine) = (Context::default(), crate::printers::tests::machine());
        let gcode = "G1 X1\n".repeat(4_000_000);
        let mut delivery = Delivery::send(&context, line(address), machine, "crab.gcode".into(), gcode, true);
        let began = Instant::now();

        while delivery.told.sent.load(Ordering::Relaxed) == 0 {
            assert!(began.elapsed() < Duration::from_secs(10));

            std::thread::sleep(QUICK);
        }

        delivery.cancel();

        let outcome = loop {
            assert!(began.elapsed() < Duration::from_secs(10));

            if let Some(outcome) = delivery.job.result() {
                break outcome;
            }

            std::thread::sleep(QUICK);
        };

        assert_eq!(outcome, Outcome::Canceled);
        assert!(!shelf.lock().unwrap().commands.contains(&"start".into()));
    }

    /// The upload was already done when it was canceled.
    #[test]
    fn a_cancel_at_the_last_moment_counts() {
        let (address, shelf) = stand("");
        let (_stop, stopped) = oneshot::channel();
        let told = Told::default();

        assert!(told.go_to(CANCELED));

        let upload = Upload::bytes("crab.gcode", "G28\n");

        assert_eq!(deliver(&line(address), upload, true, &told, stopped), Outcome::Canceled);
        assert_eq!(shelf.lock().unwrap().commands, ["upload"]);

        let told = Told::default();

        assert!(told.go_to(STARTS) && !told.go_to(CANCELED), "too late to cancel");
    }

    #[test]
    fn names_of_files() {
        assert_eq!(file_name(" Crab 2 ").unwrap(), "Crab 2.gcode");
        assert_eq!(file_name("crab.GCODE").unwrap(), "crab.GCODE");
        assert!(["", " ", ".crab", "a/b", "a\\b", "a\"b"].into_iter().all(|name| file_name(name).is_err()));

        for model in ["Crab", "../a/b", "", "...", "a\"b"] {
            assert!(file_name(&usual_name(model)).is_ok(), "{model}");
        }
    }
}
