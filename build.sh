#!/bin/sh
# Builds dist/Patchbay.app and dist/Patchbay.driver for this Mac.
set -e
cd "$(dirname "$0")"
# Terminals opened before Rust was installed do not know where it is.
PATH="$PATH:${CARGO_HOME:-$HOME/.cargo}/bin"
command -v cargo >/dev/null || { echo "Install Rust first: https://rustup.rs"; exit 1; }
xcode-select -p >/dev/null 2>&1 || { echo "Install Apple's command line tools first: xcode-select --install"; exit 1; }
# Keeps the names of your folders out of the app.
CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo$(printf '\037')--remap-path-prefix=$PWD=/patchbay"
export CARGO_ENCODED_RUSTFLAGS
cargo build --release --locked
A=dist/Patchbay.app
rm -rf "$A"
mkdir -p "$A/Contents/MacOS" "$A/Contents/Resources"
cp target/release/patchbay target/release/patchbay-engine "$A/Contents/MacOS/"
cp app/Info.plist "$A/Contents/Info.plist"
cp app/icons/icon.icns LICENSE "$A/Contents/Resources/"
codesign --force -s - -i io.github.irving-caamal.patchbay.engine "$A/Contents/MacOS/patchbay-engine"
codesign --force -s - "$A"
codesign --verify --deep --strict "$A"
echo "Built $A"
driver/build.sh
