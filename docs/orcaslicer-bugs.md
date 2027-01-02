# Bugs found in OrcaSlicer

Found while porting. All are in OrcaSlicer 2.5.5, and were looked up in its source once more on 1 and 2 January 2027. None
of them has been reported to OrcaSlicer by us yet.

- **Seen** means that it happened when slicing. **Read** means that the code shows it, but nobody has looked at what it
  does to a print.
- **Fixed here** means that CrabSlicer does it right. **Kept** means that CrabSlicer does the same, so that its result
  stays the same as OrcaSlicer's.

What only depends on the computer, such as the order of equal things, is no bug and is in
[porting.md](porting.md#where-the-port-differs-on-purpose).

| | Bug | Found by | Here |
|---|---|---|---|
| [1](#1-supports-fill-the-memory) | Supports fill the memory | Seen | Fixed here |
| [2](#2-a-wall-without-width-stops-the-slicing) | A wall without width stops the slicing | Seen | Fixed here |
| [3](#3-holes-in-models-of-several-metres) | Holes in models of several metres | Read | Fixed here |
| [4](#4-the-wrong-outlines-are-removed) | The wrong outlines are removed | Read | Kept |
| [5](#5-short-ends-of-walls-are-never-left-out) | Short ends of walls are never left out | Read | Kept |
| [6](#6-the-shorter-way-is-taken-in-supports) | The shorter way is taken in supports | Read | Kept |
| [7](#7-a-support-line-ends-in-the-wrong-place) | A support line ends in the wrong place | Read | Kept |
| [8](#8-lengths-compared-with-squared-lengths) | Lengths compared with squared lengths | Read | Kept |
| [9](#9-one-end-too-few-is-marked-as-used) | One end too few is marked as used | Read | Kept |
| [10](#10-straight-lines-have-no-box) | Straight lines have no box | Read | Kept |
| [13](#13-the-brim-makes-room-for-supports-in-the-air) | The brim makes room for supports in the air | Read | Kept |
| [15](#15-slow-computers-get-other-trees) | Slow computers get other trees | Read | Fixed here |
| [16](#16-trees-miss-one-of-two-overhangs-in-a-layer) | Trees miss one of two overhangs in a layer | Read | Kept |
| [17](#17-a-percentage-becomes-millimetres) | A percentage becomes millimetres | Read | Kept |
| [18](#18-micrometres-become-nanometres) | Micrometres become nanometres | Read | Kept |
| [19](#19-branches-are-pushed-away-by-the-square) | Branches are pushed away by the square | Read | Kept |
| [20](#20-areas-are-simplified-and-thrown-away) | Areas are simplified and thrown away | Read | Kept |
| [21](#21-a-raft-turns-the-lines-that-bridges-hold-on-to) | A raft turns the lines that bridges hold on to | Read | Kept |
| [22](#22-a-raft-of-one-layer-gets-a-second-one) | A raft of one layer gets a second one | Read | Fixed here |
| [23](#23-a-rafts-expansion-is-ignored-below-slim-trees) | A raft's expansion is ignored below slim trees | Read | Kept |
| [24](#24-the-width-of-a-line-is-a-million-times-too-small) | The width of a line is a million times too small | Read | Kept |
| [25](#25-holes-in-branches-stay-where-they-are) | Holes in branches stay where they are | Read | Kept |
| [26](#26-holes-in-branches-are-remembered-by-their-address) | Holes in branches are remembered by their address | Read | Fixed here |
| [27](#27-branches-high-up-are-printed-as-if-on-the-bed) | Branches high up are printed as if on the bed | Read | Kept |
| [28](#28-a-percentage-becomes-millimetres-in-slim-trees-too) | A percentage becomes millimetres in slim trees too | Read | Kept |
| [30](#30-a-blocked-sharp-tail-has-the-height-of-another) | A blocked sharp tail has the height of another | Read | Kept |
| [31](#31-contacts-at-painted-walls-get-no-radius) | Contacts at painted walls get no radius | Read | Kept |
| [32](#32-a-number-of-corners-becomes-an-allowed-error) | A number of corners becomes an allowed error | Read | Kept |
| [33](#33-objects-of-two-files-share-a-mesh) | Objects of two files share a mesh | Seen | Fixed here |
| [34](#34-parts-in-inches-are-put-together-in-millimetres) | Parts in inches are put together in millimetres | Seen | Fixed here |
| [35](#35-the-ears-of-copies-are-turned-like-the-first) | The ears of copies are turned like the first | Read | Fixed here |
| [36](#36-ears-in-holes-depend-on-the-width-of-the-brim) | Ears in holes depend on the width of the brim | Read | Kept |
| [37](#37-a-brim-is-printed-with-the-settings-of-another-object) | A brim is printed with the settings of another object | Seen | Kept |
| [38](#38-a-brim-of-one-object-gives-those-on-a-raft-one-too) | A brim of one object gives those on a raft one too | Seen | Kept |
| [39](#39-supports-do-not-know-the-flow-of-their-object) | Supports do not know the flow of their object | Seen | Kept |
| [40](#40-tops-and-bottoms-inside-a-modifier-lose-their-flow) | Tops and bottoms inside a modifier lose their flow | Read | Kept |
| [41](#41-walls-inside-a-modifier-lose-some-settings) | Walls inside a modifier lose some settings | Read | Kept |
| [42](#42-supports-do-not-keep-away-from-every-bridge) | Supports do not keep away from every bridge | Read | Kept |
| [43](#43-branches-at-painted-walls-start-into-mirrored-models) | Branches at painted walls start into mirrored models | Read | Fixed here |
| [44](#44-copies-are-as-high-as-the-first-one) | Copies are as high as the first one | Read | Fixed here |
| [45](#45-a-raft-of-one-layer-costs-the-models-first-layer) | A raft of one layer costs the model's first layer | Seen | Fixed here |
| [11](#11-the-wipe-tower-is-looked-for-in-the-corner) | The wipe tower is looked for in the corner | Seen | Kept |
| [12](#12-the-height-is-written-twice) | The height is written twice | Seen | Kept |
| [14](#14-a-mark-for-the-fan-stays-in-the-file) | A mark for the fan stays in the file | Seen | Kept |
| [29](#29-steps-of-slim-trees-without-effect) | Steps of slim trees without effect | Read | Kept |
| [46](#46-the-first-triangle-is-forgotten-when-a-model-is-thinned-out) | The first triangle is forgotten when a model is thinned out | Read | Kept |

Files are below `src/libslic3r`.

## Slicing fails

### 1. Supports fill the memory

`Support/SupportMaterial.cpp`, `raft_and_intermediate_support_layers()`

Where the support of one part ends as high as the support of another part begins, but for rounding, the gap between them
is more than zero and less than `EPSILON`. Then `n_layers_extra = size_t(ceil((dist - EPSILON) / ...))` is 0. Only an
`assert` checks that, which a release does not have. `-- n_layers_extra == 0` further down wraps around to the largest
number there is, and layers are added until the memory is full.

- **When:** seen with a random model of boxes with no gap between support and model below it, and a gap of 5.6e-17 mm.
- **Fix:** `if (n_layers_extra == 0) continue;`, as the same function does a few lines on. The layer above then keeps a
  height of 0, and has to be left out too: a line of that height throws `FlowErrorNegativeFlow`.
- **Here:** both are done, in `crates/supports/src/areas.rs` and `lines.rs`. The reference is changed in the same way.

### 2. A wall without width stops the slicing

`VariableWidth.cpp` and `Flow.cpp`, `Flow::rounded_rectangle_extrusion_spacing()`

With some settings, Arachne makes a line so narrow that the spacing of its flow is not above zero. That throws
`FlowErrorNegativeSpacing`, and the whole print fails.

- **Fix:** leave the line out.
- **Here:** the slicing goes on.

### 3. Holes in models of several metres

`Polygon.cpp`, `point_in_polygon()`

It multiplies differences of coordinates as `int64_t`. Beyond about two metres, the products no longer fit. A point may
then seem to be on the other side of an outline, so that a hole ends up in the wrong part.

- **Fix:** multiply as `double` or in 128 bits.
- **Here:** done with numbers that are large enough.

## The code does something else than it means to

### 4. The wrong outlines are removed

`Arachne/WallToolPaths.cpp`, `removeSmallAreas()`, without `remove_holes`

Small holes inside outlines that are removed should go too. They are collected as copies in `small_holes`, and
`*hole_it = std::move(*new_end)` writes to the copy. So the hole stays, and whatever comes last in the list is cut off
in its place.

- **Fix:** keep the places of the holes in the list, and not copies of them.

### 5. Short ends of walls are never left out

`Arachne/SkeletalTrapezoidation.cpp`, `filterCentral()`

The condition is `edge.to->isLocalMaximum() && !edge.to->isLocalMaximum()`, which is never true, so the function does
nothing.

- **Fix:** not known. One of the two was probably meant to be `edge.from`, or another function.

### 6. The shorter way is taken in supports

`Fill/FillBase.cpp`, `base_support_extend_infill_lines()`

A line that can go on along the outline to both sides should take the longer one:

```cpp
dist_y_prev < dist_y_next ? extend_prev_idx : extend_next_idx = -1;
```

C++ reads that as `a ? b : (c = -1)`. So where the next one is longer, nothing is changed, and the previous one is taken
in both cases.

- **Fix:** `(dist_y_prev < dist_y_next ? extend_prev_idx : extend_next_idx) = -1;`

### 7. A support line ends in the wrong place

`Fill/FillBase.cpp`, `emit_loops_in_band()`

Where the traced part of the outline ends between its last point and its first, `iend` is set to 0, and `t1` becomes 0
rather than the length of the outline. `t2` is that length then, and not the place of the point before. The end comes out
close to the last point of the outline when it should be close to the first, and the other way around.

- **Fix:** keep the places of the two points from before `iend` is set to 0.

### 8. Lengths compared with squared lengths

`Fill/FillBase.cpp`

- `line_rounded_thick_segment_collision()` gives `offset` to a function that takes the radius squared, when a line of
  infill is hardly longer than a point. The line above has `offset2` in the same place. The circle is then far too
  small, and the outline beside such a line does not count as covered.
- `emit_loops_in_band()` compares a `squaredNorm()` with `SCALED_EPSILON`. Two lines are joined when they are 10 units
  apart, and not 100.

### 9. One end too few is marked as used

`Fill/FillBase.cpp`, `take()`

When infill lines are joined along the outline, all ends between the two are marked as used. The loop ends when the
_next_ one is the last, so the one right before it is not marked.

- **Fix:** `cp != cp_end` as the condition.

### 10. Straight lines have no box

`BoundingBox.hpp`, `construct()`

A box around a line that is exactly upright or level has no width or no height, and so it is not `defined`. When boxes
are merged, such a one is left out. `PerimeterGenerator.cpp` takes a box like that to cut the layer below, before it
looks for steep overhangs. So part of the layer below may be missing there.

`Support/TreeSupport.cpp`, `fill_expolygon_generate_paths()`, merges the boxes of lines too, to find where a hollow branch
still needs a wall. Where one of its lines is upright, a wall is drawn that is not needed.

- **When:** with `overhang_reverse`, and with slim, strong and hybrid trees.
- **Fix:** ask for the box with its border (`IncludeBoundary`).

### 13. The brim makes room for supports in the air

`Brim.cpp`, where `no_brim_area_support` is filled, and `Print.cpp`, `first_layer_islands()`

Both take `support_layers().front()` for the supports on the bed, without looking at how high it is.

- **When:** all supports of an object stand on the object itself. The lowest of them is then somewhere up in the air, but
  the brim is still cut out below it, and the skirt goes around it.
- **Fix:** only take that layer if its bottom is on the bed.

### 15. Slow computers get other trees

`Support/TreeSupport.cpp`, `detect_overhangs()`

When looking for overhangs takes more than 30 seconds, sharp tails are no longer looked for and small overhangs are no
longer left out. So the same model gets other supports on a slow or busy computer. A layer with more than 100 overhangs
does the same. Both turn it off for all layers from then on, which are worked on in parallel, so that it depends on
chance for which ones.

- **Fix:** no limit on the time, and the one on overhangs for each layer alone, or for all of them before the start.
- **Here:** there is no limit on the time. The one on overhangs works as in OrcaSlicer with one thread: from that layer
  up.

### 16. Trees miss one of two overhangs in a layer

`Support/TreeSupport.cpp`, `OverhangCluster::push_back()`

Overhangs that are above each other are put in a group, in a `std::map` with one overhang for each layer. When two of a
layer belong to the same group, `emplace()` does nothing for the second one. Supports are made for what is in the map, so
the second one gets none.

- **When:** something that hangs over divides in two on its way up.
- **Fix:** a `std::multimap`, or a list of overhangs for each layer.

### 17. A percentage becomes millimetres

`Support/TreeSupportCommon.hpp`, `TreeSupportMeshGroupSettings`

`min_feature_size` is a percentage of the nozzle's diameter, but goes into `scaled<coord_t>()` as it is. So the usual 25 %
becomes 25 mm, and not 0.1 mm. It is added to how far branches may move at once without a look at what is in between.

- **Fix:** `config.min_feature_size.get_abs_value(nozzle_diameter)`.

### 18. Micrometres become nanometres

`Support/TreeSupport3D.cpp`

The code is from Cura, whose unit is a micrometre. Here it is a nanometre, and some numbers stayed as they were:

- `extra_speed = 5` is meant to be 5 micrometres against rounding, as its comment says.
- `max_merge_every_x_layers` is meant to let branches grow together every few layers. `5000 / maximum_move_distance` is
  always 0, so it is tried in every layer, which takes longer.
- `xy_distance + smaller_collision_radius - 3` is meant to stay 3 micrometres away.
- **Fix:** `scaled<coord_t>(0.005)` and so on.

### 19. Branches are pushed away by the square

`Support/TreeSupport3D.cpp`, `organic_smooth_branches_avoid_collisions()`

Where a branch runs into the model, `nudge_vector` is made as long as `nudge_dist`, and then `nudge_vector * nudge_dist` is
added to its place. Distances are 0.5 mm at most, so a branch moves by 0.25 mm at most, and by 0.01 mm when it should
move by 0.1 mm.

- **Fix:** add `nudge_vector` alone.

### 20. Areas are simplified and thrown away

`Support/TreeSupport3D.cpp`, `increase_single_area()`

`polygons_simplify(increased, ...)` returns the simpler areas, but nobody takes them. The comment above it says that this
"is VERY important for performance".

- **Fix:** `increased = polygons_simplify(...)`.

### 21. A raft turns the lines that bridges hold on to

`Fill/Fill.cpp`, `Layer::generate_sparse_infill_polylines_for_anchoring()`

To find the direction of a bridge over sparse infill, the lines of that infill are made once before they are printed.
This function counts layers from the first one of the model (`this->id() - ...get_layer(0)->id()`), but
`Layer::make_fills()`, which makes the lines that are printed, counts from the first layer of the raft (`this->id()`).
Patterns that turn in every other layer are then turned the wrong way.

- **When:** the raft has an odd number of layers.
- **Fix:** count in the same way in both.

### 22. A raft of one layer gets a second one

`Support/TreeSupport.cpp`, `create_tree_support_layers()`

With slim, strong and hybrid trees, the first layer of the raft is always added, and then all its dense layers. A raft of
one layer has no base layers but one dense one, so that two are made. The second one ends above the bottom of the model.

- **When:** these trees, or only their settings, with `raft_layers = 1`.
- **Fix:** start with the dense layers at 1 if there are no base layers.
- **Here:** it has one layer, and `build.sh` changes the reference too (`a_raft_of_one_layer_has_no_second_one`).

### 23. A raft's expansion is ignored below slim trees

`Support/TreeSupport.cpp`, `generate_toolpaths()`

`raft_expansion` is never read. All layers of the raft get wider by `raft_first_layer_expansion`, and the first one by
twice that.

- **Fix:** widen all layers by `raft_expansion`, and the first one by `raft_first_layer_expansion` more.

### 24. The width of a line is a million times too small

`Support/TreeSupport.cpp`, `generate_toolpaths()`

What is below branches is not to be printed as a dense layer of the raft, and that area should be wider by one line:
`offset_ex(first_non_raft_base, support_extrusion_width)`. The width is in millimetres, but the function takes
millionths of them.

- **Fix:** `scale_(support_extrusion_width)`.

### 25. Holes in branches stay where they are

`Support/TreeSupport.cpp`, `intersects_contour()` in `draw_circles()`

The walls around a hole in a hollow branch would hang in the air where the layer below has none. So the hole is added
there, "slightly moved to the contour". How far away that is, is only looked for if it crosses the hole. Otherwise the
function ends before that, both places are at the origin, and the hole does not move.

It is also meant to ask whether the lower area is a base, but asks that of the upper one once more, so that dense layers
get holes too.

- **Fix:** look for the closest points first, and ask `area_group_lower.type`.

### 26. Holes in branches are remembered by their address

`Support/TreeSupport.cpp`, `holePropagationInfos` in `draw_circles()`

The key is the address of a hole in `base_area_lower.holes`. When a further hole is added to that list, it may move in
memory. Then what was known of the earlier ones is lost, or belongs to another hole.

- **Fix:** use the number of the layer, the area and the hole.

### 27. Branches high up are printed as if on the bed

`Support/TreeSupport.cpp`, `generate_toolpaths()` and `draw_circles()`

The lowest layer that has branches is filled as a first layer: `layer_id == 0`. Layers without any are left out before
that, so this may be high up, where the branches stand on the model.

- **When:** no branch reaches the bed.
- **Fix:** ask whether the layer is on the bed.

### 28. A percentage becomes millimetres in slim trees too

`Support/TreeSupport.cpp`, `draw_circles()`

A branch that moves by more than half a line from one layer to the next gets a second wall. That is
`support_line_width / 2`, also if the width is a percentage of the nozzle: with 105 %, it is 52.5 mm, and no branch gets
one.

- **Fix:** `get_abs_value()`, as a few lines above.

### 30. A blocked sharp tail has the height of another

`Support/SupportMaterial.cpp`, `detect_overhangs()` and `PrintObjectSupportMaterial::top_contact_layers()`'s search for
tails

Each layer has a list of sharp tails and a list of their heights, and the two belong together by number. Where supports
are blocked, `layer.sharp_tails = diff_ex(layer.sharp_tails, blocker)` makes a new list of tails, but the heights stay. A
tail that is blocked entirely gives its height to the next one, and one that is cut in two moves the rest the other way.
With fewer tails than heights, the loop over the heights also reads past the end of the tails.

- **Fix:** cut each tail on its own, and add or leave out its height with it.
- **CrabSlicer** gives the heights to the same tails as OrcaSlicer does, but stops at the end of the shorter list.

### 31. Contacts at painted walls get no radius

`Support/TreeSupport.cpp`, `generate_contact_points()`

Where a wall is painted, slim, strong and hybrid trees get a contact with
`insert_point(vertical_enforcer_point, ExPolygon(), false)`. The third parameter is `radius`, and `force_add` comes after
it. So `false` becomes a radius of 0, which elsewhere means that it has not been worked out yet.

- **Fix:** pass `radius`, as the other calls do.

### 32. A number of corners becomes an allowed error

`Support/TreeSupport3D.cpp`, two calls of `make_circle()`

`SUPPORT_TREE_CIRCLE_RESOLUTION` is 25, "the number of vertices in each circle". But `make_circle(radius, error)` takes how
far the circle may be off, so it becomes 25 nanometres. A circle with a radius of 1 mm gets 445 corners instead of 25. A
third place, for the tips, calls `make_circle_num_segments()` and is right.

- **Fix:** `make_circle_num_segments(...)` in all three.

### 35. The ears of copies are turned like the first

`Brim.cpp`, `make_brim_ears()`

Copies of an object that are turned or scaled differently are sliced each on their own. But the painted ears of all are
put where `model_object()->instances[0]` has them, with the rotation and the scale of the first copy.

- **When:** an object with painted brim ears has copies that are turned or scaled differently. The ears of the others are
  then beside where they were painted, or are left out as they touch nothing.
- **Fix:** take the transformation of the copies that are sliced, `object->trafo()`, which has no place on the bed yet.
- **Here:** the ears of each copy go with it (`brim_ears_go_with_their_model`).

### 36. Ears in holes depend on the width of the brim

`Brim.cpp`, `outer_inner_brim_area()`

Painted ears have a width of their own, and outside a model only that counts. In a hole, all that is further from its edge
than `brim_width` is taken away from the ear, as it is from an ordinary brim.

- **When:** an ear was painted in a hole. With `brim_width` at 0, which a painted brim is allowed to have, there is nothing
  left of it.
- **Fix:** take nothing away when the brim is painted.

### 37. A brim is printed with the settings of another object

`GCode.cpp`, `process_layer()`

Before an object is printed, its settings are applied. But its brim comes before that: `generate_object_brim()` is called a
few lines above `m_config.apply(instance_to_print.print_object.config(), true)`. So `brim_flow_ratio`, `print_flow_ratio`
and the acceleration are those of the object that was printed before, or of the first one in the layer.

- **When:** objects have settings of their own, such as another `brim_flow_ratio`.
- **Fix:** apply the object's settings before its brim.

### 38. A brim of one object gives those on a raft one too

`Print.cpp` and `Brim.cpp`, `outer_inner_brim_area()`

An object on a raft has no brim, says `PrintObject::has_brim()`. But only `Print::has_brim()` asks for that, to find out
whether there is any brim at all. If there is, `outer_inner_brim_area()` goes over all objects, and only looks at their
`brim_type`. One on a raft then gets a brim around the outline of its lowest layer, as far as that reaches beyond the raft.

- **When:** one object has a raft of its own and another one has a brim.
- **Fix:** leave out objects with a raft there.

### 39. Supports do not know the flow of their object

`GCode.cpp`, `process_layer()`

`print_flow_ratio` belongs to the regions of an object. Before its supports are printed, the settings of the object are
applied, but those of its regions are still the usual ones. So its walls and infill get its own flow, and its supports and
raft that of the print. `first_layer_flow_ratio` and `wipe_speed` are the same.

- **When:** one object has another `print_flow_ratio`, and supports.
- **Fix:** apply the settings of its first region before the supports, or move these settings to the object.

### 40. Tops and bottoms inside a modifier lose their flow

`Fill/Fill.cpp`, `SurfaceFillParams` and `group_fills()`

Areas of an object's regions are filled as one when all that matters to their lines is the same. For sparse infill,
`role_flow_ratio` is a part of that, with a comment that a modifier's ratio would be lost otherwise. For the other kinds of
lines it stays at 1. So two tops that only differ in `top_solid_infill_flow_ratio` become one, and are printed with the
ratio of the first region. The same goes for `bottom_solid_infill_flow_ratio`, `internal_solid_infill_flow_ratio`, and
`print_flow_ratio` for all of them, also sparse infill.

- **When:** a modifier or a part has another one of these ratios, and nothing else that changes the lines there.
- **Fix:** set `role_flow_ratio` for all kinds of lines, times `print_flow_ratio`.

### 41. Walls inside a modifier lose some settings

`Layer.cpp`, `is_perimeter_compatible()`

Regions whose walls have the same settings get walls around all of them together, made with the settings of the one with
the densest infill. Which settings have to be the same is a list, and some are not on it: `alternate_extra_wall`,
`precise_outer_wall`, `overhang_reverse_internal_only`, `extra_perimeters_on_overhangs`, `counterbore_hole_bridging`,
`print_flow_ratio`, and the flow ratios of walls.

- **When:** a modifier or a part only differs in one of these. It has no effect then, or one on all of the object if the
  modifier has the denser infill.
- **Fix:** add them to the list.

### 42. Supports do not keep away from every bridge

`Support/SupportMaterial.cpp`, `trim_support_layers_by_object()`

With `thick_bridges`, supports keep away from bridges above them, which hang lower than their layer. How much lower is
worked out for each region of the object. At the first region whose bridges do not reach down to the support, a `break`
leaves the loop over the regions, so that those after it are not looked at.

- **When:** a modifier or a part has wider bridges than the regions before it, and there are supports with a gap.
- **Fix:** `continue` instead of `break`.

### 43. Branches at painted walls start into mirrored models

`TriangleMeshSlicer.cpp`, `slice_mesh_slabs()`

Where an upright wall is painted for supports, each triangle gives a point and its normal, and a branch of a slim, strong
or hybrid tree starts off along that normal. A model that is mirrored is cut from its original mesh with a transform that
mirrors it, which turns its triangles inside out. The function knows that: `mirrored_sign` corrects which of them look up
and which look down. But the normal a few lines below is not corrected, so it points into the model.

- **When:** an upright wall of a mirrored model is painted, and the supports are such trees.
- **Fix:** multiply the normal by `mirrored_sign`.
- **Here:** the triangles of a mirrored model are turned around before, so that they look outwards
  (`mirrored_walls_are_held_from_outside`).

### 44. Copies are as high as the first one

`PrintObject.cpp`, `update_slicing_parameters()`, and `Model.cpp`, `update_min_max_z()`

Copies of an object that are turned, scaled or placed at another height are sliced on their own. But how high each of them
is, and so how many layers it gets, comes from `max_z()` of the whole object, which only looks at the first copy.

- **When:** copies of one object reach up to different heights, such as when one is sunk deeper into the bed. Those that
  are higher than the first one lose their top.
- **Fix:** work out the height with the transform of the copies that are sliced, as `trafo_centered()` has it.
- **Here:** each copy has its own height (`heights_are_those_of_the_file`).

### 45. A raft of one layer costs the model's first layer

`Support/TreeSupport.cpp`, `create_tree_support_layers()`, and `GCode.cpp`, both `collect_layers_to_print()`

The second layer that such a raft gets ([22](#22-a-raft-of-one-layer-gets-a-second-one)) ends above the model's first
layer, but comes before the trees' own layers in `support_layers()`. Pairing them with the model's layers expects them from
the lowest up, and so makes two entries for the height of the model's first layer: one with that layer, and one with the
supports beside it. When all objects are put together, each has only one entry for a height, and the second overwrites the
first. The `assert()` that would notice is not in a release.

The first layer of the model is then not printed at all, and its second one starts in the air. In a print with layers of
0.24 mm and a raft of 0.2 mm, the model's lines start at 0.68 mm instead of 0.44 mm.

- **When:** slim, strong or hybrid trees that reach down to the raft, with `raft_layers = 1`.
- **Fix:** that of 22. Sorting `support_layers()` by `print_z` helps too.
- **Here:** there is no second layer, so that the model keeps its first one.

## Harmless

### 11. The wipe tower is looked for in the corner

`GCode.cpp`, where the islands of a layer are put in order

`wipe_tower_x` and `wipe_tower_y` are in millimetres, but go into a `Point`, which is in millionths of them. So the order
is worked out as if the tower were in the corner of the bed, also when there is no tower.

- **Fix:** `Point::new_scale(...)`.

### 12. The height is written twice

`GCode.cpp`

After some changes of layer, `;HEIGHT:` comes twice with the same number: once with the layer and once with the first
line.

### 14. A mark for the fan stays in the file

`GCode/CoolingBuffer.cpp`, `apply_layer_cooldown()`

`;_SUPP_INTERFACE_FAN_END` is only taken out if the fan was changed at the mark before it. In layers where it was not, such
as the first ones without a fan, the mark stays in the G-code as a comment. The marks for bridges and for ironing are
always taken out.

- **Fix:** ask whether the fan was changed inside that branch, as the one for ironing does.

### 29. Steps of slim trees without effect

`Support/TreeSupport.cpp`

- In `drop_nodes()`, `movement` is worked out from the neighbours and the way out of the model, and then overwritten. For
  strong trees, `movement.dot(...)` is asked while it is still zero.
- In `generate_contact_points()`, the result of `overhang_bounds.inflated(-radius_scaled)` is thrown away.
- There, too, each area of hybrid trees is added twice: by `insert_point()` and right after it.

### 46. The first triangle is forgotten when a model is thinned out

`ShortEdgeCollapse.cpp`, `remove_face()` in `its_short_edge_collpase()`

When a triangle is taken out, those beside it become neighbors of each other. Whether there is one is asked with
`n_a > 0` and `n_b > 0`, but the first triangle has the number 0. It keeps a neighbor that is gone, and when it goes
itself, that one is taken out again in place of the right one.

- **When:** a model has more than 16,000 triangles, and its seams are aligned or nearest. At most a triangle or so of the
  model that is looked at for hidden places is wrong.
- **Fix:** `>= 0`.

## Opening 3MF files

Both were seen with `reference/build/project`, whose reader is OrcaSlicer's without a change.

### 33. Objects of two files share a mesh

`Format/bbs_3mf.cpp`, `_generate_volumes_new()`

A 3MF file may have its objects in several `.model` files, and a number only has to be unique in its own. But
`m_shared_meshes` remembers each mesh by the object's number alone. When two files have an object 1, both get the mesh of
the first. OrcaSlicer's own projects number them all differently, so only files of other programs are affected.

- **Fix:** look it up by the file and the number.
- **Here:** each gets its own (`objects_of_two_files_may_have_the_same_number`).

### 34. Parts in inches are put together in millimetres

`Format/bbs_3mf.cpp`, `_handle_start_component()` and `_handle_start_item()`

`m_unit_factor` turns the corners of a mesh into millimetres, but not how far a part or an object is moved, which is in
the unit of the file too. Two boxes of an inch that are 3 inches apart end up 3 mm apart, one inside the other.

- **Fix:** multiply the last column of the transform by `m_unit_factor`, and by `object_unit_factor` in
  `_handle_object_start_component()`.
- **Here:** they are where the file puts them (`units_become_millimetres`).

## Adding one

Add a row to the table and a section: the file and the function, what goes wrong and when, the fix, and what CrabSlicer
does. Look it up in OrcaSlicer's source first, and make sure that it is not one of the changes in `reference/`. When one is
reported, link the issue. When a new version has fixed one, say which.
