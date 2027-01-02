#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Builds OrcaSlicer's own code for 3MF files into a program that the port is compared with. Run build.sh first.
# Needs OpenSSL too: brew install openssl@3
set -euo pipefail
cd "$(dirname "$0")"

SOURCE=${ORCA_SOURCE:-src}
DEPS=${DEPS_PREFIX:-/opt/homebrew}
SSL=${OPENSSL_PREFIX:-$DEPS/opt/openssl@3}
OUT=build/project-files
JOBS=${JOBS:-3}

[ -e build/slice_mesh ] || { echo "run build.sh first" >&2; exit 1; }
mkdir -p $OUT

# What the other programs are built with, and the headers that only this one needs.
read -r -a FLAGS < build/flags

for dep in expat nanosvg; do
    FLAGS+=(-isystem "$SOURCE/deps_src/$dep")
done

FLAGS+=(-isystem "$SSL/include")

# Without the reading of CAD files, which needs OpenCASCADE.
awk '/^Model Model::read_from_step\(/ { skipped = 1 } !skipped { print } /^}/ { skipped = 0 }' \
    "$SOURCE/src/libslic3r/Model.cpp" > $OUT/Model.cpp
# Boost has given these another name.
sed 's/copy_option::overwrite_if_exists/copy_options::overwrite_existing/' "$SOURCE/src/libslic3r/utils.cpp" > $OUT/utils.cpp

FILES=(project.cpp $OUT/Model.cpp $OUT/utils.cpp)

for name in Format/bbs_3mf miniz_extension ObjectID TextureDisplacement NSVGUtils Geometry/MedialAxis Geometry/VoronoiOffset \
    GCode/ThumbnailData; do
    FILES+=("$SOURCE/src/libslic3r/$name.cpp")
done

for file in "$SOURCE"/deps_src/qhull/src/libqhullcpp/*.cpp; do
    case "$file" in *qt-qhull* | *usermem* | *_test*) ;; *) FILES+=("$file") ;; esac
done

OBJECTS=() PIDS=()

for file in "${FILES[@]}"; do
    object="$OUT/$(basename "$file" .cpp).o"
    OBJECTS+=("$object")
    while [ "$(jobs -rp | wc -l)" -ge "$JOBS" ]; do sleep 0.1; done
    clang++ "${FLAGS[@]}" -c "$file" -o "$object" & PIDS+=($!)
done

for pid in "${PIDS[@]}"; do wait "$pid"; done

for file in "$SOURCE"/deps_src/qhull/src/libqhull_r/*.c "$SOURCE/deps_src/miniz/miniz.c"; do
    # This is in another file too.
    case "$file" in *userprintf_r.c) continue ;; esac
    object="$OUT/c_$(basename "$file" .c).o"
    OBJECTS+=("$object")
    clang -O2 -w -I"$SOURCE/deps_src/qhull/src" -I"$SOURCE/deps_src/miniz" -c "$file" -o "$object"
done

# All that the other programs are made of, but for themselves.
for object in build/*.o; do
    [ -e "$(basename "$object" .o).cpp" ] || OBJECTS+=("$object")
done

case "$(uname)" in Darwin) STRIP=-Wl,-dead_strip ;; *) STRIP=-Wl,--gc-sections ;; esac
clang++ "${OBJECTS[@]}" "$STRIP" -L"$DEPS/lib" -L"$SSL/lib" -ltbb -ltbbmalloc -lboost_log -lboost_thread -lboost_filesystem \
    -lboost_iostreams -lexpat -lcrypto -o build/project
echo "built reference/build/project"
