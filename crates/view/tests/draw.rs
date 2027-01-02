// SPDX-License-Identifier: AGPL-3.0-only

//! Draws on the computer's own graphics card. Where there is none, as on most build servers, nothing is tested.

use std::sync::{Mutex, MutexGuard, PoisonError};

use crabslicer_view::glam::{Vec2, Vec3};
use crabslicer_view::{Camera, LineKind, Lines, Mark, Moment, Palette, Picture, Print, Shown, Standing, Stroke, View};

const SIZE: [u32; 2] = [256, 256];

const PALETTE: Palette = Palette {
    backdrop: [[0.0, 0.0, 1.0]; 2],
    bed: [0.0, 0.0, 1.0],
    grid: [[0.0, 0.0, 1.0]; 3],
    model: [0.0, 1.0, 0.0],
    lines: [[1.0, 0.0, 0.0]; LineKind::ALL.len()],
    scale: [[0.0, 1.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]],
    travel: [1.0, 1.0, 0.0],
    wipe: [1.0, 1.0, 0.0],
    marks: [[1.0, 1.0, 1.0], [0.0, 1.0, 1.0], [1.0, 0.0, 1.0]],
    nozzle: [[0.0, 1.0, 1.0]; 2],
};

/// Windows' own drawing, which build servers have in place of a graphics card, sometimes crashes when two tests draw at the
/// same time. The app never does, as it has one window.
static TURN: Mutex<()> = Mutex::new(());

/// The turn comes first, so that it is given back last.
fn graphics() -> Option<(MutexGuard<'static, ()>, wgpu::Device, wgpu::Queue)> {
    let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).ok()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).ok()?;

    Some((turn, device, queue))
}

fn standing(at: Vec2) -> Standing {
    Standing { shape: 7, at, color: [0.0, 1.0, 0.0], opacity: 1.0 }
}

fn picture(shown: Shown) -> Picture {
    let camera = Camera { target: Vec3::new(0.0, 0.0, 5.0), distance: 60.0, turn: 0.4, tilt: 0.6 };
    Picture { size: SIZE, camera, shift: Vec2::ZERO, palette: PALETTE, shown, models: vec![standing(Vec2::ZERO)] }
}

/// How much red, green and blue there is in the middle of the picture.
fn middle(device: &wgpu::Device, queue: &wgpu::Queue, view: &View) -> [u8; 3] {
    let texture = view.texture().unwrap();

    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(SIZE[0] * SIZE[1] * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let layout =
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SIZE[0] * 4), rows_per_image: Some(SIZE[1]) };

    let mut encoder = device.create_command_encoder(&Default::default());

    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo { buffer: &buffer, layout },
        texture.size(),
    );

    queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |result| result.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();

    let bytes = buffer.slice(..).get_mapped_range().unwrap().to_vec();
    let place = ((SIZE[1] / 2 * SIZE[0] + SIZE[0] / 2) * 4) as usize;

    [bytes[place], bytes[place + 1], bytes[place + 2]]
}

#[test]
fn shows_the_model_or_its_lines() {
    let Some((_turn, device, queue)) = graphics() else {
        eprintln!("no graphics card: nothing was tested");

        return;
    };

    let mut view = View::new(&device, [100.0, 100.0]);

    let color = |view: &mut View, shown| {
        assert!(view.draw(&device, &queue, &picture(shown)));
        assert!(!view.draw(&device, &queue, &picture(shown)), "the same picture is not drawn twice");

        middle(&device, &queue, view)
    };

    // Only the bed.
    assert_eq!(color(&mut view, Shown::Models), [0, 0, 255]);

    // A roof over the middle, seen from either side of its triangles.
    let corners = [[-20.0, -20.0, 5.0], [20.0, -20.0, 5.0], [20.0, 20.0, 5.0], [-20.0, 20.0, 5.0]];

    for triangles in [[[0, 1, 2], [0, 2, 3]], [[0, 2, 1], [0, 3, 2]]] {
        view.set_shape(&device, 7, &corners, &triangles);
        let [red, green, blue] = color(&mut view, Shown::Models);

        assert!(red == 0 && green > 80 && blue == 0);
    }

    // Moved out of the middle, and then with another one in its place.
    let aside = standing(Vec2::new(0.0, 45.0));
    let other = Standing { color: [1.0, 0.0, 0.0], ..standing(Vec2::ZERO) };

    assert!(view.draw(&device, &queue, &Picture { models: vec![aside], ..picture(Shown::Models) }));
    assert_eq!(middle(&device, &queue, &view), [0, 0, 255]);
    assert!(view.draw(&device, &queue, &Picture { models: vec![aside, other], ..picture(Shown::Models) }));

    let [red, green, _] = middle(&device, &queue, &view);

    assert!(red > 80 && green == 0);

    // What is behind a model that can be seen through stays, and it hides nothing that comes after it.
    let pale = Standing { opacity: 0.5, ..other };

    assert!(view.draw(&device, &queue, &Picture { models: vec![pale], ..picture(Shown::Models) }));

    let [red, green, blue] = middle(&device, &queue, &view);

    assert!(red > 40 && green == 0 && blue > 100);

    // Two layers, the upper one in the middle of the picture.
    let mut lines = Lines::default();

    for top in [0.2, 5.0] {
        for step in -50..=50 {
            let y = step as f32 * 0.4;
            lines.add_path([[-20.0, y], [20.0, y]], top, 0.5, 0.2, LineKind::Solid);
        }

        lines.end_layer();
    }

    view.set_lines(&device, lines);
    let [red, green, blue] = color(&mut view, Shown::Lines { layers: 2, shadow_above: None });

    assert!(red > 80 && green == 0 && blue == 0);

    // The rest of the model is a shadow, but only above where the lines end.
    let shadow = |height| Shown::Lines { layers: 0, shadow_above: Some(height) };
    let [_, green, blue] = color(&mut view, shadow(1.0));

    assert!(green > 0 && green < 60 && blue > 180);
    assert_eq!(color(&mut view, shadow(6.0)), [0, 0, 255]);
}

#[test]
fn shows_a_print_up_to_a_moment() {
    let Some((_turn, device, queue)) = graphics() else {
        eprintln!("no graphics card: nothing was tested");

        return;
    };

    let mut view = View::new(&device, [100.0, 100.0]);
    let mut print = Print::default();

    // A line of a low value far away, and then one of a high value over the middle.
    let stroke = |y, value| Stroke {
        from: [-20.0, y],
        to: [20.0, y],
        top: 5.0,
        width: 4.0,
        height: 0.2,
        kind: LineKind::Sparse,
        value,
    };

    print.lines.add(stroke(40.0, 0.0));
    print.lines.add(stroke(0.0, 1.0));

    for mark in Mark::ALL {
        print.add_mark(mark, [0.0, 0.0, 5.0]);
    }

    view.set_print(&device, Some(&print));

    let mut color = |moment| {
        assert!(view.draw(&device, &queue, &picture(Shown::Print { moment, shadow_above: None })));

        middle(&device, &queue, &view)
    };

    let usual = Moment { dot: 9.0, ..Moment::default() };
    let is_red = |[red, green, blue]: [u8; 3]| red > 80 && green == 0 && blue == 0;

    assert_eq!(color(Moment { lines: 1, ..usual }), [0, 0, 255]);
    assert!(is_red(color(Moment { lines: 2, ..usual })));
    assert!(is_red(color(Moment { lines: 2, colors_value: true, ..usual })));

    // Only as far as the nozzle.
    let line = |to| Some(Stroke { to, ..stroke(0.0, 0.0) });

    assert_eq!(color(Moment { lines: 1, line: line([-10.0, 0.0]), ..usual }), [0, 0, 255]);
    assert!(is_red(color(Moment { lines: 1, line: line([10.0, 0.0]), ..usual })));

    let [red, green, _] = color(Moment { lines: 1, line: line([10.0, 0.0]), colors_value: true, ..usual });

    assert!(red < 10 && green > 80, "the first of the scale");

    // With more of the model's green.
    let [red, green, _] = color(Moment { lines: 2, pale_below: Some(6.0), ..usual });

    assert!(red > 20 && green > red);

    for (mark, expected) in [[255; 3], [0, 255, 255], [255, 0, 255]].into_iter().enumerate() {
        let mut marks = [[0; 2]; 3];
        marks[mark] = [0, 1];

        assert_eq!(color(Moment { lines: 2, marks, ..usual }), expected);
    }

    let [red, green, blue] = color(Moment { lines: 2, nozzle: Some(Vec3::new(0.0, 0.0, 5.0)), ..usual });

    assert!(red == 0 && green > 40 && green == blue);
}

#[test]
fn a_ray_goes_through_what_is_there_in_the_picture() {
    let picture = Picture { size: [300, 200], shift: Vec2::new(0.2, -0.1), ..picture(Shown::Models) };
    let place = Vec3::new(7.0, -4.0, 3.0);
    let (eye, direction) = picture.ray(picture.find(place).unwrap());

    assert!((place - eye).normalize().abs_diff_eq(direction, 1e-4));
    assert_eq!(picture.find(eye - direction * 50.0), None);
}
