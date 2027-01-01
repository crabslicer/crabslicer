// SPDX-License-Identifier: AGPL-3.0-only

//! The app, for the desktop and the browser: an interface in egui around the 3D view of `crabslicer-view`.

mod app;
mod files;
mod job;
mod settings;
mod task;
mod theme;

pub use job::{Model, Printer, Sliced, slice};
pub use settings::Settings;

/// Opens the window, with the model in the file if there is one.
#[cfg(not(target_arch = "wasm32"))]
pub fn run(file: Option<&std::path::Path>) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("CrabSlicer")
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([1000.0, 640.0]),
        ..Default::default()
    };
    let file = file.map(files::read);

    eframe::run_native("CrabSlicer", options, Box::new(|context| Ok(Box::new(app::App::new(context, file)?))))
}

/// Fills the canvas with the app.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub async fn start(canvas: web_sys::HtmlCanvasElement) -> Result<(), wasm_bindgen::JsValue> {
    let options = eframe::WebOptions::default();
    eframe::WebRunner::new()
        .start(canvas, options, Box::new(|context| Ok(Box::new(app::App::new(context, None)?))))
        .await
}
