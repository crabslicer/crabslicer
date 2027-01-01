#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Runs all tests on code that is optimized as in the packages. What is compiled for them is used for a package again.
set -eu
cd "$(dirname "$0")/.."
. packaging/common.sh

cargo test --release --workspace --locked --target $TARGET
