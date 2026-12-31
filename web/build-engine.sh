#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Builds the Rust engine to WebAssembly, into web/engine.
set -eu
cd "$(dirname "$0")/.."

VERSION=0.2.130

if [ "$(wasm-bindgen --version 2>/dev/null)" != "wasm-bindgen $VERSION" ]; then
    echo "This needs wasm-bindgen $VERSION: cargo install wasm-bindgen-cli --version $VERSION" >&2
    exit 1
fi

cargo build --release --target wasm32-unknown-unknown -p crabslicer-web
wasm-bindgen --target web --remove-producers-section --out-dir web/engine \
    target/wasm32-unknown-unknown/release/crabslicer_web.wasm
