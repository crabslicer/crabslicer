// SPDX-License-Identifier: AGPL-3.0-only

//! The window with the licences of the app, and of everything in it.

use eframe::egui::{self, Align2, Context, Key, Label, Layout, RichText, ScrollArea, TextEdit, Ui, vec2};

use crate::files;
use crate::theme::Look;

/// What packaging/licences.py wrote, compressed. Empty unless the app was built with `CRABSLICER_BUILD_LICENCES`.
const LIBRARIES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/licences"));

const LIST: f32 = 230.0;
const ROW: f32 = 26.0;

/// Something with a licence: the app itself, or a library in it.
struct Entry {
    name: String,
    /// The short name of its licence, and who made it.
    about: String,
    texts: Vec<String>,
}

/// Read when the window is opened the first time.
#[derive(Default)]
pub struct Licences {
    entries: Vec<Entry>,
    /// How many of them are ours, which come first.
    own: usize,
    chosen: usize,
    search: String,
    is_open: bool,
}

impl Licences {
    pub fn open(&mut self) {
        if self.entries.is_empty() {
            self.entries = own();
            self.own = self.entries.len();
            self.entries.extend(libraries(LIBRARIES));
        }

        self.is_open = true;
    }

    pub fn show(&mut self, context: &Context, look: &Look) {
        if !self.is_open {
            return;
        }

        if context.input(|input| input.key_pressed(Key::Escape)) {
            self.is_open = false;
        }

        let mut is_open = self.is_open;
        let room = context.content_rect().size() - vec2(60.0, 110.0);
        let size = vec2(860.0, 560.0).min(room);

        egui::Window::new("Licences")
            .open(&mut is_open)
            .collapsible(false)
            .resizable(false)
            .fixed_size(size)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(context, |ui| {
                ui.with_layout(Layout::left_to_right(egui::Align::Min), |ui| {
                    ui.allocate_ui_with_layout(vec2(LIST, size.y), Layout::top_down(egui::Align::Min), |ui| {
                        self.show_list(ui, look);
                    });

                    ui.separator();

                    ui.vertical(|ui| self.show_chosen(ui, look));
                });
            });

        self.is_open = is_open;
    }

    fn show_list(&mut self, ui: &mut Ui, look: &Look) {
        ui.set_width(LIST);
        ui.add(TextEdit::singleline(&mut self.search).hint_text("Search").desired_width(f32::INFINITY));

        let search = self.search.trim().to_lowercase();
        let found = self.entries.iter().enumerate().filter(|(_, entry)| entry.matches(&search));
        let (own, libraries): (Vec<_>, Vec<_>) = found.partition(|(index, _)| *index < self.own);
        let mut chosen = self.chosen;

        if own.is_empty() && libraries.is_empty() {
            ui.label(RichText::new("Nothing is called that").color(look.dim));

            return;
        }

        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.spacing_mut().interact_size.y = ROW;

            for (title, group) in [("This app", own), ("Libraries and fonts", libraries)] {
                if group.is_empty() {
                    continue;
                }

                ui.add_space(6.0);
                ui.label(RichText::new(title).small().color(look.dim));
                ui.add_space(2.0);

                // As wide as the list, with the names on the left.
                ui.with_layout(Layout::top_down_justified(egui::Align::Min), |ui| {
                    for (index, entry) in group {
                        if ui.add(egui::Button::selectable(index == chosen, &entry.name).truncate()).clicked() {
                            chosen = index;
                        }
                    }
                });
            }
        });

        self.chosen = chosen;
    }

    fn show_chosen(&self, ui: &mut Ui, look: &Look) {
        let Some(entry) = self.entries.get(self.chosen) else { return };

        ui.heading(&entry.name);
        ui.label(RichText::new(&entry.about).color(look.dim));
        ui.add_space(4.0);

        // Each has its own place in the text.
        ScrollArea::vertical().id_salt(self.chosen).auto_shrink(false).show(ui, |ui| {
            for (number, text) in entry.texts.iter().enumerate() {
                if number > 0 {
                    ui.separator();
                }

                ui.add(Label::new(RichText::new(text).monospace().size(12.0)).wrap().selectable(true));
            }
        });
    }
}

impl Entry {
    /// Whether it is meant by what was searched for, in small letters.
    fn matches(&self, search: &str) -> bool {
        self.name.to_lowercase().contains(search) || self.about.to_lowercase().contains(search)
    }
}

/// Those that are beside the source.
fn own() -> Vec<Entry> {
    let entry = |name: &str, about: &str, text: &str| Entry {
        name: name.into(),
        about: about.into(),
        texts: vec![text.trim_matches('\n').into()],
    };

    vec![
        entry("CrabSlicer", "AGPL-3.0", include_str!("../../../LICENSE")),
        entry("What it is made from", "OrcaSlicer, Clipper2, Boost and others", include_str!("../../../NOTICE")),
        entry(
            "Clipper2 and Boost.Polygon",
            "BSL-1.0, by Angus Johnson and Andrii Sydorchuk",
            include_str!("../../../LICENSES/BSL-1.0.txt"),
        ),
    ]
}

/// The libraries by their names, each with all of its texts.
fn libraries(packed: &[u8]) -> Vec<Entry> {
    let bytes = files::unpack(packed).unwrap_or_default();
    let groups: Vec<serde_json::Value> = serde_json::from_slice(&bytes).unwrap_or_default();
    let mut entries: Vec<Entry> = Vec::new();

    for group in &groups {
        let text = group["text"].as_str().unwrap_or_default();

        for library in group["libraries"].as_array().into_iter().flatten() {
            let word = |key: &str| library[key].as_str().unwrap_or_default();
            let name = format!("{} {}", word("name"), word("version"));

            if let Some(entry) = entries.iter_mut().find(|entry| entry.name == name) {
                entry.texts.push(text.into());

                continue;
            }

            let about = match word("authors") {
                "" => word("licence").into(),
                authors => format!("{}, by {authors}", word("licence")),
            };

            entries.push(Entry { name, about, texts: vec![text.into()] });
        }
    }

    entries.sort_by_cached_key(|entry| entry.name.to_lowercase());

    entries
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use egui_kittest::{Harness, kittest::Queryable};
    use flate2::{Compression, write::DeflateEncoder};

    use super::*;

    const SAMPLE: &str = r#"[
        {"text": "You may.", "libraries": [
            {"name": "shell", "version": "2.0.0", "licence": "MIT", "authors": "A Crab"},
            {"name": "Claw", "version": "1.0.0", "licence": "MIT OR Apache-2.0", "authors": ""}
        ]},
        {"text": "You may too.", "libraries": [
            {"name": "shell", "version": "2.0.0", "licence": "MIT", "authors": "A Crab"}
        ]}
    ]"#;

    fn sample() -> Vec<Entry> {
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(SAMPLE.as_bytes()).unwrap();

        libraries(&encoder.finish().unwrap())
    }

    #[test]
    fn a_library_has_all_its_texts() {
        let entries = sample();

        assert_eq!(entries.iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>(), ["Claw 1.0.0", "shell 2.0.0"]);
        assert_eq!(
            entries.iter().map(|entry| entry.about.as_str()).collect::<Vec<_>>(),
            ["MIT OR Apache-2.0", "MIT, by A Crab"]
        );
        assert_eq!(entries[1].texts, ["You may.", "You may too."]);
    }

    // Only when it is built as for a download. Otherwise there are none.
    #[test]
    fn built_in_licences_can_be_read() {
        let entries = libraries(LIBRARIES);

        assert!(LIBRARIES.is_empty() || entries.iter().any(|entry| entry.name.starts_with("egui ")));
        assert!(entries.iter().all(|entry| entry.texts.iter().all(|text| !text.is_empty())));
    }

    #[test]
    fn is_found_by_name_or_licence_and_shown() {
        let mut licences = Licences { entries: own(), ..Default::default() };
        licences.own = licences.entries.len();
        licences.entries.extend(sample());
        licences.open();

        let show = |ui: &mut Ui, licences: &mut Licences| licences.show(ui.ctx(), Look::of(egui::Theme::Dark));
        let mut harness = Harness::builder().with_size(vec2(1000.0, 640.0)).build_ui_state(show, licences);

        assert!(harness.query_by_label("shell 2.0.0").is_some());

        harness.state_mut().search = "apache".into();
        harness.run();

        assert!(harness.query_by_label("shell 2.0.0").is_none());

        harness.get_by_label("Claw 1.0.0").click();
        harness.run();

        assert!(harness.query_by_label("You may.").is_some());

        harness.key_press(Key::Escape);
        harness.run();

        assert!(!harness.state().is_open);
    }
}
