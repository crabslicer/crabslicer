#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Makes an installer and a zip for Windows, in the shell that comes with Git. It needs WiX 5:
#
#     dotnet tool install --global wix --version 5.0.2
set -eu
cd "$(dirname "$0")/.."
PYTHON=${PYTHON:-python}
. packaging/common.sh

TARGET=x86_64-pc-windows-msvc
NAME=crabslicer-$VERSION-windows-x64
FOLDER=$WORK/CrabSlicer

# With the C runtime inside, nothing else has to be installed.
export RUSTFLAGS="-C target-feature=+crt-static"
build $TARGET

mkdir -p "$FOLDER"
cp "$BUILD/$TARGET/release/crabslicer.exe" "$FOLDER/CrabSlicer.exe"
add_licences "$FOLDER/licences" $TARGET

"$PYTHON" -c 'import shutil, sys; shutil.make_archive(*sys.argv[1:])' "$OUT/$NAME-portable" zip "$WORK" CrabSlicer
finish "$NAME-portable.zip"

# WiX looks for files from other folders than this one, so it is told the whole path.
wix build packaging/windows.wxs -arch x64 -pdbtype none -d "Version=$VERSION" \
    -d "Folder=$(cygpath -m "$PWD/$FOLDER")" -o "$OUT/$NAME.msi"
finish "$NAME.msi"
