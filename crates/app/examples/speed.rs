// SPDX-License-Identifier: AGPL-3.0-only

//! Measures how long a model takes to slice, and its lines to draw on a large screen.
//!
//!     cargo run --release -p crabslicer-app --example speed -- MODEL [HEIGHT IN MM] [LAYER HEIGHT IN MM]

use std::time::Instant;

use crabslicer_app::{Model, Printer, Settings, slice};
use crabslicer_view::glam::{Vec2, Vec3};
use crabslicer_view::{Camera, LineKind, Palette, Picture, Shown, View, wgpu};

const SIZE: [u32; 2] = [2880, 1800];
const PICTURES: usize = 60;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let path = arguments.first().ok_or("which model?")?;
    let number = |index: usize| arguments.get(index).map(|text| text.parse::<f32>()).transpose();
    let mut model = Model::read(path, &std::fs::read(path)?)?;

    if let Some(height) = number(1)? {
        model = model.scaled(height / model.size[2]);
    }

    let settings = Settings { layer_height: f64::from(number(2)?.unwrap_or(0.2)), ..Settings::default() };
    let printer = Printer { bed: [1000.0; 2], nozzle_temperature: 210, bed_temperature: 60 };
    let start = Instant::now();
    let sliced = slice(&model, &settings, &printer, &|| false)?;
    let (layers, count) = (sliced.lines.layer_count(), sliced.lines.len());

    println!("{:.0?} mm, {layers} layers, {count} lines, {} MB of G-code", model.size, sliced.gcode.len() / 1_000_000);
    println!("sliced in {:.2?}", start.elapsed());

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?;
    let wait = || device.poll(wgpu::PollType::wait_indefinitely());
    let mut view = View::new(&device, [220.0, 220.0]);
    let start = Instant::now();

    view.set_model(&device, &model.mesh.vertices, &model.mesh.triangles);
    view.set_lines(&device, sliced.lines);
    wait()?;
    println!("on the {} in {:.2?}", adapter.get_info().name, start.elapsed());

    for (name, layers) in [("all layers", layers), ("half of the layers", layers / 2)] {
        let mut camera = Camera::home(Vec3::new(0.0, 0.0, model.size[2] / 2.0), Vec3::from(model.size).length() / 2.0);
        let mut times = Vec::new();

        for _ in 0..PICTURES {
            camera.orbit(Vec2::new(15.0, 0.0));
            let shown = Shown::Lines { layers, shadow_above: Some(model.size[2] / 2.0) };
            let start = Instant::now();
            view.draw(&device, &queue, &Picture { size: SIZE, camera, shift: Vec2::ZERO, palette: PALETTE, shown });
            wait()?;
            times.push(start.elapsed());
        }

        times.sort();
        println!("{name}: {:.1?} a picture, {:.1?} at worst", times[PICTURES / 2], times[PICTURES - 1]);
    }

    Ok(())
}

const PALETTE: Palette = Palette {
    backdrop: [[0.2; 3]; 2],
    bed: [0.2; 3],
    grid: [[0.3; 3]; 3],
    model: [0.6; 3],
    lines: [[0.8; 3]; LineKind::ALL.len()],
};
