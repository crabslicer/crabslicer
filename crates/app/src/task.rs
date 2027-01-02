// SPDX-License-Identifier: AGPL-3.0-only

//! Slicing beside the interface, which keeps responding: on a thread of its own, or in a worker of its own in a browser.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, channel};

use crabslicer_profiles::{LocalTime, Plan};
use eframe::egui::Context;

use crate::job::{Object, Sliced, slice};

/// Stops when it is dropped.
pub struct Task {
    result: Receiver<Result<Sliced, String>>,

    /// In percent.
    done: Arc<AtomicU8>,
    #[cfg(not(target_arch = "wasm32"))]
    is_cancelled: Arc<std::sync::atomic::AtomicBool>,
    #[cfg(target_arch = "wasm32")]
    worker: web::Worker,
}

impl Task {
    /// What came of it, once it is done.
    pub fn result(&self) -> Option<Result<Sliced, String>> {
        self.result.try_recv().ok()
    }

    /// About how much is done, in percent.
    pub fn done(&self) -> u8 {
        self.done.load(Ordering::Relaxed)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Task {
    pub fn start(context: &Context, objects: Vec<Object>, plan: &Plan) -> Self {
        let (sender, result) = channel();
        let is_cancelled = Arc::<std::sync::atomic::AtomicBool>::default();
        let done = Arc::<AtomicU8>::default();
        let (cancelled, percent, context, plan) = (is_cancelled.clone(), done.clone(), context.clone(), plan.clone());

        std::thread::spawn(move || {
            let watch = |done| {
                percent.fetch_max(to_percent(done), Ordering::Relaxed);

                cancelled.load(Ordering::Relaxed)
            };

            let _ = sender.send(slice(&objects, &plan, now(), &watch));
            context.request_repaint();
        });

        Self { result, done, is_cancelled }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Task {
    fn drop(&mut self) {
        self.is_cancelled.store(true, Ordering::Relaxed);
    }
}

#[cfg(target_arch = "wasm32")]
impl Task {
    pub fn start(context: &Context, objects: Vec<Object>, plan: &Plan) -> Self {
        let (sender, result) = channel();
        let context = context.clone();
        let done = Arc::<AtomicU8>::default();

        let worker = web::Worker::start(&objects, plan, done.clone(), move |answer| {
            let _ = sender.send(answer);
            context.request_repaint();
        });

        Self { result, done, worker }
    }
}

#[cfg(target_arch = "wasm32")]
impl Drop for Task {
    fn drop(&mut self) {
        self.worker.stop();
    }
}

fn to_percent(done: f32) -> u8 {
    (done * 100.0) as u8
}

fn now() -> LocalTime {
    use chrono::{Datelike, Timelike};

    let now = chrono::Local::now();

    let [month, day, hour, minute, second] =
        [now.month(), now.day(), now.hour(), now.minute(), now.second()].map(|part| part as u8);

    LocalTime { year: now.year() as u16, month, day, hour, minute, second }
}

/// Each slicing has a new worker, so that it can be stopped halfway, and its memory goes with it. The page's engine is
/// passed on ready to run, and is not fetched again.
#[cfg(target_arch = "wasm32")]
pub use web::set_worker;

#[cfg(target_arch = "wasm32")]
mod web {
    use std::rc::Rc;

    use bytemuck::Zeroable;
    use crabslicer_gcode::Ear;
    use crabslicer_mesh::{Paint, TriangleMesh};
    use crabslicer_profiles::{PlateName, Settings, definition};
    use crabslicer_view::Lines;
    use js_sys::{Array, Float32Array, Uint8Array, Uint32Array};
    use wasm_bindgen::prelude::*;
    use web_sys::{Event, MessageEvent, WorkerOptions, WorkerType};

    use super::*;
    use crate::job::{Model, Piece, Shape, middle_of_bed};
    use crate::playback::{Playback, Step};
    use crate::settings::Changes;
    use crate::zone::Purpose;

    /// By the numbers that the worker is told.
    /// The address of worker.js.
    static SCRIPT: std::sync::OnceLock<String> = std::sync::OnceLock::new();

    pub fn set_worker(address: String) {
        let _ = SCRIPT.set(address);
    }

    pub struct Worker {
        worker: Option<web_sys::Worker>,

        /// Called for as long as they are kept.
        _listeners: Option<(Closure<dyn FnMut(MessageEvent)>, Closure<dyn FnMut(Event)>)>,
    }

    impl Worker {
        pub fn start(
            objects: &[Object],
            plan: &Plan,
            done: Arc<AtomicU8>,
            answer: impl Fn(Result<Sliced, String>) + 'static,
        ) -> Self {
            let options = WorkerOptions::new();
            options.set_type(WorkerType::Module);

            let script = SCRIPT.get().map_or("", |address| address);

            let Ok(worker) = web_sys::Worker::new_with_options(script, &options) else {
                answer(Err("the browser did not start the engine".into()));

                return Self { worker: None, _listeners: None };
            };

            let answer = Rc::new(answer);
            let failed = answer.clone();
            let middle = middle_of_bed(plan);

            let on_message = Closure::new(move |event: MessageEvent| match event.data().as_f64() {
                Some(percent) => done.store(percent as u8, Ordering::Relaxed),
                None => answer(read(&event.data(), middle)),
            });

            let on_error = Closure::new(move |_: Event| {
                failed(Err("the engine did not start, or ran out of memory".into()));
            });

            worker.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
            worker.set_onerror(Some(on_error.as_ref().unchecked_ref()));

            // What slice_in_worker takes, after the engine.
            let order = Array::of(&[
                wasm_bindgen::module(),
                objects.iter().map(to_parts).collect::<Array>().into(),
                plan.settings.to_texts().into_iter().map(JsValue::from).collect::<Array>().into(),
                JsValue::from(plan.plate.index as u32),
                plan.plate.name.as_str().into(),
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

    /// The vertices, the triangles, the size with how far it is above the bed, the name, the places, what is painted for
    /// supports, the shapes around it: what each is for, the vertices, the triangles, and its settings, the ears of its brim: the
    /// place and the radius of each, its own settings: each key with its value after it, its parts: how many triangles
    /// each has, and its settings, and what is painted for seams.
    fn to_parts(object: &Object) -> Array {
        let Object { model, pieces, paint, seams, zones, ears, settings, places } = object;

        let zones = zones.iter().map(|Shape { purpose, mesh, settings }| {
            Array::of(&[
                JsValue::from(Purpose::ALL.iter().position(|other| other == purpose).unwrap_or_default() as u32),
                Float32Array::from(mesh.vertices.as_flattened()).into(),
                Uint32Array::from(mesh.triangles.as_flattened()).into(),
                texts_of(settings).into(),
            ])
        });

        let pieces = pieces
            .iter()
            .map(|piece| Array::of(&[JsValue::from(piece.triangles as u32), texts_of(&piece.settings).into()]));

        let ears: Vec<f32> = ears.iter().flat_map(|&Ear { at: [x, y], radius }| [x, y, radius]).collect();

        Array::of(&[
            Float32Array::from(model.mesh.vertices.as_flattened()).into(),
            Uint32Array::from(model.mesh.triangles.as_flattened()).into(),
            Float32Array::from(&[&model.size[..], &[model.lift]].concat()[..]).into(),
            model.name.as_str().into(),
            Float32Array::from(places.as_flattened()).into(),
            painted_parts(paint).into(),
            zones.collect::<Array>().into(),
            Float32Array::from(&ears[..]).into(),
            texts_of(settings).into(),
            pieces.collect::<Array>().into(),
            painted_parts(seams).into(),
        ])
    }

    /// The number of each triangle and its text, and where the triangles of mirrored parts begin and end.
    fn painted_parts(paint: &Paint) -> Array {
        let texts: Vec<String> = paint.texts().map(|(triangle, text)| format!("{triangle} {text}")).collect();
        let mirrored = paint.mirrored().iter().flat_map(|part| [part.start as u32, part.end as u32]);
        let mirrored: Vec<u32> = mirrored.collect();

        Array::of(&[texts.join("\n").into(), Uint32Array::from(&mirrored[..]).into()])
    }

    fn paint_from(parts: &Array, index: u32) -> Paint {
        let parts = parts.get(index).unchecked_into::<Array>();
        let mut paint = Paint::default();

        for line in parts.get(0).as_string().unwrap_or_default().lines() {
            // It was written by this same program.
            if let Some((triangle, text)) = line.split_once(' ')
                && let Ok(triangle) = triangle.parse()
            {
                let _ = paint.set_text(triangle, text);
            }
        }

        for &[first, end] in parts.get(1).unchecked_into::<Uint32Array>().to_vec().as_chunks().0 {
            paint.mirror(first as usize..end as usize);
        }

        paint
    }

    /// Each key with its value after it.
    fn texts_of(settings: &Changes) -> Array {
        settings.iter().flat_map(|(key, text)| [*key, &text[..]]).map(JsValue::from).collect()
    }

    fn settings_from(parts: &Array, index: u32) -> Changes {
        let texts: Vec<String> =
            parts.get(index).unchecked_into::<Array>().iter().filter_map(|text| text.as_string()).collect();

        texts.as_chunks().0.iter().filter_map(|[key, text]| Some((definition(key)?.key, text.clone()))).collect()
    }

    /// From its vertices, which are at `index`, and its triangles after them.
    fn mesh_from(parts: &Array, index: u32) -> TriangleMesh {
        let vertices = parts.get(index).unchecked_into::<Float32Array>().to_vec();
        let triangles = parts.get(index + 1).unchecked_into::<Uint32Array>().to_vec();

        TriangleMesh::new(vertices.as_chunks().0.to_vec(), triangles.as_chunks().0.to_vec())
    }

    fn from_parts(parts: &Array) -> Object {
        let floats = |index| parts.get(index).unchecked_into::<Float32Array>().to_vec();
        let mesh = mesh_from(parts, 0);
        let size = floats(2);
        let name = parts.get(3).as_string().unwrap_or_default();
        let model = Model { name, mesh: mesh.into(), size: [size[0], size[1], size[2]], lift: size[3] };

        let zones = parts.get(6).unchecked_into::<Array>();

        let zones = zones.iter().map(|zone| {
            let zone: &Array = zone.unchecked_ref();
            let purpose = zone.get(0).as_f64().unwrap_or_default() as usize;

            Shape {
                purpose: Purpose::ALL.get(purpose).copied().unwrap_or(Purpose::ALL[0]),
                mesh: mesh_from(zone, 1).into(),
                settings: settings_from(zone, 3).into(),
            }
        });

        let ears = floats(7);
        let ears = ears.as_chunks().0.iter().map(|&[x, y, radius]| Ear { at: [x, y], radius });

        let pieces = parts.get(9).unchecked_into::<Array>();

        let pieces = pieces.iter().map(|piece| {
            let piece: &Array = piece.unchecked_ref();

            Piece { triangles: piece.get(0).as_f64().unwrap_or_default() as usize, settings: settings_from(piece, 1) }
        });

        Object {
            model,
            pieces: Arc::new(pieces.collect()),
            paint: paint_from(parts, 5).into(),
            seams: paint_from(parts, 10).into(),
            zones: zones.collect(),
            ears: ears.collect(),
            settings: settings_from(parts, 8).into(),
            places: floats(4).as_chunks().0.to_vec(),
        }
    }

    /// Runs in the worker. Sends how many percent are done. Gives what went wrong in words, or what `read` takes.
    #[wasm_bindgen]
    pub fn slice_in_worker(objects: Array, settings: Vec<String>, plate: u32, plate_name: String) -> JsValue {
        let objects: Vec<Object> = objects.iter().map(|parts| from_parts(parts.unchecked_ref())).collect();

        let told = AtomicU8::new(0);

        let watch = |done| {
            let percent = to_percent(done);

            if percent > told.fetch_max(percent, Ordering::Relaxed) {
                let page: web_sys::DedicatedWorkerGlobalScope = js_sys::global().unchecked_into();
                let _ = page.post_message(&percent.into());
            }

            // Stopping the worker is how it is cancelled.
            false
        };

        let sliced = Plan::from_settings(Settings::from_texts(&settings))
            .map_err(crate::choice::in_words)
            .map(|plan| plan.on_plate(PlateName { index: plate as usize, name: plate_name }))
            .and_then(|plan| slice(&objects, &plan, now(), &watch));

        match sliced {
            Ok(sliced) => Array::<JsValue>::of(&[
                Uint8Array::from(sliced.lines.as_bytes()).into(),
                Uint32Array::from(sliced.lines.layer_ends()).into(),
                Float32Array::from(&sliced.layer_tops[..]).into(),
                Uint8Array::from(sliced.gcode.as_bytes()).into(),
                Uint8Array::from(bytemuck::cast_slice(sliced.playback.steps())).into(),
                Uint32Array::from(sliced.playback.layer_ends()).into(),
            ])
            .into(),
            Err(error) => error.into(),
        }
    }

    fn read(answer: &JsValue, middle: [f32; 2]) -> Result<Sliced, String> {
        if let Some(error) = answer.as_string() {
            return Err(error);
        }

        let parts: &Array = answer.unchecked_ref();
        let bytes = |index| parts.get(index).unchecked_into::<Uint8Array>();
        let layer_ends = parts.get(1).unchecked_into::<Uint32Array>().to_vec();
        let lines = Lines::read(bytes(0).length() as usize, layer_ends, |into| bytes(0).copy_to(into));
        let layer_tops = parts.get(2).unchecked_into::<Float32Array>().to_vec();
        let gcode = String::from_utf8(bytes(3).to_vec()).map_err(|error| error.to_string())?;

        let mut steps = vec![Step::zeroed(); bytes(4).length() as usize / size_of::<Step>()];
        bytes(4).copy_to(bytemuck::cast_slice_mut(&mut steps));
        let step_ends = parts.get(5).unchecked_into::<Uint32Array>().to_vec();

        Ok(Sliced { lines, layer_tops, gcode, playback: Playback::from_steps(steps, step_ends, middle) })
    }
}
