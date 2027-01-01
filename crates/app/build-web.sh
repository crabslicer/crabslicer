#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Builds the app for the browser, into target/app-web. Any web server can serve that folder.
set -eu
cd "$(dirname "$0")/../.."

VERSION=0.2.130

if [ "$(wasm-bindgen --version 2>/dev/null)" != "wasm-bindgen $VERSION" ]; then
    echo "This needs wasm-bindgen $VERSION: cargo install wasm-bindgen-cli --version $VERSION" >&2
    exit 1
fi

cargo build --release --lib --target wasm32-unknown-unknown -p crabslicer-app
wasm-bindgen --target web --no-typescript --remove-producers-section --out-dir target/app-web \
    "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/crabslicer_app.wasm"
cp crates/app/web/index.html target/app-web/
