# Bugs found in OrcaSlicer

Found while porting. All are in OrcaSlicer 2.5.5, and were looked up in its source once more on 1 January 2027. None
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
| [11](#11-the-wipe-tower-is-looked-for-in-the-corner) | The wipe tower is looked for in the corner | Seen | Kept |
| [12](#12-the-height-is-written-twice) | The height is written twice | Seen | Kept |
| [14](#14-a-mark-for-the-fan-stays-in-the-file) | A mark for the fan stays in the file | Seen | Kept |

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

- **When:** only with `overhang_reverse`.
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

## Adding one

Add a row to the table and a section: the file and the function, what goes wrong and when, the fix, and what CrabSlicer
does. Look it up in OrcaSlicer's source first, and make sure that it is not one of the changes in `reference/`. When one is
reported, link the issue. When a new version has fixed one, say which.
