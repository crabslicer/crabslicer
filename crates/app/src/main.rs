// SPDX-License-Identifier: AGPL-3.0-only

// No console window beside the app on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result {
    crabslicer_app::run(std::env::args_os().nth(1).as_deref().map(std::path::Path::new))
}

// The browser starts the library instead.
#[cfg(target_arch = "wasm32")]
fn main() {}
