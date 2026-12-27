#!/bin/sh
# Builds dist/Patchbay.driver. With an argument (address or thread) it builds
# only the test program, with that sanitizer. Builds for this Mac's processor;
# set ARCHS="arm64 x86_64" for both.
set -e
cd "$(dirname "$0")"
SAN=$1
ARCHS=${ARCHS:-$(uname -m)}
OUT=../target/driver-$(echo "$ARCHS" | tr " " "-")${SAN:+-$SAN}
ARCH=$(for a in $ARCHS; do printf -- "-arch %s " "$a"; done)
FLAGS="-std=c++17 $ARCH-mmacosx-version-min=14.2 -O2 -g -fblocks -fvisibility=hidden -Wall -Wno-reorder-init-list -Wno-invalid-offsetof -Ivendor/libASPL/include"
[ -n "$SAN" ] && FLAGS="$FLAGS -fsanitize=$SAN"
mkdir -p "$OUT"
rm -f "$OUT/host-test"
ls vendor/libASPL/src/*.cpp src/PatchbayDriver.cpp test/host.cpp | tr "\n" "\0" | xargs -0 -P ${JOBS:-6} -I{} sh -c \
  'o="$2/$(basename "$1").o"; [ "$o" -nt "$1" ] && [ "$o" -nt src/LoopbackRing.hpp ] && [ "$o" -nt src/PassThru.hpp ] || clang++ $3 -c "$1" -o "$o"' _ {} "$OUT" "$FLAGS"
clang++ $FLAGS "$OUT"/*.o -framework CoreFoundation -framework CoreAudio -o "$OUT/host-test"
[ -n "$SAN" ] && exit 0
B=../dist/Patchbay.driver
rm -rf "$B"; mkdir -p "$B/Contents/MacOS" "$B/Contents/Resources"
clang++ $FLAGS -bundle $(ls "$OUT"/*.o | grep -v host.cpp.o) -framework CoreFoundation -framework CoreAudio -o "$B/Contents/MacOS/Patchbay"
cp Info.plist "$B/Contents/"
cp vendor/libASPL/LICENSE "$B/Contents/Resources/libASPL-LICENSE"
codesign --force -s - "$B"
codesign --verify --strict "$B"
echo "Built dist/Patchbay.driver"
