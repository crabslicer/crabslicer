// SPDX-License-Identifier: AGPL-3.0-only

// No console window beside the app on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result {
    let files: Vec<std::path::PathBuf> = std::env::args_os().skip(1).map(Into::into).collect();
    crabslicer_app::run(&files)
}

// The browser starts the library instead.
#[cfg(target_arch = "wasm32")]
fn main() {}
