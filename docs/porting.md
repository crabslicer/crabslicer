# How the port is done

One stage at a time, from OrcaSlicer 2.5.5. A stage is finished when OrcaSlicer's tests for it are ported and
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

The bugs that were found on the way have [a list of their own](orcaslicer-bugs.md), with those that are kept.

- **Rounding.** OrcaSlicer rounds differently on ARM than on x86, because ARM builds do `a*b+c` in one step. The port
  gives x86's result everywhere. Only lengths in the print time are added up as on ARM, where the
  comparison is made; x86 may differ there in the last digit.
- **Models of several metres.** OrcaSlicer's test for a point in a polygon overflows beyond about two metres, so that a
  hole may end up in the wrong place. The port's does not.
- **Sines.** Rounded and cut-off corners need them, and their last digit differs from system to system. The port has its
  own (the `libm` crate), so that it gives the same result everywhere. About ten in a million random polygon cases then
  differ from OrcaSlicer, by a unit or two (nanometres). With the `system-math` feature, which uses the system's sines
  as OrcaSlicer does, none do.
- **Ties.** Where edges, gaps or crossings are equal, OrcaSlicer's choice depends on the C++ library's sort. The port
  takes the first in the file. The reference is built with a stable sort to match; `UNMODIFIED=1 ./reference/build.sh`
  leaves its sorting as it is (after deleting `reference/build`), and layers with such ties then differ.
- **Order of walls that are as good.** OrcaSlicer goes through hash tables where Arachne's walls are put in order, so
  that the C++ library decides. The port takes what came first, and `build.sh` makes the reference do so too.
- **Walls without any width.** With some settings a line of Arachne's comes out so narrow that OrcaSlicer stops slicing.
  The port goes on.
- **Order of a layer's cuts.** OrcaSlicer's depends on its threads. The port's is the order of the triangles.
- **Time-lapse pictures.** On printers with a moving bed or several nozzles, OrcaSlicer writes the profile's time-lapse
  G-code in the middle or at the end of a layer. The port writes it at the start, as for other printers, and
  `build.sh` makes the reference do so too.
- **Supports with next to no gap between them.** Where the support of one part ends as high as that on another, but for
  rounding, OrcaSlicer makes layers until the memory is full. The port makes none, and the reference is changed to
  do so too.
- **A raft of one layer below trees.** OrcaSlicer gives it a second one with slim, strong and hybrid trees, and then leaves
  out the model's first layer. The port makes one layer, and `build.sh` changes the reference to do so too.
- **Holes in hollow branches.** OrcaSlicer remembers them by their address, which changes when there are more of them.
  The port remembers their number, and `build.sh` gives the reference enough room that no address changes.
- **Broken 3MF files.** Paint with a letter that means nothing is left out, where OrcaSlicer reads the letter as a zero.
  A setting that cannot be understood is as usual, where OrcaSlicer leaves out all that come after it. Objects that are no
  models, such as supports of other programs, are left out, where OrcaSlicer refuses the file.
- **The brim of an object with several parts.** OrcaSlicer makes one around each group of parts that touch, and works out
  the width of an automatic brim for each. Here an object is one group. The lines are then in another order, and an
  automatic brim can be wider or narrower.
- **What a profile asks for that is not there yet.** Such a setting is changed to the nearest that is
  (`crates/profiles/src/supported.rs`), and `Plan::changes` says so in plain words. OrcaSlicer gets the changed settings
  too when prints are compared.

## Stages

| Stage | OrcaSlicer | State |
|---|---|---|
| Contours from a mesh | `slice_mesh` | Done |
| Regions with holes from contours | `slice_mesh_ex`, Clipper2, part of `ClipperUtils` | Done |
| Top, bottom and bridge surfaces | `PrintObject::detect_surfaces_type` | Done, but for what is listed below |
| Classic walls | `PerimeterGenerator::process_classic`, `Flow`, part of `ShortestPath` | Done, but for what is listed below |
| Arachne walls | `PerimeterGenerator::process_arachne`, `Arachne`, `Geometry/Voronoi`, Boost's Voronoi diagrams | Done, but for what is listed below |
| Solid layers and infill | `PrintObject`, `Fill`, part of `ShortestPath` | Done, but for what is listed below |
| G-code | `GCode`, `GCodeWriter`, `CoolingBuffer`, `SeamPlacer`, the skirt in `Print` | Done, but for what is listed below |
| Profiles | `PresetBundle`, `Preset`, `PrintConfig`, `PlaceholderParser` | Done, but for what is listed below |
| Print time | `GCodeProcessor` | Done, but for what is listed below |
| Supports | `SupportMaterial`, `SupportCommon`, `SupportParameters`, `TriangleSelector`, `TreeSupport3D`, `TreeModelVolumes`, `TreeSupportCommon`, `TreeSupport`, part of `MutablePolygon` and of Anti-Grain Geometry; for the lines `Fill/FillConcentric` and parts of `FillBase` and `FillRectilinear` | Normal supports, grid and snug, trees that are organic, slim, strong or hybrid, and rafts below any of them or alone, from the model down to the bed, with dense layers next to the model, also where supports were painted, blocked or asked for with a shape, the lines of them all and their G-code, but for what is listed below |
| 3MF files | `bbs_3mf`, parts of `Model`, `TriangleMesh` and `PartPlate` | Models, parts, copies, plates, painted supports and seams, brim ears and settings are read. Nothing is written. Plates of projects from before version 1.5.9 of Bambu Studio were a little further apart, which is not accounted for |
| Multi-material | | |

Left out of the surfaces so far:

- **Tops and bottoms where one part of an object meets another** (`interface_shells`, off unless asked for).
- **Counterbore holes** that are bridged or filled, which needs walls first.
- **Cutting the areas to fill** to the new surfaces, which also needs walls.
- **The order of a layer's islands**, by distance. The surfaces come in the order of the regions they are found in.

Left out of the walls so far:

- **Lines that fill the gaps between classic walls.** Arachne's leave none. The gaps are found, and given as regions. To
  fill them with lines of the right width takes their middle line (`medial_axis`), for which the Voronoi diagram is
  there now. Infill is not cut back around such lines either.
- **Thin classic walls** (`detect_thin_wall`, off unless asked for), which need the same.
- **Extra walls on overhangs** (`extra_perimeters_on_overhangs`, off unless asked for).
- **Fuzzy skin, bridged counterbore holes and several materials.**

Left out of solid layers and infill so far:

- **Most patterns.** Nine are there: rectilinear, aligned rectilinear, monotonic, monotonic line, grid, triangles,
  tri-hexagon, cubic and cross hatch, which is OrcaSlicer's usual one. Gyroid, honeycomb, lightning, adaptive cubic and
  the rest are not.
- **Lines in gaps**, for the same reason as in walls. Narrow solid areas are filled as wide ones are, which is what
  OrcaSlicer does with `detect_narrow_internal_solid_infill` off.
- **Settings that are off unless asked for:** infill combined over several layers, several lines side by side, templates
  that turn the infill from layer to layer, a bridge angle of one's own, an extra bridge layer, and the other ways to
  keep vertical shells thick (`ensure_vertical_shell_thickness`).
- **Several materials.**

And where it differs:

- **What patterns line up with.** Here the origin. In OrcaSlicer the middle of the object, so put the model there to get
  the same.
- **Ties between bridge directions** are settled by the order of a hash table in OrcaSlicer, and by the order of the
  directions here.
- **Very many separate pieces** in one top or bottom, over 2,000, are printed in the first order that is found, without
  looking for a shorter one.

Left out of the G-code so far:

- **Warnings about shapes for seams** that change nothing, or not all that they should.
- **Ironing**, and several materials, with their tool changes and wipe towers.
- **Several objects one after the other** (`print_sequence`), or in the order of their list (`print_order`). They are
  printed layer by layer, in the order that OrcaSlicer usually takes.
- **Travel around walls** (`reduce_crossing_wall`) and **slower overhangs** (`enable_overhang_speed`).
- **Vase mode** from start to end, arcs, scarf seams, input shaping, and pressure advance that adapts to the speed.
- **Firmware other than Marlin, Klipper, RepRapFirmware and Repetier.**
- **Time and filament estimates** in the file itself, thumbnails, and the list of settings at the end of the file.

Left out of the supports so far:

- **Dense layers drawn as loops** (`support_interface_loop_pattern`), **ironed** or from another filament, and supports
  filled with a **honeycomb**.
- **Slim, strong and hybrid trees filled with lightning.** They are filled with straight lines instead.
- **Painting by angle, by height or by filling.** The app has a round brush.
- **Printers with a belt**, and beds that are tilted to make up for a crooked printer.

Left out of the profiles so far:

- **Bambu Lab's printers.** They take a file of their own kind, with G-code that OrcaSlicer writes only for them.
- **Profiles of your own.** Only those that come with OrcaSlicer are read, and those in a project file.
- **More than one filament.** A printer with several gets a print with the first.
- **Printers with a belt**, which print at an angle. They are refused. Printers with heads that move by themselves
  (`is_imex`) print with the first head only.
- **Print time, weight, cost and length of filament** in a printer's own G-code, which OrcaSlicer fills in once all G-code
  is there. They are zero. As in OrcaSlicer, calculating with them is an error.
- **The new settings of 2.5** for infill that is denser in places (`adaptive_infill_mode`) or has rounded corners
  (`sparse_infill_smooth_factor`), the order and direction of solid layers (`top_surface_fill_order`,
  `top_layer_direction`, `center_of_surface_pattern`, `separated_infills`, `infill_complete_top`), walls without support
  that are printed last (`unsupported_wall_last`), wiping inwards (`wipe_inward`), space above the bed that is kept free
  (`bed_exclude_volumes`), and plugins. They are off unless asked for.
- **A few profiles that ask for something OrcaSlicer does not know either**, or have layers higher than the nozzle is
  wide. They are refused, with the reason.

`check_place` is new: OrcaSlicer's own check is in its interface. It refuses a print that does not fit on the bed, with
its skirt, or is on a part that the printer needs for itself.

Left out of the print time so far:

- **More than one filament**, and so the time to change them.
- **Commands that only Bambu Lab's printers know**, and `M1020`.
- **Pauses, color changes and G-code of your own** at a chosen height.
- **Marlin's silent mode**, which has limits of its own.
- **The layers of G-code without `;LAYER_CHANGE`**, and seams of walls that rise as they go round.

And where it differs:

- **Time of the move after a seam.** OrcaSlicer gives it to the mark of the seam, so that the move itself seems to take
  none. Here the move keeps it. The total is the same.
- **Height of the moves in the start G-code.** OrcaSlicer draws them all at the height of the first layer. Here they are
  where the printer makes them, and marked as preparation. A wall that begins right there has its seam halfway between
  the two heights in OrcaSlicer, or none.
- **Real speeds.** OrcaSlicer splits a move where its speed changes. Here it stays whole, and `Course` tells how it
  speeds up and slows down.
- **Arcs of over 100,000 moves, and numbers over 10^9**, are more than any printer makes. Such an arc is an error, and
  such a number is not read.

Some of OrcaSlicer's quirks show in its G-code, and are kept: the height is said twice after some layer changes, and the
last island of a layer is the one closest to the corner of the bed, since the place of the wipe tower is taken in the wrong
unit.

The last digits of a layer's height depend on how high the model is, since OrcaSlicer works each height out from the place
in the model. They rarely show, as a last digit in a spiral lift. `LayerHeights` adds the layers up in the same way.

The curve through the seams adds up many small numbers, and the last digit depends on how many the processor takes at
once. The port adds them one after another; the reference is built to do so for that one curve (`reference/spline.cpp`).

Seams that hide look at 30,000 places all over the model, and at models of more than 16,000 triangles with fewer of them.
OrcaSlicer picks both by chance, but always the same. Which triangles it takes out depends on how the C++ library
shuffles, which differs between systems. The port does it as OrcaSlicer on a Mac. A seam that is nearest can go elsewhere
when the last digit changes, since two places are often nearly as good.

## Ported tests

| OrcaSlicer | Here | Left out so far |
|---|---|---|
| `fff_print/test_trianglemesh.cpp`, slice behavior | `crates/slicing/tests/slice_mesh.rs` | |
| `libslic3r/test_clipper_utils.cpp` | `crates/clipper/tests/clipper.rs` | Ordering a tree's contours by distance, `diff_expanded` and `top_level_expolygons` |
| `libslic3r/test_arachne_walls.cpp` | `crates/toolpaths/src/arachne/mod.rs`, `beads.rs` | Those of fuzzy skin |
| `libslic3r/test_kdtree.cpp` | `crates/geometry/src/tree.rs` | Visiting points without collecting them |
| `libslic3r/test_clipper_offset.cpp` | `crates/clipper/tests/clipper.rs` | A different offset for each side (`variable_offset`) |
| `libslic3r/test_stl.cpp`, `test_obj.cpp` | `crates/mesh/tests/read.rs` | What textures look like, which is not read |
| `fff_print/test_flow.cpp` | `crates/toolpaths/tests/flow.rs` | |
| `fff_print/test_perimeters.cpp` | `crates/toolpaths/tests/tubes.rs`, `grown_tops.rs`, `crates/profiles/tests/plan.rs` | Those of fuzzy skin, and walls that nothing holds going last |
| `fff_print/test_printobject.cpp` | `crates/toolpaths/tests/infill.rs` | All but those of solid layers and bridges |
| `fff_print/test_fill.cpp` | `crates/toolpaths/src/infill/tests.rs` | Those that read G-code, and those of patterns that are not here |
| `fff_print/test_gcodewriter.cpp` | `crates/gcode/src/tests.rs`, `crates/profiles/tests/plan.rs` | Arcs, belt printers, turned axes, and more than one nozzle |
| `fff_print/test_seam_placer.cpp`, both `test_precise_seam.cpp` | `crates/gcode/src/seams.rs`, `seam_paint.rs`, `seam_shapes.rs`, `surface.rs` | Those of warnings |
| `libslic3r/test_seam_contour.cpp` | `crates/gcode/src/contours.rs` | Those that only differ in the shapes |
| `libslic3r/test_shortest_path.cpp`, `test_ordering_strategies.cpp` | `crates/toolpaths/src/travel.rs` | The snake order, which is not here |
| `fff_print/test_printgcode.cpp` of 2.4.2, `test_gcode.cpp`, `test_skirt_brim.cpp`, `test_cooling.cpp`, `test_wipe.cpp` | `crates/gcode/tests/gcode.rs`, `crates/gcode/src/brim.rs` | Those of brims on belts, a skirt for each object, estimates, arcs, wiping inwards, overhang fans and the list of settings |
| `fff_print/test_support_material.cpp` | `crates/supports/tests/supports`, `crates/gcode/tests/supports.rs` | Those of ironing, and the warning that supports are needed |
| `fff_print/test_tree_support.cpp` | `crates/supports/tests/supports/rafts.rs`, `trees.rs`, `branches.rs` | |
| `fff_print/test_print.cpp`, the one on blocked supports above a raft | `crates/supports/src/trees/volumes.rs` | The rest of that file |
| `libslic3r/test_triangle_selector.cpp` | `crates/mesh/tests/paint.rs` | |
| `libslic3r/test_3mf.cpp` | `crates/project/tests/threemf.rs` | Those that write files, and those of textures, CAD recipes and assemblies |
| `libslic3r/test_placeholder_parser.cpp` | `crates/profiles/src/placeholders.rs` | Checking names in branches that are not taken, which only OrcaSlicer's own tools do |
| `fff_print/test_gcode_timing.cpp` | `crates/simulation/tests/simulate.rs`, `planning.rs` | Those of a second filament, several nozzles and Bambu Lab's arcs |
| `fff_print/test_gcodeprocessor.cpp` of 2.5.5 | `crates/simulation/tests/planning.rs` | All but those of Klipper's saved states and of temperatures |
| `libslic3r/test_config.cpp` | | All: they are about the C++ interface to the settings, and files that are not read here |

OrcaSlicer tests its surfaces, walls and solid layers only together, so most of `crates/slicing/tests/surfaces.rs`,
`crates/toolpaths/tests/walls.rs`, `crates/toolpaths/tests/infill.rs` and `crates/profiles/tests/plan.rs` is new.
