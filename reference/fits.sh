#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Looks whether OrcaSlicer's code still has all that build.sh changes or takes out, as often as before. If not, a change
# might do nothing, and the comparison would be with something else than is meant. Needs only the source, not a build.
#
# When something does not fit: look at OrcaSlicer's code, put build.sh right, and then the number here.
set -euo pipefail
cd "$(dirname "$0")"

SOURCE=${ORCA_SOURCE:-src}
LIBRARY=$SOURCE/src/libslic3r
MISFITS=0

. ./files.sh

fits() { # How many lines, in which file, have which extended regular expression, and what to call it.
    local found
    found=$(grep -cE -- "$3" "$2" 2>/dev/null) || found=${found:-no file}
    [ "$found" = "$1" ] && return
    echo "${2#"$SOURCE"/}: $found instead of $1 with ${4:-$3}"
    MISFITS=$((MISFITS + 1))
}

# The patterns that the port has, and the others, which are drawn as lines.
fits 4 "$LIBRARY/Fill/Fill.cpp" 'dynamic_cast<Fill'
fits 31 "$LIBRARY/Fill/FillBase.cpp" 'return new Fill[A-Za-z0-9:]+\(\);'
fits 9 "$LIBRARY/Fill/FillBase.cpp" 'case (ipRectilinear|ipAlignedRectilinear|ipCrossHatch|ipMonotonic|ipGrid|ipTriangles|ipStars|ipCubic|ipMonotonicLine):.*return new'

# G-code that is not read again, and one picture of a layer.
fits 1 "$LIBRARY/GCode.cpp" '^ *m_processor\.process_buffer\(std::string\(gcode\)\);$'
fits 1 "$LIBRARY/GCode.cpp" 'process_buffer\('
fits 1 "$LIBRARY/GCode.cpp" 'timelapse_gcode_for_traditional = \(\(is_i3'

# The curve through the seams.
fits 1 "$LIBRARY/GCode/SeamPlacer.cpp" 'Geometry::fit_cubic_bspline\(observations'
fits 1 "$LIBRARY/GCode/SeamPlacer.cpp" '^namespace Slic3r \{'

# A virtual function of a print.
fits 1 "$LIBRARY/Brim.cpp" 'print\.print_object_ids\(\)'

# Hash tables in whose order the result is.
fits 1 "$LIBRARY/BridgeDetector.hpp" 'std::unordered_map<double, Vec2d> directions\{\};'
fits 1 "$LIBRARY/BridgeDetector.hpp" '^namespace Slic3r \{'
fits 1 "$LIBRARY/PerimeterGenerator.cpp" 'std::unordered_map<Point, PointInfo, PointHash>'
fits 4 "$LIBRARY/PerimeterGenerator.cpp" 'std::unordered_set<int>'
fits 8 "$LIBRARY/PerimeterGenerator.cpp" 'std::unordered_(map|set)<'

# The gaps between walls.
fits 1 "$LIBRARY/PerimeterGenerator.cpp" 'ex\.medial_axis\(min, max, &polylines\);'
fits 1 "$LIBRARY/PerimeterGenerator.cpp" '^#include "PerimeterGenerator\.hpp"'

# What checks a Voronoi diagram, without CGAL.
fits 1 "$LIBRARY/Geometry/VoronoiUtilsCgal.cpp" '^class MP_Float;$'
fits 1 "$LIBRARY/Geometry/VoronoiUtilsCgal.cpp" '\(const Point &pt\) \{ return \{pt\.x\(\), pt\.y\(\)\}; \}'
fits 1 "$LIBRARY/Geometry/VoronoiUtilsCgal.cpp" 'class Epick'
fits 1 "$LIBRARY/Geometry/VoronoiUtilsCgal.cpp" '^bool VoronoiUtilsCgal::is_voronoi_diagram_planar_intersection'

# A gap of nothing but rounding between supports, which would be filled with layers until the memory is full.
fits 1 "$LIBRARY/Support/SupportMaterial.cpp" '^ *assert\(n_layers_extra > 0\);$'
fits 2 "$LIBRARY/Support/SupportMaterial.cpp" 'n_layers_extra == 0'

# Looking for what trees hold up, which leaves out a part of it after half a minute, and an error that is printed.
fits 1 "$LIBRARY/Support/TreeSupport.cpp" 'if \(duration > 30 \|\|'
fits 1 "$LIBRARY/Support/TreeSupportCommon.hpp" '^ *printf\("Error: .*critical.*;$'

# Single functions.
fits 1 "$LIBRARY/PrintObject.cpp" '^void PrintObject::detect_surfaces_type\(\)'
fits 16 "$LIBRARY/Print.cpp" '^(void Print::_make_skirt|Flow Print::(skirt|brim)_flow|bool Print::has_(infinite_)?skirt|double Print::skirt_first_layer_height|bool Print::has_(belt_brim|tilted_belt|brim)|Polygons Print::get_extruder_shared_printable_polygon|std::vector<Polygons> Print::get_extruder_printable_polygons|std::vector<ObjectID> Print::print_object_ids)\(\)|^int Print::get_(config_index|nozzle_config_index|filament_config_indx)\('
fits 5 "$LIBRARY/Model.cpp" '^void Model::set(PrintSpeedTable|ExtruderParams)\(|^double Model::(findMaxSpeed|getThermalLength)\('
fits 4 "$LIBRARY/Support/SupportMaterial.cpp" '^static (std::vector<unsigned char> rasterize_polygons|Polygons contours_simplified)\(|^(struct SupportGridParams|class SupportGridPattern)'
fits 1 "$LIBRARY/utils.cpp" '^size_t get_utf8_sequence_length\(const char'
fits 1 "$LIBRARY/GCode/Thumbnails.cpp" '^std::pair<.*make_and_check_thumbnail_list\(const std::string'

# Sorting that may leave equal ones in any order. build.sh makes it stable in its copies, so there it may come and go,
# but not another way to sort. In the rest it stays as it is: a new one needs a look at whether ties change the result.
UNSTABLE='std::sort\(|ranges::sort|parallel_sort|nth_element|partial_sort|boost::sort'

for name in "${CHANGED[@]}" PerimeterGenerator Support/TreeSupport3D; do
    fits 0 "$LIBRARY/$name.cpp" "${UNSTABLE#*|}" "another way to sort"
done

# A file that is not here has none.
SORTS="
2 Point.cpp
6 ClipperUtils.cpp
4 BridgeDetector.cpp
1 Geometry.cpp
2 Geometry/ConvexHull.cpp
1 Layer.cpp
1 GCodeWriter.cpp
1 GCode/PchipInterpolatorHelper.cpp
5 GCode/ToolOrdering.cpp
1 GCode/SeamContour.cpp
2 GCode/PreciseSeam.cpp
2 MultiNozzleUtils.cpp
1 IMEXHelpers.cpp
4 GCode/OrderingStrategies.cpp
2 FilamentMixer.cpp
3 Fill/AdaptiveInfillField.cpp
5 Preset.cpp
1 PresetBundle.cpp
1 AABBTreeIndirect.hpp
1 AABBTreeLines.hpp
1 ClipperZUtils.hpp
2 GCode/ExtrusionProcessor.hpp
1 Model.hpp
2 Preset.hpp
"

for file in "${PLAIN[@]/%/.cpp}" $(cd "$LIBRARY" && find . -name '*.hpp' | sed 's|^\./||' | sort); do
    count=$(awk -v file="$file" '$2 == file { print $1 }' <<< "$SORTS")
    fits "${count:-0}" "$LIBRARY/$file" "$UNSTABLE" sorting
done

[ "$MISFITS" = 0 ] || { echo "$MISFITS of build.sh's changes need a look" >&2; exit 1; }
