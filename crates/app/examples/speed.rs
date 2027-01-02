// SPDX-License-Identifier: AGPL-3.0-only

//! Measures how long a model takes to slice, and its lines to draw on a large screen.
//!
//!     cargo run --release -p crabslicer-app --example speed -- MODEL [HEIGHT IN MM] [LAYER HEIGHT IN MM]

use std::time::Instant;

use crabslicer_app::{Changes, Choice, ColorBy, Model, Object, Profiles, change, slice};
use crabslicer_view::glam::{Vec2, Vec3};
use crabslicer_view::{Camera, LineKind, Moment, Palette, Picture, Shown, Standing, View, wgpu};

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

    let layer_height = number(2)?.unwrap_or(0.2).to_string();

    let changes = Changes::from([
        ("layer_height", layer_height.clone()),
        ("initial_layer_print_height", layer_height),
        ("printable_area", "0x0,1000x0,1000x1000,0x1000".into()),
        ("printable_height", "1000".into()),
    ]);

    let plan = change(&Profiles::generic().choose(&Choice::default())?.plan?, &changes)?;
    let start = Instant::now();
    let sliced = slice(&[Object::alone(model.clone())], &plan, Default::default(), &|_| false)?;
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

    view.set_shape(&device, 0, &model.mesh.vertices, &model.mesh.triangles);
    view.set_lines(&device, sliced.lines);
    wait()?;
    println!("on the {} in {:.2?}", adapter.get_info().name, start.elapsed());

    let start = Instant::now();
    let print = sliced.playback.print(&sliced.playback.scale(ColorBy::Speed));

    let moment = Moment {
        lines: print.lines.len(),
        nozzle: Some(Vec3::new(0.0, 0.0, model.size[2])),
        pale_below: Some(model.size[2] / 2.0),
        ..Moment::default()
    };

    view.set_print(&device, Some(&print));
    wait()?;
    println!("{} moves for the simulation in {:.2?}", sliced.playback.steps().len(), start.elapsed());

    let shadow_above = Some(model.size[2] / 2.0);

    for (name, shown) in [
        ("all layers", Shown::Lines { layers, shadow_above }),
        ("half of the layers", Shown::Lines { layers: layers / 2, shadow_above }),
        ("simulation", Shown::Print { moment, shadow_above }),
    ] {
        let mut camera = Camera::home(Vec3::new(0.0, 0.0, model.size[2] / 2.0), Vec3::from(model.size).length() / 2.0);
        let mut times = Vec::new();

        for _ in 0..PICTURES {
            camera.orbit(Vec2::new(15.0, 0.0));
            let start = Instant::now();
            let models = vec![Standing { shape: 0, at: Vec2::ZERO, color: [0.6; 3], opacity: 1.0 }];

            view.draw(
                &device,
                &queue,
                &Picture { size: SIZE, camera, shift: Vec2::ZERO, palette: PALETTE, shown, models },
            );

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
    scale: [[0.8; 3]; 3],
    travel: [0.5; 3],
    wipe: [0.5; 3],
    marks: [[0.5; 3]; 3],
    nozzle: [[0.5; 3]; 2],
};
