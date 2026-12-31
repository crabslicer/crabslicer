#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Builds OrcaSlicer's own code into small programs the port is compared with.
# Needs clang, Boost, oneTBB, Eigen 5 and cereal: brew install boost tbb eigen cereal
set -euo pipefail
cd "$(dirname "$0")"

VERSION=v2.4.2
COMMIT=8500fcdccaa10b5099ac20d252af3a7c560046f1
SOURCE=${ORCA_SOURCE:-src}
DEPS=${DEPS_PREFIX:-/opt/homebrew}

if [ ! -d "$SOURCE" ]; then
    git -c advice.detachedHead=false clone -q --depth 1 --branch "$VERSION" --filter=blob:none --sparse \
        https://github.com/OrcaSlicer/OrcaSlicer.git "$SOURCE"
    git -C "$SOURCE" sparse-checkout set src/libslic3r deps_src
fi

[ "$(git -C "$SOURCE" rev-parse HEAD)" = "$COMMIT" ] || { echo "$SOURCE is not OrcaSlicer $VERSION" >&2; exit 1; }

mkdir -p build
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

# Slicing reads no CAD files, so OpenCASCADE is left out: this stands in for Format/STEP.hpp.
FLAGS+=(-include no_step.hpp)

FILES=(slice_mesh.cpp clip.cpp surfaces.cpp)
for name in libslic3r Point MultiPoint Polygon Line Polyline ExPolygon BoundingBox ClipperUtils clipper Surface; do
    FILES+=("$SOURCE/src/libslic3r/$name.cpp")
done
FILES+=("$SOURCE/deps_src/clipper/clipper_z.cpp")

# Where two edges, gaps or crossings are equal, OrcaSlicer takes whichever std::sort happens to leave first, which
# depends on the C++ library. A stable sort takes the first in the file, as the port does. UNMODIFIED=1 builds without
# this change.
SORT=std::stable_sort
[ -z "${UNMODIFIED:-}" ] || SORT=std::sort
for name in TriangleMesh TriangleMeshSlicer; do
    sed "s/std::sort(/$SORT(/g" "$SOURCE/src/libslic3r/$name.cpp" > "build/$name.new"
    cmp -s "build/$name.new" "build/$name.cpp" || cp "build/$name.new" "build/$name.cpp"
    FILES+=("build/$name.cpp")
done
# libslic3r/clipper.cpp includes <clipper/clipper.cpp>, and finds this copy first.
mkdir -p build/clipper
sed -e "s/std::sort(/$SORT(/g" -e "s/return static_cast<IType>(v);/return IType(x86_to_integer(v));/" \
    "$SOURCE/deps_src/clipper/clipper.cpp" > build/clipper.new
grep -q x86_to_integer build/clipper.new
cmp -s build/clipper.new build/clipper/clipper.cpp || cp build/clipper.new build/clipper/clipper.cpp

# One function of PrintObject.cpp, as it is. surfaces.cpp has the few things around it that it uses.
awk '/^void PrintObject::detect_surfaces_type\(\)/ { inside = 1 } inside { print } inside && /^}/ { exit }' \
    "$SOURCE/src/libslic3r/PrintObject.cpp" > build/detect_surfaces_type.new
grep -q 'm_typed_slices = true' build/detect_surfaces_type.new
cmp -s build/detect_surfaces_type.new build/detect_surfaces_type.inc ||
    cp build/detect_surfaces_type.new build/detect_surfaces_type.inc

OBJECTS=() PIDS=()
for file in "${FILES[@]}"; do
    object="build/$(basename "$file" .cpp).o"
    OBJECTS+=("$object")
    if [ ! "$object" -nt "$file" ] || [ ! "$object" -nt build.sh ] || [ ! "$object" -nt x86_rounding.hpp ] ||
        [ ! "$object" -nt build/clipper/clipper.cpp ] || [ ! "$object" -nt build/detect_surfaces_type.inc ] ||
        [ ! "$object" -nt surfaces.hpp ]; then
        clang++ "${FLAGS[@]}" -c "$file" -o "$object" & PIDS+=($!)
    fi
done
for pid in ${PIDS[@]+"${PIDS[@]}"}; do wait "$pid"; done

case "$(uname)" in Darwin) STRIP=-Wl,-dead_strip ;; *) STRIP=-Wl,--gc-sections ;; esac
for program in slice_mesh clip; do
    # The first two objects are the programs themselves.
    clang++ "build/$program.o" "${OBJECTS[@]:2}" "$STRIP" -L"$DEPS/lib" -ltbb -ltbbmalloc -lboost_log -lboost_thread \
        -lboost_filesystem -o "build/$program"
    echo "built reference/build/$program"
done
