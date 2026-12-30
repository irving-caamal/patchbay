#!/bin/sh
# Builds dist/Patchbay.app and dist/Patchbay.driver for this Mac.
# Set ARCHS="arm64 x86_64" for both kinds of processor.
set -e
cd "$(dirname "$0")"
# Terminals opened before Rust was installed do not know where it is.
PATH="$PATH:${CARGO_HOME:-$HOME/.cargo}/bin"
command -v cargo >/dev/null || { echo "Install Rust first: https://rustup.rs"; exit 1; }
xcode-select -p >/dev/null 2>&1 || { echo "Install Apple's command line tools first: xcode-select --install"; exit 1; }
# Keeps the names of your folders out of the app.
CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo$(printf '\037')--remap-path-prefix=$PWD=/patchbay"
export CARGO_ENCODED_RUSTFLAGS
if [ -z "$ARCHS" ]; then
  cargo build --release --locked
  BUILT=target/release
else
  BUILT=target/universal
  mkdir -p "$BUILT"
  SLICES=
  for a in $ARCHS; do
    t=$(echo "$a" | sed s/arm64/aarch64/)-apple-darwin
    cargo build --release --locked --target "$t"
    SLICES="$SLICES target/$t/release"
  done
  for b in patchbay patchbay-engine; do
    # shellcheck disable=SC2046
    lipo -create $(for s in $SLICES; do echo "$s/$b"; done) -output "$BUILT/$b"
  done
fi
A=dist/Patchbay.app
rm -rf "$A"
mkdir -p "$A/Contents/MacOS" "$A/Contents/Resources/tools/driver"
cp "$BUILT/patchbay" "$BUILT/patchbay-engine" "$A/Contents/MacOS/"
cp app/Info.plist "$A/Contents/Info.plist"
cp app/icons/icon.icns LICENSE "$A/Contents/Resources/"
# For people who installed a download and have no copy of this folder.
cp uninstall.sh stop.sh "$A/Contents/Resources/tools/"
cp driver/uninstall.sh driver/recover.sh "$A/Contents/Resources/tools/driver/"
codesign --force -s - -i io.github.irving-caamal.patchbay.engine "$A/Contents/MacOS/patchbay-engine"
codesign --force -s - "$A"
codesign --verify --deep --strict "$A"
echo "Built $A"
driver/build.sh
