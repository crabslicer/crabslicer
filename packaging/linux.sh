#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Makes an AppImage for Linux. It runs on systems with the same glibc as the one it is built on, or a newer one.
set -eu
cd "$(dirname "$0")/.."
. packaging/common.sh

TARGET=x86_64-unknown-linux-gnu
NAME=crabslicer-$VERSION-linux-x86_64.AppImage
APP=$WORK/CrabSlicer.AppDir
TOOLS=target/packaging-tools

# Fetches a file, and looks whether it is the one that was meant.
fetch() {
    [ -f "$TOOLS/$1" ] || curl -fsSL --retry 3 -o "$TOOLS/$1" "$2"
    echo "$3  $TOOLS/$1" | sha256sum --check --quiet
}

build $TARGET

mkdir -p "$APP/usr/bin" "$APP/usr/share/applications" "$APP/usr/share/icons/hicolor/256x256/apps" "$TOOLS"
cp "$BUILD/$TARGET/release/crabslicer" "$APP/usr/bin/crabslicer"
cp packaging/CrabSlicer.desktop "$APP/usr/share/applications/"
cp crates/app/src/icon.png "$APP/usr/share/icons/hicolor/256x256/apps/CrabSlicer.png"
add_licences "$APP/usr/share/doc/crabslicer" $TARGET

# An AppImage looks for these in its first folder.
ln -s usr/bin/crabslicer "$APP/AppRun"
ln -s usr/share/applications/CrabSlicer.desktop "$APP/CrabSlicer.desktop"
ln -s usr/share/icons/hicolor/256x256/apps/CrabSlicer.png "$APP/CrabSlicer.png"
ln -s CrabSlicer.png "$APP/.DirIcon"

fetch appimagetool https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage \
    ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
fetch runtime https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64 \
    2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
chmod +x "$TOOLS/appimagetool"

# The tool is an AppImage too, and would otherwise need FUSE.
APPIMAGE_EXTRACT_AND_RUN=1 ARCH=x86_64 "$TOOLS/appimagetool" --no-appstream --runtime-file "$TOOLS/runtime" \
    "$APP" "$OUT/$NAME"
finish "$NAME"
