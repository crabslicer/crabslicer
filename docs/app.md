# The desktop and browser app

Not started yet. This is what has been decided.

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
- **The first step is a small test**: one window with a settings panel and a large sliced model, on desktop and in a
  browser, to see that big previews stay smooth.
