# CrabSlicer

**OrcaSlicer's slicing engine, ported to Rust: one engine for the desktop, the browser, the command line and servers.**

[**Try the demo in your browser**](https://srs.github.io/crabslicer/)

> [!IMPORTANT]
> This is the very beginning. CrabSlicer cuts models into layers of solid areas, exactly as OrcaSlicer does. It does
> **not** make G-code yet, so you cannot print with it. To print something today, use
> [OrcaSlicer](https://github.com/OrcaSlicer/OrcaSlicer).

## Why

[OrcaSlicer](https://github.com/OrcaSlicer/OrcaSlicer) is an excellent slicer. It carries more than a decade of work,
from Slic3r through PrusaSlicer and Bambu Studio, on what makes a print come out well. But it is built as one large
C++ desktop application, and that knowledge is hard to use anywhere else.

We would like to be able to:

- **Slice in a web page**, with nothing to install and without the model leaving your computer.
- **Slice in a service**, for many people and different printers at once.
- **Let other programs slice**: scripts, print farms, CAD programs, and AI assistants through MCP.
- **Use just one part**, such as the code that cuts a mesh into layers, in a project of your own.

### Why port it, rather than start afresh?

A slicer's value is in its details: how to close the gap in a broken model, where to hide a seam, when to slow down.
Those were learned from years of failed prints. A port keeps them, and the original can check every step.

### Why Rust?

The same code compiles to a native program and to WebAssembly. It splits naturally into libraries that others can use.
And the compiler rules out whole classes of crashes and threading mistakes, which matters for a program that opens
files from strangers.

## How we know it is right

We don't ask you to trust a rewrite. OrcaSlicer's own C++ code is built beside the port, both get the same input, and
their output is compared point by point.

So far that covers cutting a mesh into contours, and turning those into solid areas with holes. 26 of OrcaSlicer's test
models are each sliced 25 ways: upright, turned, cut exactly along flat faces, with triangles missing or flipped, torn
into loose triangles, overlapping themselves, grown and shrunk. The part that unites and offsets polygons also gets
random ones that cross themselves and each other.

| | Compared | Identical to OrcaSlicer 2.4.2 |
|---|---|---|
| Layers | 60,688 | 60,688 |
| Random polygon cases | 2,000,000 | 2,000,000 |

The original is built with small changes, so that exact ties, and rounding on ARM, come out the same way every time.
The random cases use the same sine functions as the original, whose last digit differs from system to system.
[docs/porting.md](docs/porting.md) explains those, and the few places where the port differs on purpose. OrcaSlicer's own
tests are ported too, stage by stage.

## Where it stands

- [x] Read STL and OBJ files
- [x] Cut a mesh into contours
- [x] Turn contours into solid regions with holes
- [x] A browser demo that shows them, layer by layer
- [ ] Classic walls, top and bottom layers, infill
- [ ] G-code: the first printable cube
- [ ] A desktop and browser app with a preview
- [ ] Supports, Arachne walls, seams
- [ ] OrcaSlicer's printer profiles and project files
- [ ] Multi-material
- [ ] MCP server and slicing service

Resin printing, CAD tools and Bambu Lab's closed networking plugin are not planned for now.

## Use a part of it

Each crate works on its own. None is published to crates.io yet.

| Crate | What it does | Licence |
|---|---|---|
| `mesh-io` | Reads STL and OBJ files from bytes | MIT or Apache-2.0 |
| `crabslicer-clipper` | Unites, intersects, subtracts and offsets polygons | AGPL-3.0 |
| `crabslicer-geometry` | Points, polygons and the coordinate scale | AGPL-3.0 |
| `crabslicer-mesh` | Triangle meshes and transforms | AGPL-3.0 |
| `crabslicer-slicing` | Cuts a mesh into contours and solid regions | AGPL-3.0 |
| `crabslicer-web` | The engine for a web page, used by the demo | AGPL-3.0 |
| `crabslicer-conformance` | Compares the port with the original | AGPL-3.0 |

```rust
use crabslicer_mesh::TriangleMesh;
use crabslicer_slicing::{SliceParams, slice_mesh};

let file = mesh_io::read_stl(&bytes)?;
let mesh = TriangleMesh::new(file.vertices, file.triangles);

// Contours at 0.1, 0.3 and 0.5 mm. The last argument lets you stop a long job.
let layers = slice_mesh(&mesh, &[0.1, 0.3, 0.5], &SliceParams::default(), &|| false)?;
```

`slice_regions` does the same and gives solid regions, each with its holes.

The engine crates keep no global state and touch no files or network. Threads are optional: without the `parallel`
feature they build for `wasm32-unknown-unknown`.

## Try the browser demo

[The demo](https://srs.github.io/crabslicer/) opens an STL or OBJ file and lets you scroll through its layers.
The slicing happens in the page, so the model stays on your computer. The demo shows solid areas only: there is nothing
to print yet.

To run it yourself, you need [Rust](https://rustup.rs) and [Bun](https://bun.sh).

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130
cd web
bun install
bun run dev
```

`bun run build` puts the finished page in `web/dist`. It is only files, so any web host will do, in any folder.

## Build and test

You need a recent stable [Rust](https://rustup.rs).

```sh
cargo test --workspace
```

To compare with OrcaSlicer's own code, on macOS with Homebrew:

```sh
brew install boost tbb eigen cereal
./reference/build.sh
cargo run --release -p crabslicer-conformance -- compare reference/build/slice_mesh tests/data/*.obj tests/data/stl/*.stl
cargo run --release -p crabslicer-conformance --features system-math -- clip reference/build/clip 400
```

The script fetches OrcaSlicer 2.4.2 and compiles only the parts it needs. On another system, set `DEPS_PREFIX` to where
the libraries are; only macOS has been tried so far.

## Licence

The ported code is a derivative of OrcaSlicer and keeps its licence, the
[GNU Affero General Public License, version 3](LICENSE). In short: you may use, change and sell it, but whoever gets it
from you, or uses your changed version over a network, must be able to get its source. Crates written from scratch may
use [MIT](LICENSES/MIT.txt) or [Apache-2.0](LICENSES/Apache-2.0.txt), as the table says. What you slice stays yours.

## Thanks

To Alessandro Ranellucci and the Slic3r contributors, Prusa Research, Bambu Lab, SoftFever and everyone who has worked
on OrcaSlicer. This project is their work in another language. See [NOTICE](NOTICE).

CrabSlicer is independent, and not made or endorsed by the OrcaSlicer project.
