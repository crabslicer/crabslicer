# How the port is done

One stage at a time, from OrcaSlicer 2.4.2. A stage is finished when OrcaSlicer's tests for it are ported and
`orca-conformance` finds no difference from the original code on the same input.

## Rules for the engine crates

They will run in a desktop app, a browser, a command line, an MCP server and a slicing service, so:

- **No global state.** OrcaSlicer keeps its coordinate scale in a global that depends on the printer. Here it is a
  parameter (`Scale`), so that one process can slice for different printers at once.
- **No files, network or clock.** Bytes and values in, values out.
- **Can be stopped.** Long work asks `is_cancelled` now and then.
- **Bad input is an error, not a crash.** A service gets models from strangers.
- **Threads are optional** (the `parallel` feature), and never change the result.

## Where the port differs on purpose

- **Rounding.** OrcaSlicer rounds differently on ARM than on x86, because ARM builds do `a*b+c` in one step. The port
  gives x86's result everywhere.
- **Ties.** Where edges or gaps are equal, OrcaSlicer's choice depends on the C++ library's sort. The port takes the
  first in the file. The reference is built with a stable sort to match; `UNMODIFIED=1 ./reference/build.sh`
  leaves OrcaSlicer as it is (after deleting `reference/build`), and layers with such ties then differ.
- **Order of a layer's cuts.** OrcaSlicer's depends on its threads. The port's is the order of the triangles.

## Stages

| Stage | OrcaSlicer | State |
|---|---|---|
| Contours from a mesh | `slice_mesh` | Done |
| Regions with holes from contours | `slice_mesh_ex`, `ClipperUtils` | Next |
| Top and bottom surfaces | `slice_mesh_slabs` | |
| Classic walls | `PerimeterGenerator` | |
| Infill | `Fill` | |
| G-code | `GCode`, `GCodeWriter` | |
| Supports, Arachne, seams, multi-material | | |

## Ported tests

| OrcaSlicer | Here | Left out so far |
|---|---|---|
| `fff_print/test_trianglemesh.cpp`, slice behavior | `crates/slicing/tests/slice_mesh.rs` | Its last step, through Clipper |
| `libslic3r/test_stl.cpp` | `crates/mesh-io/tests/read.rs` | |
