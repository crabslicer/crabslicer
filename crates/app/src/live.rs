// SPDX-License-Identifier: AGPL-3.0-only

//! Draws what the printers are doing.

use std::time::{Duration, Instant};

use crabprint::{State, Status, Temperature};
use eframe::egui::{
    self, Align, Align2, Color32, Layout, Pos2, ProgressBar, Rect, RichText, Sense, Shape, Stroke, TextStyle, Ui, pos2,
    vec2,
};

use crate::follow::{Followed, News, REMEMBERED, Sample, about, words};
use crate::printers::Machine;
use crate::theme::{self, Look};

/// Of a printer in the overview.
pub const CARD: f32 = 150.0;
const NARROWEST: f32 = 240.0;

/// Of the words that a printer adds itself, which can be a whole page.
const LONGEST: usize = 400;

/// Without an answer for longer than this, the line in the graph is broken.
const GAP: Duration = Duration::from_secs(15);

/// The top of the graph is one of these, so that it does not change all the time.
const TOPS: [f64; 6] = [50.0, 100.0, 150.0, 250.0, 350.0, 500.0];

pub fn state(look: &Look, news: Option<&News>) -> (Color32, &'static str) {
    let Some(news) = news else { return (look.dim, "Connecting") };
    let Ok(status) = news else { return (look.error, "No connection") };

    let color = match status.state {
        State::Idle | State::Finished => theme::good(look),
        State::Printing | State::Paused | State::Occupied => look.accent,
        State::Failed | State::NeedsAttention => look.error,
        _ => look.dim,
    };

    (color, words(status.state))
}

/// What is in the list: the state, and how far a print is.
pub fn summary(look: &Look, followed: Option<&Followed>) -> (Color32, String) {
    let (color, words) = state(look, followed.and_then(|followed| followed.news.as_ref()));

    match followed.and_then(Followed::percent) {
        Some(percent) => (color, format!("{words}, {percent} %")),
        None => (color, words.into()),
    }
}

/// The state in full: how far the print is, and what the printer says itself.
pub fn show_status(ui: &mut Ui, look: &Look, followed: Option<&Followed>) {
    let (color, words) = state(look, followed.and_then(|followed| followed.news.as_ref()));

    ui.horizontal(|ui| {
        let (dot, _) = ui.allocate_exact_size(vec2(10.0, 20.0), Sense::hover());
        ui.painter().circle_filled(dot.center(), 4.5, color);
        ui.label(words);

        if let Some(percent) = followed.and_then(Followed::percent) {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(format!("{percent} %")));
        }
    });

    match followed.and_then(|followed| followed.news.as_ref()) {
        Some(Ok(status)) => show_print(ui, look, status),
        Some(Err(error)) => {
            ui.label(RichText::new(short(error)).color(look.error));
        }
        None => {}
    }
}

fn show_print(ui: &mut Ui, look: &Look, status: &Status) {
    if status.state.is_busy() {
        show_bar(ui, look, status);
    }

    if let Some(file) = &status.file {
        let text = if status.state.is_busy() { file.clone() } else { format!("Last print: {file}") };
        ui.add(egui::Label::new(text).truncate());
    }

    let times = [
        status.remaining.filter(|_| status.state.is_busy()).map(left),
        status.printed.filter(|time| time.as_secs() >= 60).map(|time| format!("{} so far", capital(&about(time)))),
    ];

    // Only the first matters while it prints, and only the second afterwards.
    for (index, text) in times.into_iter().flatten().enumerate() {
        let text = if status.state.is_busy() { text } else { text.replace(" so far", " of printing") };
        let color = if index == 0 { look.ink } else { look.dim };
        ui.label(RichText::new(text).color(color));
    }

    if let Some(message) = &status.message {
        let is_wrong = matches!(status.state, State::Failed | State::NeedsAttention);
        ui.label(RichText::new(short(message)).color(if is_wrong { look.error } else { look.dim }));
    }
}

fn show_bar(ui: &mut Ui, look: &Look, status: &Status) {
    // Without progress there is nothing to fill it with.
    if let Some(progress) = status.progress {
        let bar = ProgressBar::new(progress.clamp(0.0, 1.0) as f32).desired_height(8.0).fill(look.accent);

        ui.add(bar.desired_width(ui.available_width()));
    }
}

fn left(time: Duration) -> String {
    let time = about(time);
    let about = if time.starts_with("less") { "" } else { "about " };

    capital(&format!("{about}{time} left"))
}

fn capital(text: &str) -> String {
    let mut letters = text.chars();

    letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
}

fn short(text: &str) -> String {
    let text = text.trim();

    match text.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.into(),
    }
}

/// The heaters, and how warm they have been.
pub fn show_temperatures(ui: &mut Ui, look: &Look, followed: Option<&Followed>) {
    ui.heading("Temperatures");
    ui.add_space(4.0);

    let status = followed.and_then(Followed::status);

    let heaters =
        [("Nozzle", look.accent, status.and_then(|it| it.nozzle)), ("Bed", look.travel, status.and_then(|it| it.bed))];

    for (name, color, temperature) in heaters {
        ui.horizontal(|ui| {
            let (swatch, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
            ui.painter().rect_filled(swatch, 3.0, color);
            ui.label(name);

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| match temperature {
                Some(temperature) => ui.label(warmth(temperature)),
                None => ui.label(RichText::new("Not known").color(look.dim)),
            });
        });
    }

    if let Some(followed) = followed {
        ui.add_space(4.0);
        show_graph(ui, look, followed.samples.iter().copied(), heaters.map(|heater| heater.2));
        ui.label(RichText::new("The last 10 minutes").small().color(look.dim));
    }
}

fn warmth(temperature: Temperature) -> String {
    if temperature.target > 0.0 {
        format!("{:.0} of {:.0} °C", temperature.now, temperature.target)
    } else {
        format!("{:.0} °C, off", temperature.now)
    }
}

fn show_graph(ui: &mut Ui, look: &Look, samples: impl Iterator<Item = Sample>, heaters: [Option<Temperature>; 2]) {
    let height = (ui.available_height() - 24.0).max(60.0);
    let (plot, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let samples: Vec<Sample> = samples.collect();
    let now = Instant::now();

    let warmest = samples.iter().flat_map(|sample| [sample.nozzle, sample.bed]).flatten();
    let targets = heaters.into_iter().flatten().map(|heater| heater.target);
    let highest = warmest.chain(targets).fold(0.0, f64::max);
    let top = TOPS.into_iter().find(|top| *top > highest).unwrap_or(highest * 1.1);

    let high = |degrees: f64| plot.bottom() - (degrees.max(0.0) / top) as f32 * plot.height();
    let painter = ui.painter().with_clip_rect(plot.intersect(ui.clip_rect()));
    painter.rect_filled(plot, 4.0, look.field);
    painter.hline(plot.x_range(), high(top / 2.0), Stroke::new(1.0, look.rule));

    for (heater, color) in heaters.into_iter().zip([look.accent, look.travel]) {
        if let Some(target) = heater.map(|heater| heater.target).filter(|target| *target > 0.0) {
            let line = [pos2(plot.left(), high(target)), pos2(plot.right(), high(target))];
            let stroke = Stroke::new(1.0, color.gamma_multiply(0.6));

            painter.extend(Shape::dashed_line(&line, stroke, 4.0, 4.0));
        }
    }

    let place = |sample: &Sample, degrees: f64| {
        let ago = now.saturating_duration_since(sample.at).as_secs_f32() / REMEMBERED.as_secs_f32();

        pos2(plot.right() - ago * plot.width(), high(degrees))
    };

    let heater = |index: usize| move |sample: &Sample| [sample.nozzle, sample.bed][index];

    for (index, color) in [(1, look.travel), (0, look.accent)] {
        for line in lines(&samples, heater(index)) {
            let points: Vec<Pos2> = line.iter().map(|(sample, degrees)| place(sample, *degrees)).collect();

            painter.add(Shape::line(points, Stroke::new(2.0, color)));
        }
    }

    let font = TextStyle::Small.resolve(ui.style());

    for (degrees, align) in [(top, Align2::LEFT_TOP), (top / 2.0, Align2::LEFT_TOP)] {
        let corner = pos2(plot.left() + 5.0, high(degrees) + 2.0);
        painter.text(corner, align, format!("{degrees:.0} °C"), font.clone(), look.dim);
    }

    // It changes all the time.
    ui.ctx().request_repaint_after(Duration::from_secs(1));
}

/// The pieces without a gap.
fn lines(samples: &[Sample], heater: impl Fn(&Sample) -> Option<f64>) -> Vec<Vec<(Sample, f64)>> {
    let mut lines: Vec<Vec<(Sample, f64)>> = Vec::new();
    let mut last: Option<Instant> = None;

    for sample in samples {
        let Some(degrees) = heater(sample) else {
            last = None;
            continue;
        };

        match lines.last_mut() {
            Some(line) if last.is_some_and(|last| sample.at.duration_since(last) < GAP) => {
                line.push((*sample, degrees))
            }
            _ => lines.push(vec![(*sample, degrees)]),
        }

        last = Some(sample.at);
    }

    lines
}

/// All printers at once. Gives the id of the one that was clicked.
pub fn show_overview<'a>(
    ui: &mut Ui,
    look: &Look,
    printers: impl ExactSizeIterator<Item = (&'a Machine, Option<&'a Followed>)>,
) -> Option<String> {
    const SPACE: f32 = 8.0;

    let width = ui.available_width();
    let columns = ((width + SPACE) / (NARROWEST + SPACE)).floor().clamp(1.0, 4.0);

    // A few take all of the width.
    let columns = columns.min(printers.len().max(1) as f32);
    let size = vec2((width - SPACE * (columns - 1.0)) / columns, CARD);
    let rows = (printers.len() as f32 / columns).ceil();
    let (whole, _) = ui.allocate_exact_size(vec2(width, rows * (CARD + SPACE) - SPACE), Sense::hover());
    let mut clicked = None;

    for (index, (machine, followed)) in printers.enumerate() {
        let (column, row) = (index % columns as usize, index / columns as usize);
        let corner = whole.min + vec2(column as f32 * (size.x + SPACE), row as f32 * (size.y + SPACE));
        let rect = Rect::from_min_size(corner, size);

        if show_card(ui, look, rect, machine, followed) {
            clicked = Some(machine.id.clone());
        }
    }

    clicked
}

fn show_card(ui: &mut Ui, look: &Look, rect: Rect, machine: &Machine, followed: Option<&Followed>) -> bool {
    let card = ui.interact(rect, ui.scope_id().with(&machine.id), Sense::click());
    let (_, summary) = summary(look, followed);
    let needs_help = followed.is_some_and(Followed::needs_help);
    let edge = if needs_help { look.error } else { look.rule };
    let fill = if card.hovered() { look.hover } else { look.panel };

    card.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Show {}, {summary}", machine.name))
    });

    ui.painter().rect(rect, 9.0, fill, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    theme::focus_ring(ui, look, &card);

    let inside = egui::UiBuilder::new().id_salt(&machine.id).max_rect(rect.shrink2(vec2(14.0, 10.0)));

    ui.scope_builder(inside, |ui| {
        ui.set_clip_rect(rect.shrink(2.0).intersect(ui.clip_rect()));
        ui.add(egui::Label::new(RichText::new(&machine.name).heading()).truncate());
        show_status(ui, look, followed);
    });

    card.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_has_gaps_where_nothing_is_known() {
        let start = Instant::now();
        let sample = |seconds, nozzle| Sample { at: start + Duration::from_secs(seconds), nozzle, bed: None };
        let warm = Some(200.0);

        let samples =
            [sample(0, warm), sample(2, warm), sample(4, None), sample(6, warm), sample(60, warm), sample(62, warm)];

        let lengths: Vec<usize> = lines(&samples, |sample| sample.nozzle).iter().map(Vec::len).collect();

        assert_eq!(lengths, [2, 1, 2]);
        assert!(lines(&samples, |sample| sample.bed).is_empty());
    }

    #[test]
    fn says_what_is_left() {
        assert_eq!(left(Duration::from_secs(10)), "Less than a minute left");
        assert_eq!(left(Duration::from_secs(2_580)), "About 43 min left");
    }

    #[test]
    fn cuts_what_is_too_long() {
        assert_eq!(short(" Move out of range\n"), "Move out of range");
        assert_eq!(short(&"é".repeat(1000)).chars().count(), LONGEST + 1);
    }
}
