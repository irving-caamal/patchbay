#!/bin/sh
# Installs or updates the Patchbay audio driver. Run with sudo.
# Restarting the audio system interrupts all sound for a few seconds.
set -e
SRC="$(cd "$(dirname "$0")/.." && pwd)/dist/Patchbay.driver"
DIR=/Library/Audio/Plug-Ins/HAL
DST="$DIR/Patchbay.driver"
[ "$(id -u)" = 0 ] || { echo "Run this with sudo."; exit 1; }
codesign --verify --strict "$SRC" || { echo "Build the driver first: driver/build.sh"; exit 1; }
if [ -e "$DST" ]; then
  case "$(defaults read "$DST/Contents/Info" CFBundleIdentifier 2>/dev/null)" in
    io.github.irving-caamal.patchbay.driver|local.patchbay.driver) ;; # the second is from before the first release
    *) echo "$DST belongs to something else. Nothing was changed."; exit 1 ;;
  esac
fi
mkdir -p "$DIR"
rm -rf "$DST"
cp -R "$SRC" "$DST"
chown -R root:wheel "$DST"
chmod -R u=rwX,go=rX "$DST"
OLD=$(pgrep -x coreaudiod || true)
killall coreaudiod 2>/dev/null || true
sleep 2
# A stuck audio service ignores a polite request.
if [ -n "$OLD" ] && kill -0 $OLD 2>/dev/null; then kill -9 $OLD; sleep 2; fi
echo "Installed. Sound will return in a few seconds."
