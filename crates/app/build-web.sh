#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Builds the app for the browser, into target/app-web. Any web server can serve that folder, at any address.
set -eu
cd "$(dirname "$0")/../.."

VERSION=0.2.130
OUT=target/app-web

if [ "$(wasm-bindgen --version 2>/dev/null)" != "wasm-bindgen $VERSION" ]; then
    echo "This needs wasm-bindgen $VERSION: cargo install wasm-bindgen-cli --version $VERSION" >&2
    exit 1
fi

./crates/app/get-profiles.sh

# For the window of licences in the app.
python3 packaging/licences.py --json wasm32-unknown-unknown > target/licences.json
export CRABSLICER_BUILD_LICENCES=target/licences.json

cargo build --release --lib --target wasm32-unknown-unknown -p crabslicer-app
rm -rf "$OUT"
mkdir -p "$OUT/app/samples"
wasm-bindgen --target web --no-typescript --remove-name-section --remove-producers-section --out-dir "$OUT/app" \
    "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/crabslicer_app.wasm"
cp crates/app/web/worker.js "$OUT/app/"
cp -R target/profiles "$OUT/app/"

for model in $(sed -n 's/.*sample!("[^"]*", "\([^"]*\)", "\([^"]*\)").*/\1\2/p' crates/app/src/files.rs); do
    cp "$model" "$OUT/app/samples/"
done

# A browser may keep files for a while. With a new address for each build, it never mixes those of two.
APP=app-$(find "$OUT/app" -type f | LC_ALL=C sort | tr '\n' '\0' | xargs -0 cat | cksum | cut -d ' ' -f 1)
mv "$OUT/app" "$OUT/$APP"
sed "s/FOLDER/$APP/g" crates/app/web/index.html > "$OUT/index.html"
cp docs/logo-simple.svg "$OUT/icon.svg"
