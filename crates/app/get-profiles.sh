#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Gets OrcaSlicer's profiles, and packs them into target/profiles, where the app looks for them.
set -eu
cd "$(dirname "$0")/../.."

sh reference/source.sh
# ORCA_SOURCE is from the folder reference, as in source.sh.
SOURCE=$(cd reference && cd "${ORCA_SOURCE:-src}" && pwd)
cargo run --release -q -p crabslicer-profiles --example pack -- "$SOURCE/resources/profiles" target/profiles
