#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Gets OrcaSlicer's source and profiles, of the version that this is a port of, into reference/src.
set -eu
cd "$(dirname "$0")"

VERSION=v2.4.2
COMMIT=8500fcdccaa10b5099ac20d252af3a7c560046f1
SOURCE=${ORCA_SOURCE:-src}

if [ ! -d "$SOURCE" ]; then
    git -c advice.detachedHead=false clone -q --depth 1 --branch "$VERSION" --filter=blob:none --sparse \
        https://github.com/OrcaSlicer/OrcaSlicer.git "$SOURCE"
    git -C "$SOURCE" sparse-checkout set src/libslic3r deps_src resources/profiles
fi
[ -d "$SOURCE/resources/profiles" ] || git -C "$SOURCE" sparse-checkout add resources/profiles

[ "$(git -C "$SOURCE" rev-parse HEAD)" = "$COMMIT" ] || { echo "$SOURCE is not OrcaSlicer $VERSION" >&2; exit 1; }
