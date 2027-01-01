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
#define SLIC3R_VERSION "2.5.5"
#define SoftFever_VERSION "2.5.5"
#define SLIC3R_BUILD_ID "reference"
#define GIT_COMMIT_HASH "3c88cf7"
#define BBL_INTERNAL_TESTING 0
#define ORCA_CHECK_GCODE_PLACEHOLDERS 0
H

# OrcaSlicer rounds differently on ARM, where the compiler and Eigen do a*b+c in one step, than on x86. The port rounds
# as x86 does, everywhere; -ffp-contract=off and x86_rounding.hpp make an ARM build of the reference do the same. So
# does x86_to_integer() below, for numbers too large for an integer, and -fwrapv for sums that are.
FLAGS=(-std=c++17 -O2 -w -DNDEBUG -ffp-contract=off -fwrapv -include x86_rounding.hpp -DBOOST_ALL_DYN_LINK -ffunction-sections -fdata-sections
    -Ibuild -I. -I"$SOURCE/src" -I"$SOURCE/src/libslic3r" -I"$SOURCE/src/libslic3r/Arachne" -I"$SOURCE/src/libslic3r/Geometry" -isystem "$SOURCE/deps_src")
for dep in admesh clipper2/Clipper2Lib/include semver ankerl libigl nlohmann fast_float libnest2d qhull/src mcut miniz eigen; do
    FLAGS+=(-isystem "$SOURCE/deps_src/$dep")
done
FLAGS+=(-isystem "$DEPS/include" -isystem "$DEPS/include/eigen3")

# Slicing reads no CAD files, so OpenCASCADE is left out: this stands in for Format/STEP.hpp. LocalesUtils.cpp
# counts on another header for <sstream>.
FLAGS+=(-include no_step.hpp -include sstream)

FILES=(slice_mesh.cpp clip.cpp profiles.cpp times.cpp surfaces.cpp walls.cpp infill.cpp gcode_text.cpp spline.cpp)
for name in libslic3r Point MultiPoint Polygon Line Polyline ExPolygon BoundingBox ClipperUtils ClipperZUtils Surface \
    SurfaceCollection Flow ExtrusionEntity ExtrusionEntityCollection PrintConfig Config MaterialType Circle \
    BridgeDetector VariableWidth PrincipalComponents2D Geometry Geometry/ConvexHull Layer \
    PrintRegion MutablePolygon Fill/FillCrossHatch EdgeGrid GCodeWriter Extruder PlaceholderParser \
    GCode/AdaptivePAProcessor GCode/AdaptivePAInterpolator GCode/PchipInterpolatorHelper GCode/GCodeProcessor GCode/ToolOrdering GCodeReader GCode/SeamContour GCode/PreciseSeam LocalesUtils \
    MultiNozzleUtils IMEXHelpers GCode/WipePathHelpers GCode/MachineKinematics GCode/OrderingStrategies Fill/FillCornerSmoothing \
    BeltTransform GCode/MachineFrameTransform GCode/ElegooGCodeProcessorHelper InstanceLock PresetCacheFormat FilamentMixer Fill/AdaptiveInfillField GCode/ExclusionVolumePathCheck \
    Preset PresetBundle AppConfig Geometry/Voronoi Geometry/VoronoiUtils Arachne/SkeletalTrapezoidationGraph Arachne/WallToolPaths \
    Arachne/BeadingStrategy/{BeadingStrategy,BeadingStrategyFactory,DistributedBeadingStrategy,LimitedBeadingStrategy} \
    Arachne/BeadingStrategy/{OuterWallInset,Redistribute,Widening}BeadingStrategy Arachne/utils/{ExtrusionLine,PolylineStitcher,SquareGrid}; do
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
    Fill/FillRectilinear ShortestPath GCode GCode/CoolingBuffer GCode/SeamPlacer Arachne/SkeletalTrapezoidation; do
    mkdir -p "build/$(dirname "$name")"
    file="$SOURCE/src/libslic3r/$name.cpp"
    case "$name" in
    # Only the patterns that the port has. The class of a fill is known, and needs no looking up.
    Fill/Fill) sed "s/dynamic_cast<Fill/static_cast<Fill/g" "$file" ;;
    Fill/FillBase) sed -E -e "$PATTERNS" "$file" ;;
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
        -e 's|#include "SeamContour|#include "GCode/SeamContour|' -e 's|#include "PreciseSeam|#include "GCode/PreciseSeam|' \
        -e 's|#include "CoolingBuffer|#include "GCode/CoolingBuffer|' | copy "build/$name.cpp"
    FILES+=("build/$name.cpp")
done
grep -q 'curve_in_order(observations' build/GCode/SeamPlacer.cpp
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
awk '/^(void Print::_make_skirt|Flow Print::(skirt|brim)_flow|bool Print::has_(infinite_)?skirt|double Print::skirt_first_layer_height|bool Print::has_(belt_brim|tilted_belt)|Polygons Print::get_extruder_shared_printable_polygon)\(\)|^int Print::get_(config_index|nozzle_config_index|filament_config_indx)\(/ { inside = 1 } inside { print } /^}/ { inside = 0 }' \
    "$SOURCE/src/libslic3r/Print.cpp" | copy build/make_skirt.inc
grep -q 'm_skirt_brim_groups.push_back' build/make_skirt.inc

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
    case "$file" in */*) ;; *) newer+=(*.hpp build/detect_surfaces_type.inc build/make_skirt.inc) ;; esac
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
