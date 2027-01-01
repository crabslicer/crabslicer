# SPDX-License-Identifier: AGPL-3.0-only
# What the packages for all systems need. The scripts beside it read this, from the folder of the repository.
#
# The names of the packages have no version, so that the website can link to those of the latest release. Don't change them.

VERSION=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
BUILD=${CARGO_TARGET_DIR:-target}
OUT=target/packages
WORK=target/packaging

mkdir -p "$OUT"
rm -rf "$WORK"
mkdir -p "$WORK"

./crates/app/get-profiles.sh
export CRABSLICER_BUILD_PROFILES=target/profiles

# What debuggers need makes the program several times larger.
export CARGO_PROFILE_RELEASE_DEBUG=0

# The tests and the packages are built for the same target, in the same way, so that the libraries are compiled once.
case $(uname -s) in
    Darwin)
        TARGET=aarch64-apple-darwin
        export MACOSX_DEPLOYMENT_TARGET=11.0
        ;;
    Linux)
        TARGET=x86_64-unknown-linux-gnu
        ;;
    *)
        TARGET=x86_64-pc-windows-msvc
        # With the C runtime inside, nothing else has to be installed.
        export RUSTFLAGS="-C target-feature=+crt-static"
        ;;
esac

# Builds the app for a target of Rust.
build() {
    cargo build --release --locked -p crabslicer-app --bin crabslicer --target "$1"
}

# Puts the licences of everything in the app into a folder, for the targets named after it.
add_licences() {
    folder=$1
    shift
    mkdir -p "$folder"
    cp LICENSE NOTICE "$folder/"
    cp -R LICENSES "$folder/"
    "${PYTHON:-python3}" packaging/licences.py "$@" > "$folder/LIBRARIES.txt"
}

# Writes the checksum of a package beside it.
finish() {
    (cd "$OUT" && if command -v sha256sum > /dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi > "$1.sha256")
    echo "Made $OUT/$1"
}
