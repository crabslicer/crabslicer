#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Builds OrcaSlicer's own code into small programs the port is compared with.
# Needs clang, Boost, oneTBB, Eigen 5 and cereal: brew install boost tbb eigen cereal
set -euo pipefail
cd "$(dirname "$0")"

SOURCE=${ORCA_SOURCE:-src}
DEPS=${DEPS_PREFIX:-/opt/homebrew}

sh source.sh

mkdir -p build
copy() { # From standard input to a file, if that is not the same already.
    cat > "$1.new"
    cmp -s "$1.new" "$1" || cp "$1.new" "$1"
}
cat > build/libslic3r_version.h <<'H'
#pragma once
#define SLIC3R_APP_NAME "reference"
#define SLIC3R_APP_KEY "reference"
#define SLIC3R_VERSION "2.4.2"
#define SoftFever_VERSION "2.4.2"
#define SLIC3R_BUILD_ID "reference"
#define GIT_COMMIT_HASH "8500fcd"
#define BBL_INTERNAL_TESTING 0
#define ORCA_CHECK_GCODE_PLACEHOLDERS 0
H

# OrcaSlicer rounds differently on ARM, where the compiler and Eigen do a*b+c in one step, than on x86. The port rounds
# as x86 does, everywhere; -ffp-contract=off and x86_rounding.hpp make an ARM build of the reference do the same. So
# does x86_to_integer() below, for numbers too large for an integer, and -fwrapv for sums that are.
FLAGS=(-std=c++17 -O2 -w -DNDEBUG -ffp-contract=off -fwrapv -include x86_rounding.hpp -DBOOST_ALL_DYN_LINK -ffunction-sections -fdata-sections
    -Ibuild -I"$SOURCE/src" -I"$SOURCE/src/libslic3r" -isystem "$SOURCE/deps_src")
for dep in admesh clipper semver ankerl libigl nlohmann fast_float libnest2d qhull/src mcut miniz eigen; do
    FLAGS+=(-isystem "$SOURCE/deps_src/$dep")
done
FLAGS+=(-isystem "$DEPS/include" -isystem "$DEPS/include/eigen3")

# Slicing reads no CAD files, so OpenCASCADE is left out: this stands in for Format/STEP.hpp. LocalesUtils.cpp
# counts on another header for <sstream>.
FLAGS+=(-include no_step.hpp -include sstream)

FILES=(slice_mesh.cpp clip.cpp profiles.cpp times.cpp surfaces.cpp walls.cpp infill.cpp gcode_text.cpp spline.cpp)
for name in libslic3r Point MultiPoint Polygon Line Polyline ExPolygon BoundingBox ClipperUtils clipper Surface \
    SurfaceCollection Flow ExtrusionEntity ExtrusionEntityCollection PrintConfig Config MaterialType Circle \
    BridgeDetector VariableWidth PrincipalComponents2D Geometry Geometry/ConvexHull Layer \
    PrintRegion MutablePolygon Fill/FillCrossHatch EdgeGrid GCodeWriter Extruder PlaceholderParser \
    GCode/AdaptivePAProcessor GCode/AdaptivePAInterpolator GCode/PchipInterpolatorHelper GCode/GCodeProcessor GCode/ToolOrdering GCodeReader LocalesUtils \
    Preset PresetBundle AppConfig; do
    FILES+=("$SOURCE/src/libslic3r/$name.cpp")
done

# Where two edges, gaps or crossings are equal, OrcaSlicer takes whichever std::sort happens to leave first, which
# depends on the C++ library. A stable sort takes the first in the file, as the port does. UNMODIFIED=1 builds without
# this change.
SORT=std::stable_sort
[ -z "${UNMODIFIED:-}" ] || SORT=std::sort
KEPT='ipRectilinear|ipAlignedRectilinear|ipCrossHatch|ipMonotonic|ipGrid|ipTriangles|ipStars|ipCubic|ipMonotonicLine'
PATTERNS="/case ($KEPT):/!s/return new Fill[A-Za-z0-9:]+\\(\\);/return new FillRectilinear();/"
for name in TriangleMesh TriangleMeshSlicer PrintObject LayerRegion Algorithm/RegionExpansion Fill/Fill Fill/FillBase \
    Fill/FillRectilinear ShortestPath GCode GCode/CoolingBuffer GCode/SeamPlacer; do
    mkdir -p "build/$(dirname "$name")"
    file="$SOURCE/src/libslic3r/$name.cpp"
    case "$name" in
    # Only the patterns that the port has. The class of a fill is known, and needs no looking up.
    Fill/Fill) sed "s/dynamic_cast<Fill/static_cast<Fill/g" "$file" ;;
    # Several lines beside each other need Clipper2, and are not in the port.
    Fill/FillBase) awk '/Fill Multiline -Clipper2 version/ { print "}"; exit } { print }' "$file" |
        sed -E -e '/Clipper2Utils.hpp/d' -e "$PATTERNS" ;;
    # Walls whose width varies are not in the port either.
    LayerRegion) sed 's/g\.process_arachne();/throw Slic3r::RuntimeError("no such walls");/' "$file" ;;
    # G-code is only written, and not read again to tell how long it takes.
    # A printer with a bed that moves or with two nozzles would take its picture of a layer twice: the second time in
    # the middle of the layer, which is meant for Bambu Lab's printers only.
    GCode) sed -e 's/^ *m_processor.process_buffer(std::string(gcode));$//' \
        -e 's/\(timelapse_gcode_for_traditional = \)((is_i3.*/\1is_BBL_Printer();/' "$file" ;;
    # The curve through the seams, from spline.cpp.
    GCode/SeamPlacer) sed -e 's/Geometry::fit_cubic_bspline(/curve_in_order(/' -e '/^namespace Slic3r {/{
r seam_curve.inc
}' "$file" ;;
    *) cat "$file" ;;
    esac | sed -e "s/std::sort(/$SORT(/g" -e 's|#include "\.\./|#include "|' \
        -e 's|#include "RegionExpansion|#include "Algorithm/RegionExpansion|' \
        -e 's|#include "Fill\([^/"]*\)"|#include "Fill/Fill\1"|' \
        -e 's|#include "SeamPlacer|#include "GCode/SeamPlacer|' \
        -e 's|#include "CoolingBuffer|#include "GCode/CoolingBuffer|' | copy "build/$name.cpp"
    FILES+=("build/$name.cpp")
done
grep -q 'curve_in_order(observations' build/GCode/SeamPlacer.cpp
# libslic3r/clipper.cpp includes <clipper/clipper.cpp>, and finds this copy first.
mkdir -p build/clipper
sed -e "s/std::sort(/$SORT(/g" -e "s/return static_cast<IType>(v);/return IType(x86_to_integer(v));/" \
    "$SOURCE/deps_src/clipper/clipper.cpp" > build/clipper.new
grep -q x86_to_integer build/clipper.new
cmp -s build/clipper.new build/clipper/clipper.cpp || cp build/clipper.new build/clipper/clipper.cpp
copy build/clipper/clipper_z.cpp < "$SOURCE/deps_src/clipper/clipper_z.cpp"
copy build/clipper/clipper.hpp < "$SOURCE/deps_src/clipper/clipper.hpp"
FILES+=(build/clipper/clipper_z.cpp)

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

# EdgeGrid.cpp includes it for pictures that it never draws here.
: | copy build/png.h

# One function of PrintObject.cpp, as it is. surfaces.cpp has the few things around it that it uses.
awk '/^void PrintObject::detect_surfaces_type\(\)/ { inside = 1 } inside { print } inside && /^}/ { exit }' \
    "$SOURCE/src/libslic3r/PrintObject.cpp" > build/detect_surfaces_type.new
grep -q 'm_typed_slices = true' build/detect_surfaces_type.new
cmp -s build/detect_surfaces_type.new build/detect_surfaces_type.inc ||
    cp build/detect_surfaces_type.new build/detect_surfaces_type.inc

# And a few of Print.cpp, for gcode_text.cpp.
awk '/^(void Print::_make_skirt|Flow Print::(skirt|brim)_flow|bool Print::has_(infinite_)?skirt|double Print::skirt_first_layer_height)\(\)/ { inside = 1 } inside { print } /^}/ { inside = 0 }' \
    "$SOURCE/src/libslic3r/Print.cpp" | copy build/make_skirt.inc
grep -q 'm_skirt_brim_groups.push_back' build/make_skirt.inc

awk '/^size_t get_utf8_sequence_length\(const char/ { inside = 1 } inside { print } /^}/ { inside = 0 }' \
    "$SOURCE/src/libslic3r/utils.cpp" | copy build/utf8_length.inc
grep -q 0xC0 build/utf8_length.inc

# The wall generator as it is, but for the gaps between walls: it gives their outlines to walls.cpp, where OrcaSlicer
# would go on to fill them with lines.
sed -e 's/^#include "PerimeterGenerator.hpp"/&\
namespace Slic3r { void reference_gap(const ExPolygon \&gap); }/' \
    -e 's/ex\.medial_axis(min, max, &polylines);/reference_gap(ex);/' \
    "$SOURCE/src/libslic3r/PerimeterGenerator.cpp" > build/PerimeterGenerator.new
[ "$(grep -c 'reference_gap(' build/PerimeterGenerator.new)" = 2 ]
cmp -s build/PerimeterGenerator.new build/PerimeterGenerator.cpp ||
    cp build/PerimeterGenerator.new build/PerimeterGenerator.cpp
FILES+=(build/PerimeterGenerator.cpp)

# Reading a list of thumbnail sizes, without what draws thumbnails.
{
    printf '#include "GCode/Thumbnails.hpp"\n#include "format.hpp"\n#include <boost/algorithm/string.hpp>\n'
    printf 'namespace Slic3r::GCodeThumbnails {\nusing namespace std::literals;\n'
    sed -n '/^std::pair<.*make_and_check_thumbnail_list(const std::string/,$p' "$SOURCE/src/libslic3r/GCode/Thumbnails.cpp"
} | copy build/GCode/Thumbnails.cpp
grep -q 'InvalidExt' build/GCode/Thumbnails.cpp
FILES+=(build/GCode/Thumbnails.cpp)
[ -e build/semver.o ] || clang -O2 -w -c "$SOURCE/deps_src/semver/semver.c" -o build/semver.o

# Everything is built again when the flags or what the files share change.
echo "${FLAGS[@]}" | copy build/flags
SHARED=(build/flags x86_rounding.hpp no_step.hpp build/clipper/clipper.cpp build/BridgeDetector.hpp)
OBJECTS=() PIDS=()
for file in "${FILES[@]}"; do
    object="build/$(basename "$file" .cpp).o"
    OBJECTS+=("$object")
    newer=("$file" "${SHARED[@]}")
    case "$file" in */*) ;; *) newer+=(*.hpp build/detect_surfaces_type.inc build/make_skirt.inc) ;; esac
    if [ ! -e "$object" ] || [ -n "$(find "${newer[@]}" -newer "$object")" ]; then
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
