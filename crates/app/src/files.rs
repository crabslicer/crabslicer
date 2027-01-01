// SPDX-License-Identifier: AGPL-3.0-only

//! Opens and saves files, on the computer or in a browser.

#[cfg(not(target_arch = "wasm32"))]
use std::io::Read;
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Sender;

use eframe::egui::{Context, DroppedFile};

/// A file's name and what is in it, or why it could not be read.
pub type Opened = Result<(String, Vec<u8>), String>;

/// What was asked for earlier.
pub enum Arrived {
    Model(Opened),
    Sample(Opened),

    /// The name of a file of profiles, and what is in it.
    Profiles(String, Result<Vec<u8>, String>),
}

/// The list of all brands, as the name of a file of profiles.
pub const BRANDS: &str = "index";

/// A model to try.
pub struct Sample {
    pub name: &'static str,
    file: &'static str,
    #[cfg(not(target_arch = "wasm32"))]
    bytes: &'static [u8],
}

macro_rules! sample {
    ($name:literal, $folder:literal, $file:literal) => {
        Sample {
            name: $name,
            file: $file,
            #[cfg(not(target_arch = "wasm32"))]
            bytes: include_bytes!(concat!("../../../", $folder, $file)),
        }
    };
}

// For a browser, build-web.sh copies the same files.
pub const SAMPLES: [Sample; 6] = [
    sample!("Crab", "crates/app/samples/", "crab.obj"),
    sample!("Frog legs", "tests/data/", "frog_legs.obj"),
    sample!("Sloping hole", "tests/data/", "sloping_hole.obj"),
    sample!("Tablet stand", "tests/data/", "ipadstand.obj"),
    sample!("Overhang", "tests/data/", "overhang.obj"),
    sample!("20 mm cube", "tests/data/", "20mm_cube.obj"),
];

#[cfg(not(target_arch = "wasm32"))]
pub fn sample(context: &Context, sample: &Sample, sender: Sender<Arrived>) {
    let _ = sender.send(Arrived::Sample(Ok((sample.file.into(), sample.bytes.into()))));
    context.request_repaint();
}

#[cfg(target_arch = "wasm32")]
pub fn sample(context: &Context, sample: &'static Sample, sender: Sender<Arrived>) {
    fetch(context, format!("samples/{}", sample.file), move |bytes| {
        let _ = sender.send(Arrived::Sample(bytes.map(|bytes| (sample.file.into(), bytes))));
    });
}

/// The profiles that are part of the program, compressed: the name of each file, and what is in it. Empty unless the
/// program was built with `CRABSLICER_BUILD_PROFILES`.
#[cfg(not(target_arch = "wasm32"))]
const BUILT_IN: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/profiles.rs"));

/// Reads a file that get-profiles.sh made: from the folder in `CRABSLICER_PROFILES`, from the program itself, or from
/// `profiles` near the program.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_profiles(name: &str) -> Result<Vec<u8>, String> {
    let in_folder = |folder: PathBuf| Some(folder.join(format!("{name}.json"))).filter(|path| path.exists());
    let read = |path: PathBuf| std::fs::read(path).map_err(|error| error.to_string());

    if let Some(path) = std::env::var_os("CRABSLICER_PROFILES").and_then(|folder| in_folder(folder.into())) {
        return read(path);
    }

    if let Some((_, packed)) = BUILT_IN.iter().find(|(file, _)| *file == name) {
        return unpack(packed);
    }

    let program = std::env::current_exe().unwrap_or_default();
    let near = program.ancestors().skip(1).take(2).find_map(|folder| in_folder(folder.join("profiles")));

    near.map_or_else(|| Err(format!("there is no {name}.json")), read)
}

#[cfg(not(target_arch = "wasm32"))]
fn unpack(packed: &[u8]) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    flate2::read::DeflateDecoder::new(packed).read_to_end(&mut bytes).map_err(|error| error.to_string())?;

    Ok(bytes)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn load_profiles(context: &Context, name: String, sender: Sender<Arrived>) {
    let bytes = read_profiles(&name);
    let _ = sender.send(Arrived::Profiles(name, bytes));
    context.request_repaint();
}

#[cfg(target_arch = "wasm32")]
pub fn load_profiles(context: &Context, name: String, sender: Sender<Arrived>) {
    let file = js_sys::encode_uri_component(&name);

    fetch(context, format!("profiles/{file}.json"), move |bytes| {
        let _ = sender.send(Arrived::Profiles(name, bytes));
    });
}

#[cfg(target_arch = "wasm32")]
static FOLDER: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Where the profiles and the samples are.
#[cfg(target_arch = "wasm32")]
pub fn set_folder(address: String) {
    let _ = FOLDER.set(address);
}

/// Gets a file from the app's folder.
#[cfg(target_arch = "wasm32")]
fn fetch(context: &Context, address: String, done: impl FnOnce(Result<Vec<u8>, String>) + 'static) {
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;

    let context = context.clone();
    let address = format!("{}{address}", FOLDER.get().map_or("", |folder| folder));

    wasm_bindgen_futures::spawn_local(async move {
        let bytes = async {
            let window = web_sys::window().ok_or("there is no page")?;
            let response: web_sys::Response = JsFuture::from(window.fetch_with_str(&address)).await?.unchecked_into();

            if !response.ok() {
                return Err(JsValue::from(format!("the server answered {}", response.status())));
            }

            Ok(js_sys::Uint8Array::new(&JsFuture::from(response.array_buffer()?).await?).to_vec())
        };

        done(
            bytes
                .await
                .map_err(|error: JsValue| error.as_string().unwrap_or_else(|| format!("{address} did not arrive"))),
        );

        context.request_repaint();
    });
}

const ENDINGS: [&str; 4] = ["stl", "obj", "STL", "OBJ"];

/// Asks for a file, which is sent when it has been read. Nothing is sent when none is chosen.
#[cfg(not(target_arch = "wasm32"))]
pub fn open(context: &Context, sender: Sender<Arrived>) {
    for path in rfd::FileDialog::new().add_filter("Models", &ENDINGS).pick_files().unwrap_or_default() {
        let _ = sender.send(Arrived::Model(read(&path)));
    }

    context.request_repaint();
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
pub fn read_dropped(context: &Context, file: Arc<dyn DroppedFile + Send + Sync>, sender: Sender<Arrived>) {
    let _ = sender.send(Arrived::Model(read(file.path())));
    context.request_repaint();
}

/// Whether it was saved; not when no place for it is chosen.
#[cfg(not(target_arch = "wasm32"))]
pub fn save(name: &str, contents: &str) -> Result<bool, String> {
    let Some(path) = rfd::FileDialog::new().set_file_name(name).save_file() else { return Ok(false) };
    std::fs::write(path, contents).map(|()| true).map_err(|error| format!("{name} could not be saved: {error}"))
}

#[cfg(target_arch = "wasm32")]
pub fn open(context: &Context, sender: Sender<Arrived>) {
    let context = context.clone();

    wasm_bindgen_futures::spawn_local(async move {
        for file in rfd::AsyncFileDialog::new().add_filter("Models", &ENDINGS).pick_files().await.unwrap_or_default() {
            let _ = sender.send(Arrived::Model(Ok((file.file_name(), file.read().await))));
            context.request_repaint();
        }
    });
}

#[cfg(target_arch = "wasm32")]
pub fn read_dropped(context: &Context, file: Arc<dyn DroppedFile + Send + Sync>, sender: Sender<Arrived>) {
    let context = context.clone();

    wasm_bindgen_futures::spawn_local(async move {
        let name = file.path().file_name().unwrap_or_default().to_string_lossy().into_owned();
        let bytes = file.bytes_async().await;

        let _ = sender.send(Arrived::Model(match bytes {
            Ok(bytes) => Ok((name, bytes)),
            Err(error) => Err(format!("{name} could not be read: {error}")),
        }));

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

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    // Only when it is built as for a download. Otherwise there are none.
    #[test]
    fn built_in_profiles_can_be_read() {
        for (name, packed) in BUILT_IN {
            let bytes = unpack(packed).unwrap();

            assert!(serde_json::from_slice::<serde_json::Value>(&bytes).is_ok(), "{name}");
        }

        assert!(BUILT_IN.is_empty() || BUILT_IN.iter().any(|(name, _)| *name == BRANDS));
    }
}
