# The desktop and browser app

The app runs on the desktop and [in a browser](https://srs.github.io/crabslicer/), from the same code.
[development.md](development.md) says how to start it. It opens an STL or OBJ file or one of a few samples, slices it
with OrcaSlicer's profiles, shows the lines layer by layer, and saves the G-code.

## Profiles

The brand, printer, process and filament are chosen among OrcaSlicer's own, without those of Bambu Lab. Each list can be
searched. The app loads one brand at a time, and remembers the choice. A setting that is changed gets a dot, and choosing
another process undoes the changes. What the engine does not do as the profile asks is listed below the settings.

Without OrcaSlicer's profiles, which are not in this repository, the desktop app has three generic Marlin printers.

## egui and wgpu

*Decided 1 January 2027.* The interface is built with [egui](https://github.com/emilk/egui), and the 3D view is drawn
with [wgpu](https://github.com/gfx-rs/wgpu). One Rust codebase gives both the desktop and the browser app.

A slicer is mostly a large 3D view with settings around it, so the 3D view decided it: with egui, our own wgpu drawing
goes straight into the window. [SolidCraft](https://github.com/tangency-labs/solidcraft), a CAD program, is built this
way and runs on both desktop and web.

[GPUI](https://github.com/zed-industries/gpui), which the Zed editor uses, was the alternative. It looks better from the
start and is stronger on text and layout. But we found no public way to put our own 3D drawing in its window: its
element for outside images takes only video buffers, on macOS and iOS. Its default browser build also needs nightly
Rust.

The price is that egui looks plain until it is given a design.

## What follows from it

- **The 3D view is its own crate**, on wgpu, and knows nothing about egui. The interface can then be replaced without
  rewriting the view.
- **Standard egui**, not SolidCraft's patched copy. Parts of SolidCraft's interface code may be borrowed, as it is under
  MIT or Apache-2.0. Its name, logo and interface icons are not.

## Do big previews stay smooth?

Yes, up to a few million lines. Measured 1 January 2027 on an Apple M3 Pro, drawing 2880 × 1800 pixels while the model
turns, with `extruder_idler.obj` scaled up:

| Height | Layers | Lines | Slicing | One picture, typical |
| --- | --- | --- | --- | --- |
| 150 mm | 750 | 560,563 | 0.5 s | 3.7 ms |
| 250 mm | 1,250 | 1,949,741 | 1.3 s | 10.9 ms |
| 250 mm | 3,125 | 3,879,630 | 2.3 s | 24.5 ms |

A screen that shows 60 pictures a second leaves 16.7 ms for each, so the last one is at about 40 a second. The view
always draws every line; leaving out those hidden inside the model is the obvious next gain. A line takes 24 bytes of
graphics memory.

In the browser it was tried with WebGPU, and with WebGL 2 for those without it, up to 577,686 lines. Drawing was not
timed there.

## Placing the models

- **Open** and **Samples** add a model where there is room. In a browser, the sample that the page starts with makes room
  for the first file of your own.
- **A click** selects a model, on the bed or in the list. With Shift, Ctrl or Cmd it adds one, or takes one away.
- **Clone** makes as many copies as are wanted, with the same size and rotation. If there is no room for new models, all
  are arranged anew, unless that does not help either.
- **Arrange** spreads the models over the bed, 5 mm apart. It sees each as a rectangle, and does not turn them.
- **Move** drags what is selected over the bed, or takes the X and Y of a model's middle as the printer counts them.
- **Rotate** turns a model around the axes of the bed, which it goes on standing on.
- **Lay flat** shows the side under the pointer, and puts it on the bed with a click. A side that another part sticks out
  past cannot be chosen.
- **Undo** and **Redo** go through the last 100 changes to the models. Settings are not among them.

The arrow in the box over the 3D view folds it down to its title, in Prepare and in Preview.

Models turn red when part of them is outside the bed, or when they may overlap. That is judged by their outlines from
above without dents, so a model that stands in another one's dent turns red too, and can still be sliced.

| Keys | |
|---|---|
| Ctrl or Cmd + D | Clone once |
| Delete or Backspace | Delete what is selected |
| Ctrl or Cmd + A | Select all |
| Ctrl or Cmd + Z | Undo |
| Ctrl or Cmd + Shift + Z, or Y | Redo |

The engine gets all models as one mesh. So the nozzle goes to what is nearest, and not from model to model as in
OrcaSlicer, and the G-code for several models is not the same as OrcaSlicer's.

## Slicing beside the interface

On the desktop, slicing has its own thread. In a browser, each slicing gets a new worker, which is handed the page's
engine ready to run. Cancelling stops the worker, and its memory goes with it. Slicing those 577,686 lines took 2.6 s,
and the page never stood still for more than 0.12 s. The worker uses one processor core; the desktop uses them all.

## What it does not do yet

- The browser has to fetch 3.5 MB, compressed, and then the profiles.
- All models have the same settings, and are printed together, layer by layer.
- Most of OrcaSlicer's settings can only be had from a profile, not changed. Some that the engine lacks are shown as
  "Not yet".
- Profiles of your own cannot be opened.
- In a browser, screen readers find nothing in the app: egui draws it as one picture.
- On a phone the page is the desktop's, made smaller.
- Linux and Windows have not been tried.
