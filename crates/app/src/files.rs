// SPDX-License-Identifier: AGPL-3.0-only

//! Opens and saves files, on the computer or in a browser.

use std::sync::Arc;
use std::sync::mpsc::Sender;

use eframe::egui::{Context, DroppedFile};

/// A file's name and what is in it, or why it could not be read.
pub type Opened = Result<(String, Vec<u8>), String>;

const ENDINGS: [&str; 4] = ["stl", "obj", "STL", "OBJ"];

/// Asks for a file, which is sent when it has been read. Nothing is sent when none is chosen.
#[cfg(not(target_arch = "wasm32"))]
pub fn open(context: &Context, sender: Sender<Opened>) {
    if let Some(path) = rfd::FileDialog::new().add_filter("Models", &ENDINGS).pick_file() {
        let _ = sender.send(read(&path));
        context.request_repaint();
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn read(path: &std::path::Path) -> Opened {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();

    match std::fs::read(path) {
        Ok(bytes) => Ok((name, bytes)),
        Err(error) => Err(format!("{name} could not be read: {error}")),
    }
}

/// Reads a file that was dropped on the window, and sends it.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_dropped(context: &Context, file: Arc<dyn DroppedFile + Send + Sync>, sender: Sender<Opened>) {
    let _ = sender.send(read(file.path()));
    context.request_repaint();
}

/// Whether it was saved; not when no place for it is chosen.
#[cfg(not(target_arch = "wasm32"))]
pub fn save(name: &str, contents: &str) -> Result<bool, String> {
    let Some(path) = rfd::FileDialog::new().set_file_name(name).save_file() else { return Ok(false) };
    std::fs::write(path, contents).map(|()| true).map_err(|error| format!("{name} could not be saved: {error}"))
}

#[cfg(target_arch = "wasm32")]
pub fn open(context: &Context, sender: Sender<Opened>) {
    let context = context.clone();

    wasm_bindgen_futures::spawn_local(async move {
        if let Some(file) = rfd::AsyncFileDialog::new().add_filter("Models", &ENDINGS).pick_file().await {
            let _ = sender.send(Ok((file.file_name(), file.read().await)));
            context.request_repaint();
        }
    });
}

#[cfg(target_arch = "wasm32")]
pub fn read_dropped(context: &Context, file: Arc<dyn DroppedFile + Send + Sync>, sender: Sender<Opened>) {
    let context = context.clone();

    wasm_bindgen_futures::spawn_local(async move {
        let name = file.path().file_name().unwrap_or_default().to_string_lossy().into_owned();
        let bytes = file.bytes_async().await;
        let _ = sender.send(match bytes {
            Ok(bytes) => Ok((name, bytes)),
            Err(error) => Err(format!("{name} could not be read: {error}")),
        });
        context.request_repaint();
    });
}

/// Hands it to the browser as a download.
#[cfg(target_arch = "wasm32")]
pub fn save(name: &str, contents: &str) -> Result<bool, String> {
    use wasm_bindgen::{JsCast, JsValue};

    let download = || -> Result<(), JsValue> {
        let parts = js_sys::Array::of1(&JsValue::from_str(contents));
        let url = web_sys::Url::create_object_url_with_blob(&web_sys::Blob::new_with_str_sequence(&parts)?)?;
        let document = web_sys::window().and_then(|window| window.document()).ok_or("no page")?;
        let link: web_sys::HtmlAnchorElement = document.create_element("a")?.unchecked_into();

        link.set_href(&url);
        link.set_download(name);
        link.click();
        web_sys::Url::revoke_object_url(&url)
    };

    download().map(|()| true).map_err(|_| format!("{name} could not be saved"))
}
