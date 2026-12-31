# How the port is done

One stage at a time, from OrcaSlicer 2.4.2. A stage is finished when OrcaSlicer's tests for it are ported and
`crabslicer-conformance` finds no difference from the original code on the same input.

## Rules for the engine crates

They will run in a desktop app, a browser, a command line, an MCP server and a slicing service, so:

- **No global state.** OrcaSlicer keeps its coordinate scale in a global that depends on the printer. Here it is a
  parameter (`Scale`), so that one process can slice for different printers at once.
- **No files, network or clock.** Bytes and values in, values out.
- **Can be stopped.** Long work asks `is_cancelled` now and then.
- **Bad input is an error, not a crash.** A service gets models from strangers. So a point more than 10^12 units from
  the origin (a kilometre at the standard scale) is refused, where OrcaSlicer's numbers would overflow. So is a layer
  that Clipper gives up on, which OrcaSlicer leaves empty.
- **Threads are optional** (the `parallel` feature), and never change the result.

## Where the port differs on purpose

- **Rounding.** OrcaSlicer rounds differently on ARM than on x86, because ARM builds do `a*b+c` in one step. The port
  gives x86's result everywhere.
- **Numbers that do not fit.** Clipper sometimes works out a place too far away for any integer. x86 and ARM turn that
  into different numbers. The port takes x86's, and `build.sh` makes the reference do so too.
- **Sines.** Rounded and cut-off corners need them, and their last digit differs from system to system. The port has its
  own (the `libm` crate), so that it gives the same result everywhere. About ten in a million random polygon cases then
  differ from OrcaSlicer, by a unit or two (nanometres). With the `system-math` feature, which uses the system's sines
  as OrcaSlicer does, none do.
- **Ties.** Where edges, gaps or crossings are equal, OrcaSlicer's choice depends on the C++ library's sort. The port
  takes the first in the file. The reference is built with a stable sort to match; `UNMODIFIED=1 ./reference/build.sh`
  leaves its sorting as it is (after deleting `reference/build`), and layers with such ties then differ.
- **Order of a layer's cuts.** OrcaSlicer's depends on its threads. The port's is the order of the triangles.

## Stages

| Stage | OrcaSlicer | State |
|---|---|---|
| Contours from a mesh | `slice_mesh` | Done |
| Regions with holes from contours | `slice_mesh_ex`, Clipper, part of `ClipperUtils` | Done |
| Top, bottom and bridge surfaces | `PrintObject::detect_surfaces_type` | Done, but for what is listed below |
| Classic walls | `PerimeterGenerator` | Next |
| Infill | `Fill` | |
| G-code | `GCode`, `GCodeWriter` | |
| Supports, Arachne, seams, multi-material | | |

Left out of the surfaces so far:

- **Several materials.** Tops and bottoms where one material meets another (`interface_shells`).
- **Counterbore holes** that are bridged or filled, which needs walls first.
- **Cutting the areas to fill** to the new surfaces, which also needs walls.
- **The order of a layer's islands**, by distance. The surfaces come in the order of the regions they are found in.

## Ported tests

| OrcaSlicer | Here | Left out so far |
|---|---|---|
| `fff_print/test_trianglemesh.cpp`, slice behavior | `crates/slicing/tests/slice_mesh.rs` | |
| `libslic3r/test_clipper_utils.cpp` | `crates/clipper/tests/clipper.rs` | Ordering a tree's contours by distance |
| `libslic3r/test_clipper_offset.cpp` | `crates/clipper/tests/clipper.rs` | A different offset for each side (`variable_offset`) |
| `libslic3r/test_stl.cpp` | `crates/mesh/tests/read.rs` | |

OrcaSlicer has no test of its own for the surfaces, so `crates/slicing/tests/surfaces.rs` is new.
