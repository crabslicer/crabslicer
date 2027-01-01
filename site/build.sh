#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Puts the website into target/site: these pages, with the browser app in the folder app.
# The app must have been built, with crates/app/build-web.sh.
set -eu
cd "$(dirname "$0")/.."

OUT=target/site

if [ ! -f target/app-web/index.html ]; then
    echo "This needs the browser app: ./crates/app/build-web.sh" >&2
    exit 1
fi

rm -rf "$OUT"
mkdir -p "$OUT"
cp -R site/index.html site/style.css site/crab.js site/fonts site/images site/desktop site/download site/ecosystem site/compatibility "$OUT/"
cp docs/logo.svg "$OUT/logo.svg"
cp docs/logo-simple.svg "$OUT/icon.svg"
cp -R target/app-web "$OUT/app"
