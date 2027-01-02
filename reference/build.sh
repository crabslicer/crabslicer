#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Builds OrcaSlicer's own code into small programs the port is compared with.
# Needs clang, Boost, oneTBB, Eigen 5 and cereal: brew install boost tbb eigen cereal
set -euo pipefail
cd "$(dirname "$0")"

SOURCE=${ORCA_SOURCE:-src}
DEPS=${DEPS_PREFIX:-/opt/homebrew}

sh source.sh
./fits.sh
. ./version.sh
. ./files.sh

mkdir -p build
copy() { # From standard input to a file, if that is not the same already.
    cat > "$1.new"
    cmp -s "$1.new" "$1" || cp "$1.new" "$1"
}
cat > build/libslic3r_version.h <<H
#pragma once
#define SLIC3R_APP_NAME "reference"
#define SLIC3R_APP_KEY "reference"
#define SLIC3R_VERSION "$VERSION"
#define SoftFever_VERSION "$VERSION"
#define SLIC3R_BUILD_ID "reference"
#define GIT_COMMIT_HASH "${COMMIT:0:7}"
#define BBL_INTERNAL_TESTING 0
#define ORCA_CHECK_GCODE_PLACEHOLDERS 0
H

# OrcaSlicer rounds differently on ARM, where the compiler and Eigen do a*b+c in one step, than on x86. The port rounds
# as x86 does, everywhere; -ffp-contract=off and x86_rounding.hpp make an ARM build of the reference do the same.
# -fwrapv is for sums too large for an integer.
FLAGS=(-std=c++17 -O2 -w -DNDEBUG -ffp-contract=off -fwrapv -include x86_rounding.hpp -DBOOST_ALL_DYN_LINK -ffunction-sections -fdata-sections
    -Ibuild -I. -I"$SOURCE/src" -I"$SOURCE/src/libslic3r" -I"$SOURCE/src/libslic3r/Arachne" -I"$SOURCE/src/libslic3r/Geometry" -isystem "$SOURCE/deps_src")

for dep in admesh clipper2/Clipper2Lib/include semver ankerl libigl nlohmann fast_float libnest2d libnest2d/include qhull/src mcut miniz eigen; do
    FLAGS+=(-isystem "$SOURCE/deps_src/$dep")
done

FLAGS+=(-isystem "$DEPS/include" -isystem "$DEPS/include/eigen3")

# Slicing reads no CAD files, so OpenCASCADE is left out: this stands in for Format/STEP.hpp. LocalesUtils.cpp
# counts on another header for <sstream>.
FLAGS+=(-include no_step.hpp -include sstream)

FILES=(slice_mesh.cpp clip.cpp profiles.cpp times.cpp parts.cpp surfaces.cpp walls.cpp infill.cpp gcode_text.cpp spline.cpp supports.cpp support_areas.cpp trees.cpp branches.cpp)

for name in "${PLAIN[@]}"; do
    FILES+=("$SOURCE/src/libslic3r/$name.cpp")
done

# Where two edges, gaps or crossings are equal, OrcaSlicer takes whichever std::sort happens to leave first, which
# depends on the C++ library. A stable sort takes the first in the file, as the port does. UNMODIFIED=1 builds without
# this change.
SORT=std::stable_sort
[ -z "${UNMODIFIED:-}" ] || SORT=std::sort
KEPT='ipRectilinear|ipAlignedRectilinear|ipCrossHatch|ipMonotonic|ipGrid|ipTriangles|ipStars|ipCubic|ipMonotonicLine|ipSupportBase|ipConcentric'
PATTERNS="/case ($KEPT):/!s/return new Fill[A-Za-z0-9:]+\\(\\);/return new FillRectilinear();/"

for name in "${CHANGED[@]}"; do
    mkdir -p "build/$(dirname "$name")"
    file="$SOURCE/src/libslic3r/$name.cpp"
    case "$name" in
    # Only the patterns that the port has. The class of a fill is known, and needs no looking up.
    Fill/Fill) sed "s/dynamic_cast<Fill/static_cast<Fill/g" "$file" ;;
    Fill/FillBase) sed -E -e "$PATTERNS" "$file" ;;
    # G-code is only written, and not read again to tell how long it takes.
    # A printer with a bed that moves or with two nozzles would take its picture of a layer twice: the second time in
    # the middle of the layer, which is meant for Bambu Lab's printers only.
    # Nobody is there to be warned of empty layers.
    GCode) sed -e 's/const_cast<Print\*>(object.print())->active_step_add_warning(/(void) std::make_tuple(/' -e 's/^ *m_processor.process_buffer(std::string(gcode));$//' \
        -e 's/\(timelapse_gcode_for_traditional = \)((is_i3.*/\1is_BBL_Printer();/' "$file" ;;
    # The curve through the seams, from spline.cpp.
    GCode/SeamPlacer) sed -e 's/Geometry::fit_cubic_bspline(/curve_in_order(/' -e '/^namespace Slic3r {/{
r seam_curve.inc
}' "$file" ;;
    # A print that is not made by its constructor has no virtual functions.
    Brim) sed 's/print\.print_object_ids()/print.Print::print_object_ids()/' "$file" ;;
    # Between supports with a gap of nothing but rounding, it would make layers until the memory is full.
    Support/SupportMaterial) sed 's/^\( *\)assert(n_layers_extra > 0);$/\1if (n_layers_extra == 0) continue;/' "$file" ;;
    # Looking for overhangs leaves out a part of it after half a minute. Where it goes through a hash table, this takes
    # what came first. What it remembers of a hole by its address is for another hole, or lost, once the holes around it
    # have moved in memory, so this gives them room.
    # A raft of one layer would get a second one, and the model would then lose its first layer.
    Support/TreeSupport) sed -e 's/if (duration > 30 ||/if (/' -e 's/^namespace Slic3r/#include "in_order.hpp"\n&/' \
        -e '/interface_raft_layers; i++)/s/i = 0;/i = m_slicing_params.base_raft_layers == 0;/' \
        -e 's/std::unordered_map<Point, SupportNode\*, PointHash>/InOrderMap<Point, SupportNode*>/g' \
        -e 's/^\( *\)std::map<const Polygon\*, .* holePropagationInfos;$/&\
            for (SupportLayer *layer : m_object->support_layers())\
                for (auto \&group : layer->area_groups)\
                    group.area->holes.reserve(group.area->holes.size() + 256);/' "$file" ;;
    *) cat "$file" ;;
    esac | sed -e "s/std::sort(/$SORT(/g" -e 's|#include "\.\./|#include "|' \
        -e 's|#include "RegionExpansion|#include "Algorithm/RegionExpansion|' \
        -e 's|#include "Fill\([^/"]*\)"|#include "Fill/Fill\1"|' \
        -e 's|#include "SeamPlacer|#include "GCode/SeamPlacer|' \
        -e 's|#include "SeamContour|#include "GCode/SeamContour|' -e 's|#include "PreciseSeam|#include "GCode/PreciseSeam|' \
        -e 's|#include "Support\([^/"]*\)"|#include "Support/Support\1"|' -e 's|#include "BeltFloor|#include "Support/BeltFloor|' \
        -e 's|#include "\(libslic3r/Support/\)\{0,1\}Tree|#include "Support/Tree|' \
        -e 's|#include "CoolingBuffer|#include "GCode/CoolingBuffer|' | copy "build/$name.cpp"
    FILES+=("build/$name.cpp")
done

grep -q 'curve_in_order(observations' build/GCode/SeamPlacer.cpp
grep -q 'if ( overhangs_all_layers' build/Support/TreeSupport.cpp
[ "$(grep -c 'InOrderMap<Point' build/Support/TreeSupport.cpp)" = 2 ]
grep -q 'holes.reserve(' build/Support/TreeSupport.cpp
grep -q 'i = m_slicing_params.base_raft_layers == 0;' build/Support/TreeSupport.cpp

# Organic supports, for trees.cpp. Their headers too: one prints to where the results go.
for name in TreeSupport3D.cpp TreeSupport.hpp TreeSupport3D.hpp TreeModelVolumes.hpp TreeSupportCommon.hpp; do
    sed -e "s/std::sort(/$SORT(/g" -e 's|#include "\.\./|#include "|' -e 's/^ *printf("Error: .*critical.*;$//' \
        -e 's|#include "\(libslic3r/Support/\)\{0,1\}Tree|#include "Support/Tree|' \
        -e 's|#include "Support\([^/"]*\)"|#include "Support/Support\1"|' -e 's|#include "BeltFloor|#include "Support/BeltFloor|' \
        "$SOURCE/src/libslic3r/Support/$name" | copy "build/Support/$name"
done

# Clipper2, with the same change.
mkdir -p build/clipper2

for name in clipper.engine clipper.offset clipper.rectclip clipper.triangulation clipper2_z; do
    sed "s/std::sort(/$SORT(/g" "$SOURCE/deps_src/clipper2/Clipper2Lib/src/$name.cpp" | copy "build/clipper2/$name.cpp"
    FILES+=("build/clipper2/$name.cpp")
done

# Of two bridge directions that are as good, OrcaSlicer takes the one that its hash table happens to give first. This
# takes the first in the outline, as the port does.
sed -e 's/std::unordered_map<double, Vec2d> directions{};/InOrder directions{};/' -e 's/^namespace Slic3r {/&\
struct InOrder : std::vector<std::pair<double, Vec2d>> {\
    void emplace(double key, const Vec2d \&value) {\
        for (const auto \&known : *this)\
            if (known.first == key) return;\
        emplace_back(key, value);\
    }\
};/' "$SOURCE/src/libslic3r/BridgeDetector.hpp" | copy build/BridgeDetector.hpp
grep -q 'InOrder directions' build/BridgeDetector.hpp

# Walls whose width varies. Boost's Voronoi diagram sorts the ends of the lines too, and each is there twice.
for name in voronoi voronoi_builder; do
    mkdir -p build/boost/polygon
    sed -E -e "s/std::sort\(/$SORT(/" -e 's|#include "([a-z_/]+\.hpp)"|#include <boost/polygon/\1>|' \
        "$DEPS/include/boost/polygon/$name.hpp" | copy "build/boost/polygon/$name.hpp"
done
grep -q "$SORT(site_events_" build/boost/polygon/voronoi_builder.hpp
mkdir -p build/Geometry
# What checks the diagram, with cgal.hpp in place of CGAL, and without what only an assertion uses.
{
    printf '#include "cgal.hpp"\n'
    awk '/^#include <CGAL/ || /class Epick/ { next } /^bool VoronoiUtilsCgal::is_voronoi_diagram_planar_intersection/ { skipped = 1 } !skipped { print } /^}/ { skipped = 0 }' \
        "$SOURCE/src/libslic3r/Geometry/VoronoiUtilsCgal.cpp" |
        sed -e '/^class MP_Float;$/d' -e 's/(const Point &pt) { return {pt.x(), pt.y()}; }/(const Point \&pt) { return {double(pt.x()), double(pt.y())}; }/'
} | copy build/Geometry/VoronoiUtilsCgal.cpp
FILES+=(build/Geometry/VoronoiUtilsCgal.cpp)

# EdgeGrid.cpp includes it for pictures that it never draws here.
: | copy build/png.h

# One function of PrintObject.cpp, as it is. surfaces.cpp has the few things around it that it uses.
awk '/^void PrintObject::detect_surfaces_type\(\)/ { inside = 1 } inside { print } inside && /^}/ { exit }' \
    "$SOURCE/src/libslic3r/PrintObject.cpp" > build/detect_surfaces_type.new
grep -q 'm_typed_slices = true' build/detect_surfaces_type.new
cmp -s build/detect_surfaces_type.new build/detect_surfaces_type.inc ||
    cp build/detect_surfaces_type.new build/detect_surfaces_type.inc

# And a few of Print.cpp, for gcode_text.cpp.
awk '/^(void Print::_make_skirt|Flow Print::(skirt|brim)_flow|bool Print::has_(infinite_)?skirt|double Print::skirt_first_layer_height|bool Print::has_(belt_brim|tilted_belt|brim)|Polygons Print::get_extruder_shared_printable_polygon|std::vector<Polygons> Print::get_extruder_printable_polygons|std::vector<ObjectID> Print::print_object_ids)\(\)|^int Print::get_(config_index|nozzle_config_index|filament_config_indx)\(/ { inside = 1 } inside { print } /^}/ { inside = 0 }' \
    "$SOURCE/src/libslic3r/Print.cpp" | copy build/make_skirt.inc
grep -q 'm_skirt_brim_groups.push_back' build/make_skirt.inc

# The grid that supports are stretched into, for supports.cpp.
awk '/^static (std::vector<unsigned char> rasterize_polygons|Polygons contours_simplified)\(/ || /^(struct SupportGridParams|class SupportGridPattern)/ { inside = 1 } inside { print } /^};?$/ { inside = 0 }' \
    "$SOURCE/src/libslic3r/Support/SupportMaterial.cpp" | sed "s/std::sort(/$SORT(/g" | copy build/support_grid.inc
grep -q 'smooth_outward(closing(' build/support_grid.inc

# What is painted on a model, and the shapes that say where supports go, for support_areas.cpp.
{
    awk '/^(indexed_triangle_set|void|bool|std::string) FacetsAnnotation::(get_facets|get_facets_strict|has_facets|set_triangle_from_string)\(const ModelVolume& mv, EnforcerBlockerType|^void FacetsAnnotation::set_triangle_from_string\(/ { inside = 1 } inside { print } /^}/ { inside = 0 }' \
        "$SOURCE/src/libslic3r/Model.cpp"
    awk '/^static std::vector<ExPolygons> slice_volume\(/ && !seen { seen = inside = 1 } /^std::vector<(Polygons> PrintObject::slice_support_volumes|ExPolygons> PrintObject::slice_single_volume_regions)\(/ { inside = 1 } inside { print } /^}/ { inside = 0 }' \
        "$SOURCE/src/libslic3r/PrintObjectSlice.cpp"
} | copy build/asked_supports.inc
grep -q 'selector.get_facets_strict(type)' build/asked_supports.inc
grep -q 'bitstream.insert\|bitstream.push_back' build/asked_supports.inc
grep -q 'merge_layers\[i\] = true' build/asked_supports.inc
grep -q 'return slice_volume(\*volume, zs, params' build/asked_supports.inc

# How an object of several parts is split into regions, for parts.cpp. There are no printers with a belt here.
{
    awk '/^(class LayerRanges|static inline bool model_volume_solid_or_modifier|static inline Transform3f trafo_for_bbox|static PrintObjectRegions::BoundingBox transformed_its_bbox2d|static void transformed_its_bboxes_in_z_ranges|void update_volume_bboxes|const PrintObjectRegions::BoundingBox\* find_volume_extents|PrintObjectRegions::BoundingBox find_modifier_volume_extents|static PrintObjectRegions\* generate_print_object_regions)/ { inside = 1 } inside { print } /^};?$/ { inside = 0 }' \
        "$SOURCE/src/libslic3r/PrintApply.cpp"
    awk '/^static .*(slice_volume|model_volume_needs_slicing|slice_volumes_inner|volume_slices_find_by_id|overlap_in_xy|layer_range_first|layer_range_next|slices_to_regions)\(/ { inside = 1 } inside { print } /^}/ { inside = 0 }' \
        "$SOURCE/src/libslic3r/PrintObjectSlice.cpp" | sed '/BeltSliceStrategy::apply_preslice_transforms/d'
} | sed "s/std::sort(/$SORT(/g" | copy build/object_regions.inc
grep -q 'get_create_region(std::move(config))' build/object_regions.inc
grep -q 'closing_ex(expolygons' build/object_regions.inc

# What an automatic brim wants to know of the material and the speeds.
awk '/^void Model::set(PrintSpeedTable|ExtruderParams)\(|^double Model::(findMaxSpeed|getThermalLength)\(/ { inside = 1 } inside { print } /^}/ { inside = 0 }' \
    "$SOURCE/src/libslic3r/Model.cpp" | copy build/model_brim.inc
grep -q 'extruderParamsMap.insert' build/model_brim.inc

awk '/^size_t get_utf8_sequence_length\(const char/ { inside = 1 } inside { print } /^}/ { inside = 0 }' \
    "$SOURCE/src/libslic3r/utils.cpp" | copy build/utf8_length.inc
grep -q 0xC0 build/utf8_length.inc

# The wall generator as it is, but for the gaps between walls: it gives their outlines to walls.cpp, where OrcaSlicer
# would go on to fill them with lines. Where OrcaSlicer goes through a hash table, this takes what came first.
sed -e 's/^#include "PerimeterGenerator.hpp"/&\
#include "in_order.hpp"\
namespace Slic3r { void reference_gap(const ExPolygon \&gap); }/' \
    -e 's/ex\.medial_axis(min, max, &polylines);/reference_gap(ex);/' \
    -e 's/std::unordered_set<int>/InOrderSet/g' \
    -e 's/std::unordered_map<Point, PointInfo, PointHash>/InOrderMap<Point, PointInfo>/' \
    -e "s/std::sort(/$SORT(/g" \
    "$SOURCE/src/libslic3r/PerimeterGenerator.cpp" > build/PerimeterGenerator.new
[ "$(grep -c 'reference_gap(' build/PerimeterGenerator.new)" = 2 ]
[ "$(grep -c 'InOrder\(Set\|Map\)' build/PerimeterGenerator.new)" = 5 ]
cmp -s build/PerimeterGenerator.new build/PerimeterGenerator.cpp ||
    cp build/PerimeterGenerator.new build/PerimeterGenerator.cpp
FILES+=(build/PerimeterGenerator.cpp)

# Reading a list of thumbnail sizes, without what draws thumbnails.
{
    printf '#include "GCode/Thumbnails.hpp"\n#include "format.hpp"\n#include <boost/algorithm/string.hpp>\n'
    printf 'namespace Slic3r::GCodeThumbnails {\nusing namespace std::literals;\nstatic std::string _u8L(const char *text) { return text; }\n'
    sed -n '/^std::pair<.*make_and_check_thumbnail_list(const std::string/,$p' "$SOURCE/src/libslic3r/GCode/Thumbnails.cpp"
} | copy build/GCode/Thumbnails.cpp
grep -q 'InvalidExt' build/GCode/Thumbnails.cpp
FILES+=(build/GCode/Thumbnails.cpp)
[ -e build/semver.o ] || clang -O2 -w -c "$SOURCE/deps_src/semver/semver.c" -o build/semver.o

# Not all at once: a compiler takes up to a gigabyte of memory.
JOBS=${JOBS:-3}

# Everything is built again when the flags or what the files share change.
echo "${FLAGS[@]}" | copy build/flags
SHARED=(build/flags x86_rounding.hpp no_step.hpp cgal.hpp in_order.hpp build/boost/polygon/voronoi_builder.hpp build/BridgeDetector.hpp)
OBJECTS=() PIDS=()
for file in "${FILES[@]}"; do
    object="build/$(basename "$file" .cpp).o"
    OBJECTS+=("$object")
    newer=("$file" "${SHARED[@]}")
    case "$file" in
    */Tree*) newer+=(build/Support/Tree*.hpp) ;;
    */*) ;;
    *) newer+=(*.hpp build/detect_surfaces_type.inc build/make_skirt.inc build/model_brim.inc build/support_grid.inc build/asked_supports.inc build/object_regions.inc build/Support/Tree*) ;;
    esac
    if [ ! -e "$object" ] || [ -n "$(find "${newer[@]}" -newer "$object")" ]; then
        while [ "$(jobs -rp | wc -l)" -ge "$JOBS" ]; do sleep 0.1; done
        clang++ "${FLAGS[@]}" -c "$file" -o "$object" & PIDS+=($!)
    fi
done
for pid in ${PIDS[@]+"${PIDS[@]}"}; do wait "$pid"; done

case "$(uname)" in Darwin) STRIP=-Wl,-dead_strip ;; *) STRIP=-Wl,--gc-sections ;; esac
for program in slice_mesh clip profiles times; do
    # The first four objects are the programs themselves.
    clang++ "build/$program.o" "${OBJECTS[@]:4}" build/semver.o "$STRIP" -L"$DEPS/lib" -ltbb -ltbbmalloc -lboost_log -lboost_thread \
        -lboost_filesystem -o "build/$program"
    echo "built reference/build/$program"
done
