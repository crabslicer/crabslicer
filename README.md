<div align="center">
  <a href="https://crabslicer.org/">
    <img src="docs/logo.svg" alt="" width="180">
  </a>
  <h1>CrabSlicer</h1>
  <p><strong>OrcaSlicer's slicing engine in Rust, for the browser, the desktop and servers.</strong></p>

  <p>
    <a href="https://github.com/crabslicer/crabslicer/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/crabslicer/crabslicer/ci.yml?branch=main&label=tests" alt="Tests"></a>
    <a href="docs/porting.md"><img src="https://img.shields.io/badge/ported_from-OrcaSlicer_2.5.5-e2562c" alt="Ported from OrcaSlicer 2.5.5"></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/licence-AGPL--3.0-e2562c" alt="Licence: AGPL-3.0"></a>
  </p>

  <p>
    <a href="https://crabslicer.org/app/"><strong>Try it in your browser</strong></a> ·
    <a href="https://crabslicer.org/desktop/"><strong>Download</strong></a> ·
    <a href="#where-it-stands"><strong>Status</strong></a> ·
    <a href="docs/porting.md"><strong>How it is ported</strong></a> ·
    <a href="docs/development.md"><strong>Development</strong></a>
  </p>
</div>

<br>

CrabSlicer is a port of [OrcaSlicer](https://github.com/OrcaSlicer/OrcaSlicer)'s slicing engine to Rust, split into
libraries that run anywhere: in a web page, in a desktop app, on a command line or in a service.

> [!IMPORTANT]
> This is the very beginning. CrabSlicer turns simple models into G-code, the same as OrcaSlicer's to the last digit for
> what is ported, and takes its settings from OrcaSlicer's own printer profiles. But nobody has printed with it yet. To
> print something you care about today, use OrcaSlicer.

## Why CrabSlicer?

OrcaSlicer carries more than a decade of work, from Slic3r through PrusaSlicer and Bambu Studio, on what makes a print
come out well. But it is one large C++ desktop application, and that knowledge is hard to use anywhere else.

- **Slice in a web page:** there is nothing to install, and the model never leaves your computer.
- **Slice from other programs:** scripts, print farms, CAD programs, web services, and AI assistants through MCP are what
  the engine is designed for.
- **Use just one part:** each crate works on its own, such as the one that cuts a mesh into layers.
- **A port, not a fresh start:** a slicer's value is in details learned from years of failed prints. A port keeps them,
  and the original can check every step.
- **Rust:** the same code compiles to native programs and to WebAssembly, and the compiler rules out whole classes of
  crashes, which matters for a program that opens files from strangers.

## Quickstart

[Open the app](https://crabslicer.org/app/), drop in an STL, OBJ or 3MF file, choose your printer, slice, scroll
through the layers or play the print move by move, and save the G-code.

[Download it](https://crabslicer.org/desktop/) for macOS, Windows or Linux to slice with all of your processor, and to
print on printers that run Klipper or OctoPrint. The downloads are not signed yet, so your system asks you to allow it.

Or slice from Rust. The crates are not on crates.io yet, so take them from here:

```bash
cargo add --git https://github.com/crabslicer/crabslicer crabslicer-mesh crabslicer-slicing
```

```rust
use crabslicer_mesh::read_stl;
use crabslicer_slicing::{SliceParams, slice_mesh};

let mesh = read_stl(&bytes)?;

// Contours at 0.1, 0.3 and 0.5 mm. The last argument lets you stop a long job.
let layers = slice_mesh(&mesh, &[0.1, 0.3, 0.5], &SliceParams::default(), &|| false)?;
```

`slice_regions` does the same and gives solid regions, each with its holes. `find_surfaces` splits those into tops,
bottoms, bridges and what is inside. In `crabslicer-toolpaths`, `make_walls` gives the walls in the order they are
printed, `find_fill_areas` finds what to fill solid and what sparsely, and `make_infill` draws the lines.
`make_gcode` in `crabslicer-gcode` turns all of that into commands for the printer.

The settings for each of these steps come from a `Plan`, which `crabslicer-profiles` makes of a printer, a quality and a
filament from OrcaSlicer's profiles.

## The same result as OrcaSlicer, for what is ported

You don't have to trust a rewrite. OrcaSlicer's own C++ code is built beside the port, both get the same input, and
their output is compared point by point.

The numbers below are for what is ported. [Other features](#where-it-stands) are still missing.
Where a profile asks for one of them, both slicers get the nearest setting that CrabSlicer has.

| What is ported, against OrcaSlicer 2.5.5 | Compared | Identical |
|---|---|---|
| **Layers**, from 73 models sliced 544 ways, 268 of them all the way to G-code, with supports and rafts | 6,304,577 | 6,304,577 |
| **Objects put together from random parts**, with cuts and modifiers: 2,000 prints all the way to G-code, and the lines of 3,000 more objects | 589,666 | 589,666 |
| **Random polygons**, united, cut, offset, split into surfaces and given walls | 1,999,383 | 1,999,383 |
| **Profiles**: every printer, quality and filament, with all of its settings | 12,795 | 12,795 |
| **Whole prints**, of one model with each of 1,170 printers and of 22 more with every fifth, a third with supports and a fifth with a raft | 6,357 | 6,357 |

Two million random polygons were tried; OrcaSlicer itself gives up on the walls of the other 617. It also gives up on
organic trees for one of the models, which is too far from the origin.
[docs/porting.md](docs/porting.md) tells how, and lists the few places where the port differs on purpose. OrcaSlicer's
own tests are ported too, stage by stage.

## What's in this repository

| | |
|---|---|
| **[`crabslicer-geometry`](crates/geometry)** | Points, polygons and the coordinate scale. |
| **[`crabslicer-mesh`](crates/mesh)** | Reads STL and OBJ files into triangle meshes. |
| **[`crabslicer-clipper`](crates/clipper)** | Unites, intersects, subtracts and offsets polygons. |
| **[`crabslicer-voronoi`](crates/voronoi)** | Divides the plane by which line segment is nearest, for the walls. |
| **[`crabslicer-slicing`](crates/slicing)** | Cuts a mesh into contours and solid regions, and finds tops, bottoms and bridges. |
| **[`crabslicer-toolpaths`](crates/toolpaths)** | Lays the walls and the infill of each layer. |
| **[`crabslicer-supports`](crates/supports)** | Where supports go and the lines they are made of. |
| **[`crabslicer-gcode`](crates/gcode)** | Orders the lines, adds seams, travel, speeds and cooling, and writes G-code. |
| **[`crabslicer-simulation`](crates/simulation)** | Follows G-code as a printer would, and tells how long each move takes. |
| **[`crabslicer-profiles`](crates/profiles)** | Reads OrcaSlicer's profiles, fills in their start and end G-code, and plans a print. |
| **[`crabslicer-project`](crates/project)** | Reads 3MF files: OrcaSlicer's projects, and models of other programs. |
| **[`crabslicer-view`](crates/view)** | Draws the bed, the model and the sliced lines with wgpu. |
| **[`crabslicer-app`](crates/app)** | The app, for the desktop and the browser. |
| **[`crabslicer-conformance`](crates/conformance)** and **[`reference/`](reference)** | Compares the port with the original. |

The engine crates keep no global state and touch no files or network. Threads are optional.

## Where it stands

- [x] Read STL and OBJ files
- [x] Cut a mesh into contours
- [x] Turn contours into solid regions with holes
- [x] Find top, bottom and bridge surfaces
- [x] Arachne walls, whose width varies ([#4](https://github.com/crabslicer/crabslicer/issues/4))
- [x] Classic walls, but for [the thinnest parts](docs/porting.md#stages)
- [x] Solid layers and infill, in [nine patterns](docs/porting.md#stages)
- [x] Brims, also with ears that were painted ([#7](https://github.com/crabslicer/crabslicer/issues/7))
- [x] G-code for one material, but for [what is listed here](docs/porting.md#stages)
- [x] OrcaSlicer's profiles, for Marlin, Klipper, RepRapFirmware and Repetier, [but not Bambu Lab's](docs/porting.md#stages)
- [x] The print time of G-code, [as OrcaSlicer estimates it](docs/porting.md#stages)
- [x] An app for the desktop and the browser, [in egui and wgpu](docs/app.md)
- [ ] The first cube from a real printer ([#1](https://github.com/crabslicer/crabslicer/issues/1))
- [x] [Several models on the bed](docs/app.md#placing-the-models), in the same order as OrcaSlicer prints them
- [ ] Several models one after the other ([#2](https://github.com/crabslicer/crabslicer/issues/2)), each from bottom to top
- [ ] Lines in the gaps of classic walls and of solid areas ([#3](https://github.com/crabslicer/crabslicer/issues/3))
- [ ] The other infill patterns ([#5](https://github.com/crabslicer/crabslicer/issues/5))
- [x] Supports, [straight or as trees of any kind](docs/porting.md#stages), and rafts
- [x] Supports where you paint them or put a shape, and none where you block them ([#28](https://github.com/crabslicer/crabslicer/issues/28))
- [x] [Modifiers](docs/app.md#placing-the-models), parts that cut something out, and settings of single parts ([#29](https://github.com/crabslicer/crabslicer/issues/29))
- [x] Seams where you paint them or put a shape, and none where you block them ([#29](https://github.com/crabslicer/crabslicer/issues/29))
- [x] Seams that are aligned, nearest, random or at the back ([#8](https://github.com/crabslicer/crabslicer/issues/8))
- [x] OrcaSlicer's project files and other 3MF files, [but for what is listed here](docs/app.md#projects) ([#9](https://github.com/crabslicer/crabslicer/issues/9))
- [ ] Profiles of your own ([#10](https://github.com/crabslicer/crabslicer/issues/10))
- [ ] Other files: STEP ([#15](https://github.com/crabslicer/crabslicer/issues/15)), SVG ([#16](https://github.com/crabslicer/crabslicer/issues/16)), AMF and Draco ([#17](https://github.com/crabslicer/crabslicer/issues/17)), PLY, USD and Alembic ([#18](https://github.com/crabslicer/crabslicer/issues/18))
- [ ] Multi-material ([#11](https://github.com/crabslicer/crabslicer/issues/11))
- [ ] MCP server ([#13](https://github.com/crabslicer/crabslicer/issues/13)) and slicing service ([#14](https://github.com/crabslicer/crabslicer/issues/14)), [as planned here](docs/service.md), on one crate for the whole job ([#12](https://github.com/crabslicer/crabslicer/issues/12))
- [x] [Downloads of the desktop app](https://crabslicer.org/desktop/) for macOS, Windows and Linux
- [ ] Downloads that are signed, and tried by people on Windows and Linux ([#27](https://github.com/crabslicer/crabslicer/issues/27))
- [ ] Crates on crates.io ([#20](https://github.com/crabslicer/crabslicer/issues/20))

Resin printing, CAD tools and Bambu Lab's closed networking plugin are not planned for now.

## Development

```bash
cargo test --workspace
```

[docs/development.md](docs/development.md) shows how to run the app yourself and compare with OrcaSlicer's own code.

## Licence

[GNU Affero General Public License, version 3](LICENSE), as OrcaSlicer. In short: you may use, change and sell it, but
whoever gets it from you, or uses your changed version over a network, must be able to get its source. A few files are
written from scratch and say at the top that they may be used under [MIT](LICENSES/MIT.txt) or
[Apache-2.0](LICENSES/Apache-2.0.txt). What you slice stays yours.

## Thanks

To Alessandro Ranellucci and the Slic3r contributors, Prusa Research, Bambu Lab, SoftFever and everyone who has worked
on OrcaSlicer. This project is their work in another language. See [NOTICE](NOTICE).

To [SolidCraft](https://github.com/tangency-labs/solidcraft), whose CAD program in Rust, for the desktop and the web,
inspired this one.

CrabSlicer is independent, and not made or endorsed by the OrcaSlicer project.
