// SPDX-License-Identifier: AGPL-3.0-only

//! Slicing beside the interface, which keeps responding: on a thread of its own, or in a worker of its own in a browser.

use std::sync::mpsc::{Receiver, channel};

use eframe::egui::Context;

use crate::job::{Model, Printer, Sliced, slice};
use crate::settings::Settings;

/// Stops when it is dropped.
pub struct Task {
    result: Receiver<Result<Sliced, String>>,
    #[cfg(not(target_arch = "wasm32"))]
    is_cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[cfg(target_arch = "wasm32")]
    worker: web::Worker,
}

impl Task {
    /// What came of it, once it is done.
    pub fn result(&self) -> Option<Result<Sliced, String>> {
        self.result.try_recv().ok()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Task {
    pub fn start(context: &Context, model: Model, settings: Settings, printer: Printer) -> Self {
        use std::sync::atomic::Ordering;

        let (sender, result) = channel();
        let is_cancelled = std::sync::Arc::<std::sync::atomic::AtomicBool>::default();
        let (cancelled, context) = (is_cancelled.clone(), context.clone());

        std::thread::spawn(move || {
            let _ = sender.send(slice(&model, &settings, &printer, &|| cancelled.load(Ordering::Relaxed)));
            context.request_repaint();
        });

        Self { result, is_cancelled }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Task {
    fn drop(&mut self) {
        self.is_cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

#[cfg(target_arch = "wasm32")]
impl Task {
    pub fn start(context: &Context, model: Model, settings: Settings, printer: Printer) -> Self {
        let (sender, result) = channel();
        let context = context.clone();
        let worker = web::Worker::start(&model, &settings, &printer, move |answer| {
            let _ = sender.send(answer);
            context.request_repaint();
        });

        Self { result, worker }
    }
}

#[cfg(target_arch = "wasm32")]
impl Drop for Task {
    fn drop(&mut self) {
        self.worker.stop();
    }
}

/// Each slicing has a new worker, so that it can be stopped halfway, and its memory goes with it. The page's engine is
/// passed on ready to run, and is not fetched again.
#[cfg(target_arch = "wasm32")]
mod web {
    use std::rc::Rc;

    use crabslicer_mesh::TriangleMesh;
    use crabslicer_view::Lines;
    use js_sys::{Array, Float32Array, Float64Array, Uint8Array, Uint32Array};
    use wasm_bindgen::prelude::*;
    use web_sys::{Event, MessageEvent, WorkerOptions, WorkerType};

    use super::*;

    /// Beside the page.
    const SCRIPT: &str = "./worker.js";

    pub struct Worker {
        worker: Option<web_sys::Worker>,
        /// Called for as long as they are kept.
        _listeners: Option<(Closure<dyn FnMut(MessageEvent)>, Closure<dyn FnMut(Event)>)>,
    }

    impl Worker {
        pub fn start(
            model: &Model,
            settings: &Settings,
            printer: &Printer,
            answer: impl Fn(Result<Sliced, String>) + 'static,
        ) -> Self {
            let options = WorkerOptions::new();
            options.set_type(WorkerType::Module);

            let Ok(worker) = web_sys::Worker::new_with_options(SCRIPT, &options) else {
                answer(Err("the browser did not start the engine".into()));
                return Self { worker: None, _listeners: None };
            };

            let answer = Rc::new(answer);
            let failed = answer.clone();
            let on_message = Closure::new(move |event: MessageEvent| answer(read(&event.data())));
            let on_error = Closure::new(move |_: Event| {
                failed(Err("the engine did not start, or ran out of memory".into()));
            });
            worker.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
            worker.set_onerror(Some(on_error.as_ref().unchecked_ref()));

            // What slice_in_worker takes, after the engine.
            let order = Array::of(&[
                wasm_bindgen::module(),
                Float32Array::from(model.mesh.vertices.as_flattened()).into(),
                Uint32Array::from(model.mesh.triangles.as_flattened()).into(),
                Float32Array::from(&model.size[..]).into(),
                Float64Array::from(&settings.to_numbers()[..]).into(),
                Float32Array::from(&printer.bed[..]).into(),
                printer.nozzle_temperature.into(),
                printer.bed_temperature.into(),
            ]);

            if worker.post_message(&order).is_err() {
                on_error.as_ref().unchecked_ref::<js_sys::Function>().call0(&JsValue::NULL).ok();
            }

            Self { worker: Some(worker), _listeners: Some((on_message, on_error)) }
        }

        pub fn stop(&self) {
            if let Some(worker) = &self.worker {
                // An answer may be on its way.
                worker.set_onmessage(None);
                worker.set_onerror(None);
                worker.terminate();
            }
        }
    }

    /// Runs in the worker. Gives what went wrong in words, or what `read` takes.
    #[wasm_bindgen]
    pub fn slice_in_worker(
        vertices: &[f32],
        triangles: &[u32],
        size: &[f32],
        settings: &[f64],
        bed: &[f32],
        nozzle_temperature: u32,
        bed_temperature: u32,
    ) -> JsValue {
        let mesh = TriangleMesh::new(vertices.as_chunks().0.to_vec(), triangles.as_chunks().0.to_vec());
        let model = Model { name: String::new(), mesh: mesh.into(), size: [size[0], size[1], size[2]] };
        let printer = Printer { bed: [bed[0], bed[1]], nozzle_temperature, bed_temperature };

        // Stopping the worker is how it is cancelled.
        match slice(&model, &Settings::from_numbers(settings), &printer, &|| false) {
            Ok(sliced) => Array::<JsValue>::of(&[
                Uint8Array::from(sliced.lines.as_bytes()).into(),
                Uint32Array::from(sliced.lines.layer_ends()).into(),
                sliced.layer_height.into(),
                Uint8Array::from(sliced.gcode.as_bytes()).into(),
            ])
            .into(),
            Err(error) => error.into(),
        }
    }

    fn read(answer: &JsValue) -> Result<Sliced, String> {
        if let Some(error) = answer.as_string() {
            return Err(error);
        }

        let parts: &Array = answer.unchecked_ref();
        let bytes = |index| parts.get(index).unchecked_into::<Uint8Array>();
        let layer_ends = parts.get(1).unchecked_into::<Uint32Array>().to_vec();
        let lines = Lines::read(bytes(0).length() as usize, layer_ends, |into| bytes(0).copy_to(into));
        let gcode = String::from_utf8(bytes(3).to_vec()).map_err(|error| error.to_string())?;

        Ok(Sliced { lines, layer_height: parts.get(2).as_f64().unwrap_or_default() as f32, gcode })
    }
}
