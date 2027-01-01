// SPDX-License-Identifier: AGPL-3.0-only

//! The whole file of G-code, with what each line does beside it.

use eframe::egui::{
    self, Align, FontId, Key, Layout, Modifiers, Rect, RichText, Sense, TextEdit, Ui,
    text::{LayoutJob, TextFormat, TextWrapping},
    vec2,
};

use crate::explain::explain;
use crate::playback::{At, Playback, Text};
use crate::theme::{self, Look};

/// Of a line, in points.
const LINE: f32 = 18.0;
const BAR: f32 = 12.0;

/// A place to go to in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Jump {
    Start,
    FirstLayer,
    LayerBefore,
    NextLayer,
    NextType,
    NextHeat,
    NextFan,
    End,
}

impl Jump {
    const ALL: [(Jump, &str); 8] = [
        (Jump::Start, "Start G-code"),
        (Jump::FirstLayer, "First layer"),
        (Jump::LayerBefore, "Layer before"),
        (Jump::NextLayer, "Next layer"),
        (Jump::NextType, "Next line type"),
        (Jump::NextHeat, "Next change of temperature"),
        (Jump::NextFan, "Next change of the fan"),
        (Jump::End, "End G-code"),
    ];

    /// Where a line begins that is so, from a line that begins at `from`.
    fn find(self, text: &str, from: usize) -> Option<usize> {
        const LAYER: &str = ";LAYER_CHANGE";
        const CUSTOM: &str = ";TYPE:Custom";
        let after = from + text[from..].find('\n')? + 1;

        match self {
            Jump::Start => find_line(text, 0, &[CUSTOM]),
            Jump::FirstLayer => find_line(text, 0, &[LAYER]),
            Jump::LayerBefore => {
                // The one that this line is in begins before it, unless it is this line.
                let this = if text[from..].starts_with(LAYER) { from } else { rfind_line(text, from, LAYER)? };

                rfind_line(text, this, LAYER)
            }
            Jump::NextLayer => find_line(text, after, &[LAYER]),
            Jump::NextType => find_line(text, after, &[";TYPE:"]),
            Jump::NextHeat => find_line(text, after, &["M104", "M109", "M140", "M190", "M141", "M191"]),
            Jump::NextFan => find_line(text, after, &["M106", "M107"]),
            Jump::End => {
                let last = rfind_line(text, text.len(), LAYER)?;

                rfind_line(text, text.len(), CUSTOM).filter(|end| *end > last)
            }
        }
    }
}

/// `from` is where a line begins.
fn find_line(text: &str, from: usize, starts: &[&str]) -> Option<usize> {
    let mut place = from;

    for line in text[from..].split_inclusive('\n') {
        if starts.iter().any(|start| line.starts_with(start)) {
            return Some(place);
        }

        place += line.len();
    }

    None
}

fn rfind_line(text: &str, before: usize, start: &str) -> Option<usize> {
    let mut places = text[..before].rmatch_indices(start).map(|(place, _)| place);
    places.find(|place| *place == 0 || text.as_bytes()[place - 1] == b'\n')
}

/// Where some words are next, or were last, whatever their case. It goes round at the end.
fn search(text: &str, words: &str, from: usize, is_back: bool) -> Option<usize> {
    let (text, words) = (text.as_bytes(), words.as_bytes());
    let [first, rest @ ..] = words else { return None };

    let is_there = |place: &usize| {
        text[*place].eq_ignore_ascii_case(first)
            && text.get(place + 1..=place + rest.len()).is_some_and(|part| part.eq_ignore_ascii_case(rest))
    };

    if is_back {
        (0..from).rev().find(is_there).or_else(|| (from..text.len()).rev().find(is_there))
    } else {
        (from..text.len()).find(is_there).or_else(|| (0..from).find(is_there))
    }
}

/// What a click in the file asks for.
pub enum Asked {
    Close,

    /// Shows the print at this moment.
    Show(At),
}

#[derive(Default)]
pub struct Reader {
    /// The line at the top, counted from zero. A part of it may be above.
    top: f64,

    /// The one that stands out.
    line: usize,

    /// The moment that goes with it. At another one, the line is that of the move.
    at: Option<At>,
    words: String,

    /// Why the last search went nowhere.
    nothing: &'static str,
}

impl Reader {
    /// For another file.
    pub fn restart(&mut self) {
        *self = Self { words: std::mem::take(&mut self.words), ..Self::default() };
    }

    fn follow(&mut self, playback: &Playback, at: At, rows: f64) {
        if self.at != Some(at) {
            self.at = Some(at);
            self.line = (playback.step(at).line as usize).saturating_sub(1);
            self.nothing = "";
            self.show_line(rows);
        }
    }

    /// Goes there only if the line is not to be seen already.
    fn show_line(&mut self, rows: f64) {
        let line = self.line as f64;

        if line < self.top + 1.0 || line > self.top + rows - 3.0 {
            self.top = line - (rows / 4.0).floor();
        }
    }

    /// Chooses a line. Gives the moment when the printer has just done it.
    fn choose(&mut self, playback: &Playback, line: usize) -> Asked {
        let at = At { done: playback.steps_of_line(line + 1).end, into: 0.0 };
        (self.line, self.at, self.nothing) = (line, Some(at), "");

        Asked::Show(at)
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        look: &Look,
        text: (&str, &Text),
        playback: &Playback,
        at: At,
    ) -> Option<Asked> {
        let (text, lines) = text;
        let count = lines.count();
        let mut asked = None;
        let mut wanted = None;

        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let close = ui.add_sized([28.0, 28.0], egui::Button::new("").frame_when_inactive(false));
                close.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Close"));
                theme::draw_icon(ui, CLOSE, close.rect.center(), 16.0, look.ink);

                if close.on_hover_text("Close").clicked() {
                    asked = Some(Asked::Close);
                }

                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.heading("G-code");
                    ui.label(RichText::new(format!("{} lines", crate::app::thousands(count))).color(look.dim));
                });
            });
        });

        ui.horizontal(|ui| {
            let from = lines.start(text, self.line);
            let menu = ui.button("Go to");

            egui::Popup::menu(&menu).show(|ui| {
                for (jump, name) in Jump::ALL {
                    if ui.button(name).clicked() {
                        wanted = Some(jump.find(text, from).ok_or("There are no more"));
                    }
                }
            });

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let next = ui.button("Next").on_hover_text("Enter").clicked();
                let before = ui.button("Previous").on_hover_text("Shift + Enter").clicked();
                let field = TextEdit::singleline(&mut self.words).hint_text("Search the G-code");
                let field = ui.add(field.desired_width(f32::INFINITY));

                let (is_enter, is_shift) =
                    ui.input(|input| (input.key_pressed(Key::Enter), input.modifiers.contains(Modifiers::SHIFT)));

                let is_entered = field.lost_focus() && is_enter;

                if is_entered {
                    field.request_focus();
                }

                if (next || before || is_entered) && !self.words.is_empty() {
                    let is_back = before || is_entered && is_shift;
                    // What is found in this line has been seen.
                    let from = if is_back { from } else { lines.start(text, self.line + 1) };
                    wanted = Some(search(text, &self.words, from, is_back).ok_or("It is not in the file"));
                }
            });
        });

        let whole = ui.available_rect_before_wrap();
        let note = Rect::from_min_max(whole.left_bottom() - vec2(0.0, 20.0), whole.max);
        let table = Rect::from_min_max(whole.min, note.right_top() - vec2(BAR, 4.0));
        let rows = f64::from(table.height() / LINE);

        self.follow(playback, at, rows);

        match wanted {
            Some(Ok(place)) => {
                asked = Some(self.choose(playback, lines.line_at(text, place)));
                self.show_line(rows);
            }
            Some(Err(nothing)) => self.nothing = nothing,
            None => {}
        }

        // Not while something is typed.
        if ui.memory(|memory| memory.focused().is_none()) {
            let (up, down) = ui.input(|input| (input.key_pressed(Key::ArrowUp), input.key_pressed(Key::ArrowDown)));
            let line = if up { self.line.saturating_sub(1) } else { self.line + usize::from(down) };

            if line != self.line && line < count {
                asked = Some(self.choose(playback, line));
                self.show_line(rows);
            }
        }

        let most = (count as f64 - rows + 1.0).max(0.0);
        self.show_bar(ui, look, Rect::from_min_max(table.right_top(), note.right_top() - vec2(0.0, 4.0)), rows, most);

        if ui.rect_contains_pointer(table) {
            self.top -= f64::from(ui.input(|input| input.smooth_scroll_delta().y) / LINE);
        }

        self.top = self.top.clamp(0.0, most);

        if let Some(line) = self.show_lines(ui, look, table, (text, lines), playback) {
            asked = Some(self.choose(playback, line));
        }

        let note_text = if self.nothing.is_empty() { "Click a line to see that moment" } else { self.nothing };

        ui.painter().text(
            note.left_center(),
            egui::Align2::LEFT_CENTER,
            note_text,
            FontId::proportional(12.0),
            look.dim,
        );

        ui.advance_cursor_after_rect(whole);

        asked
    }

    /// Gives the line that is clicked.
    fn show_lines(
        &self,
        ui: &mut Ui,
        look: &Look,
        table: Rect,
        (text, lines): (&str, &Text),
        playback: &Playback,
    ) -> Option<usize> {
        let first = self.top as usize;
        let above = (self.top - first as f64) as f32 * LINE;
        let painter = ui.painter().with_clip_rect(table.intersect(ui.clip_rect()));
        // As wide as the last number.
        let digits = lines.count().max(1000).ilog10() as f32 + 1.0;
        let numbers = digits * 7.0 + 14.0;
        let code = ((table.width() - numbers) * 0.44).min(260.0);
        let mut clicked = None;

        for (index, raw) in lines.lines(text, first).enumerate() {
            let corner = table.min + vec2(0.0, index as f32 * LINE - above);

            if corner.y >= table.bottom() {
                break;
            }

            let row = Rect::from_min_size(corner, vec2(table.width() - 4.0, LINE));
            let line = first + index;
            let said = explain(raw, playback.deed_of_line(line + 1).as_ref());
            let response = ui.interact(row.intersect(table), ui.scope_id().with(("line", line)), Sense::click());
            let is_current = line == self.line;

            response.widget_info(|| {
                let label = format!("{}: {raw}. {said}", line + 1);

                egui::WidgetInfo::selected(egui::Role::Button, true, is_current, label)
            });

            if is_current {
                painter.rect_filled(row, 4.0, look.chosen);
            } else if response.hovered() {
                painter.rect_filled(row, 4.0, look.hover);
            }

            let write = |text: &str, x: f32, width: f32, font: FontId, color| {
                let mut job = LayoutJob::single_section(text.into(), TextFormat::simple(font, color));
                job.wrap = TextWrapping::truncate_at_width(width.max(1.0));
                let text = painter.layout_job(job);
                let is_cut = text.elided;
                painter.galley(row.min + vec2(x, (LINE - text.size().y) / 2.0), text, color);

                is_cut
            };

            let ink = if is_current { look.ink } else { look.dim };
            let mono = || FontId::monospace(11.0);
            let number = (line + 1).to_string();
            write(&number, numbers - 14.0 - number.len() as f32 * 6.7, numbers, mono(), look.dim);
            let is_code_cut = write(raw, numbers, code - 10.0, mono(), look.ink);
            let x = numbers + code;
            let is_said_cut = write(&said, x, row.width() - x - 4.0, FontId::proportional(12.5), ink);

            if response.clicked() {
                clicked = Some(line);
            }

            if is_code_cut || is_said_cut {
                response.on_hover_ui(|ui| {
                    ui.label(RichText::new(raw).monospace());
                    ui.label(said);
                });
            }
        }

        clicked
    }

    /// As long as the file, unlike what egui can scroll.
    fn show_bar(&mut self, ui: &mut Ui, look: &Look, rect: Rect, rows: f64, most: f64) {
        if most <= 0.0 {
            return;
        }

        let response = ui.interact(rect, ui.scope_id().with("bar"), Sense::click_and_drag());
        response.widget_info(|| egui::WidgetInfo::slider(true, self.top, "Place in the G-code"));
        let length = (rect.height() * (rows / (rows + most)) as f32).max(28.0);
        let free = rect.height() - length;

        if let Some(pointer) = response.interact_pointer_pos() {
            let part = (pointer.y - rect.top() - length / 2.0) / free;
            self.top = most * f64::from(part.clamp(0.0, 1.0));
        }

        let y = rect.top() + free * (self.top / most).clamp(0.0, 1.0) as f32;
        let handle = Rect::from_min_size(egui::pos2(rect.right() - 7.0, y), vec2(7.0, length));
        let color = if response.hovered() || response.dragged() { look.ink } else { look.dim };
        ui.painter().rect_filled(handle, 3.5, color.gamma_multiply(0.6));
    }
}

const CLOSE: theme::Icon = &[&[[6.0, 6.0], [18.0, 18.0]], &[[18.0, 6.0], [6.0, 18.0]]];

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "; a ;LAYER_CHANGE\nM104 S200\n;TYPE:Custom\nG28\n;LAYER_CHANGE\nM106 S0\n;TYPE:Skirt\nG1 X1\n\
                        ;LAYER_CHANGE\nM104 S190\n;TYPE:Outer wall\nG1 X2\n;TYPE:Custom\nM104 S0\n";

    #[test]
    fn goes_to_places() {
        let text = Text::new(FILE);

        let found = |jump: Jump, from| {
            let place = jump.find(FILE, text.start(FILE, from))?;

            Some(text.line_at(FILE, place))
        };

        for (jump, from, expected) in [
            (Jump::Start, 7, Some(2)),
            (Jump::FirstLayer, 9, Some(4)),
            (Jump::NextLayer, 0, Some(4)),
            (Jump::NextLayer, 4, Some(8)),
            (Jump::NextLayer, 8, None),
            (Jump::LayerBefore, 11, Some(4)),
            (Jump::LayerBefore, 8, Some(4)),
            (Jump::LayerBefore, 5, None),
            (Jump::LayerBefore, 1, None),
            (Jump::NextType, 2, Some(6)),
            (Jump::NextHeat, 1, Some(9)),
            (Jump::NextFan, 0, Some(5)),
            (Jump::NextFan, 5, None),
            (Jump::End, 0, Some(12)),
        ] {
            assert_eq!(found(jump, from), expected, "{jump:?} from {from}");
        }

        assert!(Jump::ALL.iter().all(|(jump, _)| jump.find("", 0).is_none()));
    }

    #[test]
    fn searches_both_ways_and_round() {
        let text = "G1 X1\nG1 X2\nM104\n";

        assert_eq!(search(text, "g1 x", 0, false), Some(0));
        assert_eq!(search(text, "g1 x", 1, false), Some(6));
        assert_eq!(search(text, "g1 x", 7, false), Some(0));
        assert_eq!(search(text, "g1 x", 6, true), Some(0));
        assert_eq!(search(text, "g1 x", 0, true), Some(6));
        assert_eq!(search(text, "M104\n\n", 0, false), None);
        assert_eq!(search(text, "", 0, false), None);
    }

    #[test]
    fn keeps_the_line_in_sight() {
        let mut reader = Reader { line: 100, ..Reader::default() };
        reader.show_line(20.0);

        assert_eq!(reader.top, 95.0);

        reader.line = 105;
        reader.show_line(20.0);

        assert_eq!(reader.top, 95.0);

        reader.line = 115;
        reader.show_line(20.0);

        assert_eq!(reader.top, 110.0);
    }
}
