// SPDX-License-Identifier: AGPL-3.0-only

//! The app, for the desktop and the browser: an interface in egui around the 3D view of `crabslicer-view`.

mod app;
mod choice;
mod ear;
mod explain;
mod files;
#[cfg(not(target_arch = "wasm32"))]
mod follow;
mod job;
mod licences;
#[cfg(not(target_arch = "wasm32"))]
mod live;
mod place;
mod plate;
mod playback;
#[cfg(not(target_arch = "wasm32"))]
mod print_view;
#[cfg(not(target_arch = "wasm32"))]
mod printers;
#[cfg(not(target_arch = "wasm32"))]
mod printers_tab;
mod project;
mod reader;
mod rings;
#[cfg(not(target_arch = "wasm32"))]
mod send;
mod settings;
mod sheets;
mod task;
mod theme;
#[cfg(not(target_arch = "wasm32"))]
mod update;
mod zone;

pub use choice::{Choice, Profiles};
pub use job::{Model, Object, Sliced, slice};
pub use playback::ColorBy;
pub use settings::{Changes, change};

/// Opens the window, with the models in the files.
#[cfg(not(target_arch = "wasm32"))]
pub fn run(files: &[std::path::PathBuf]) -> eframe::Result {
    // docs/icon.svg as a picture, made with packaging/icon.swift.
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("icon.png")).expect("the icon is part of the program");

    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_icon(icon)
            .with_title("CrabSlicer")
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([1000.0, 640.0]),
        ..Default::default()
    };

    let files = files.iter().map(|file| files::read(file)).collect();

    eframe::run_native("CrabSlicer", options, Box::new(|context| Ok(Box::new(app::App::new(context, files)?))))
}

/// Fills the canvas with the app. `folder` is the address of the folder with the app's other files.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub async fn start(canvas: web_sys::HtmlCanvasElement, folder: String) -> Result<(), wasm_bindgen::JsValue> {
    task::set_worker(format!("{folder}worker.js"));
    files::set_folder(folder);
    let options = eframe::WebOptions::default();

    eframe::WebRunner::new()
        .start(canvas, options, Box::new(|context| Ok(Box::new(app::App::new(context, Vec::new())?))))
        .await
}
