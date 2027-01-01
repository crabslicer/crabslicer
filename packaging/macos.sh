#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Makes the app for macOS, for Apple and Intel processors, in a disk image. It is not signed by a known developer yet.
set -eu
cd "$(dirname "$0")/.."
. packaging/common.sh

NAME=crabslicer-$VERSION-macos-universal.dmg
IMAGE=$WORK/image
CONTENTS=$IMAGE/CrabSlicer.app/Contents

export MACOSX_DEPLOYMENT_TARGET=11.0
build aarch64-apple-darwin
build x86_64-apple-darwin

mkdir -p "$CONTENTS/MacOS" "$CONTENTS/Resources" "$WORK/icon.iconset"
lipo -create -output "$CONTENTS/MacOS/CrabSlicer" \
    "$BUILD/aarch64-apple-darwin/release/crabslicer" "$BUILD/x86_64-apple-darwin/release/crabslicer"
sed -e "s/VERSION/$VERSION/g" -e "s/OLDEST/$MACOSX_DEPLOYMENT_TARGET/g" packaging/Info.plist > "$CONTENTS/Info.plist"
add_licences "$CONTENTS/Resources/licences" aarch64-apple-darwin x86_64-apple-darwin

for size in 16 32 128 256 512; do
    double=$((size * 2))
    sips -z $size $size packaging/icon.png --out "$WORK/icon.iconset/icon_${size}x$size.png" > /dev/null
    sips -z $double $double packaging/icon.png --out "$WORK/icon.iconset/icon_${size}x$size@2x.png" > /dev/null
done

iconutil -c icns -o "$CONTENTS/Resources/CrabSlicer.icns" "$WORK/icon.iconset"

# Without a name. It only tells that nothing was changed, without which macOS calls a download damaged.
codesign --force --sign - "$IMAGE/CrabSlicer.app"
codesign --verify --strict "$IMAGE/CrabSlicer.app"

ln -s /Applications "$IMAGE/Applications"
hdiutil create -quiet -ov -volname CrabSlicer -fs HFS+ -format UDZO -srcfolder "$IMAGE" "$OUT/$NAME"
finish "$NAME"
